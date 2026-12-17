use std::collections::HashSet;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use crate::ffprobe::SourceInfo;
use crate::formats::{AudioMode, ConversionSettings, UrlOutput};
use crate::metadata::Metadata;
use crate::naming;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConflictPolicy {
    #[default]
    Ask,
    Skip,
    Overwrite,
    Rename,
}

impl ConflictPolicy {
    pub fn label(self) -> &'static str {
        match self {
            Self::Ask => "Ask",
            Self::Skip => "Skip",
            Self::Overwrite => "Overwrite",
            Self::Rename => "Rename",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FolderLayout {
    #[default]
    Flat,
    Album,
    AlbumNested,
    ArtistAlbum,
    ArtistAlbumNested,
    ArtistAlbumCombined,
    Source,
}

impl FolderLayout {
    pub const ALL: [Self; 7] = [
        Self::Flat,
        Self::Album,
        Self::AlbumNested,
        Self::ArtistAlbum,
        Self::ArtistAlbumNested,
        Self::ArtistAlbumCombined,
        Self::Source,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Flat => "Flat — filename pattern only",
            Self::Album => "Various artists — Album",
            Self::AlbumNested => "Album + input subfolders",
            Self::ArtistAlbum => "Artist/Album",
            Self::ArtistAlbumNested => "Artist/Album + input subfolders",
            Self::ArtistAlbumCombined => "Artist -- Album",
            Self::Source => "Keep input folder structure",
        }
    }

    pub fn recommended_pattern(self) -> &'static str {
        match self {
            Self::ArtistAlbumCombined => naming::TRACK_TITLE_PATTERN,
            _ => naming::DEFAULT_PATTERN,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobStatus {
    Ready,
    Queued,
    Running,
    Done,
    Skipped,
    Failed,
    Cancelled,
}

impl JobStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Ready => "Ready",
            Self::Queued => "Queued",
            Self::Running => "Converting",
            Self::Done => "Done",
            Self::Skipped => "Skipped",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
        }
    }
}

#[derive(Clone, Debug)]
pub enum Source {
    File {
        path: PathBuf,
        root: Option<PathBuf>,
    },
    Url {
        url: String,
        output: UrlOutput,
    },
}

impl Source {
    pub fn display_name(&self) -> String {
        match self {
            Self::File { path, .. } => path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string()),
            Self::Url { url, .. } => url.clone(),
        }
    }

    pub fn file_name(&self) -> Option<String> {
        match self {
            Self::File { path, .. } => path
                .file_stem()
                .map(|name| name.to_string_lossy().into_owned()),
            Self::Url { .. } => None,
        }
    }

    pub fn file_path(&self) -> Option<&Path> {
        match self {
            Self::File { path, .. } => Some(path),
            Self::Url { .. } => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Job {
    pub id: u64,
    pub source: Source,
    pub metadata: Metadata,
    pub source_info: Option<SourceInfo>,
    pub status: JobStatus,
    pub progress: f32,
    pub error: Option<String>,
    pub output: Option<PathBuf>,
}

impl Job {
    pub fn display_title(&self) -> String {
        let title = self.metadata.values.title.trim();
        if !title.is_empty() {
            return title.to_string();
        }
        self.source.display_name()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OutputSettings {
    pub output_dir: PathBuf,
    pub folder_layout: FolderLayout,
    pub filename_pattern: String,
    pub conflict_policy: ConflictPolicy,
    pub skip_existing_format: bool,
    pub preserve_metadata: bool,
}

impl Default for OutputSettings {
    fn default() -> Self {
        Self {
            output_dir: PathBuf::new(),
            folder_layout: FolderLayout::Flat,
            filename_pattern: naming::DEFAULT_PATTERN.into(),
            conflict_policy: ConflictPolicy::Ask,
            skip_existing_format: false,
            preserve_metadata: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanAction {
    Encode { encoder: String },
    Copy,
    DownloadWebm,
    RemuxOpus,
    Skip { reason: String },
}

impl PlanAction {
    pub fn label(&self) -> String {
        match self {
            Self::Encode { encoder } => format!("Encode ({encoder})"),
            Self::Copy => "Copy audio".into(),
            Self::DownloadWebm => "Download WebM/Opus (no re-encode)".into(),
            Self::RemuxOpus => "Download WebM → Ogg Opus (remux only)".into(),
            Self::Skip { reason } => format!("Skip — {reason}"),
        }
    }

    pub fn is_skip(&self) -> bool {
        matches!(self, Self::Skip { .. })
    }
}

#[derive(Clone, Debug)]
pub struct PlannedOutput {
    pub target: PathBuf,
    pub action: PlanAction,
    pub conflict: bool,
    pub renamed: bool,
}

impl PlannedOutput {
    pub fn will_write(&self) -> bool {
        !self.action.is_skip()
    }
}

fn source_relative_parent(job: &Job) -> Option<&Path> {
    if let Source::File {
        path,
        root: Some(root),
    } = &job.source
    {
        path.strip_prefix(root)
            .ok()
            .and_then(|relative| relative.parent())
            .filter(|parent| !parent.as_os_str().is_empty())
    } else {
        None
    }
}

pub fn plan_job(
    job: &Job,
    conversion: &ConversionSettings,
    output: &OutputSettings,
    policy: ConflictPolicy,
    reserved: &mut HashSet<PathBuf>,
) -> Result<PlannedOutput> {
    conversion.validate()?;
    naming::validate(&output.filename_pattern)?;
    if output.output_dir.as_os_str().is_empty() {
        bail!("no output folder selected");
    }

    let (source_codec, extension, mut action) = match &job.source {
        Source::File { path, .. } => {
            let info = job.source_info.as_ref().ok_or_else(|| {
                anyhow::anyhow!("missing source information for {}", path.display())
            })?;
            let effective = conversion.effective_for(info)?;
            let extension = effective.output_extension(info)?;
            let mode = effective.audio_mode(info)?;
            let action = match mode {
                AudioMode::Copy => PlanAction::Copy,
                AudioMode::Encode => PlanAction::Encode {
                    encoder: conversion.format.encoder().unwrap_or("unknown").into(),
                },
            };
            (info.audio_codec.clone(), extension, action)
        }
        Source::Url {
            output: url_output, ..
        } => {
            let action = match url_output {
                UrlOutput::Webm => PlanAction::DownloadWebm,
                UrlOutput::Opus => PlanAction::RemuxOpus,
            };
            (None, url_output.extension(), action)
        }
    };

    if let Source::File { path, .. } = &job.source {
        if output.skip_existing_format {
            if let Some(info) = job.source_info.as_ref() {
                if conversion.source_already_target(path, info) {
                    action = PlanAction::Skip {
                        reason: "already in target format".into(),
                    };
                }
            }
        }
    }

    let _ = source_codec;
    let filename = match &job.source {
        Source::File { path, .. } => path
            .file_stem()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "audio".into()),
        Source::Url { .. } => {
            let title = job.metadata.values.title.trim();
            if title.is_empty() {
                "audio".into()
            } else {
                title.to_string()
            }
        }
    };

    let mut directory = output.output_dir.clone();
    let artist = {
        let artist = job.metadata.values.artist.trim();
        if !artist.is_empty() {
            artist
        } else {
            job.metadata.values.album_artist.trim()
        }
    };
    let artist = if artist.is_empty() {
        "Unknown Artist"
    } else {
        artist
    };
    let album = {
        let album = job.metadata.values.album.trim();
        if album.is_empty() {
            "Unknown Album"
        } else {
            album
        }
    };
    match output.folder_layout {
        FolderLayout::Flat => {}
        FolderLayout::Album => {
            directory.push(naming::sanitize_component(album));
        }
        FolderLayout::AlbumNested => {
            directory.push(naming::sanitize_component(album));
            if let Some(parent) = source_relative_parent(job) {
                directory.push(parent);
            }
        }
        FolderLayout::ArtistAlbum => {
            directory.push(naming::sanitize_component(artist));
            directory.push(naming::sanitize_component(album));
        }
        FolderLayout::ArtistAlbumNested => {
            directory.push(naming::sanitize_component(artist));
            directory.push(naming::sanitize_component(album));
            if let Some(parent) = source_relative_parent(job) {
                directory.push(parent);
            }
        }
        FolderLayout::ArtistAlbumCombined => {
            directory.push(naming::sanitize_component(&format!("{artist} -- {album}")));
        }
        FolderLayout::Source => {
            if let Source::File {
                path,
                root: Some(root),
            } = &job.source
            {
                if path.strip_prefix(root).is_ok() {
                    if let Some(name) = root.file_name() {
                        directory.push(name);
                    }
                    if let Some(parent) = source_relative_parent(job) {
                        directory.push(parent);
                    }
                }
            }
        }
    }

    let mut base = naming::render(&output.filename_pattern, &job.metadata.values, &filename)?;
    if base.trim().is_empty() {
        base = filename.clone();
    }
    let base = naming::sanitize_component(&base);
    let target = directory.join(format!("{base}.{extension}"));

    let existing = target.exists();
    let reserved_collision = reserved.contains(&target);
    let had_collision = existing || reserved_collision;
    let mut conflict = false;
    let mut renamed = false;
    let mut final_target = target.clone();

    if !action.is_skip() && had_collision {
        conflict = true;
        match policy {
            ConflictPolicy::Ask => {}
            ConflictPolicy::Skip => {
                action = PlanAction::Skip {
                    reason: "target already exists or is already planned".into(),
                };
                conflict = true;
            }
            ConflictPolicy::Overwrite => {
                if reserved_collision {
                    final_target = unique_path(&target, reserved)?;
                    renamed = true;
                }
            }
            ConflictPolicy::Rename => {
                final_target = unique_path(&target, reserved)?;
                renamed = true;
            }
        }
    }

    if let Source::File { path, .. } = &job.source {
        if final_target == *path {
            bail!(
                "refusing to write the output over the input file: {}",
                path.display()
            );
        }
    }

    if !action.is_skip() {
        reserved.insert(final_target.clone());
    }

    Ok(PlannedOutput {
        target: final_target,
        action,
        conflict,
        renamed,
    })
}

fn unique_path(base: &Path, reserved: &HashSet<PathBuf>) -> Result<PathBuf> {
    let parent = base
        .parent()
        .ok_or_else(|| anyhow::anyhow!("output file has no parent directory"))?;
    let stem = base
        .file_stem()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| "audio".into());
    let extension = base
        .extension()
        .map(|value| value.to_string_lossy().into_owned());
    for index in 2..=10_000 {
        let name = match &extension {
            Some(extension) => format!("{stem} ({index}).{extension}"),
            None => format!("{stem} ({index})"),
        };
        let candidate = parent.join(name);
        if !candidate.exists() && !reserved.contains(&candidate) {
            return Ok(candidate);
        }
    }
    bail!(
        "could not find a unique output filename for {}",
        base.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::OutputFormat;
    use crate::metadata::TagValues;

    fn info() -> SourceInfo {
        SourceInfo {
            audio_codec: Some("aac".into()),
            sample_rate: Some(48_000),
            channels: Some(2),
            audio_bitrate_kbps: Some(160),
            ..SourceInfo::default()
        }
    }

    fn job(path: &Path, root: Option<PathBuf>) -> Job {
        Job {
            id: 1,
            source: Source::File {
                path: path.to_path_buf(),
                root,
            },
            metadata: Metadata {
                values: TagValues {
                    title: "Song".into(),
                    artist: "Artist".into(),
                    album: "Album".into(),
                    track: "3".into(),
                    ..TagValues::default()
                },
                cover: None,
            },
            source_info: Some(info()),
            status: JobStatus::Ready,
            progress: 0.0,
            error: None,
            output: None,
        }
    }

    fn settings(dir: &Path) -> OutputSettings {
        OutputSettings {
            output_dir: dir.to_path_buf(),
            filename_pattern: naming::DEFAULT_PATTERN.into(),
            ..OutputSettings::default()
        }
    }

    #[test]
    fn applies_pattern_and_tag_folders() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("input.m4v");
        std::fs::write(&source, b"x").unwrap();
        let mut output = settings(&dir.path().join("out"));
        output.folder_layout = FolderLayout::ArtistAlbum;
        let mut reserved = HashSet::new();
        let conversion = ConversionSettings::new(OutputFormat::Flac, None);
        let plan = plan_job(
            &job(&source, None),
            &conversion,
            &output,
            ConflictPolicy::Ask,
            &mut reserved,
        )
        .unwrap();
        assert_eq!(
            plan.target,
            dir.path()
                .join("out")
                .join("Artist")
                .join("Album")
                .join("03. Artist - Song.flac")
        );
        assert_eq!(
            plan.action,
            PlanAction::Encode {
                encoder: "flac".into()
            }
        );
    }

    #[test]
    fn applies_album_and_artist_dash_album_layouts() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("input.m4v");
        std::fs::write(&source, b"x").unwrap();
        let conversion = ConversionSettings::new(OutputFormat::Flac, None);

        let mut output = settings(&dir.path().join("out"));
        output.folder_layout = FolderLayout::Album;
        let mut reserved = HashSet::new();
        let plan = plan_job(
            &job(&source, None),
            &conversion,
            &output,
            ConflictPolicy::Ask,
            &mut reserved,
        )
        .unwrap();
        assert_eq!(
            plan.target,
            dir.path()
                .join("out")
                .join("Album")
                .join("03. Artist - Song.flac")
        );

        output.folder_layout = FolderLayout::ArtistAlbumCombined;
        output.filename_pattern = naming::TRACK_TITLE_PATTERN.into();
        let mut reserved = HashSet::new();
        let plan = plan_job(
            &job(&source, None),
            &conversion,
            &output,
            ConflictPolicy::Ask,
            &mut reserved,
        )
        .unwrap();
        assert_eq!(
            plan.target,
            dir.path()
                .join("out")
                .join("Artist -- Album")
                .join("03. Song.flac")
        );

        output.folder_layout = FolderLayout::Flat;
        output.filename_pattern = naming::DEFAULT_PATTERN.into();
        let mut reserved = HashSet::new();
        let plan = plan_job(
            &job(&source, None),
            &conversion,
            &output,
            ConflictPolicy::Ask,
            &mut reserved,
        )
        .unwrap();
        assert_eq!(
            plan.target,
            dir.path().join("out").join("03. Artist - Song.flac")
        );
    }

    #[test]
    fn renames_existing_targets_and_respects_structure() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("input");
        let source = root.join("album").join("track.m4v");
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::write(&source, b"x").unwrap();
        let mut output = settings(&dir.path().join("out"));
        output.folder_layout = FolderLayout::Source;
        let target_dir = output.output_dir.join("input").join("album");
        std::fs::create_dir_all(&target_dir).unwrap();
        std::fs::write(target_dir.join("03. Artist - Song.flac"), b"existing").unwrap();
        let mut reserved = HashSet::new();
        let conversion = ConversionSettings::new(OutputFormat::Flac, None);
        let plan = plan_job(
            &job(&source, Some(root)),
            &conversion,
            &output,
            ConflictPolicy::Rename,
            &mut reserved,
        )
        .unwrap();
        assert_eq!(
            plan.target,
            dir.path()
                .join("out")
                .join("input")
                .join("album")
                .join("03. Artist - Song (2).flac")
        );
        assert!(plan.renamed);
    }

    #[test]
    fn preserves_opened_folder_and_nested_subfolders() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Artist");
        let mut output = settings(&dir.path().join("out"));
        output.folder_layout = FolderLayout::Source;
        let conversion = ConversionSettings::new(OutputFormat::Flac, None);
        let mut reserved = HashSet::new();
        let mut targets = Vec::new();
        for disc in ["Disc 1", "Disc 2"] {
            let source = root.join(disc).join("track.m4v");
            std::fs::create_dir_all(source.parent().unwrap()).unwrap();
            std::fs::write(&source, b"x").unwrap();
            let plan = plan_job(
                &job(&source, Some(root.clone())),
                &conversion,
                &output,
                ConflictPolicy::Ask,
                &mut reserved,
            )
            .unwrap();
            targets.push(plan.target);
        }
        assert_eq!(
            targets,
            vec![
                dir.path()
                    .join("out")
                    .join("Artist")
                    .join("Disc 1")
                    .join("03. Artist - Song.flac"),
                dir.path()
                    .join("out")
                    .join("Artist")
                    .join("Disc 2")
                    .join("03. Artist - Song.flac"),
            ]
        );
    }

    #[test]
    fn artist_album_layout_can_include_nested_input_folders() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Opened Album");
        let mut output = settings(&dir.path().join("out"));
        output.folder_layout = FolderLayout::ArtistAlbumNested;
        let conversion = ConversionSettings::new(OutputFormat::Flac, None);
        let mut reserved = HashSet::new();
        let mut targets = Vec::new();
        for disc in ["Disc 1", "Disc 2"] {
            let source = root.join(disc).join("track.m4v");
            std::fs::create_dir_all(source.parent().unwrap()).unwrap();
            std::fs::write(&source, b"x").unwrap();
            let plan = plan_job(
                &job(&source, Some(root.clone())),
                &conversion,
                &output,
                ConflictPolicy::Ask,
                &mut reserved,
            )
            .unwrap();
            targets.push(plan.target);
        }
        assert_eq!(
            targets,
            vec![
                dir.path()
                    .join("out")
                    .join("Artist")
                    .join("Album")
                    .join("Disc 1")
                    .join("03. Artist - Song.flac"),
                dir.path()
                    .join("out")
                    .join("Artist")
                    .join("Album")
                    .join("Disc 2")
                    .join("03. Artist - Song.flac"),
            ]
        );
    }

    #[test]
    fn album_layout_can_include_nested_input_folders() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Opened Album");
        let mut output = settings(&dir.path().join("out"));
        output.folder_layout = FolderLayout::AlbumNested;
        let conversion = ConversionSettings::new(OutputFormat::Flac, None);
        let mut reserved = HashSet::new();
        let mut targets = Vec::new();
        for disc in ["Disc 1", "Disc 2"] {
            let source = root.join(disc).join("track.m4v");
            std::fs::create_dir_all(source.parent().unwrap()).unwrap();
            std::fs::write(&source, b"x").unwrap();
            let plan = plan_job(
                &job(&source, Some(root.clone())),
                &conversion,
                &output,
                ConflictPolicy::Ask,
                &mut reserved,
            )
            .unwrap();
            targets.push(plan.target);
        }
        assert_eq!(
            targets,
            vec![
                dir.path()
                    .join("out")
                    .join("Album")
                    .join("Disc 1")
                    .join("03. Artist - Song.flac"),
                dir.path()
                    .join("out")
                    .join("Album")
                    .join("Disc 2")
                    .join("03. Artist - Song.flac"),
            ]
        );
    }

    #[test]
    fn skips_existing_when_requested() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("input.m4v");
        std::fs::write(&source, b"x").unwrap();
        let output = settings(&dir.path().join("out"));
        std::fs::create_dir_all(&output.output_dir).unwrap();
        std::fs::write(output.output_dir.join("03. Artist - Song.m4a"), b"old").unwrap();
        let mut reserved = HashSet::new();
        let conversion = ConversionSettings::new(OutputFormat::AacM4a, Some(320));
        let plan = plan_job(
            &job(&source, None),
            &conversion,
            &output,
            ConflictPolicy::Skip,
            &mut reserved,
        )
        .unwrap();
        assert!(plan.action.is_skip());
    }

    #[test]
    fn copy_preset_and_url_planning() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("input.m4v");
        std::fs::write(&source, b"x").unwrap();
        let output = settings(&dir.path().join("out"));
        let mut reserved = HashSet::new();
        let conversion = ConversionSettings::new(OutputFormat::Copy, None);
        let plan = plan_job(
            &job(&source, None),
            &conversion,
            &output,
            ConflictPolicy::Ask,
            &mut reserved,
        )
        .unwrap();
        assert_eq!(plan.action, PlanAction::Copy);
        assert_eq!(plan.target.extension().unwrap(), "m4a");

        let url_job = Job {
            id: 2,
            source: Source::Url {
                url: "https://example.com/v".into(),
                output: UrlOutput::Webm,
            },
            metadata: Metadata {
                values: TagValues {
                    title: "Video".into(),
                    ..TagValues::default()
                },
                cover: None,
            },
            source_info: None,
            status: JobStatus::Ready,
            progress: 0.0,
            error: None,
            output: None,
        };
        let mut output = output;
        output.filename_pattern = "{title}".into();
        let plan = plan_job(
            &url_job,
            &conversion,
            &output,
            ConflictPolicy::Ask,
            &mut reserved,
        )
        .unwrap();
        assert_eq!(plan.target.extension().unwrap(), "webm");
        assert_eq!(plan.action, PlanAction::DownloadWebm);
    }

    #[test]
    fn refuses_to_overwrite_the_input() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("03. Artist - Song.flac");
        std::fs::write(&source, b"x").unwrap();
        let output = settings(dir.path());
        let mut reserved = HashSet::new();
        let conversion = ConversionSettings::new(OutputFormat::Flac, None);
        assert!(
            plan_job(
                &job(&source, None),
                &conversion,
                &output,
                ConflictPolicy::Overwrite,
                &mut reserved
            )
            .is_err()
        );
    }
}
