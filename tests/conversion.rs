use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use alcor::backend::{Backend, Origin};
use alcor::convert::convert_job;
use alcor::ffprobe::{SourceInfo, probe};
use alcor::formats::{ConversionSettings, OutputFormat, UrlOutput};
use alcor::metadata::{Metadata, make_cover, read_metadata, write_metadata};
use alcor::plan::plan_job;
use alcor::plan::{ConflictPolicy, Job, JobStatus, OutputSettings, Source};
use alcor::process::Cancellation;
use tempfile::TempDir;

fn run_ffmpeg(backend: &Backend, args: &[String]) {
    let output = Command::new(&backend.active.ffmpeg)
        .args(args)
        .output()
        .expect("running ffmpeg");
    if !output.status.success() {
        panic!(
            "ffmpeg failed:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

fn make_m4v(backend: &Backend, path: &Path) {
    let args = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-y".into(),
        "-f".into(),
        "lavfi".into(),
        "-i".into(),
        "sine=frequency=440:duration=0.4".into(),
        "-f".into(),
        "lavfi".into(),
        "-i".into(),
        "color=c=black:s=16x16:d=0.4".into(),
        "-map".into(),
        "0:a".into(),
        "-map".into(),
        "1:v".into(),
        "-c:a".into(),
        "aac".into(),
        "-b:a".into(),
        "160k".into(),
        "-c:v".into(),
        "mpeg4".into(),
        "-shortest".into(),
        "-metadata".into(),
        "title=M4V Source".into(),
        "-metadata".into(),
        "artist=M4V Artist".into(),
        path.to_string_lossy().into_owned(),
    ];
    run_ffmpeg(backend, &args);
}

fn make_flac(backend: &Backend, path: &Path) {
    let args = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-y".into(),
        "-f".into(),
        "lavfi".into(),
        "-i".into(),
        "sine=frequency=660:duration=0.35".into(),
        "-c:a".into(),
        "flac".into(),
        "-metadata".into(),
        "title=FLAC Source".into(),
        "-metadata".into(),
        "artist=FLAC Artist".into(),
        "-metadata".into(),
        "album=FLAC Album".into(),
        "-metadata".into(),
        "track=3".into(),
        path.to_string_lossy().into_owned(),
    ];
    run_ffmpeg(backend, &args);
}

fn make_webm(backend: &Backend, path: &Path) {
    let args = vec![
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-y".into(),
        "-f".into(),
        "lavfi".into(),
        "-i".into(),
        "sine=frequency=440:duration=0.4".into(),
        "-c:a".into(),
        "libopus".into(),
        "-b:a".into(),
        "96k".into(),
        "-metadata".into(),
        "title=WebM Source".into(),
        "-metadata".into(),
        "artist=WebM Artist".into(),
        path.to_string_lossy().into_owned(),
    ];
    run_ffmpeg(backend, &args);
}

#[cfg(unix)]
fn fake_ytdlp(directory: &Path, name: &str, source: Option<&Path>) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;

    let path = directory.join(name);
    let script = match source {
        Some(source) => format!(
            "#!/bin/sh\nout=''\nwhile [ \"$#\" -gt 0 ]; do\n  case \"$1\" in\n    -o) shift; out=\"$1\" ;;\n  esac\n  shift\ndone\ncp \"{}\" \"$out\"\n",
            source.display()
        ),
        None => "#!/bin/sh\necho 'host yt-dlp failed' >&2\nexit 1\n".to_string(),
    };
    std::fs::write(&path, script).unwrap();
    let mut permissions = std::fs::metadata(&path).unwrap().permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&path, permissions).unwrap();
    path
}

fn audio_packet_hash(backend: &Backend, path: &Path) -> String {
    let output = Command::new(&backend.active.ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-i",
            &path.to_string_lossy(),
            "-map",
            "0:a:0",
            "-c",
            "copy",
            "-f",
            "hash",
            "-hash",
            "sha256",
            "-",
        ])
        .output()
        .expect("hashing audio packets");
    assert!(
        output.status.success(),
        "ffmpeg hash failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn url_job(output: UrlOutput) -> Job {
    Job {
        id: 1,
        source: Source::Url {
            url: "https://example.invalid/audio".into(),
            output,
        },
        metadata: Metadata::default(),
        source_info: Some(SourceInfo {
            format_name: "webm".into(),
            duration_secs: 0.4,
            audio_codec: Some("opus".into()),
            ..SourceInfo::default()
        }),
        status: JobStatus::Ready,
        progress: 0.0,
        error: None,
        output: None,
    }
}

fn output_settings(dir: &Path) -> OutputSettings {
    OutputSettings {
        output_dir: dir.to_path_buf(),
        filename_pattern: "{title}".into(),
        ..OutputSettings::default()
    }
}

fn convert_one(
    backend: &Backend,
    job: &Job,
    conversion: &ConversionSettings,
    output: &OutputSettings,
) -> PathBuf {
    let mut reserved = std::collections::HashSet::new();
    let plan = plan_job(job, conversion, output, ConflictPolicy::Ask, &mut reserved).unwrap();
    convert_job(
        backend,
        job,
        &plan,
        conversion,
        output.preserve_metadata,
        &Cancellation::new(),
        &mut |_| {},
    )
    .unwrap_or_else(|error| panic!("conversion failed: {error:#}"));
    plan.target
}

#[test]
fn extracts_m4v_audio_without_reencoding() {
    let backend = Backend::detect().expect("a capable ffmpeg is required for this test");
    let dir: TempDir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.m4v");
    make_m4v(&backend, &source);
    let source_info = probe(&backend.active.ffprobe, &source).unwrap();
    assert_eq!(source_info.audio_codec.as_deref(), Some("aac"));
    let metadata = read_metadata(&source).unwrap().unwrap();
    let job = Job {
        id: 1,
        source: Source::File {
            path: source.clone(),
            root: None,
        },
        metadata,
        source_info: Some(source_info),
        status: JobStatus::Ready,
        progress: 0.0,
        error: None,
        output: None,
    };
    let output = output_settings(&dir.path().join("out"));
    let conversion = ConversionSettings::new(OutputFormat::Copy, None);
    let target = convert_one(&backend, &job, &conversion, &output);
    assert_eq!(target.extension().unwrap(), "m4a");
    let info = probe(&backend.active.ffprobe, &target).unwrap();
    assert_eq!(info.audio_codec.as_deref(), Some("aac"));
    let tags = read_metadata(&target).unwrap().unwrap();
    assert_eq!(tags.values.title, "M4V Source");
    assert_eq!(tags.values.artist, "M4V Artist");
}

#[test]
fn converts_tagged_flac_to_every_target() {
    let backend = Backend::detect().expect("a capable ffmpeg is required for this test");
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.flac");
    make_flac(&backend, &source);
    let mut metadata = read_metadata(&source).unwrap().unwrap();
    metadata.values.title = "Tagged FLAC".into();
    metadata.values.artist = "Tagged Artist".into();
    metadata.values.album = "Tagged Album".into();
    metadata.values.album_artist = "Tagged Album Artist".into();
    metadata.values.track = "3".into();
    metadata.values.disc = "1".into();
    metadata.values.date = "2026".into();
    metadata.values.genre = "Test".into();
    metadata.values.comment = "Comment".into();
    let image = image::RgbaImage::from_pixel(8, 8, image::Rgba([90, 120, 150, 255]));
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(image)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    metadata.cover = Some(Arc::new(make_cover(png).unwrap()));
    write_metadata(&source, &metadata).unwrap();

    let source_info = probe(&backend.active.ffprobe, &source).unwrap();
    let job = Job {
        id: 1,
        source: Source::File {
            path: source.clone(),
            root: None,
        },
        metadata,
        source_info: Some(source_info),
        status: JobStatus::Ready,
        progress: 0.0,
        error: None,
        output: None,
    };

    for (format, bitrate, expected_codec) in [
        (OutputFormat::AacM4a, Some(320), "aac"),
        (OutputFormat::AlacM4a, None, "alac"),
        (OutputFormat::Mp3, Some(320), "mp3"),
        (OutputFormat::Flac, None, "flac"),
        (OutputFormat::OggVorbis, Some(500), "vorbis"),
        (OutputFormat::Opus, Some(512), "opus"),
        (OutputFormat::Wav, None, "pcm_s16le"),
    ] {
        let output = output_settings(
            &dir.path()
                .join(format.label().replace(['/', ' ', '(', ')', ','], "_")),
        );
        let conversion = ConversionSettings::new(format, bitrate);
        let target = convert_one(&backend, &job, &conversion, &output);
        let info = probe(&backend.active.ffprobe, &target).unwrap();
        assert_eq!(
            info.audio_codec.as_deref(),
            Some(expected_codec),
            "{}",
            target.display()
        );
        let tags = read_metadata(&target)
            .unwrap_or_else(|error| panic!("reading metadata from {}: {error:#}", target.display()))
            .unwrap();
        assert_eq!(tags.values.title, "Tagged FLAC", "{}", target.display());
        assert_eq!(tags.values.artist, "Tagged Artist", "{}", target.display());
        assert_eq!(tags.values.album, "Tagged Album", "{}", target.display());
        assert!(
            tags.cover.is_some(),
            "cover art missing from {}",
            target.display()
        );
    }
}

#[cfg(unix)]
#[test]
fn url_import_keeps_webm_and_remuxes_opus_without_reencoding() {
    let mut backend = Backend::detect().expect("a capable ffmpeg is required for this test");
    let dir = tempfile::tempdir().unwrap();
    let fixture = dir.path().join("fixture.webm");
    make_webm(&backend, &fixture);
    let fake = fake_ytdlp(dir.path(), "yt-dlp", Some(&fixture));
    backend.yt_dlp = Some(fake);
    backend.yt_dlp_origin = Some(Origin::Host);
    backend.yt_dlp_fallback = None;

    let conversion = ConversionSettings::default();
    let output = output_settings(&dir.path().join("out"));

    let webm_job = url_job(UrlOutput::Webm);
    let webm_target = convert_one(&backend, &webm_job, &conversion, &output);
    assert_eq!(webm_target.extension().unwrap(), "webm");
    assert_eq!(
        std::fs::read(&webm_target).unwrap(),
        std::fs::read(&fixture).unwrap(),
        "WebM download should be moved without re-encoding"
    );

    let opus_job = url_job(UrlOutput::Opus);
    let opus_target = convert_one(&backend, &opus_job, &conversion, &output);
    assert_eq!(opus_target.extension().unwrap(), "opus");
    let info = probe(&backend.active.ffprobe, &opus_target).unwrap();
    assert_eq!(info.audio_codec.as_deref(), Some("opus"));
    assert_eq!(
        audio_packet_hash(&backend, &fixture),
        audio_packet_hash(&backend, &opus_target),
        "Opus remux must preserve the original audio packets"
    );
}

#[cfg(unix)]
#[test]
fn url_import_falls_back_to_bundled_ytdlp_on_failure() {
    let mut backend = Backend::detect().expect("a capable ffmpeg is required for this test");
    let dir = tempfile::tempdir().unwrap();
    let fixture = dir.path().join("fixture.webm");
    make_webm(&backend, &fixture);
    let host = fake_ytdlp(dir.path(), "host-yt-dlp", None);
    let fallback = fake_ytdlp(dir.path(), "bundled-yt-dlp", Some(&fixture));
    backend.yt_dlp = Some(host);
    backend.yt_dlp_origin = Some(Origin::Host);
    backend.yt_dlp_fallback = Some(fallback);

    let conversion = ConversionSettings::default();
    let output = output_settings(&dir.path().join("out"));
    let job = url_job(UrlOutput::Webm);
    let target = convert_one(&backend, &job, &conversion, &output);
    assert_eq!(target.extension().unwrap(), "webm");
    assert_eq!(
        std::fs::read(&target).unwrap(),
        std::fs::read(&fixture).unwrap()
    );
}
