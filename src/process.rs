use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

use anyhow::{Context, Result, bail};

use crate::formats::{ConversionSettings, OutputFormat};
use crate::plan::PlanAction;

#[derive(Clone)]
pub struct Cancellation {
    flag: Arc<AtomicBool>,
    pid: Arc<AtomicI32>,
}

impl Default for Cancellation {
    fn default() -> Self {
        Self::new()
    }
}

impl Cancellation {
    pub fn new() -> Self {
        Self {
            flag: Arc::new(AtomicBool::new(false)),
            pid: Arc::new(AtomicI32::new(0)),
        }
    }

    pub fn cancel(&self) {
        self.flag.store(true, Ordering::SeqCst);
        self.signal_child();
    }

    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }

    fn set_pid(&self, pid: u32) {
        self.pid.store(pid as i32, Ordering::SeqCst);
        if self.is_cancelled() {
            self.signal_child();
        }
    }

    fn clear_pid(&self) {
        self.pid.store(0, Ordering::SeqCst);
    }

    fn signal_child(&self) {
        let pid = self.pid.load(Ordering::SeqCst);
        if pid > 0 {
            unsafe {
                libc::kill(pid, libc::SIGTERM);
            }
        }
    }
}

pub fn run_process(
    command: &mut Command,
    cancel: &Cancellation,
    mut on_line: impl FnMut(&str),
) -> Result<()> {
    if cancel.is_cancelled() {
        bail!("cancelled");
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let program = command.get_program().to_string_lossy().into_owned();
    let mut child = command
        .spawn()
        .with_context(|| format!("starting {program}"))?;
    cancel.set_pid(child.id());
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow::anyhow!("no stdout from {program}"))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| anyhow::anyhow!("no stderr from {program}"))?;
    let stderr_thread = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = BufReader::new(stderr).read_to_string(&mut text);
        text
    });
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    loop {
        line.clear();
        let read = match reader.read_line(&mut line) {
            Ok(read) => read,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                cancel.clear_pid();
                let _ = stderr_thread.join();
                return Err(error).context("reading process progress");
            }
        };
        if read == 0 {
            break;
        }
        on_line(line.trim_end_matches(['\r', '\n']));
    }
    let status = child
        .wait()
        .with_context(|| format!("waiting for {program}"))?;
    cancel.clear_pid();
    let stderr = stderr_thread.join().unwrap_or_default();
    if cancel.is_cancelled() {
        bail!("cancelled");
    }
    if !status.success() {
        let mut detail = stderr.trim().to_string();
        if detail.len() > 2400 {
            detail = detail[detail.len() - 2400..].to_string();
        }
        if detail.is_empty() {
            detail = format!("exit status {status}");
        }
        bail!("{program} failed: {detail}");
    }
    Ok(())
}

pub fn ffmpeg_conversion_args(
    source: &Path,
    output: &Path,
    action: &PlanAction,
    settings: &ConversionSettings,
    preserve_metadata: bool,
) -> Result<Vec<String>> {
    settings.validate()?;
    let mut args = ffmpeg_prefix(source, output, preserve_metadata);
    match action {
        PlanAction::Copy => {
            args.extend(["-c:a".into(), "copy".into()]);
        }
        PlanAction::Encode { .. } => {
            if settings.format == OutputFormat::Copy {
                bail!("cannot encode with the copy preset");
            }
            push_encode_args(&mut args, settings)?;
        }
        other => bail!("{} cannot be run through the file converter", other.label()),
    }
    push_sample_args(&mut args, settings);
    args.push(output.to_string_lossy().into_owned());
    Ok(args)
}

pub fn ffmpeg_remux_args(input: &Path, output: &Path) -> Vec<String> {
    let mut args = ffmpeg_prefix(input, output, true);
    args.extend(["-c:a".into(), "copy".into()]);
    args.push(output.to_string_lossy().into_owned());
    args
}

fn ffmpeg_prefix(source: &Path, output: &Path, preserve_metadata: bool) -> Vec<String> {
    let mut args = vec![
        "-hide_banner".into(),
        "-nostdin".into(),
        "-y".into(),
        "-loglevel".into(),
        "error".into(),
        "-i".into(),
        source.to_string_lossy().into_owned(),
        "-map".into(),
        "0:a:0".into(),
        "-vn".into(),
        "-sn".into(),
        "-dn".into(),
    ];
    args.extend([
        "-map_metadata".into(),
        if preserve_metadata { "0" } else { "-1" }.into(),
    ]);
    args.extend(["-progress".into(), "pipe:1".into(), "-nostats".into()]);
    let _ = output;
    args
}

fn push_encode_args(args: &mut Vec<String>, settings: &ConversionSettings) -> Result<()> {
    let format = settings.format;
    let encoder = format
        .encoder()
        .ok_or_else(|| anyhow::anyhow!("{} has no encoder", format.label()))?;
    args.extend(["-c:a".into(), encoder.into()]);
    if format == OutputFormat::AacM4a {
        args.extend(["-profile:a".into(), "aac_low".into()]);
    }
    if let Some(bitrate) = settings.bitrate_kbps {
        args.extend(["-b:a".into(), format!("{bitrate}k")]);
    }
    if format == OutputFormat::Opus {
        args.extend(["-vbr".into(), "on".into()]);
    }
    Ok(())
}

fn push_sample_args(args: &mut Vec<String>, settings: &ConversionSettings) {
    if let Some(rate) = settings.sample_rate {
        args.extend(["-ar".into(), rate.to_string()]);
    }
    if let Some(channels) = settings.channels {
        args.extend(["-ac".into(), channels.to_string()]);
    }
}

pub fn parse_ffmpeg_progress(line: &str) -> Option<f64> {
    let value = line
        .strip_prefix("out_time_us=")
        .or_else(|| line.strip_prefix("out_time_ms="))?;
    value
        .parse::<u64>()
        .ok()
        .map(|micros| micros as f64 / 1_000_000.0)
}

pub fn parse_ytdlp_progress(line: &str) -> Option<f32> {
    let percent_index = line.find('%')?;
    let prefix = &line[..percent_index];
    let start = prefix
        .rfind(|character: char| !character.is_ascii_digit() && character != '.')
        .map(|index| index + 1)
        .unwrap_or(0);
    prefix[start..]
        .trim()
        .parse::<f32>()
        .ok()
        .map(|value| (value / 100.0).clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_aac_conversion_with_progress_and_metadata() {
        let args = ffmpeg_conversion_args(
            Path::new("input.m4v"),
            Path::new("output.m4a"),
            &PlanAction::Encode {
                encoder: "aac".into(),
            },
            &ConversionSettings::new(OutputFormat::AacM4a, Some(320)),
            true,
        )
        .unwrap();
        assert!(args.windows(2).any(|pair| pair == ["-c:a", "aac"]));
        assert!(
            args.windows(2)
                .any(|pair| pair == ["-profile:a", "aac_low"])
        );
        assert!(args.windows(2).any(|pair| pair == ["-b:a", "320k"]));
        assert!(args.windows(2).any(|pair| pair == ["-map", "0:a:0"]));
        assert!(args.windows(2).any(|pair| pair == ["-map_metadata", "0"]));
        assert_eq!(args.last().unwrap(), "output.m4a");
    }

    #[test]
    fn copy_action_never_encodes() {
        let args = ffmpeg_conversion_args(
            Path::new("input.m4v"),
            Path::new("output.m4a"),
            &PlanAction::Copy,
            &ConversionSettings::new(OutputFormat::Copy, None),
            true,
        )
        .unwrap();
        assert!(args.windows(2).any(|pair| pair == ["-c:a", "copy"]));
        assert!(!args.iter().any(|arg| arg == "aac"));
    }

    #[test]
    fn parses_progress_lines() {
        assert_eq!(parse_ffmpeg_progress("out_time_us=1500000"), Some(1.5));
        assert_eq!(
            parse_ytdlp_progress("[download]  42.5% of 1MiB"),
            Some(0.425)
        );
        assert_eq!(parse_ytdlp_progress("no progress"), None);
    }

    #[test]
    fn captures_output_and_failure() {
        let mut command = Command::new("sh");
        command.args(["-c", "printf 'one\\ntwo\\n'; exit 0"]);
        let mut lines = Vec::new();
        run_process(&mut command, &Cancellation::new(), |line| {
            lines.push(line.to_string())
        })
        .unwrap();
        assert_eq!(lines, vec!["one", "two"]);

        let mut command = Command::new("sh");
        command.args(["-c", "printf 'broken' >&2; exit 3"]);
        assert!(run_process(&mut command, &Cancellation::new(), |_| {}).is_err());
    }

    #[test]
    fn cancellation_stops_a_running_process() {
        let mut command = Command::new("sh");
        command.args(["-c", "sleep 10"]);
        let cancel = Cancellation::new();
        let cancel_from_thread = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(150));
            cancel_from_thread.cancel();
        });
        let error = run_process(&mut command, &cancel, &mut |_: &str| {})
            .expect_err("the process should be cancelled");
        assert!(cancel.is_cancelled());
        assert!(format!("{error:#}").to_lowercase().contains("cancelled"));
    }
}
