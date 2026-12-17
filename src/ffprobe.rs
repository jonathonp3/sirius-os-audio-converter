use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use serde_json::Value;

#[derive(Clone, Debug, Default)]
pub struct SourceInfo {
    pub path: Option<PathBuf>,
    pub format_name: String,
    pub format_long_name: String,
    pub duration_secs: f64,
    pub size_bytes: u64,
    pub overall_bitrate_kbps: Option<u32>,
    pub audio_codec: Option<String>,
    pub audio_codec_long: Option<String>,
    pub audio_bitrate_kbps: Option<u32>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u16>,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
}

impl SourceInfo {
    pub fn container_label(&self) -> String {
        let name = self.format_name.to_ascii_lowercase();
        if name.contains("mp4") {
            "MP4/M4V".into()
        } else if name.contains("matroska") || name.contains("webm") {
            "Matroska/WebM".into()
        } else if name.contains("ogg") {
            "Ogg".into()
        } else if name.contains("flac") {
            "FLAC".into()
        } else if name.contains("mp3") {
            "MP3".into()
        } else if name.contains("wav") {
            "WAV".into()
        } else if name.contains("aac") || name.contains("adts") {
            "AAC/ADTS".into()
        } else if name.is_empty() {
            "Unknown container".into()
        } else {
            self.format_long_name.clone()
        }
    }

    pub fn audio_codec_label(&self) -> String {
        self.audio_codec
            .as_deref()
            .map(|codec| match codec.to_ascii_lowercase().as_str() {
                "aac" => "AAC".into(),
                "alac" => "ALAC".into(),
                "mp3" => "MP3".into(),
                "flac" => "FLAC".into(),
                "vorbis" => "Vorbis".into(),
                "opus" => "Opus".into(),
                codec if codec.starts_with("pcm_") => "PCM".into(),
                other => other.to_string(),
            })
            .unwrap_or_else(|| "Unknown audio".into())
    }

    pub fn channel_label(&self) -> String {
        match self.channels {
            Some(1) => "mono".into(),
            Some(2) => "stereo".into(),
            Some(6) => "5.1".into(),
            Some(8) => "7.1".into(),
            Some(count) => format!("{count} channels"),
            None => "unknown channels".into(),
        }
    }

    pub fn bitrate_label(&self) -> String {
        match self.audio_bitrate_kbps.or(self.overall_bitrate_kbps) {
            Some(bitrate) => format!("{bitrate} kb/s"),
            None => "unknown bitrate".into(),
        }
    }

    pub fn sample_rate_label(&self) -> String {
        self.sample_rate
            .map(|rate| {
                if rate % 1000 == 0 {
                    format!("{} kHz", rate / 1000)
                } else {
                    format!("{:.1} kHz", rate as f64 / 1000.0)
                }
            })
            .unwrap_or_else(|| "unknown rate".into())
    }

    pub fn duration_label(&self) -> String {
        if self.duration_secs <= 0.0 {
            return "unknown duration".into();
        }
        let total = self.duration_secs.round() as u64;
        let seconds = total % 60;
        let minutes = (total / 60) % 60;
        let hours = total / 3600;
        if hours > 0 {
            format!("{hours}:{minutes:02}:{seconds:02}")
        } else {
            format!("{minutes}:{seconds:02}")
        }
    }

    pub fn summary(&self) -> String {
        let codec = self.audio_codec_label();
        let bitrate = self.bitrate_label();
        let rate = self.sample_rate_label();
        let channels = self.channel_label();
        format!(
            "{} · {} {} · {} · {} · {}",
            self.container_label(),
            codec,
            bitrate,
            rate,
            channels,
            self.duration_label()
        )
    }
}

pub fn probe(ffprobe: &Path, path: &Path) -> Result<SourceInfo> {
    let output = Command::new(ffprobe)
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(path)
        .output()
        .with_context(|| format!("running ffprobe for {}", path.display()))?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);
        bail!("ffprobe failed for {}: {}", path.display(), message.trim());
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut info = parse_probe_json(&text)?;
    info.path = Some(path.to_path_buf());
    Ok(info)
}

pub fn parse_probe_json(text: &str) -> Result<SourceInfo> {
    let root: Value = serde_json::from_str(text).context("parsing ffprobe JSON")?;
    let format = root.get("format"); // Some probes may omit format for raw streams.
    let streams = root
        .get("streams")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let audio = streams
        .iter()
        .find(|stream| stream.get("codec_type").and_then(Value::as_str) == Some("audio"));

    let mut info = SourceInfo::default();
    if let Some(format) = format {
        info.format_name = string_field(format, "format_name");
        info.format_long_name = string_field(format, "format_long_name");
        info.duration_secs = number_field(format, "duration");
        info.size_bytes = integer_field(format, "size");
        info.overall_bitrate_kbps = integer_field(format, "bit_rate")
            .try_into()
            .ok()
            .map(|value: u64| (value / 1000) as u32);
        let tags = format.get("tags");
        info.title = tag_field(tags, &["title"]);
        info.artist = tag_field(tags, &["artist"]);
        info.album = tag_field(tags, &["album"]);
    }
    if let Some(stream) = audio {
        info.audio_codec = Some(string_field(stream, "codec_name"));
        info.audio_codec_long = Some(string_field(stream, "codec_long_name"));
        info.audio_bitrate_kbps = integer_field(stream, "bit_rate")
            .try_into()
            .ok()
            .map(|value: u64| (value / 1000) as u32);
        info.sample_rate = integer_field(stream, "sample_rate")
            .try_into()
            .ok()
            .map(|value: u64| value as u32);
        info.channels = integer_field(stream, "channels")
            .try_into()
            .ok()
            .map(|value: u64| value as u16);
        let tags = stream.get("tags");
        info.title = info.title.or_else(|| tag_field(tags, &["title"]));
        info.artist = info.artist.or_else(|| tag_field(tags, &["artist"]));
        info.album = info.album.or_else(|| tag_field(tags, &["album"]));
    }
    if info.duration_secs <= 0.0 {
        if let Some(ticks) = audio.map(|stream| integer_field(stream, "duration_ts")) {
            if let Some(rate) = info.sample_rate {
                if rate > 0 {
                    info.duration_secs = ticks as f64 / rate as f64;
                }
            }
        }
    }
    Ok(info)
}

fn string_field(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn number_field(value: &Value, key: &str) -> f64 {
    value
        .get(key)
        .and_then(|value| {
            value
                .as_f64()
                .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
        })
        .unwrap_or(0.0)
}

fn integer_field(value: &Value, key: &str) -> u64 {
    value
        .get(key)
        .and_then(|value| {
            value
                .as_u64()
                .or_else(|| value.as_str().and_then(|text| text.parse::<u64>().ok()))
        })
        .unwrap_or(0)
}

fn tag_field(tags: Option<&Value>, keys: &[&str]) -> Option<String> {
    let tags = tags?.as_object()?;
    for (key, value) in tags {
        if keys.iter().any(|wanted| key.eq_ignore_ascii_case(wanted)) {
            if let Some(text) = value.as_str() {
                if !text.trim().is_empty() {
                    return Some(text.to_string());
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_audio_stream_and_format() {
        let json = r#"{
          "format": {
            "format_name": "mov,mp4,m4a,3gp,3g2,mj2",
            "format_long_name": "QuickTime / MOV",
            "duration": "12.5",
            "size": "2000",
            "bit_rate": "128000",
            "tags": {"title": "Test Track", "artist": "Test Artist"}
          },
          "streams": [
            {"codec_type": "video", "codec_name": "h264"},
            {"codec_type": "audio", "codec_name": "aac", "sample_rate": "44100", "channels": 2, "bit_rate": "128000"}
          ]
        }"#;
        let info = parse_probe_json(json).unwrap();
        assert_eq!(info.container_label(), "MP4/M4V");
        assert_eq!(info.audio_codec.as_deref(), Some("aac"));
        assert_eq!(info.sample_rate, Some(44_100));
        assert_eq!(info.channels, Some(2));
        assert_eq!(info.audio_bitrate_kbps, Some(128));
        assert_eq!(info.title.as_deref(), Some("Test Track"));
        assert_eq!(info.duration_label(), "0:13");
    }

    #[test]
    fn handles_raw_aac_without_format() {
        let json = r#"{"streams":[{"codec_type":"audio","codec_name":"aac","sample_rate":"48000","channels":1,"bit_rate":"96000"}]}"#;
        let info = parse_probe_json(json).unwrap();
        assert_eq!(info.audio_codec.as_deref(), Some("aac"));
        assert_eq!(info.overall_bitrate_kbps, None);
        assert_eq!(info.audio_bitrate_kbps, Some(96));
        assert_eq!(info.channel_label(), "mono");
    }
}
