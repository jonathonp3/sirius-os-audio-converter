use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::metadata::{Metadata, TagValues};

#[derive(Clone, Debug)]
pub struct UrlProbe {
    pub title: String,
    pub uploader: Option<String>,
    pub duration_secs: Option<f64>,
    pub id: Option<String>,
    pub webpage_url: Option<String>,
    pub has_webm_opus: bool,
}

impl UrlProbe {
    pub fn metadata(&self) -> Metadata {
        Metadata {
            values: TagValues {
                title: self.title.clone(),
                artist: self.uploader.clone().unwrap_or_default(),
                ..TagValues::default()
            },
            cover: None,
        }
    }
}

pub fn probe_url(yt_dlp: &Path, url: &str) -> Result<UrlProbe> {
    let output = Command::new(yt_dlp)
        .args([
            "--no-playlist",
            "--skip-download",
            "--dump-single-json",
            url,
        ])
        .output()
        .with_context(|| format!("running yt-dlp for {url}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("yt-dlp could not read URL: {}", stderr.trim());
    }
    parse_probe_json(&String::from_utf8_lossy(&output.stdout))
}

pub fn parse_probe_json(text: &str) -> Result<UrlProbe> {
    let value: Value = serde_json::from_str(text).context("parsing yt-dlp JSON")?;
    let title = value
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or("Audio")
        .to_string();
    let uploader = value
        .get("uploader")
        .or_else(|| value.get("channel"))
        .or_else(|| value.get("creator"))
        .and_then(Value::as_str)
        .map(ToString::to_string);
    let duration_secs = value.get("duration").and_then(Value::as_f64);
    let id = value
        .get("id")
        .and_then(Value::as_str)
        .map(ToString::to_string);
    let webpage_url = value
        .get("webpage_url")
        .and_then(Value::as_str)
        .map(ToString::to_string);
    let has_webm_opus = value
        .get("formats")
        .and_then(Value::as_array)
        .is_some_and(|formats| {
            formats.iter().any(|format| {
                format.get("ext").and_then(Value::as_str) == Some("webm")
                    && format
                        .get("acodec")
                        .and_then(Value::as_str)
                        .is_some_and(|codec| {
                            codec.eq_ignore_ascii_case("opus") || codec.starts_with("opus")
                        })
                    && format
                        .get("vcodec")
                        .and_then(Value::as_str)
                        .is_some_and(|codec| codec.eq_ignore_ascii_case("none"))
            })
        });
    Ok(UrlProbe {
        title,
        uploader,
        duration_secs,
        id,
        webpage_url,
        has_webm_opus,
    })
}

pub fn probe_url_with_fallback(tools: &[PathBuf], url: &str) -> Result<UrlProbe> {
    let mut first_ok = None;
    let mut errors = Vec::new();
    for tool in tools {
        match probe_url(tool, url) {
            Ok(probe) if probe.has_webm_opus => return Ok(probe),
            Ok(probe) => {
                if first_ok.is_none() {
                    first_ok = Some(probe);
                }
            }
            Err(error) => errors.push(format!("{}: {error:#}", tool.display())),
        }
    }
    if let Some(probe) = first_ok {
        return Ok(probe);
    }
    if errors.is_empty() {
        bail!("yt-dlp is not available");
    }
    bail!("yt-dlp could not read URL: {}", errors.join("; "))
}

pub fn download_args(url: &str, output: &Path) -> Vec<String> {
    vec![
        "--no-playlist".into(),
        "--no-part".into(),
        "--newline".into(),
        "--no-warnings".into(),
        "-f".into(),
        "bestaudio[ext=webm][acodec^=opus][vcodec=none]".into(),
        "-o".into(),
        output.to_string_lossy().into_owned(),
        url.into(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_metadata_and_opus_webm_format() {
        let json = r#"{
          "title": "Example",
          "uploader": "Example Artist",
          "duration": 123,
          "formats": [
            {"ext": "m4a", "acodec": "aac", "vcodec": "none"},
            {"ext": "webm", "acodec": "opus", "vcodec": "none"}
          ]
        }"#;
        let probe = parse_probe_json(json).unwrap();
        assert_eq!(probe.title, "Example");
        assert_eq!(probe.uploader.as_deref(), Some("Example Artist"));
        assert!(probe.has_webm_opus);
        assert_eq!(probe.metadata().values.artist, "Example Artist");
    }

    #[test]
    fn download_prefers_audio_only_webm_opus() {
        let arguments = download_args("https://example.invalid/a", Path::new("/tmp/a.webm"));
        let format = arguments
            .windows(2)
            .find(|pair| pair[0] == "-f")
            .map(|pair| pair[1].as_str());
        assert_eq!(
            format,
            Some("bestaudio[ext=webm][acodec^=opus][vcodec=none]")
        );
    }

    #[test]
    fn falls_back_to_a_second_ytdlp() {
        use std::os::unix::fs::PermissionsExt;

        let directory = tempfile::tempdir().unwrap();
        let failing = directory.path().join("yt-dlp-host");
        std::fs::write(&failing, "#!/bin/sh\necho 'host failed' >&2\nexit 1\n").unwrap();
        let working = directory.path().join("yt-dlp-bundled");
        std::fs::write(
            &working,
            r#"#!/bin/sh
printf '%s' '{"title":"Fallback","formats":[{"ext":"webm","acodec":"opus","vcodec":"none"}]}'
"#,
        )
        .unwrap();
        for path in [&failing, &working] {
            let mut permissions = std::fs::metadata(path).unwrap().permissions();
            permissions.set_mode(0o755);
            std::fs::set_permissions(path, permissions).unwrap();
        }
        let probe =
            probe_url_with_fallback(&[failing, working], "https://example.invalid/fallback")
                .unwrap();
        assert_eq!(probe.title, "Fallback");
        assert!(probe.has_webm_opus);
    }

    #[test]
    fn rejects_audio_without_opus_webm() {
        let json =
            r#"{"title":"No Opus","formats":[{"ext":"m4a","acodec":"aac","vcodec":"none"}]}"#;
        assert!(!parse_probe_json(json).unwrap().has_webm_opus);
    }
}
