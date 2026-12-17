use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use crate::ffprobe::SourceInfo;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum OutputFormat {
    AacM4a,
    AlacM4a,
    Mp3,
    Flac,
    OggVorbis,
    Opus,
    Wav,
    Copy,
}

impl Default for OutputFormat {
    fn default() -> Self {
        Self::AacM4a
    }
}

impl OutputFormat {
    pub const ALL: [Self; 8] = [
        Self::AacM4a,
        Self::AlacM4a,
        Self::Mp3,
        Self::Flac,
        Self::OggVorbis,
        Self::Opus,
        Self::Wav,
        Self::Copy,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::AacM4a => "AAC-LC (M4A)",
            Self::AlacM4a => "ALAC (M4A, lossless)",
            Self::Mp3 => "MP3",
            Self::Flac => "FLAC (lossless)",
            Self::OggVorbis => "Ogg Vorbis",
            Self::Opus => "Opus",
            Self::Wav => "WAV",
            Self::Copy => "Copy audio (no re-encode)",
        }
    }

    pub fn extension(self) -> Option<&'static str> {
        match self {
            Self::AacM4a | Self::AlacM4a => Some("m4a"),
            Self::Mp3 => Some("mp3"),
            Self::Flac => Some("flac"),
            Self::OggVorbis => Some("ogg"),
            Self::Opus => Some("opus"),
            Self::Wav => Some("wav"),
            Self::Copy => None,
        }
    }

    pub fn encoder(self) -> Option<&'static str> {
        match self {
            Self::AacM4a => Some("aac"),
            Self::AlacM4a => Some("alac"),
            Self::Mp3 => Some("libmp3lame"),
            Self::Flac => Some("flac"),
            Self::OggVorbis => Some("libvorbis"),
            Self::Opus => Some("libopus"),
            Self::Wav => Some("pcm_s16le"),
            Self::Copy => None,
        }
    }

    pub fn target_codec(self) -> Option<&'static str> {
        match self {
            Self::AacM4a => Some("aac"),
            Self::AlacM4a => Some("alac"),
            Self::Mp3 => Some("mp3"),
            Self::Flac => Some("flac"),
            Self::OggVorbis => Some("vorbis"),
            Self::Opus => Some("opus"),
            Self::Wav => Some("pcm_s16le"),
            Self::Copy => None,
        }
    }

    pub fn is_lossless(self) -> bool {
        matches!(self, Self::AlacM4a | Self::Flac | Self::Wav)
    }

    pub fn is_lossy(self) -> bool {
        matches!(
            self,
            Self::AacM4a | Self::Mp3 | Self::OggVorbis | Self::Opus
        )
    }

    pub fn is_copy(self) -> bool {
        matches!(self, Self::Copy)
    }

    pub fn bitrate_limits(self) -> Option<(u32, u32)> {
        match self {
            Self::AacM4a => Some((8, 320)),
            Self::Mp3 => Some((32, 320)),
            Self::OggVorbis => Some((45, 500)),
            Self::Opus => Some((6, 512)),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversionSettings {
    pub format: OutputFormat,
    pub bitrate_kbps: Option<u32>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u16>,
}

impl Default for ConversionSettings {
    fn default() -> Self {
        Self {
            format: OutputFormat::AacM4a,
            bitrate_kbps: Some(320),
            sample_rate: None,
            channels: None,
        }
    }
}

impl ConversionSettings {
    pub fn new(format: OutputFormat, bitrate_kbps: Option<u32>) -> Self {
        Self {
            format,
            bitrate_kbps,
            sample_rate: None,
            channels: None,
        }
    }

    pub fn validate(&self) -> Result<()> {
        if let Some(rate) = self.sample_rate {
            if !(8_000..=192_000).contains(&rate) {
                bail!("sample rate must be between 8,000 and 192,000 Hz");
            }
        }
        if let Some(channels) = self.channels {
            if !(1..=8).contains(&channels) {
                bail!("channel count must be between 1 and 8");
            }
        }
        if self.format.is_copy() {
            if self.bitrate_kbps.is_some() || self.sample_rate.is_some() || self.channels.is_some()
            {
                bail!("stream copy cannot change bitrate, sample rate or channels");
            }
            return Ok(());
        }
        match self.format.bitrate_limits() {
            Some((low, high)) => {
                let Some(bitrate) = self.bitrate_kbps else {
                    bail!("{} requires a bitrate", self.format.label());
                };
                if !(low..=high).contains(&bitrate) {
                    bail!(
                        "{} bitrate must be between {low} and {high} kb/s",
                        self.format.label()
                    );
                }
            }
            None => {
                if self.bitrate_kbps.is_some() {
                    bail!("{} does not use a bitrate setting", self.format.label());
                }
            }
        }
        Ok(())
    }

    pub fn effective_for(&self, source: &SourceInfo) -> Result<Self> {
        self.validate()?;
        let mut effective = self.clone();
        let channels = self.channels.or(source.channels).unwrap_or(2);
        if self.format == OutputFormat::Mp3 && channels > 2 {
            bail!(
                "MP3 supports mono or stereo only; set channels to Mono or Stereo, or choose another format"
            );
        }
        if let Some(bitrate) = self.bitrate_kbps {
            let limit = match self.format {
                OutputFormat::OggVorbis if channels == 1 => 224,
                OutputFormat::OggVorbis => 500,
                OutputFormat::Opus if channels == 1 => 256,
                OutputFormat::Opus => 512,
                _ => bitrate,
            };
            effective.bitrate_kbps = Some(bitrate.min(limit));
        }
        Ok(effective)
    }

    pub fn audio_mode(&self, source: &SourceInfo) -> Result<AudioMode> {
        if self.format.is_copy() {
            return Ok(AudioMode::Copy);
        }
        let effective = self.effective_for(source)?;
        let Some(source_codec) = source.audio_codec.as_deref() else {
            return Ok(AudioMode::Encode);
        };
        let Some(target_codec) = self.format.target_codec() else {
            return Ok(AudioMode::Encode);
        };
        if !codec_matches(self.format, target_codec, source_codec) {
            return Ok(AudioMode::Encode);
        }
        if let Some(rate) = effective.sample_rate {
            if source.sample_rate != Some(rate) {
                return Ok(AudioMode::Encode);
            }
        }
        if let Some(channels) = effective.channels {
            if source.channels != Some(channels) {
                return Ok(AudioMode::Encode);
            }
        }
        if effective.format.is_lossless() {
            return Ok(AudioMode::Copy);
        }
        if let (Some(target), Some(actual)) = (effective.bitrate_kbps, source.audio_bitrate_kbps) {
            if target == actual {
                return Ok(AudioMode::Copy);
            }
        }
        Ok(AudioMode::Encode)
    }

    pub fn source_already_target(&self, path: &std::path::Path, source: &SourceInfo) -> bool {
        if self.format.is_copy() {
            return false;
        }
        let Some(extension) = self.format.extension() else {
            return false;
        };
        let same_extension = path
            .extension()
            .and_then(|value| value.to_str())
            .is_some_and(|value| value.eq_ignore_ascii_case(extension));
        if !same_extension {
            return false;
        }
        let Some(codec) = source.audio_codec.as_deref() else {
            return false;
        };
        if self.format == OutputFormat::Wav {
            return codec.starts_with("pcm_");
        }
        self.format
            .target_codec()
            .is_some_and(|target| codec_matches(self.format, target, codec))
    }

    pub fn output_extension(&self, source: &SourceInfo) -> Result<&'static str> {
        if let Some(extension) = self.format.extension() {
            return Ok(extension);
        }
        let codec = source
            .audio_codec
            .as_deref()
            .ok_or_else(|| anyhow::anyhow!("source has no audio codec to copy"))?;
        copy_extension(codec).ok_or_else(|| {
            anyhow::anyhow!("cannot choose an output container for copied codec `{codec}`")
        })
    }
}

fn codec_matches(format: OutputFormat, target: &str, source: &str) -> bool {
    if format == OutputFormat::Wav {
        return source.starts_with("pcm_") && target == "pcm_s16le";
    }
    target.eq_ignore_ascii_case(source)
}

fn copy_extension(codec: &str) -> Option<&'static str> {
    if codec.starts_with("pcm_") {
        return Some("wav");
    }
    match codec.to_ascii_lowercase().as_str() {
        "aac" | "alac" => Some("m4a"),
        "mp3" => Some("mp3"),
        "flac" => Some("flac"),
        "vorbis" => Some("ogg"),
        "opus" => Some("opus"),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioMode {
    Copy,
    Encode,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    pub settings: ConversionSettings,
}

pub fn builtin_presets() -> Vec<Preset> {
    vec![
        Preset {
            name: "AAC-LC (max 320 kb/s)".into(),
            settings: ConversionSettings::new(OutputFormat::AacM4a, Some(320)),
        },
        Preset {
            name: "AAC-LC 256 kb/s".into(),
            settings: ConversionSettings::new(OutputFormat::AacM4a, Some(256)),
        },
        Preset {
            name: "ALAC (M4A, lossless)".into(),
            settings: ConversionSettings::new(OutputFormat::AlacM4a, None),
        },
        Preset {
            name: "FLAC (lossless)".into(),
            settings: ConversionSettings::new(OutputFormat::Flac, None),
        },
        Preset {
            name: "MP3 320 kb/s".into(),
            settings: ConversionSettings::new(OutputFormat::Mp3, Some(320)),
        },
        Preset {
            name: "Ogg Vorbis 320 kb/s".into(),
            settings: ConversionSettings::new(OutputFormat::OggVorbis, Some(320)),
        },
        Preset {
            name: "Ogg Vorbis (max 500 kb/s)".into(),
            settings: ConversionSettings::new(OutputFormat::OggVorbis, Some(500)),
        },
        Preset {
            name: "Opus 320 kb/s".into(),
            settings: ConversionSettings::new(OutputFormat::Opus, Some(320)),
        },
        Preset {
            name: "Opus (max 512 kb/s)".into(),
            settings: ConversionSettings::new(OutputFormat::Opus, Some(512)),
        },
        Preset {
            name: "WAV (PCM 16-bit)".into(),
            settings: ConversionSettings::new(OutputFormat::Wav, None),
        },
        Preset {
            name: "Copy audio (no re-encode)".into(),
            settings: ConversionSettings::new(OutputFormat::Copy, None),
        },
    ]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UrlOutput {
    Webm,
    Opus,
}

impl UrlOutput {
    pub fn label(self) -> &'static str {
        match self {
            Self::Webm => "WebM/Opus (keep original, no re-encode)",
            Self::Opus => "Ogg Opus (remux only, no re-encode)",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Webm => "webm",
            Self::Opus => "opus",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(codec: &str, rate: u32, channels: u16, bitrate: u32) -> SourceInfo {
        SourceInfo {
            audio_codec: Some(codec.into()),
            sample_rate: Some(rate),
            channels: Some(channels),
            audio_bitrate_kbps: Some(bitrate),
            ..SourceInfo::default()
        }
    }

    #[test]
    fn includes_320_kbps_vorbis_and_opus_presets() {
        let presets = builtin_presets();
        assert!(presets.iter().any(|preset| {
            preset.settings.format == OutputFormat::OggVorbis
                && preset.settings.bitrate_kbps == Some(320)
        }));
        assert!(presets.iter().any(|preset| {
            preset.settings.format == OutputFormat::Opus
                && preset.settings.bitrate_kbps == Some(320)
        }));
    }

    #[test]
    fn includes_requested_aac_presets_and_caps_aac_at_320() {
        let presets = builtin_presets();
        assert!(presets.iter().any(|preset| {
            preset.name == "AAC-LC (max 320 kb/s)"
                && preset.settings.format == OutputFormat::AacM4a
                && preset.settings.bitrate_kbps == Some(320)
        }));
        assert!(presets.iter().any(|preset| {
            preset.name == "AAC-LC 256 kb/s"
                && preset.settings.format == OutputFormat::AacM4a
                && preset.settings.bitrate_kbps == Some(256)
        }));
        assert!(
            ConversionSettings::new(OutputFormat::AacM4a, Some(321))
                .validate()
                .is_err()
        );
    }

    #[test]
    fn presets_validate() {
        for preset in builtin_presets() {
            preset.settings.validate().unwrap();
        }
    }

    #[test]
    fn copy_when_target_already_matches() {
        let flac = source("flac", 44_100, 2, 800);
        let settings = ConversionSettings::new(OutputFormat::Flac, None);
        assert_eq!(settings.audio_mode(&flac).unwrap(), AudioMode::Copy);
        assert!(settings.source_already_target(std::path::Path::new("song.flac"), &flac));
        let aac = source("aac", 44_100, 2, 128);
        assert_eq!(settings.audio_mode(&aac).unwrap(), AudioMode::Encode);
    }

    #[test]
    fn copy_preset_maps_aac_to_m4a() {
        let aac = source("aac", 48_000, 2, 128);
        let settings = ConversionSettings::new(OutputFormat::Copy, None);
        assert_eq!(settings.audio_mode(&aac).unwrap(), AudioMode::Copy);
        assert_eq!(settings.output_extension(&aac).unwrap(), "m4a");
    }

    #[test]
    fn stream_copy_is_not_used_when_resampling() {
        let flac = source("flac", 44_100, 2, 800);
        let mut settings = ConversionSettings::new(OutputFormat::Flac, None);
        settings.sample_rate = Some(48_000);
        assert_eq!(settings.audio_mode(&flac).unwrap(), AudioMode::Encode);
    }

    #[test]
    fn channel_dependent_encoder_limits_are_applied() {
        let mono = source("flac", 44_100, 1, 800);
        let stereo = source("flac", 44_100, 2, 800);
        let vorbis = ConversionSettings::new(OutputFormat::OggVorbis, Some(500));
        assert_eq!(vorbis.effective_for(&mono).unwrap().bitrate_kbps, Some(224));
        assert_eq!(
            vorbis.effective_for(&stereo).unwrap().bitrate_kbps,
            Some(500)
        );
        let opus = ConversionSettings::new(OutputFormat::Opus, Some(512));
        assert_eq!(opus.effective_for(&mono).unwrap().bitrate_kbps, Some(256));
        assert_eq!(opus.effective_for(&stereo).unwrap().bitrate_kbps, Some(512));
        let surround = source("ac3", 48_000, 6, 448);
        let mp3 = ConversionSettings::new(OutputFormat::Mp3, Some(320));
        assert!(mp3.effective_for(&surround).is_err());
        let mut downmix = mp3.clone();
        downmix.channels = Some(2);
        assert_eq!(downmix.effective_for(&surround).unwrap().channels, Some(2));
    }

    #[test]
    fn vorbis_and_mp3_limits_are_enforced() {
        let mut settings = ConversionSettings::new(OutputFormat::OggVorbis, Some(501));
        assert!(settings.validate().is_err());
        settings.format = OutputFormat::Mp3;
        settings.bitrate_kbps = Some(321);
        assert!(settings.validate().is_err());
        settings.format = OutputFormat::AacM4a;
        settings.bitrate_kbps = Some(321);
        assert!(settings.validate().is_err());
    }
}
