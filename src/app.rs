use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use adw::prelude::*;
use anyhow::{Context, Result, bail};
use glib::ControlFlow;
use glib::prelude::*;
use gtk::gio;
use gtk4 as gtk;
use libadwaita as adw;
use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use alcor::backend::Backend;
use alcor::convert::convert_job;
use alcor::ffprobe::{self, SourceInfo};
use alcor::formats::{ConversionSettings, OutputFormat, Preset, UrlOutput, builtin_presets};
use alcor::metadata::{Metadata, TagValues, read_metadata};
use alcor::naming;
use alcor::plan::{
    ConflictPolicy, FolderLayout, Job, JobStatus, OutputSettings, PlannedOutput, Source, plan_job,
};
use alcor::process::Cancellation;
use alcor::ytdlp::UrlProbe;

use crate::dialogs::{self, ConflictChoice};
use crate::metadata_dialog;
use crate::url_dialog;

const INPUT_EXTENSIONS: &[&str] = &[
    "aac", "alac", "flac", "m4a", "m4b", "mp3", "oga", "ogg", "opus", "wav", "m4v", "mp4", "mov",
    "webm",
];

const SAMPLE_RATES: [u32; 10] = [
    8_000, 11_025, 16_000, 22_050, 32_000, 44_100, 48_000, 88_200, 96_000, 192_000,
];
const SAMPLE_RATE_LABELS: [&str; 11] = [
    "Same as source",
    "8 kHz",
    "11.025 kHz",
    "16 kHz",
    "22.05 kHz",
    "32 kHz",
    "44.1 kHz",
    "48 kHz",
    "88.2 kHz",
    "96 kHz",
    "192 kHz",
];
const CHANNEL_VALUES: [u16; 4] = [1, 2, 6, 8];
const CHANNEL_LABELS: [&str; 5] = ["Same as source", "Mono", "Stereo", "5.1", "7.1"];
const CONFLICT_LABELS: [&str; 4] = ["Ask", "Skip", "Overwrite", "Rename"];

thread_local! {
    static CURRENT_APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

#[derive(Serialize, Deserialize, Default)]
struct Config {
    #[serde(default)]
    last_input_dir: Option<PathBuf>,
    #[serde(default)]
    last_output_dir: Option<PathBuf>,
    #[serde(default)]
    custom_presets: Vec<Preset>,
}

fn config_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
    Some(base.join("sirius-os").join("alcor.json"))
}

fn load_config() -> Config {
    config_path()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save_config(config: &Config) {
    let Some(path) = config_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(config) {
        let _ = std::fs::write(path, text);
    }
}

fn default_output_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Music")
        .join("Alcor")
}

fn preset_entries(config: &Config) -> Vec<Preset> {
    let mut result = Vec::new();
    result.push(Preset {
        name: "Custom".into(),
        settings: ConversionSettings::default(),
    });
    result.extend(builtin_presets());
    result.extend(
        config
            .custom_presets
            .iter()
            .filter(|preset| !preset.name.eq_ignore_ascii_case("Custom"))
            .cloned(),
    );
    result
}

fn default_bitrate(format: OutputFormat) -> u32 {
    match format {
        OutputFormat::AacM4a => 320,
        OutputFormat::Mp3 => 320,
        OutputFormat::OggVorbis => 500,
        OutputFormat::Opus => 512,
        _ => 0,
    }
}

fn selected_sample_rate(index: u32) -> Option<u32> {
    if index == 0 {
        None
    } else {
        SAMPLE_RATES.get((index - 1) as usize).copied()
    }
}

fn sample_rate_index(rate: Option<u32>) -> u32 {
    rate.and_then(|rate| SAMPLE_RATES.iter().position(|value| *value == rate))
        .map(|position| position as u32 + 1)
        .unwrap_or(0)
}

fn selected_channels(index: u32) -> Option<u16> {
    if index == 0 {
        None
    } else {
        CHANNEL_VALUES.get((index - 1) as usize).copied()
    }
}

fn channels_index(channels: Option<u16>) -> u32 {
    channels
        .and_then(|channels| CHANNEL_VALUES.iter().position(|value| *value == channels))
        .map(|position| position as u32 + 1)
        .unwrap_or(0)
}

fn supported_input(path: &Path) -> bool {
    path.extension()
        .and_then(|value| value.to_str())
        .is_some_and(|extension| {
            INPUT_EXTENSIONS
                .iter()
                .any(|candidate| extension.eq_ignore_ascii_case(candidate))
        })
}

fn probe_with_fallback(backend: &Backend, path: &Path) -> Result<SourceInfo> {
    match ffprobe::probe(&backend.active.ffprobe, path) {
        Ok(info) => Ok(info),
        Err(primary_error) => {
            if let Some(fallback) = &backend.fallback {
                ffprobe::probe(&fallback.ffprobe, path).with_context(|| {
                    format!(
                        "preferred ffprobe failed ({primary_error:#}) and bundled ffprobe also failed"
                    )
                })
            } else {
                Err(primary_error)
            }
        }
    }
}

fn pattern_after_layout_change(current: &str, layout: FolderLayout) -> Option<&'static str> {
    let current = current.trim();
    if current == naming::DEFAULT_PATTERN || current == naming::TRACK_TITLE_PATTERN {
        let recommended = layout.recommended_pattern();
        if current != recommended {
            return Some(recommended);
        }
    }
    None
}

fn load_file_job(
    backend: &Backend,
    id: u64,
    path: &Path,
    root: Option<PathBuf>,
) -> std::result::Result<Job, String> {
    let info = probe_with_fallback(backend, path)
        .map_err(|error| format!("{}: {error:#}", path.display()))?;
    if info.audio_codec.is_none() {
        return Err(format!("{}: no audio stream", path.display()));
    }
    let mut metadata = read_metadata(path).ok().flatten().unwrap_or_default();
    let fallback = TagValues::from_source_info(&info);
    if metadata.values.title.is_empty() {
        metadata.values.title = fallback.title;
    }
    if metadata.values.artist.is_empty() {
        metadata.values.artist = fallback.artist;
    }
    if metadata.values.album.is_empty() {
        metadata.values.album = fallback.album;
    }
    Ok(Job {
        id,
        source: Source::File {
            path: path.to_path_buf(),
            root,
        },
        metadata,
        source_info: Some(info),
        status: JobStatus::Ready,
        progress: 0.0,
        error: None,
        output: None,
    })
}

fn is_local_job(job: &Job) -> bool {
    matches!(job.source, Source::File { .. })
}

fn source_summary(job: &Job) -> String {
    match &job.source {
        Source::File { path, .. } => job
            .source_info
            .as_ref()
            .map(SourceInfo::summary)
            .unwrap_or_else(|| {
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string())
            }),
        Source::Url { output, .. } => format!("Remote URL · {}", output.label()),
    }
}

fn source_details(job: &Job) -> String {
    match &job.source {
        Source::File { path, .. } => {
            let mut text = path.display().to_string();
            if let Some(info) = &job.source_info {
                text.push('\n');
                text.push_str(&info.summary());
            }
            text
        }
        Source::Url { url, output } => format!("{url}\nRemote URL · {}", output.label()),
    }
}

fn job_status_text(job: &Job) -> String {
    match job.status {
        JobStatus::Ready => "Ready".into(),
        JobStatus::Queued => "Queued".into(),
        JobStatus::Running => format!("Converting — {:.0}%", (job.progress * 100.0).round()),
        JobStatus::Done => "Done".into(),
        JobStatus::Skipped => "Skipped".into(),
        JobStatus::Failed => "Failed".into(),
        JobStatus::Cancelled => "Cancelled".into(),
    }
}

fn format_output_details(
    job: &Job,
    conversion: &ConversionSettings,
    output: &OutputSettings,
) -> String {
    let mut reserved = HashSet::new();
    let plan = match plan_job(
        job,
        conversion,
        output,
        output.conflict_policy,
        &mut reserved,
    ) {
        Ok(plan) => plan,
        Err(error) => return format!("Cannot plan output: {error:#}"),
    };
    let mut lines = Vec::new();
    match &job.source {
        Source::File { .. } => {
            if conversion.format.is_copy() {
                let extension = plan
                    .target
                    .extension()
                    .map(|value| value.to_string_lossy().to_uppercase())
                    .unwrap_or_else(|| "?".into());
                lines.push(format!("Format: Copy audio ({extension} container)"));
            } else {
                let bitrate = job
                    .source_info
                    .as_ref()
                    .and_then(|info| conversion.effective_for(info).ok())
                    .and_then(|settings| settings.bitrate_kbps);
                let label = match bitrate {
                    Some(bitrate) => format!("{} · {} kb/s", conversion.format.label(), bitrate),
                    None => conversion.format.label().to_string(),
                };
                lines.push(format!("Format: {label}"));
            }
        }
        Source::Url { output, .. } => {
            lines.push(format!("Format: {}", output.label()));
        }
    }
    lines.push(format!("Action: {}", plan.action.label()));
    lines.push(format!("Target: {}", plan.target.display()));
    if plan.conflict {
        lines.push(
            "Conflict: an output already exists or collides with another queued file.".into(),
        );
    }
    if plan.renamed {
        lines.push("The target was renamed to avoid a conflict.".into());
    }
    lines.join("\n")
}

fn build_row(job: &Job) -> (gtk::ListBoxRow, gtk::Label, gtk::Label, gtk::Label) {
    let title = gtk::Label::new(Some(&job.display_title()));
    title.set_xalign(0.0);
    title.set_hexpand(true);
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    let info = gtk::Label::new(Some(&source_summary(job)));
    info.set_xalign(0.0);
    info.set_hexpand(true);
    info.set_ellipsize(gtk::pango::EllipsizeMode::End);
    info.add_css_class("dim-label");
    let status = gtk::Label::new(Some(&job_status_text(job)));
    status.set_xalign(0.0);
    status.add_css_class("dim-label");
    let content = gtk::Box::new(gtk::Orientation::Vertical, 2);
    content.set_margin_top(6);
    content.set_margin_bottom(6);
    content.set_margin_start(8);
    content.set_margin_end(8);
    content.append(&title);
    content.append(&info);
    content.append(&status);
    let row = gtk::ListBoxRow::new();
    row.set_child(Some(&content));
    row.set_tooltip_text(Some(&job_tooltip(&job)));
    (row, title, info, status)
}

#[derive(Clone)]
struct RowWidgets {
    row: gtk::ListBoxRow,
    title: gtk::Label,
    info: gtk::Label,
    status: gtk::Label,
}

enum WorkerEvent {
    Started(usize),
    Progress(usize, f32),
    Finished(usize, std::result::Result<JobStatus, String>),
    QueueDone,
}

struct WorkerState {
    receiver: Receiver<WorkerEvent>,
    cancel: Cancellation,
}

pub struct App {
    pub window: adw::ApplicationWindow,
    backend: Backend,
    config: RefCell<Config>,
    jobs: RefCell<Vec<Job>>,
    next_id: Cell<u64>,
    guard: Cell<bool>,
    running: Cell<bool>,
    output_dir: RefCell<PathBuf>,
    presets: RefCell<Vec<Preset>>,
    row_widgets: RefCell<HashMap<u64, RowWidgets>>,
    worker: RefCell<Option<WorkerState>>,
    run_total: Cell<usize>,
    run_completed: Cell<usize>,
    list: gtk::ListBox,
    count_label: gtk::Label,
    progress_bar: gtk::ProgressBar,
    status_label: gtk::Label,
    preset_dropdown: gtk::DropDown,
    format_dropdown: gtk::DropDown,
    bitrate_entry: gtk::Entry,
    sample_rate_dropdown: gtk::DropDown,
    channels_dropdown: gtk::DropDown,
    pattern_entry: gtk::Entry,
    folder_layout_dropdown: gtk::DropDown,
    skip_existing: gtk::CheckButton,
    preserve_metadata: gtk::CheckButton,
    conflict_dropdown: gtk::DropDown,
    output_dir_label: gtk::Label,
    source_details_label: gtk::Label,
    output_details_label: gtk::Label,
    error_details_label: gtk::Label,
    lossy_warning: gtk::Label,
    add_button: gtk::MenuButton,
    remove_button: gtk::Button,
    clear_button: gtk::Button,
    retry_button: gtk::Button,
    preview_button: gtk::Button,
    convert_button: gtk::Button,
    cancel_button: gtk::Button,
    edit_metadata_button: gtk::Button,
    save_preset_button: gtk::Button,
    settings_box: gtk::Box,
}

fn job_tooltip(job: &Job) -> String {
    let mut text = match &job.source {
        Source::File { path, .. } => path.display().to_string(),
        Source::Url { url, .. } => url.clone(),
    };
    if let Some(error) = &job.error {
        text.push('\n');
        text.push_str(error);
    }
    text
}

impl App {
    pub fn job(&self, id: u64) -> Option<Job> {
        self.jobs.borrow().iter().find(|job| job.id == id).cloned()
    }

    pub fn yt_dlp_candidates(&self) -> Vec<PathBuf> {
        self.backend.yt_dlp_candidates()
    }

    fn status(&self, text: impl AsRef<str>) {
        self.status_label.set_text(text.as_ref());
    }

    fn selected_job_indices(&self) -> Vec<usize> {
        let jobs = self.jobs.borrow();
        self.list
            .selected_rows()
            .iter()
            .filter_map(|row| {
                let index = row.index() as usize;
                (index < jobs.len()).then_some(index)
            })
            .collect()
    }

    fn selected_job_ids(&self) -> Vec<u64> {
        let jobs = self.jobs.borrow();
        self.list
            .selected_rows()
            .iter()
            .filter_map(|row| jobs.get(row.index() as usize).map(|job| job.id))
            .collect()
    }

    fn update_count_label(&self) {
        let total = self.jobs.borrow().len();
        let selected = self.list.selected_rows().len();
        let text = if total == 0 {
            "No files".to_string()
        } else if selected == 0 {
            format!("{total} files")
        } else {
            format!("{total} files · {selected} selected")
        };
        self.count_label.set_text(&text);
    }

    fn update_row(&self, id: u64) {
        let Some(job) = self.job(id) else {
            return;
        };
        if let Some(widgets) = self.row_widgets.borrow().get(&id).cloned() {
            widgets.title.set_text(&job.display_title());
            widgets.info.set_text(&source_summary(&job));
            widgets.status.set_text(&job_status_text(&job));
            widgets.row.set_tooltip_text(Some(&job_tooltip(&job)));
        }
    }

    fn rebuild_list(&self, select_ids: Option<Vec<u64>>) {
        let previous = self.selected_job_ids();
        let jobs = self.jobs.borrow().clone();
        let wanted = select_ids.unwrap_or(previous);
        self.guard.set(true);
        self.list.remove_all();
        self.row_widgets.borrow_mut().clear();
        for job in &jobs {
            let (row, title, info, status) = build_row(job);
            self.row_widgets.borrow_mut().insert(
                job.id,
                RowWidgets {
                    row: row.clone(),
                    title,
                    info,
                    status,
                },
            );
            self.list.append(&row);
        }
        for id in &wanted {
            if let Some(position) = jobs.iter().position(|job| job.id == *id) {
                if let Some(row) = self.list.row_at_index(position as i32) {
                    self.list.select_row(Some(&row));
                }
            }
        }
        if self.list.selected_rows().is_empty() && !jobs.is_empty() {
            if let Some(row) = self.list.row_at_index(0) {
                self.list.select_row(Some(&row));
            }
        }
        self.guard.set(false);
        self.update_count_label();
        self.update_details();
    }

    fn update_details(&self) {
        let selected = self.selected_job_indices();
        let selected_ids: Vec<u64> = {
            let jobs = self.jobs.borrow();
            selected
                .iter()
                .filter_map(|index| jobs.get(*index).map(|job| job.id))
                .collect()
        };
        if selected_ids.len() == 1 {
            if let Some(job) = self.job(selected_ids[0]) {
                self.source_details_label
                    .set_text(&format!("Source\n{}", source_details(&job)));
                let output_text = match (
                    self.current_conversion_settings(),
                    self.current_output_settings(),
                ) {
                    (Ok(conversion), Ok(output)) => {
                        format_output_details(&job, &conversion, &output)
                    }
                    (Err(error), _) => format!("Cannot plan output: {error:#}"),
                    (_, Err(error)) => format!("Cannot plan output: {error:#}"),
                };
                self.output_details_label
                    .set_text(&format!("Output\n{output_text}"));
                self.error_details_label
                    .set_text(job.error.as_deref().unwrap_or(""));
                self.error_details_label
                    .set_visible(job.error.as_deref().is_some_and(|error| !error.is_empty()));
                self.edit_metadata_button
                    .set_sensitive(!self.running.get() && is_local_job(&job));
            }
        } else if selected_ids.len() > 1 {
            self.source_details_label
                .set_text(&format!("{} files selected.", selected_ids.len()));
            self.output_details_label
                .set_text("Use Preview / Dry run to review planned output paths.");
            self.error_details_label.set_text("");
            self.error_details_label.set_visible(false);
            self.edit_metadata_button.set_sensitive(false);
        } else {
            self.source_details_label
                .set_text("Select a file or add files to begin.");
            self.output_details_label.set_text("");
            self.error_details_label.set_text("");
            self.error_details_label.set_visible(false);
            self.edit_metadata_button.set_sensitive(false);
        }
        match self.current_conversion_settings() {
            Ok(conversion) => self.lossy_warning.set_visible(conversion.format.is_lossy()),
            Err(_) => self.lossy_warning.set_visible(true),
        }
        self.update_controls();
    }

    fn update_controls(&self) {
        let running = self.running.get();
        let jobs_empty = self.jobs.borrow().is_empty();
        let has_failed = self
            .jobs
            .borrow()
            .iter()
            .any(|job| job.status == JobStatus::Failed);
        let has_selection = !self.list.selected_rows().is_empty();
        self.add_button.set_sensitive(!running);
        self.convert_button.set_sensitive(!running && !jobs_empty);
        self.preview_button.set_sensitive(!running && !jobs_empty);
        self.cancel_button.set_sensitive(running);
        self.remove_button.set_sensitive(!running && has_selection);
        self.clear_button.set_sensitive(!running && !jobs_empty);
        self.retry_button.set_sensitive(!running && has_failed);
        self.settings_box.set_sensitive(!running);
        if running {
            self.edit_metadata_button.set_sensitive(false);
        }
        self.window.set_title(Some(if running {
            "Alcor — converting"
        } else {
            "Alcor"
        }));
    }

    fn current_conversion_settings(&self) -> Result<ConversionSettings> {
        let format = OutputFormat::ALL
            .get(self.format_dropdown.selected() as usize)
            .copied()
            .unwrap_or_default();
        let bitrate = if format.is_lossy() {
            let text = self.bitrate_entry.text().trim().to_string();
            if text.is_empty() {
                bail!("enter a bitrate for {}", format.label());
            }
            Some(
                text.parse::<u32>()
                    .map_err(|_| anyhow::anyhow!("invalid bitrate: {text}"))?,
            )
        } else {
            None
        };
        let settings = ConversionSettings {
            format,
            bitrate_kbps: bitrate,
            sample_rate: selected_sample_rate(self.sample_rate_dropdown.selected()),
            channels: selected_channels(self.channels_dropdown.selected()),
        };
        settings.validate()?;
        Ok(settings)
    }

    fn current_output_settings(&self) -> Result<OutputSettings> {
        let output_dir = self.output_dir.borrow().clone();
        let pattern = self.pattern_entry.text().trim().to_string();
        if pattern.is_empty() {
            bail!("filename pattern is empty");
        }
        naming::validate(&pattern)?;
        if output_dir.as_os_str().is_empty() {
            bail!("choose an output folder");
        }
        let conflict_policy = self
            .conflict_dropdown
            .selected()
            .try_into()
            .ok()
            .and_then(|index: usize| {
                [
                    ConflictPolicy::Ask,
                    ConflictPolicy::Skip,
                    ConflictPolicy::Overwrite,
                    ConflictPolicy::Rename,
                ]
                .get(index)
                .copied()
            })
            .unwrap_or(ConflictPolicy::Ask);
        Ok(OutputSettings {
            output_dir,
            folder_layout: FolderLayout::ALL
                .get(self.folder_layout_dropdown.selected() as usize)
                .copied()
                .unwrap_or_default(),
            filename_pattern: pattern,
            conflict_policy,
            skip_existing_format: self.skip_existing.is_active(),
            preserve_metadata: self.preserve_metadata.is_active(),
        })
    }

    fn mark_custom(&self) {
        if self.guard.get() {
            return;
        }
        self.guard.set(true);
        self.preset_dropdown.set_selected(0);
        self.guard.set(false);
    }

    fn update_format_sensitivity(&self, format: OutputFormat) {
        let lossy = format.is_lossy();
        self.bitrate_entry.set_sensitive(lossy);
        if !lossy {
            self.bitrate_entry.set_text("");
        }
        let copy = format.is_copy();
        self.sample_rate_dropdown.set_sensitive(!copy);
        self.channels_dropdown.set_sensitive(!copy);
        if copy {
            self.sample_rate_dropdown.set_selected(0);
            self.channels_dropdown.set_selected(0);
        }
    }

    fn apply_conversion_settings(&self, settings: &ConversionSettings) {
        self.guard.set(true);
        if let Some(index) = OutputFormat::ALL
            .iter()
            .position(|format| *format == settings.format)
        {
            self.format_dropdown.set_selected(index as u32);
        }
        self.bitrate_entry.set_text(
            &settings
                .bitrate_kbps
                .map(|value| value.to_string())
                .unwrap_or_default(),
        );
        self.sample_rate_dropdown
            .set_selected(sample_rate_index(settings.sample_rate));
        self.channels_dropdown
            .set_selected(channels_index(settings.channels));
        self.update_format_sensitivity(settings.format);
        self.guard.set(false);
    }

    fn on_preset_selected(&self) {
        if self.guard.get() {
            return;
        }
        let index = self.preset_dropdown.selected() as usize;
        if index == 0 {
            return;
        }
        let Some(preset) = self.presets.borrow().get(index).cloned() else {
            return;
        };
        self.apply_conversion_settings(&preset.settings);
        self.update_details();
    }

    fn on_format_changed(&self) {
        if self.guard.get() {
            return;
        }
        let format = OutputFormat::ALL
            .get(self.format_dropdown.selected() as usize)
            .copied()
            .unwrap_or_default();
        self.guard.set(true);
        self.update_format_sensitivity(format);
        if format.is_lossy() {
            let current = self.bitrate_entry.text().trim().parse::<u32>().ok();
            let valid = current.is_some_and(|value| {
                format
                    .bitrate_limits()
                    .is_some_and(|(low, high)| (low..=high).contains(&value))
            });
            if !valid {
                self.bitrate_entry
                    .set_text(&default_bitrate(format).to_string());
            }
        }
        self.guard.set(false);
        self.mark_custom();
        self.update_details();
    }

    fn on_conversion_control_changed(&self) {
        if self.guard.get() {
            return;
        }
        self.mark_custom();
        self.update_details();
    }

    fn on_output_control_changed(&self) {
        if self.guard.get() {
            return;
        }
        self.update_details();
    }

    fn on_folder_layout_changed(&self) {
        if self.guard.get() {
            return;
        }
        let layout = FolderLayout::ALL
            .get(self.folder_layout_dropdown.selected() as usize)
            .copied()
            .unwrap_or_default();
        let current = self.pattern_entry.text().trim().to_string();
        if let Some(recommended) = pattern_after_layout_change(&current, layout) {
            self.guard.set(true);
            self.pattern_entry.set_text(recommended);
            self.guard.set(false);
        }
        self.update_details();
    }

    fn refresh_preset_dropdown(&self, selected_index: Option<usize>) {
        let names: Vec<String> = self
            .presets
            .borrow()
            .iter()
            .map(|preset| preset.name.clone())
            .collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let list = gtk::StringList::new(&refs);
        let selected = selected_index
            .unwrap_or(self.preset_dropdown.selected() as usize)
            .min(names.len().saturating_sub(1));
        self.guard.set(true);
        self.preset_dropdown.set_model(Some(&list));
        self.preset_dropdown.set_selected(selected as u32);
        self.guard.set(false);
    }

    fn update_after_library_change(&self, select_ids: Vec<u64>) {
        self.rebuild_list(Some(select_ids));
        self.update_count_label();
    }

    pub fn add_url_job(&self, url: String, output: UrlOutput, probe: UrlProbe) {
        if self.running.get() {
            self.status("Wait for the current conversion to finish before adding URLs.");
            return;
        }
        let id = self.next_id.get();
        self.next_id.set(id + 1);
        let source_info = SourceInfo {
            format_name: "webm".into(),
            format_long_name: "WebM/Opus".into(),
            duration_secs: probe.duration_secs.unwrap_or(0.0),
            audio_codec: Some("opus".into()),
            audio_codec_long: Some("Opus".into()),
            title: Some(probe.title.clone()),
            artist: probe.uploader.clone(),
            ..SourceInfo::default()
        };
        self.jobs.borrow_mut().push(Job {
            id,
            source: Source::Url { url, output },
            metadata: probe.metadata(),
            source_info: Some(source_info),
            status: JobStatus::Ready,
            progress: 0.0,
            error: None,
            output: None,
        });
        self.update_after_library_change(vec![id]);
        self.status("Added URL. Choose a filename pattern and convert when ready.");
    }

    pub fn update_job_metadata(&self, id: u64, metadata: Metadata) {
        let mut changed = false;
        {
            let mut jobs = self.jobs.borrow_mut();
            if let Some(job) = jobs.iter_mut().find(|job| job.id == id) {
                job.metadata = metadata;
                job.status = JobStatus::Ready;
                job.progress = 0.0;
                job.error = None;
                job.output = None;
                changed = true;
            }
        }
        if changed {
            if !self.preserve_metadata.is_active() {
                self.guard.set(true);
                self.preserve_metadata.set_active(true);
                self.guard.set(false);
            }
            self.update_row(id);
            self.update_details();
            self.status("Tags updated for the output file.");
        }
    }

    pub fn add_input_paths(&self, paths: Vec<PathBuf>) {
        if self.running.get() {
            self.status("Wait for the current conversion to finish before adding files.");
            return;
        }
        let mut candidates: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();
        let mut errors = Vec::new();
        let mut last_input = None;
        for path in &paths {
            if path.is_dir() {
                if last_input.is_none() {
                    last_input = Some(path.clone());
                }
                let mut files: Vec<PathBuf> = WalkDir::new(path)
                    .follow_links(false)
                    .into_iter()
                    .filter_map(std::result::Result::ok)
                    .filter(|entry| entry.file_type().is_file())
                    .map(|entry| entry.into_path())
                    .filter(|candidate| supported_input(candidate))
                    .collect();
                files.sort();
                for file in files {
                    candidates.push((file, Some(path.clone())));
                }
            } else if path.is_file() {
                if last_input.is_none() {
                    last_input = path.parent().map(Path::to_path_buf);
                }
                if supported_input(path) {
                    candidates.push((path.clone(), None));
                } else {
                    errors.push(format!("{}: unsupported file type", path.display()));
                }
            } else {
                errors.push(format!("{}: not a file or folder", path.display()));
            }
        }
        if let Some(directory) = last_input {
            self.config.borrow_mut().last_input_dir = Some(directory);
            save_config(&self.config.borrow());
        }
        let mut jobs = self.jobs.borrow_mut();
        let mut added = 0usize;
        let mut first_new = None;
        for (path, root) in candidates {
            if jobs
                .iter()
                .any(|job| job.source.file_path() == Some(path.as_path()))
            {
                continue;
            }
            let id = self.next_id.get();
            match load_file_job(&self.backend, id, &path, root) {
                Ok(job) => {
                    self.next_id.set(id + 1);
                    if first_new.is_none() {
                        first_new = Some(id);
                    }
                    jobs.push(job);
                    added += 1;
                }
                Err(error) => errors.push(error),
            }
        }
        drop(jobs);
        if added > 0 {
            self.update_after_library_change(first_new.into_iter().collect());
        }
        if errors.is_empty() {
            self.status(format!("Added {added} file(s)."));
        } else if added == 0 {
            self.status(format!("No files added: {}", errors[0]));
        } else {
            self.status(format!(
                "Added {added} file(s); {} failed: {}",
                errors.len(),
                errors[0]
            ));
        }
    }

    fn open_files_dialog(self: &Rc<Self>) {
        let dialog = gtk::FileDialog::new();
        dialog.set_title("Add audio or M4V files");
        dialog.set_modal(true);
        if let Some(directory) = self.config.borrow().last_input_dir.as_ref() {
            if directory.is_dir() {
                dialog.set_initial_folder(Some(&gio::File::for_path(directory)));
            }
        }
        let app = self.clone();
        dialog.open_multiple(Some(&self.window), gio::Cancellable::NONE, move |result| {
            let Ok(model) = result else {
                return;
            };
            let mut paths = Vec::new();
            for index in 0..model.n_items() {
                if let Some(file) = model
                    .item(index)
                    .and_then(|item| item.downcast::<gio::File>().ok())
                    && let Some(path) = file.path()
                {
                    paths.push(path);
                }
            }
            app.add_input_paths(paths);
        });
    }

    fn open_folder_dialog(self: &Rc<Self>) {
        let dialog = gtk::FileDialog::new();
        dialog.set_title("Add a folder");
        dialog.set_modal(true);
        if let Some(directory) = self.config.borrow().last_input_dir.as_ref() {
            if directory.is_dir() {
                dialog.set_initial_folder(Some(&gio::File::for_path(directory)));
            }
        }
        let app = self.clone();
        dialog.select_folder(Some(&self.window), gio::Cancellable::NONE, move |result| {
            let Ok(folder) = result else {
                return;
            };
            if let Some(path) = folder.path() {
                app.add_input_paths(vec![path]);
            }
        });
    }

    fn open_url_dialog(self: &Rc<Self>) {
        url_dialog::open(self.clone());
    }

    fn choose_output_folder(self: &Rc<Self>) {
        let dialog = gtk::FileDialog::new();
        dialog.set_title("Choose output folder");
        dialog.set_modal(true);
        let current = self.output_dir.borrow().clone();
        if current.is_dir() {
            dialog.set_initial_folder(Some(&gio::File::for_path(&current)));
        }
        let app = self.clone();
        dialog.select_folder(Some(&self.window), gio::Cancellable::NONE, move |result| {
            let Ok(folder) = result else {
                return;
            };
            if let Some(path) = folder.path() {
                *app.output_dir.borrow_mut() = path.clone();
                app.output_dir_label.set_text(&path.to_string_lossy());
                app.config.borrow_mut().last_output_dir = Some(path);
                save_config(&app.config.borrow());
                app.update_details();
            }
        });
    }

    fn edit_selected_metadata(self: &Rc<Self>) {
        let selected = self.selected_job_ids();
        if selected.len() != 1 {
            self.status("Select exactly one local file to edit its tags.");
            return;
        }
        metadata_dialog::open(self.clone(), selected[0]);
    }

    fn save_preset(self: &Rc<Self>) {
        let settings = match self.current_conversion_settings() {
            Ok(settings) => settings,
            Err(error) => {
                dialogs::show_error(&self.window, "Invalid preset", &format!("{error:#}"));
                return;
            }
        };
        let app = self.clone();
        dialogs::prompt_text(
            &self.window,
            "Save preset",
            "Preset name",
            "",
            "Save",
            move |name| {
                let name = name.trim().to_string();
                if name.is_empty() {
                    dialogs::show_error(&app.window, "Preset not saved", "Give the preset a name.");
                    return;
                }
                if app.presets.borrow().iter().any(|preset| {
                    preset.name.eq_ignore_ascii_case(&name)
                        && !preset.name.eq_ignore_ascii_case("Custom")
                }) {
                    dialogs::show_error(
                        &app.window,
                        "Preset not saved",
                        "A preset with that name already exists.",
                    );
                    return;
                }
                let preset = Preset {
                    name: name.clone(),
                    settings: settings.clone(),
                };
                app.presets.borrow_mut().push(preset.clone());
                let index = app.presets.borrow().len() - 1;
                app.config.borrow_mut().custom_presets.push(preset);
                save_config(&app.config.borrow());
                app.refresh_preset_dropdown(Some(index));
                app.status(format!("Saved preset “{name}”."));
            },
        );
    }

    fn remove_selected(&self) {
        if self.running.get() {
            return;
        }
        let ids: HashSet<u64> = self.selected_job_ids().into_iter().collect();
        if ids.is_empty() {
            return;
        }
        self.jobs.borrow_mut().retain(|job| !ids.contains(&job.id));
        self.rebuild_list(None);
    }

    fn clear_queue(self: &Rc<Self>) {
        if self.running.get() || self.jobs.borrow().is_empty() {
            return;
        }
        let app = self.clone();
        dialogs::confirm(
            &self.window,
            "Clear queue?",
            "Remove all files and URLs from the conversion queue. No files will be deleted.",
            "Clear queue",
            true,
            move || {
                app.jobs.borrow_mut().clear();
                app.rebuild_list(None);
                app.status("Queue cleared.");
            },
        );
    }

    fn plan_jobs(
        &self,
        conversion: &ConversionSettings,
        output: &OutputSettings,
        policy: ConflictPolicy,
    ) -> Vec<(usize, std::result::Result<PlannedOutput, String>)> {
        let jobs = self.jobs.borrow().clone();
        let mut reserved = HashSet::new();
        jobs.iter()
            .enumerate()
            .map(|(index, job)| {
                (
                    index,
                    plan_job(job, conversion, output, policy, &mut reserved)
                        .map_err(|error| format!("{}: {error:#}", job.display_title())),
                )
            })
            .collect()
    }

    fn open_preview(&self) {
        let conversion = match self.current_conversion_settings() {
            Ok(settings) => settings,
            Err(error) => {
                dialogs::show_error(&self.window, "Invalid settings", &format!("{error:#}"));
                return;
            }
        };
        let output = match self.current_output_settings() {
            Ok(settings) => settings,
            Err(error) => {
                dialogs::show_error(
                    &self.window,
                    "Invalid output settings",
                    &format!("{error:#}"),
                );
                return;
            }
        };
        let jobs = self.jobs.borrow().clone();
        if jobs.is_empty() {
            self.status("Add files or a URL first.");
            return;
        }
        let plans = self.plan_jobs(&conversion, &output, output.conflict_policy);
        let mut text = String::from("Dry run — no files will be changed.\n\n");
        for (index, job) in jobs.iter().enumerate() {
            match &plans[index].1 {
                Ok(plan) => {
                    text.push_str(&format!(
                        "{} → {}\n",
                        job.display_title(),
                        plan.target.display()
                    ));
                    text.push_str(&format!("  {}\n", plan.action.label()));
                    if plan.conflict {
                        text.push_str("  Conflict: target exists or collides.\n");
                    }
                    if plan.renamed {
                        text.push_str("  Renamed to avoid a conflict.\n");
                    }
                    text.push('\n');
                }
                Err(error) => {
                    text.push_str(&format!("{}: {error}\n\n", job.display_title()));
                }
            }
        }
        let window = gtk::Window::builder()
            .title("Preview / dry run")
            .transient_for(&self.window)
            .modal(true)
            .default_width(820)
            .default_height(620)
            .build();
        let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
        content.set_margin_top(16);
        content.set_margin_bottom(16);
        content.set_margin_start(16);
        content.set_margin_end(16);
        let label = gtk::Label::new(Some(&text));
        label.set_xalign(0.0);
        label.set_wrap(true);
        label.set_selectable(true);
        label.add_css_class("monospace");
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_vexpand(true);
        scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
        scroll.set_child(Some(&label));
        let close = gtk::Button::with_label("Close");
        close.set_halign(gtk::Align::End);
        let close_window = window.clone();
        close.connect_clicked(move |_| close_window.close());
        content.append(&scroll);
        content.append(&close);
        window.set_child(Some(&content));
        window.present();
    }

    fn request_convert(self: &Rc<Self>, only_failed: bool) {
        if self.running.get() {
            return;
        }
        let conversion = match self.current_conversion_settings() {
            Ok(settings) => settings,
            Err(error) => {
                dialogs::show_error(
                    &self.window,
                    "Invalid conversion settings",
                    &format!("{error:#}"),
                );
                return;
            }
        };
        let output = match self.current_output_settings() {
            Ok(settings) => settings,
            Err(error) => {
                dialogs::show_error(
                    &self.window,
                    "Invalid output settings",
                    &format!("{error:#}"),
                );
                return;
            }
        };
        let jobs = self.jobs.borrow().clone();
        let selected: Vec<usize> = if only_failed {
            jobs.iter()
                .enumerate()
                .filter(|(_, job)| job.status == JobStatus::Failed)
                .map(|(index, _)| index)
                .collect()
        } else {
            (0..jobs.len()).collect()
        };
        if selected.is_empty() {
            if only_failed {
                dialogs::show_error(
                    &self.window,
                    "Nothing to retry",
                    "There are no failed conversions.",
                );
            } else {
                self.status("Add files or a URL first.");
            }
            return;
        }
        let plans = self.plan_jobs(&conversion, &output, output.conflict_policy);
        let errors: Vec<String> = plans
            .iter()
            .filter_map(|(_, result)| result.as_ref().err().cloned())
            .collect();
        if !errors.is_empty() {
            dialogs::show_error(
                &self.window,
                "Cannot start conversion",
                &errors.join("\n\n"),
            );
            return;
        }
        let conflict_count = selected
            .iter()
            .filter(|index| {
                plans
                    .get(**index)
                    .is_some_and(|(_, result)| result.as_ref().is_ok_and(|plan| plan.conflict))
            })
            .count();
        if output.conflict_policy == ConflictPolicy::Ask && conflict_count > 0 {
            let app = self.clone();
            let selected_for_callback = selected.clone();
            let conversion_for_callback = conversion.clone();
            let output_for_callback = output.clone();
            dialogs::choose_conflict(&self.window, conflict_count, move |choice| {
                let policy = match choice {
                    ConflictChoice::Cancel => return,
                    ConflictChoice::Rename => ConflictPolicy::Rename,
                    ConflictChoice::Overwrite => ConflictPolicy::Overwrite,
                    ConflictChoice::Skip => ConflictPolicy::Skip,
                };
                app.start_conversion(
                    selected_for_callback.clone(),
                    conversion_for_callback.clone(),
                    output_for_callback.clone(),
                    policy,
                );
            });
            return;
        }
        let policy = output.conflict_policy;
        self.start_conversion(selected, conversion, output, policy);
    }

    fn start_conversion(
        &self,
        selected: Vec<usize>,
        conversion: ConversionSettings,
        output: OutputSettings,
        policy: ConflictPolicy,
    ) {
        if self.running.get() || selected.is_empty() {
            return;
        }
        let plans = self.plan_jobs(&conversion, &output, policy);
        let errors: Vec<String> = plans
            .iter()
            .filter_map(|(_, result)| result.as_ref().err().cloned())
            .collect();
        if !errors.is_empty() {
            dialogs::show_error(
                &self.window,
                "Cannot start conversion",
                &errors.join("\n\n"),
            );
            return;
        }
        let jobs = self.jobs.borrow().clone();
        let mut work = Vec::new();
        for index in &selected {
            if let Some(job) = jobs.get(*index) {
                if let Some((_, Ok(plan))) = plans.get(*index) {
                    work.push((*index, job.clone(), plan.clone()));
                }
            }
        }
        if work.is_empty() {
            return;
        }
        {
            let mut jobs = self.jobs.borrow_mut();
            for (index, _, plan) in &work {
                if let Some(job) = jobs.get_mut(*index) {
                    job.status = JobStatus::Queued;
                    job.progress = 0.0;
                    job.error = None;
                    job.output = Some(plan.target.clone());
                }
            }
        }
        let total = work.len();
        let (sender, receiver) = mpsc::channel();
        let cancel = Cancellation::new();
        let cancel_worker = cancel.clone();
        let backend = self.backend.clone();
        let conversion_worker = conversion.clone();
        let preserve_metadata = output.preserve_metadata;
        std::thread::spawn(move || {
            for (index, job, plan) in work {
                if cancel_worker.is_cancelled() {
                    break;
                }
                if plan.action.is_skip() {
                    let _ = sender.send(WorkerEvent::Finished(index, Ok(JobStatus::Skipped)));
                    continue;
                }
                let _ = sender.send(WorkerEvent::Started(index));
                let sender_progress = sender.clone();
                let mut progress = move |fraction: f32| {
                    let _ = sender_progress.send(WorkerEvent::Progress(index, fraction));
                };
                let result = convert_job(
                    &backend,
                    &job,
                    &plan,
                    &conversion_worker,
                    preserve_metadata,
                    &cancel_worker,
                    &mut progress,
                );
                let status = match result {
                    Ok(()) => Ok(JobStatus::Done),
                    Err(error) => {
                        if cancel_worker.is_cancelled() {
                            Ok(JobStatus::Cancelled)
                        } else {
                            Err(format!("{error:#}"))
                        }
                    }
                };
                let _ = sender.send(WorkerEvent::Finished(index, status));
                if cancel_worker.is_cancelled() {
                    break;
                }
            }
            let _ = sender.send(WorkerEvent::QueueDone);
        });
        self.worker
            .borrow_mut()
            .replace(WorkerState { receiver, cancel });
        self.running.set(true);
        self.run_total.set(total);
        self.run_completed.set(0);
        self.progress_bar.set_fraction(0.0);
        self.status(format!("Converting {total} file(s)…"));
        let ids: Vec<u64> = self.jobs.borrow().iter().map(|job| job.id).collect();
        for id in ids {
            self.update_row(id);
        }
        self.update_count_label();
        self.update_details();
    }

    fn cancel_conversion(&self) {
        if let Some(worker) = self.worker.borrow().as_ref() {
            worker.cancel.cancel();
            self.status("Cancelling conversion…");
            self.cancel_button.set_sensitive(false);
        }
    }

    fn poll_worker(&self) {
        let (events, disconnected) = {
            let worker = self.worker.borrow();
            let Some(state) = worker.as_ref() else {
                return;
            };
            let mut events = Vec::new();
            let mut disconnected = false;
            loop {
                match state.receiver.try_recv() {
                    Ok(event) => events.push(event),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
            (events, disconnected)
        };
        let mut queue_done = disconnected;
        for event in events {
            match event {
                WorkerEvent::QueueDone => queue_done = true,
                WorkerEvent::Started(index) => {
                    let id = {
                        let mut jobs = self.jobs.borrow_mut();
                        if let Some(job) = jobs.get_mut(index) {
                            job.status = JobStatus::Running;
                            job.progress = 0.0;
                            job.error = None;
                            Some(job.id)
                        } else {
                            None
                        }
                    };
                    if let Some(id) = id {
                        self.update_row(id);
                        let completed = self.run_completed.get();
                        let total = self.run_total.get();
                        if total > 0 {
                            self.progress_bar
                                .set_fraction(completed as f64 / total as f64);
                        }
                    }
                }
                WorkerEvent::Progress(index, fraction) => {
                    let id = {
                        let mut jobs = self.jobs.borrow_mut();
                        if let Some(job) = jobs.get_mut(index) {
                            job.progress = fraction.clamp(0.0, 1.0);
                            Some(job.id)
                        } else {
                            None
                        }
                    };
                    if let Some(id) = id {
                        self.update_row(id);
                        let completed = self.run_completed.get();
                        let total = self.run_total.get();
                        if total > 0 {
                            self.progress_bar.set_fraction(
                                ((completed as f32 + fraction) / total as f32).clamp(0.0, 1.0)
                                    as f64,
                            );
                        }
                    }
                }
                WorkerEvent::Finished(index, result) => {
                    let id = {
                        let mut jobs = self.jobs.borrow_mut();
                        if let Some(job) = jobs.get_mut(index) {
                            match result {
                                Ok(status) => {
                                    job.status = status;
                                    job.progress = 1.0;
                                    job.error = None;
                                }
                                Err(error) => {
                                    job.status = JobStatus::Failed;
                                    job.progress = 0.0;
                                    job.error = Some(error);
                                }
                            }
                            Some(job.id)
                        } else {
                            None
                        }
                    };
                    self.run_completed.set(self.run_completed.get() + 1);
                    if let Some(id) = id {
                        self.update_row(id);
                        let completed = self.run_completed.get();
                        let total = self.run_total.get();
                        if total > 0 {
                            self.progress_bar
                                .set_fraction(completed as f64 / total as f64);
                        }
                        if self.selected_job_ids().contains(&id) {
                            self.update_details();
                        }
                    }
                }
            }
        }
        if queue_done {
            self.finish_worker();
        }
    }

    fn finish_worker(&self) {
        let Some(state) = self.worker.borrow_mut().take() else {
            return;
        };
        let cancelled = state.cancel.is_cancelled();
        let mut interrupted = cancelled;
        let mut jobs = self.jobs.borrow_mut();
        for job in jobs.iter_mut() {
            if matches!(job.status, JobStatus::Queued | JobStatus::Running) {
                job.status = JobStatus::Cancelled;
                job.progress = 0.0;
                interrupted = true;
            }
        }
        let done = jobs
            .iter()
            .filter(|job| job.status == JobStatus::Done)
            .count();
        let failed = jobs
            .iter()
            .filter(|job| job.status == JobStatus::Failed)
            .count();
        let skipped = jobs
            .iter()
            .filter(|job| job.status == JobStatus::Skipped)
            .count();
        let cancelled_count = jobs
            .iter()
            .filter(|job| job.status == JobStatus::Cancelled)
            .count();
        drop(jobs);
        self.running.set(false);
        self.run_total.set(0);
        self.run_completed.set(0);
        let ids: Vec<u64> = self.jobs.borrow().iter().map(|job| job.id).collect();
        for id in ids {
            self.update_row(id);
        }
        self.update_count_label();
        self.update_details();
        let message = if interrupted {
            format!(
                "Cancelled. {} done, {} failed, {} skipped, {} cancelled.",
                done, failed, skipped, cancelled_count
            )
        } else {
            format!(
                "Finished. {} done, {} failed, {} skipped.",
                done, failed, skipped
            )
        };
        self.status(message);
    }
}

fn show_backend_error(application: &adw::Application, error: &anyhow::Error) {
    let window = adw::ApplicationWindow::builder()
        .application(application)
        .title("Alcor")
        .default_width(640)
        .build();
    let label = gtk::Label::new(Some(&format!(
        "Alcor could not find a usable FFmpeg/FFprobe backend.\n\n{error:#}\n\nInstall FFmpeg, or use an Alcor build with bundled tools."
    )));
    label.set_wrap(true);
    label.set_margin_top(24);
    label.set_margin_bottom(24);
    label.set_margin_start(24);
    label.set_margin_end(24);
    window.set_content(Some(&label));
    window.present();
}

pub fn build_ui(application: &adw::Application, initial_paths: Vec<PathBuf>) {
    let backend = match Backend::detect() {
        Ok(backend) => backend,
        Err(error) => {
            show_backend_error(application, &error);
            return;
        }
    };
    let config = load_config();
    let presets = preset_entries(&config);
    let preset_names: Vec<String> = presets.iter().map(|preset| preset.name.clone()).collect();
    let preset_refs: Vec<&str> = preset_names.iter().map(String::as_str).collect();
    let format_labels: Vec<&str> = OutputFormat::ALL
        .iter()
        .map(|format| format.label())
        .collect();
    let output_dir = config
        .last_output_dir
        .clone()
        .filter(|directory| !directory.as_os_str().is_empty())
        .unwrap_or_else(default_output_dir);

    let window = adw::ApplicationWindow::builder()
        .application(application)
        .title("Alcor")
        .default_width(1280)
        .default_height(840)
        .build();
    window.set_size_request(1000, 650);

    let header = adw::HeaderBar::new();
    let title = gtk::Label::new(Some("Alcor"));
    title.add_css_class("title");
    header.set_title_widget(Some(&title));
    let add_button = gtk::MenuButton::new();
    add_button.set_label("Add");
    let add_popover = gtk::Popover::new();
    let add_menu = gtk::Box::new(gtk::Orientation::Vertical, 4);
    add_menu.set_margin_top(6);
    add_menu.set_margin_bottom(6);
    add_menu.set_margin_start(6);
    add_menu.set_margin_end(6);
    let add_files_button = gtk::Button::with_label("Files…");
    let add_folder_button = gtk::Button::with_label("Folder…");
    let add_url_button = gtk::Button::with_label("URL…");
    add_menu.append(&add_files_button);
    add_menu.append(&add_folder_button);
    add_menu.append(&add_url_button);
    add_popover.set_child(Some(&add_menu));
    add_button.set_popover(Some(&add_popover));
    let preview_button = gtk::Button::with_label("Preview / Dry run");
    let convert_button = gtk::Button::with_label("Convert");
    convert_button.add_css_class("suggested-action");
    let cancel_button = gtk::Button::with_label("Cancel");
    cancel_button.set_sensitive(false);
    header.pack_start(&add_button);
    header.pack_end(&cancel_button);
    header.pack_end(&convert_button);
    header.pack_end(&preview_button);

    let paned = gtk::Paned::new(gtk::Orientation::Horizontal);
    paned.set_vexpand(true);
    paned.set_wide_handle(true);
    paned.set_position(480);

    let file_pane = gtk::Box::new(gtk::Orientation::Vertical, 8);
    file_pane.set_size_request(420, -1);
    file_pane.set_margin_top(12);
    file_pane.set_margin_bottom(12);
    file_pane.set_margin_start(12);
    file_pane.set_margin_end(12);
    let file_heading = gtk::Label::new(Some("Conversion queue"));
    file_heading.set_xalign(0.0);
    file_heading.add_css_class("heading");
    let list = gtk::ListBox::new();
    list.set_selection_mode(gtk::SelectionMode::Multiple);
    let scrolled = gtk::ScrolledWindow::new();
    scrolled.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scrolled.set_vexpand(true);
    scrolled.set_child(Some(&list));
    let count_label = gtk::Label::new(Some("No files"));
    count_label.set_xalign(0.0);
    count_label.add_css_class("dim-label");
    let file_buttons = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let remove_button = gtk::Button::with_label("Remove");
    let clear_button = gtk::Button::with_label("Clear");
    let retry_button = gtk::Button::with_label("Retry failed");
    remove_button.set_sensitive(false);
    clear_button.set_sensitive(false);
    retry_button.set_sensitive(false);
    file_buttons.append(&remove_button);
    file_buttons.append(&clear_button);
    file_buttons.append(&retry_button);
    let progress_bar = gtk::ProgressBar::new();
    progress_bar.set_show_text(false);
    file_pane.append(&file_heading);
    file_pane.append(&scrolled);
    file_pane.append(&count_label);
    file_pane.append(&file_buttons);
    file_pane.append(&progress_bar);

    let settings_box = gtk::Box::new(gtk::Orientation::Vertical, 10);
    settings_box.set_margin_top(18);
    settings_box.set_margin_bottom(18);
    settings_box.set_margin_start(18);
    settings_box.set_margin_end(18);
    let settings_heading = gtk::Label::new(Some("Convert to"));
    settings_heading.set_xalign(0.0);
    settings_heading.add_css_class("heading");
    let preset_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let preset_label = gtk::Label::new(Some("Preset"));
    preset_label.set_xalign(0.0);
    let preset_dropdown = gtk::DropDown::from_strings(&preset_refs);
    preset_dropdown.set_hexpand(true);
    preset_dropdown.set_selected(if preset_refs.len() > 1 { 1 } else { 0 });
    let save_preset_button = gtk::Button::with_label("Save preset…");
    preset_row.append(&preset_label);
    preset_row.append(&preset_dropdown);
    preset_row.append(&save_preset_button);

    let format_dropdown = gtk::DropDown::from_strings(&format_labels);
    format_dropdown.set_hexpand(true);
    let bitrate_entry = gtk::Entry::new();
    bitrate_entry.set_text("320");
    bitrate_entry.set_width_chars(8);
    bitrate_entry.set_placeholder_text(Some("kb/s"));
    let sample_rate_dropdown = gtk::DropDown::from_strings(&SAMPLE_RATE_LABELS);
    sample_rate_dropdown.set_hexpand(true);
    let channels_dropdown = gtk::DropDown::from_strings(&CHANNEL_LABELS);
    channels_dropdown.set_hexpand(true);
    let settings_grid = gtk::Grid::new();
    settings_grid.set_column_spacing(12);
    settings_grid.set_row_spacing(8);
    let format_label = gtk::Label::new(Some("Format"));
    format_label.set_xalign(0.0);
    settings_grid.attach(&format_label, 0, 0, 1, 1);
    settings_grid.attach(&format_dropdown, 1, 0, 1, 1);
    let bitrate_label = gtk::Label::new(Some("Bitrate"));
    bitrate_label.set_xalign(0.0);
    settings_grid.attach(&bitrate_label, 0, 1, 1, 1);
    settings_grid.attach(&bitrate_entry, 1, 1, 1, 1);
    let rate_label = gtk::Label::new(Some("Sample rate"));
    rate_label.set_xalign(0.0);
    settings_grid.attach(&rate_label, 0, 2, 1, 1);
    settings_grid.attach(&sample_rate_dropdown, 1, 2, 1, 1);
    let channels_label = gtk::Label::new(Some("Channels"));
    channels_label.set_xalign(0.0);
    settings_grid.attach(&channels_label, 0, 3, 1, 1);
    settings_grid.attach(&channels_dropdown, 1, 3, 1, 1);

    let output_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let output_label_title = gtk::Label::new(Some("Output"));
    output_label_title.set_xalign(0.0);
    let output_dir_label = gtk::Label::new(Some(&output_dir.to_string_lossy()));
    output_dir_label.set_xalign(0.0);
    output_dir_label.set_hexpand(true);
    output_dir_label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    let choose_output_button = gtk::Button::with_label("Choose…");
    output_row.append(&output_label_title);
    output_row.append(&output_dir_label);
    output_row.append(&choose_output_button);

    let pattern_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let pattern_label = gtk::Label::new(Some("Filename pattern"));
    pattern_label.set_xalign(0.0);
    let pattern_entry = gtk::Entry::new();
    pattern_entry.set_text(naming::DEFAULT_PATTERN);
    pattern_entry.set_hexpand(true);
    pattern_entry.set_tooltip_text(Some(naming::help_text()));
    pattern_row.append(&pattern_label);
    pattern_row.append(&pattern_entry);

    let folder_labels: Vec<&str> = FolderLayout::ALL
        .iter()
        .map(|layout| layout.label())
        .collect();
    let folder_layout_dropdown = gtk::DropDown::from_strings(&folder_labels);
    folder_layout_dropdown.set_hexpand(true);
    folder_layout_dropdown.set_tooltip_text(Some(
        "Flat uses the filename pattern only. Various artists groups by album name. Various artists and Artist/Album create tag folders, Album + input subfolders and Artist/Album + input subfolders append source subfolders, Artist -- Album creates one combined folder, and Keep input folder structure mirrors the opened folder and its subfolders.",
    ));
    let folder_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let folder_label = gtk::Label::new(Some("Folders"));
    folder_label.set_xalign(0.0);
    folder_row.append(&folder_label);
    folder_row.append(&folder_layout_dropdown);

    let skip_existing = gtk::CheckButton::with_label("Skip files already in target format");
    let preserve_metadata = gtk::CheckButton::with_label("Preserve tags and cover art");
    preserve_metadata.set_active(true);
    let conflict_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let conflict_label = gtk::Label::new(Some("If output exists"));
    conflict_label.set_xalign(0.0);
    let conflict_dropdown = gtk::DropDown::from_strings(&CONFLICT_LABELS);
    conflict_dropdown.set_hexpand(true);
    conflict_row.append(&conflict_label);
    conflict_row.append(&conflict_dropdown);
    let lossy_warning = gtk::Label::new(Some(
        "Lossy format: a higher bitrate cannot restore quality already lost in the source. Use Copy audio to reorganize folders and tags without re-encoding.",
    ));
    lossy_warning.set_wrap(true);
    lossy_warning.set_xalign(0.0);
    lossy_warning.add_css_class("warning");
    lossy_warning.set_visible(true);

    let edit_metadata_button = gtk::Button::with_label("Tags and art…");
    edit_metadata_button.set_halign(gtk::Align::Start);
    edit_metadata_button.set_sensitive(false);
    let details_heading = gtk::Label::new(Some("Selected file"));
    details_heading.set_xalign(0.0);
    details_heading.add_css_class("heading");
    let source_details_label = gtk::Label::new(Some("Select a file or add files to begin."));
    source_details_label.set_xalign(0.0);
    source_details_label.set_wrap(true);
    source_details_label.set_selectable(true);
    let output_details_label = gtk::Label::new(None);
    output_details_label.set_xalign(0.0);
    output_details_label.set_wrap(true);
    output_details_label.set_selectable(true);
    let error_details_label = gtk::Label::new(None);
    error_details_label.set_xalign(0.0);
    error_details_label.set_wrap(true);
    error_details_label.set_selectable(true);
    error_details_label.add_css_class("error");
    error_details_label.set_visible(false);
    settings_box.append(&settings_heading);
    settings_box.append(&preset_row);
    settings_box.append(&settings_grid);
    settings_box.append(&output_row);
    settings_box.append(&pattern_row);
    settings_box.append(&folder_row);
    settings_box.append(&skip_existing);
    settings_box.append(&preserve_metadata);
    settings_box.append(&conflict_row);
    settings_box.append(&lossy_warning);
    settings_box.append(&edit_metadata_button);
    settings_box.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    settings_box.append(&details_heading);
    settings_box.append(&source_details_label);
    settings_box.append(&output_details_label);
    settings_box.append(&error_details_label);
    let settings_scroll = gtk::ScrolledWindow::new();
    settings_scroll.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
    settings_scroll.set_hexpand(true);
    settings_scroll.set_child(Some(&settings_box));
    paned.set_start_child(Some(&file_pane));
    paned.set_end_child(Some(&settings_scroll));

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&paned);
    let footer = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    footer.set_margin_top(4);
    footer.set_margin_bottom(6);
    footer.set_margin_start(12);
    footer.set_margin_end(12);
    let status_label = gtk::Label::new(Some("Ready"));
    status_label.set_xalign(0.0);
    status_label.set_hexpand(true);
    status_label.add_css_class("dim-label");
    let backend_label = gtk::Label::new(Some(&backend.summary()));
    backend_label.set_xalign(1.0);
    backend_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    backend_label.add_css_class("dim-label");
    backend_label.set_tooltip_text(Some(&backend.summary()));
    footer.append(&status_label);
    footer.append(&backend_label);
    root.append(&footer);
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&root));
    window.set_content(Some(&toolbar));

    let app = Rc::new(App {
        window: window.clone(),
        backend,
        config: RefCell::new(config),
        jobs: RefCell::new(Vec::new()),
        next_id: Cell::new(1),
        guard: Cell::new(false),
        running: Cell::new(false),
        output_dir: RefCell::new(output_dir),
        presets: RefCell::new(presets),
        row_widgets: RefCell::new(HashMap::new()),
        worker: RefCell::new(None),
        run_total: Cell::new(0),
        run_completed: Cell::new(0),
        list,
        count_label,
        progress_bar,
        status_label,
        preset_dropdown,
        format_dropdown,
        bitrate_entry,
        sample_rate_dropdown,
        channels_dropdown,
        pattern_entry,
        folder_layout_dropdown,
        skip_existing,
        preserve_metadata,
        conflict_dropdown,
        output_dir_label,
        source_details_label,
        output_details_label,
        error_details_label,
        lossy_warning,
        add_button,
        remove_button,
        clear_button,
        retry_button,
        preview_button,
        convert_button,
        cancel_button,
        edit_metadata_button,
        save_preset_button,
        settings_box,
    });

    wire_signals(
        &app,
        &add_popover,
        &add_files_button,
        &add_folder_button,
        &add_url_button,
        &choose_output_button,
    );
    glib::timeout_add_local(Duration::from_millis(80), {
        let app = app.clone();
        move || {
            app.poll_worker();
            ControlFlow::Continue
        }
    });
    {
        let app = app.clone();
        let drop_target = gtk::DropTarget::new(
            gtk::gdk::FileList::static_type(),
            gtk::gdk::DragAction::COPY,
        );
        drop_target.connect_drop(move |_, value, _, _| {
            if let Ok(files) = value.get::<gtk::gdk::FileList>() {
                let paths: Vec<PathBuf> = files
                    .files()
                    .iter()
                    .filter_map(|file| file.path())
                    .collect();
                if !paths.is_empty() {
                    app.add_input_paths(paths);
                }
                true
            } else {
                false
            }
        });
        window.add_controller(drop_target);
    }
    CURRENT_APP.with(|slot| {
        *slot.borrow_mut() = Some(app.clone());
    });
    window.present();
    app.update_controls();
    app.update_details();
    if !initial_paths.is_empty() {
        app.add_input_paths(initial_paths);
    }
}

#[allow(clippy::too_many_arguments)]
fn wire_signals(
    app: &Rc<App>,
    add_popover: &gtk::Popover,
    add_files_button: &gtk::Button,
    add_folder_button: &gtk::Button,
    add_url_button: &gtk::Button,
    choose_output_button: &gtk::Button,
) {
    {
        let u = app.clone();
        app.list.connect_selected_rows_changed(move |_| {
            if u.guard.get() {
                return;
            }
            u.update_count_label();
            u.update_details();
        });
    }
    {
        let u = app.clone();
        let popover = add_popover.clone();
        add_files_button.connect_clicked(move |_| {
            popover.popdown();
            u.open_files_dialog();
        });
    }
    {
        let u = app.clone();
        let popover = add_popover.clone();
        add_folder_button.connect_clicked(move |_| {
            popover.popdown();
            u.open_folder_dialog();
        });
    }
    {
        let u = app.clone();
        let popover = add_popover.clone();
        add_url_button.connect_clicked(move |_| {
            popover.popdown();
            u.open_url_dialog();
        });
    }
    {
        let u = app.clone();
        choose_output_button.connect_clicked(move |_| u.choose_output_folder());
    }
    {
        let u = app.clone();
        app.remove_button
            .connect_clicked(move |_| u.remove_selected());
    }
    {
        let u = app.clone();
        app.clear_button.connect_clicked(move |_| u.clear_queue());
    }
    {
        let u = app.clone();
        app.retry_button
            .connect_clicked(move |_| u.request_convert(true));
    }
    {
        let u = app.clone();
        app.preview_button
            .connect_clicked(move |_| u.open_preview());
    }
    {
        let u = app.clone();
        app.convert_button
            .connect_clicked(move |_| u.request_convert(false));
    }
    {
        let u = app.clone();
        app.cancel_button
            .connect_clicked(move |_| u.cancel_conversion());
    }
    {
        let u = app.clone();
        app.edit_metadata_button
            .connect_clicked(move |_| u.edit_selected_metadata());
    }
    {
        let u = app.clone();
        app.save_preset_button
            .connect_clicked(move |_| u.save_preset());
    }
    {
        let u = app.clone();
        app.preset_dropdown
            .connect_selected_notify(move |_| u.on_preset_selected());
    }
    {
        let u = app.clone();
        app.format_dropdown
            .connect_selected_notify(move |_| u.on_format_changed());
    }
    {
        let u = app.clone();
        app.bitrate_entry
            .connect_changed(move |_| u.on_conversion_control_changed());
    }
    {
        let u = app.clone();
        app.sample_rate_dropdown
            .connect_selected_notify(move |_| u.on_conversion_control_changed());
    }
    {
        let u = app.clone();
        app.channels_dropdown
            .connect_selected_notify(move |_| u.on_conversion_control_changed());
    }
    {
        let u = app.clone();
        app.pattern_entry
            .connect_changed(move |_| u.on_output_control_changed());
    }
    {
        let u = app.clone();
        app.folder_layout_dropdown
            .connect_selected_notify(move |_| u.on_folder_layout_changed());
    }
    {
        let u = app.clone();
        app.skip_existing
            .connect_toggled(move |_| u.on_output_control_changed());
    }
    {
        let u = app.clone();
        app.preserve_metadata
            .connect_toggled(move |_| u.on_output_control_changed());
    }
    {
        let u = app.clone();
        app.conflict_dropdown
            .connect_selected_notify(move |_| u.on_output_control_changed());
    }
}

pub fn activate_application(application: &adw::Application) {
    let existing = CURRENT_APP.with(|slot| slot.borrow().clone());
    if let Some(app) = existing {
        app.window.present();
    } else {
        build_ui(application, Vec::new());
    }
}

pub fn open_paths(application: &adw::Application, paths: Vec<PathBuf>) {
    let existing = CURRENT_APP.with(|slot| slot.borrow().clone());
    if let Some(app) = existing {
        app.add_input_paths(paths);
        app.window.present();
    } else {
        build_ui(application, paths);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alcor::backend::{Origin, ToolSet};

    #[cfg(unix)]
    #[test]
    fn file_probe_falls_back_to_bundled_ffprobe() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        let failing = directory.path().join("host-ffprobe");
        std::fs::write(
            &failing,
            "#!/bin/sh\necho 'host cannot read this file' >&2\nexit 1\n",
        )
        .unwrap();
        let working = directory.path().join("bundled-ffprobe");
        std::fs::write(
            &working,
            r#"#!/bin/sh
printf '%s' '{"format":{"format_name":"flac","duration":"1.0"},"streams":[{"codec_type":"audio","codec_name":"flac","sample_rate":"44100","channels":2}]}'
"#,
        )
        .unwrap();
        for path in [&failing, &working] {
            let mut permissions = std::fs::metadata(path).unwrap().permissions();
            permissions.set_mode(0o755);
            std::fs::set_permissions(path, permissions).unwrap();
        }
        let backend = Backend {
            active: ToolSet {
                ffmpeg: failing.clone(),
                ffprobe: failing,
            },
            origin: Origin::Host,
            ffmpeg_version: "test".into(),
            ffprobe_version: "test".into(),
            fallback: Some(ToolSet {
                ffmpeg: working.clone(),
                ffprobe: working,
            }),
            yt_dlp: None,
            yt_dlp_origin: None,
            yt_dlp_version: None,
            yt_dlp_fallback: None,
        };
        let info = probe_with_fallback(&backend, Path::new("input.flac")).unwrap();
        assert_eq!(info.audio_codec.as_deref(), Some("flac"));
        assert_eq!(info.channels, Some(2));
    }

    #[test]
    fn organization_layout_switches_between_default_patterns_only() {
        assert_eq!(
            pattern_after_layout_change(naming::DEFAULT_PATTERN, FolderLayout::ArtistAlbumCombined),
            Some(naming::TRACK_TITLE_PATTERN)
        );
        assert_eq!(
            pattern_after_layout_change(naming::TRACK_TITLE_PATTERN, FolderLayout::Flat),
            Some(naming::DEFAULT_PATTERN)
        );
        assert_eq!(
            pattern_after_layout_change(
                naming::TRACK_TITLE_PATTERN,
                FolderLayout::ArtistAlbumNested
            ),
            Some(naming::DEFAULT_PATTERN)
        );
        assert_eq!(
            pattern_after_layout_change(naming::DEFAULT_PATTERN, FolderLayout::Album),
            None
        );
        assert_eq!(
            pattern_after_layout_change("{title}", FolderLayout::ArtistAlbumCombined),
            None
        );
    }
}
