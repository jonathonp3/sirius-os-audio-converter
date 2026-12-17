use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result, bail};

use crate::backend::Backend;
use crate::formats::{ConversionSettings, UrlOutput};
use crate::metadata::write_metadata;
use crate::plan::{Job, PlannedOutput, Source};
use crate::process::{
    Cancellation, ffmpeg_conversion_args, ffmpeg_remux_args, parse_ffmpeg_progress,
    parse_ytdlp_progress, run_process,
};
use crate::ytdlp;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

pub fn convert_job(
    backend: &Backend,
    job: &Job,
    plan: &PlannedOutput,
    conversion: &ConversionSettings,
    preserve_metadata: bool,
    cancel: &Cancellation,
    progress: &mut dyn FnMut(f32),
) -> Result<()> {
    if plan.action.is_skip() {
        bail!("{} was marked to be skipped", plan.target.display());
    }
    if let Some(parent) = plan.target.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("creating output directory {}", parent.display()))?;
    }
    match &job.source {
        Source::File { path, .. } => {
            let temp = temp_path(&plan.target, None)?;
            let cleanup = TempCleanup::new(vec![temp.clone()]);
            let effective = if let Some(info) = job.source_info.as_ref() {
                conversion.effective_for(info)?
            } else {
                conversion.clone()
            };
            let args =
                ffmpeg_conversion_args(path, &temp, &plan.action, &effective, preserve_metadata)?;
            let duration = job
                .source_info
                .as_ref()
                .map(|info| info.duration_secs)
                .unwrap_or(0.0);
            run_ffmpeg(backend, &args, cancel, duration, progress)?;
            if preserve_metadata {
                write_metadata(&temp, &job.metadata)
                    .with_context(|| format!("writing tags to {}", temp.display()))?;
            }
            cleanup.commit(&temp, &plan.target)?;
            progress(1.0);
            Ok(())
        }
        Source::Url { url, output } => {
            let yt_dlp_tools = backend.yt_dlp_candidates();
            if yt_dlp_tools.is_empty() {
                bail!("yt-dlp is not installed; URL import is unavailable");
            }
            let temp_webm = temp_path(&plan.target, Some("webm"))?;
            let temp_opus = if *output == UrlOutput::Opus {
                Some(temp_path(&plan.target, Some("opus"))?)
            } else {
                None
            };
            let mut temps = vec![temp_webm.clone()];
            if let Some(temp_opus) = &temp_opus {
                temps.push(temp_opus.clone());
            }
            let cleanup = TempCleanup::new(temps);
            let args = ytdlp::download_args(url, &temp_webm);
            let weight = if temp_opus.is_some() { 0.7 } else { 1.0 };
            let mut last_error = None;
            for tool in &yt_dlp_tools {
                let _ = fs::remove_file(&temp_webm);
                progress(0.0);
                let mut on_line = |line: &str| {
                    if let Some(fraction) = parse_ytdlp_progress(line) {
                        progress(fraction * weight);
                    }
                };
                let mut command = Command::new(tool);
                command.args(&args);
                match run_process(&mut command, cancel, &mut on_line) {
                    Ok(()) if temp_webm.is_file() => {
                        last_error = None;
                        break;
                    }
                    Ok(()) => {
                        last_error = Some(anyhow::anyhow!(
                            "{} did not produce {}",
                            tool.display(),
                            temp_webm.display()
                        ));
                    }
                    Err(error) if cancel.is_cancelled() => return Err(error),
                    Err(error) => {
                        last_error =
                            Some(error.context(format!("yt-dlp failed: {}", tool.display())));
                    }
                }
            }
            if let Some(error) = last_error {
                return Err(error);
            }
            if !temp_webm.is_file() {
                bail!("yt-dlp did not produce {}", temp_webm.display());
            }
            let final_temp = if let Some(temp_opus) = temp_opus {
                let duration = job
                    .source_info
                    .as_ref()
                    .map(|info| info.duration_secs)
                    .unwrap_or(0.0);
                let args = ffmpeg_remux_args(&temp_webm, &temp_opus);
                let mut remux_progress = |fraction: f32| progress(0.7 + fraction * 0.3);
                run_ffmpeg(backend, &args, cancel, duration, &mut remux_progress)?;
                let _ = fs::remove_file(&temp_webm);
                temp_opus
            } else {
                temp_webm
            };
            cleanup.commit(&final_temp, &plan.target)?;
            progress(1.0);
            Ok(())
        }
    }
}

fn run_ffmpeg(
    backend: &Backend,
    args: &[String],
    cancel: &Cancellation,
    duration: f64,
    progress: &mut dyn FnMut(f32),
) -> Result<()> {
    match run_ffmpeg_tool(&backend.active.ffmpeg, args, cancel, duration, progress) {
        Ok(()) => Ok(()),
        Err(error) if cancel.is_cancelled() => Err(error),
        Err(error) => {
            if let Some(fallback) = backend.fallback.as_ref() {
                progress(0.0);
                run_ffmpeg_tool(&fallback.ffmpeg, args, cancel, duration, progress).with_context(
                    || format!("host FFmpeg failed ({error}); bundled fallback also failed"),
                )
            } else {
                Err(error)
            }
        }
    }
}

fn run_ffmpeg_tool(
    tool: &Path,
    args: &[String],
    cancel: &Cancellation,
    duration: f64,
    progress: &mut dyn FnMut(f32),
) -> Result<()> {
    let mut command = Command::new(tool);
    command.args(args);
    let mut on_line = |line: &str| {
        if let Some(seconds) = parse_ffmpeg_progress(line) {
            if duration > 0.0 {
                progress((seconds / duration).clamp(0.0, 1.0) as f32);
            }
        }
    };
    run_process(&mut command, cancel, &mut on_line)
}

fn temp_path(target: &Path, extension_override: Option<&str>) -> Result<PathBuf> {
    let parent = target
        .parent()
        .ok_or_else(|| anyhow::anyhow!("output file has no parent directory"))?;
    let stem = target
        .file_stem()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| "audio".into());
    let extension = extension_override
        .map(ToString::to_string)
        .or_else(|| {
            target
                .extension()
                .map(|value| value.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "tmp".into());
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    Ok(parent.join(format!(
        ".{stem}.alcor-{}-{counter}.{extension}",
        std::process::id()
    )))
}

struct TempCleanup {
    paths: Vec<PathBuf>,
    committed: bool,
}

impl TempCleanup {
    fn new(paths: Vec<PathBuf>) -> Self {
        Self {
            paths,
            committed: false,
        }
    }

    fn commit(mut self, temp: &Path, target: &Path) -> Result<()> {
        match fs::rename(temp, target) {
            Ok(()) => {
                self.committed = true;
                Ok(())
            }
            Err(error) => Err(error).with_context(|| format!("replacing {}", target.display())),
        }
    }
}

impl Drop for TempCleanup {
    fn drop(&mut self) {
        if !self.committed {
            for path in &self.paths {
                let _ = fs::remove_file(path);
            }
        }
    }
}
