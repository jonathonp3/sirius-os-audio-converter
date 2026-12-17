use std::collections::HashSet;
use std::env;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Result, bail};

const REQUIRED_ENCODERS: &[&str] = &[
    "aac",
    "alac",
    "flac",
    "libmp3lame",
    "libvorbis",
    "libopus",
    "pcm_s16le",
];

const REQUIRED_DECODERS: &[&str] = &["aac", "alac", "flac", "mp3", "vorbis", "opus", "pcm_s16le"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Host,
    Bundled,
    Explicit,
}

impl Origin {
    pub fn label(self) -> &'static str {
        match self {
            Self::Host => "host",
            Self::Bundled => "bundled",
            Self::Explicit => "configured",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolSet {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
}

#[derive(Clone, Debug)]
pub struct Backend {
    pub active: ToolSet,
    pub origin: Origin,
    pub ffmpeg_version: String,
    pub ffprobe_version: String,
    pub fallback: Option<ToolSet>,
    pub yt_dlp: Option<PathBuf>,
    pub yt_dlp_origin: Option<Origin>,
    pub yt_dlp_version: Option<String>,
    pub yt_dlp_fallback: Option<PathBuf>,
}

impl Backend {
    pub fn detect() -> Result<Self> {
        let preference = env::var("ALCOR_BACKEND")
            .unwrap_or_else(|_| "auto".into())
            .to_ascii_lowercase();
        let explicit = explicit_toolset();
        let host = host_toolset();
        let bundled = bundled_toolset();

        let choose = |preference: &str,
                      host: Option<(ToolSet, VersionInfo)>,
                      bundled: Option<(ToolSet, VersionInfo)>|
         -> Result<Option<(ToolSet, VersionInfo, Origin, Option<ToolSet>)>> {
            if let Some((toolset, versions)) = explicit {
                return Ok(Some((
                    toolset,
                    versions,
                    Origin::Explicit,
                    bundled.map(|(set, _)| set),
                )));
            }
            match preference {
                "bundled" => Ok(bundled.map(|(set, versions)| (set, versions, Origin::Bundled, None))),
                "host" => host.map(|(set, versions)| (set, versions, Origin::Host, bundled.map(|(set, _)| set))).ok_or_else(|| {
                    anyhow::anyhow!("host ffmpeg/ffprobe are missing required encoders or decoders, and ALCOR_BACKEND=host was requested")
                }).map(Some),
                _ => {
                    if let Some((set, versions)) = host {
                        Ok(Some((set, versions, Origin::Host, bundled.map(|(set, _)| set))))
                    } else {
                        Ok(bundled.map(|(set, versions)| (set, versions, Origin::Bundled, None)))
                    }
                }
            }
        };

        let host = host.and_then(|set| inspect(&set).ok().map(|versions| (set, versions)));
        let bundled = bundled.and_then(|set| inspect(&set).ok().map(|versions| (set, versions)));
        let Some((active, versions, origin, fallback)) = choose(&preference, host, bundled)? else {
            bail!(
                "no usable FFmpeg found. Install host ffmpeg/ffprobe with AAC, ALAC, MP3, FLAC, Vorbis and Opus support, or use an Alcor build with bundled tools."
            );
        };

        let (yt_dlp, yt_dlp_origin, yt_dlp_version, yt_dlp_fallback) = detect_ytdlp();

        Ok(Self {
            active,
            origin,
            ffmpeg_version: versions.ffmpeg,
            ffprobe_version: versions.ffprobe,
            fallback,
            yt_dlp,
            yt_dlp_origin,
            yt_dlp_version,
            yt_dlp_fallback,
        })
    }

    pub fn summary(&self) -> String {
        format!(
            "Using {} FFmpeg ({}) and {}",
            self.origin.label(),
            self.ffmpeg_version,
            self.yt_dlp_version
                .as_deref()
                .map(|version| format!("yt-dlp {version}"))
                .unwrap_or_else(|| "no yt-dlp (URL import unavailable)".into())
        )
    }

    pub fn require_ytdlp(&self) -> Result<&Path> {
        self.yt_dlp
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("yt-dlp is not installed; URL import is unavailable"))
    }

    pub fn yt_dlp_candidates(&self) -> Vec<PathBuf> {
        let mut candidates = Vec::new();
        if let Some(active) = &self.yt_dlp {
            candidates.push(active.clone());
        }
        if let Some(fallback) = &self.yt_dlp_fallback {
            if !candidates.contains(fallback) {
                candidates.push(fallback.clone());
            }
        }
        candidates
    }
}

#[derive(Clone, Debug)]
struct VersionInfo {
    ffmpeg: String,
    ffprobe: String,
}

pub fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    for directory in env::split_paths(&path) {
        let candidate = directory.join(name);
        if is_executable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn is_executable(path: &Path) -> bool {
    path.metadata()
        .map(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

fn host_toolset() -> Option<ToolSet> {
    let ffmpeg = find_in_path("ffmpeg")?;
    let ffprobe = find_in_path("ffprobe")?;
    Some(ToolSet { ffmpeg, ffprobe })
}

fn bundled_toolset() -> Option<ToolSet> {
    let directory = env::var_os("ALCOR_BUNDLE_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            let exe = env::current_exe().ok()?;
            Some(exe.parent()?.join("../lib/alcor"))
        })?;
    let ffmpeg = directory.join("ffmpeg");
    let ffprobe = directory.join("ffprobe");
    if is_executable(&ffmpeg) && is_executable(&ffprobe) {
        Some(ToolSet { ffmpeg, ffprobe })
    } else {
        None
    }
}

fn explicit_toolset() -> Option<(ToolSet, VersionInfo)> {
    let ffmpeg = env::var_os("ALCOR_FFMPEG").map(PathBuf::from)?;
    let ffprobe = env::var_os("ALCOR_FFPROBE").map(PathBuf::from)?;
    let set = ToolSet { ffmpeg, ffprobe };
    inspect(&set).ok().map(|versions| (set, versions))
}

fn inspect(set: &ToolSet) -> Result<VersionInfo> {
    let ffmpeg = tool_version(&set.ffmpeg, "-version")?;
    let ffprobe = tool_version(&set.ffprobe, "-version")?;
    let encoders = tool_list(&set.ffmpeg, "-encoders")?;
    let decoders = tool_list(&set.ffmpeg, "-decoders")?;
    let missing_encoders: Vec<&str> = REQUIRED_ENCODERS
        .iter()
        .copied()
        .filter(|name| !encoders.contains(*name))
        .collect();
    let missing_decoders: Vec<&str> = REQUIRED_DECODERS
        .iter()
        .copied()
        .filter(|name| !decoders.contains(*name))
        .collect();
    if !missing_encoders.is_empty() || !missing_decoders.is_empty() {
        bail!(
            "{} is missing encoders {:?} and decoders {:?}",
            set.ffmpeg.display(),
            missing_encoders,
            missing_decoders
        );
    }
    Ok(VersionInfo { ffmpeg, ffprobe })
}

fn tool_version(path: &Path, arg: &str) -> Result<String> {
    let output = Command::new(path).arg(arg).output()?;
    if !output.status.success() {
        bail!("{} {} failed", path.display(), arg);
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let line = text.lines().next().unwrap_or("unknown").trim();
    Ok(line.to_string())
}

fn tool_list(path: &Path, arg: &str) -> Result<HashSet<String>> {
    let output = Command::new(path).args(["-hide_banner", arg]).output()?;
    if !output.status.success() {
        bail!("{} {} failed", path.display(), arg);
    }
    let mut stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    stdout.push('\n');
    stdout.push_str(&String::from_utf8_lossy(&output.stderr));
    Ok(parse_tool_list(&stdout))
}

pub fn parse_tool_list(output: &str) -> HashSet<String> {
    output
        .lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let flags = parts.next()?;
            let name = parts.next()?;
            if flags.len() >= 2
                && flags
                    .chars()
                    .any(|character| character.is_ascii_alphabetic())
            {
                Some(name.to_string())
            } else {
                None
            }
        })
        .collect()
}

fn detect_ytdlp() -> (
    Option<PathBuf>,
    Option<Origin>,
    Option<String>,
    Option<PathBuf>,
) {
    if let Some(path) = env::var_os("ALCOR_YTDLP").map(PathBuf::from) {
        if let Some(version) = ytdlp_version(&path) {
            return (Some(path), Some(Origin::Explicit), Some(version), None);
        }
    }
    let host = find_in_path("yt-dlp").filter(|path| ytdlp_version(path).is_some());
    let bundled_directory = env::var_os("ALCOR_BUNDLE_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            let exe = env::current_exe().ok()?;
            Some(exe.parent()?.join("../lib/alcor"))
        });
    let bundled = bundled_directory
        .map(|directory| directory.join("yt-dlp"))
        .filter(|path| is_executable(path) && ytdlp_version(path).is_some());
    if let Some(path) = host {
        let version = ytdlp_version(&path);
        (Some(path), Some(Origin::Host), version, bundled)
    } else if let Some(path) = bundled {
        let version = ytdlp_version(&path);
        (Some(path), Some(Origin::Bundled), version, None)
    } else {
        (None, None, None, None)
    }
}

fn ytdlp_version(path: &Path) -> Option<String> {
    let output = Command::new(path).arg("--version").output().ok()?;
    if !output.status.success() {
        return None;
    }
    Some(
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .next()
            .unwrap_or("unknown")
            .trim()
            .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ffmpeg_encoder_table() {
        let parsed = parse_tool_list(
            "Encoders:\n A....D aac                  AAC\n A....D libopus              Opus\n",
        );
        assert!(parsed.contains("aac"));
        assert!(parsed.contains("libopus"));
        assert!(!parsed.contains("Encoders:"));
    }
}
