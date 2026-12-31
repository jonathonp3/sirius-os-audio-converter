# Sirius OS Audio Converter — Alcor

**Alcor** is the audio converter for Sirius OS, distributed as an AppImage.
It is part of the same astronomical family as Rigel, Bellatrix, Pictor and Mira.

Alcor is the companion of Mizar in Ursa Major and part of a multiple-star
system. The name fits the Sirius OS star naming family and keeps the converter
distinct from the Orion names and Mira.

**Download:** [Alcor 0.5.3 AppImage](https://github.com/jonathonp3/sirius-os-audio-converter/releases/download/latest/Alcor-0.5.3.AppImage) · [Latest release](https://github.com/jonathonp3/sirius-os-audio-converter/releases/tag/latest)

## Screenshot

![Alcor main window](screenshots/alcor.png)

## Purpose

Alcor converts audio between AAC, M4A (AAC or ALAC), MP3, FLAC, Ogg Vorbis,
Opus and WAV. It is designed around high-quality, safe conversion:

- AAC-LC (max 320 kb/s) and AAC-LC 256 kb/s presets
- Opus 320 kb/s and Ogg Vorbis 320 kb/s presets alongside the maximum-quality
  options
- Lossless FLAC and ALAC output
- Custom codec, bitrate, sample-rate, channel, and stream-copy settings
- Audio extraction from M4V
- Metadata and album-art preservation and editing
- Flat, Album (various artists), Album + input subfolders, Artist/Album +
  input subfolders and input-folder organization, filename patterns and output
  previews
- Safe conflict handling that never overwrites silently
- Queue progress, cancellation and retry
- URL import through `yt-dlp`, preserving Opus/WebM without re-encoding
- Automatic Sweet and Space-dark libadwaita color overlays matched to GNOME’s GTK theme and light/dark mode

## Theme integration

Alcor follows GNOME's GTK theme and light/dark color scheme and includes
bundled libadwaita overlays for the Sweet family and Space-dark. Selecting one
of those themes with the Quick Theme Switcher extension—or changing
`gtk-theme` or `color-scheme` another way—updates the open window without a
restart. There is no per-app switch to enable.

Themes without a bundled overlay use their own libadwaita CSS when present,
otherwise libadwaita's default colors. Per-user overrides live at
`~/.local/share/themes/<gtk-theme>/libadwaita/{light,dark}.css`.

See [App theme integration](https://github.com/jonathonp3/sirius-os-themes/blob/main/docs/app-theme-integration.md)
for the switch flow, bundled variants, and resolution order.

## Presets

Built-in presets include AAC-LC (max 320 kb/s), AAC-LC 256 kb/s, ALAC lossless,
FLAC lossless, MP3 320 kb/s, Ogg Vorbis 320 kb/s, Ogg Vorbis 500 kb/s, Opus
320 kb/s, Opus (max 512 kb/s), WAV (PCM 16-bit), and Copy audio. Custom presets
can be saved from any current conversion setup.

## Packaging

Alcor is distributed as an AppImage. At runtime it prefers the host `ffmpeg`
and `ffprobe` when they are present and capable, and falls back to binaries
bundled in the AppImage. URL import prefers host `yt-dlp` and can fall back to a
bundled copy.

The AppImage uses the host GTK4 (4.12 or newer) and libadwaita (1.4 or newer)
libraries, consistent with the other Sirius OS apps. The AppImage bundles static
FFmpeg/FFprobe and standalone yt-dlp as fallbacks.

The AppImage is built in GitHub Actions inside a Fedora 45 container using
Fedora's GTK4/libadwaita development packages and `ffmpeg-free` for the
conversion tests. The installed AppImage still uses the host GTK4 and FFmpeg
when available, with the bundled static tools as fallbacks.

## App identity

- App ID: `org.siriusos.Alcor`
- Desktop name: **Alcor**
- Generic name: **Audio Converter**
- Repository: `sirius-os-audio-converter`
- Binary: `alcor`

## Install the AppImage

Gearlever is the supported way to install and update Alcor. See
[docs/gearlever-releases.md](docs/gearlever-releases.md) for the release
contract and update procedure.

### COPR RPM (Wolf-OS)

Alcor is also available as the `sirius-os-audio-converter` COPR package:

```bash
sudo curl -Lo /etc/yum.repos.d/_copr_jonathonp3-sirius-os.repo \
  "https://copr.fedorainfracloud.org/coprs/jonathonp3/sirius-os/repo/fedora-$(rpm -E %fedora)/jonathonp3-sirius-os-fedora-$(rpm -E %fedora).repo"
sudo rpm-ostree install sirius-os-audio-converter
sudo systemctl reboot
```

The RPM uses the system `ffmpeg`/`ffprobe` and `yt-dlp` packages instead of
bundling static tools. Release tags are `v<version>`; pushing a tag builds an
SRPM with vendored Cargo dependencies, submits it to COPR, and attaches it to
a draft GitHub release.

For manual testing, download the latest `Alcor-<version>.AppImage` from the
[GitHub release](https://github.com/jonathonp3/sirius-os-audio-converter/releases/latest),
make it executable, and run it:

```sh
chmod +x Alcor-*.AppImage
./Alcor-*.AppImage
```

The `.sha256` file can be checked with `sha256sum -c`. The AppImage uses the
host GTK4/libadwaita libraries and includes static FFmpeg/FFprobe and
standalone yt-dlp as fallbacks. No Flatpak is required or provided.

## Using Alcor

1. Add files, a folder, or a URL. Files and folders can also be dragged onto the
   window. Use Ctrl-click or Shift-click/Shift-arrow to select multiple queue
   entries.
2. Choose a preset or customize format, bitrate, sample rate, channels, output
   folder, filename pattern, folder layout and conflict policy.
3. Use **Preview / Dry run** to review every target path before writing anything.
4. Use **Convert** to run the queue. **Cancel** stops the current FFmpeg/yt-dlp
   process and remaining entries; **Retry failed** retries only failed entries.
5. Use **Tags and art…** to edit the metadata and cover saved into the converted
   output. The source file is left unchanged.

Lossy formats show a warning that a higher bitrate cannot restore quality already
lost in the source. An existing output is never overwritten silently: the
default policy asks, and Skip, Overwrite and Rename are available.

For lossy sources, choose **Copy audio (no re-encode)** to reorganize files and
edit tags without another lossy encode. For M4V extraction, Copy audio also
extracts the audio stream without re-encoding. Matching lossless formats are
stream-copied automatically; matching lossy formats are copied when the target
bitrate matches the source.

URL import calls `yt-dlp` and accepts only WebM/Opus audio. It saves the WebM or
remuxes it to Ogg Opus without re-encoding. It does not silently fall back to
transcoding if no suitable Opus/WebM format is available.

## FFmpeg backend

At startup Alcor checks for a capable host `ffmpeg`/`ffprobe` first. If the host
is missing or lacks a required encoder/decoder, it uses the copies bundled in
the AppImage. URL import likewise prefers host `yt-dlp` and can fall back to the
bundled copy. `ALCOR_BACKEND=host|bundled` can force a choice; `ALCOR_BUNDLE_DIR`,
`ALCOR_FFMPEG`, `ALCOR_FFPROBE`, and `ALCOR_YTDLP` are available for development
and testing. Run `alcor --backend-check` to print the selected backend.

## Filename patterns

The default filename pattern is `{track:02}. {artist} - {title}`. Available
tokens are `{filename}`, `{title}`, `{artist}`, `{album}`, `{albumartist}`,
`{track}`, `{disc}`, `{date}`, `{genre}`, `{composer}` and `{comment}`. A numeric
track or disc token can use zero-padding such as `{track:02}`.

The folder layout can be chosen separately:

- **Flat** — filename pattern only, for example
  `{track:02}. {artist} - {title}`
- **Various artists — Album** —
  `Album/{track:02}. {artist} - {title}`
- **Album + input subfolders** — album tag folder, then the nested input
  folders, for example `Album/Disc 1/{track:02}. {artist} - {title}`
- **Artist/Album + input subfolders** — tag folders, then the nested folders
  inside the opened folder, for example
  `Artist/Album/Disc 1/{track:02}. {artist} - {title}`
- **Keep input folder structure** — mirror the opened folder and all its nested
  folders, for example `Artist/Disc 1/...`

Album and artist folder names come from tags, with `Unknown Album` and
`Unknown Artist` fallbacks. The Album + input subfolders and Artist/Album +
input subfolders layouts do not repeat the opened folder name; they append only
the folders beneath it.

## Build and test

The UI requires GTK4 and libadwaita development packages. Conversion tests also
require an FFmpeg with AAC, ALAC, FLAC, MP3, Vorbis, Opus and WAV support.

```sh
cargo test --locked
cargo build --release --locked
```

The AppImage is assembled in CI by `packaging/package-appimage.sh`. The script
fetches verified static FFmpeg/FFprobe and standalone yt-dlp builds if they are
not already in the tool cache. It is also possible to run it locally from a
Linux x86_64 checkout with `appimagetool` available:

```sh
bash packaging/package-appimage.sh
```

## Project layout

- `src/` — conversion library and GTK UI
- `tests/` — real FFmpeg conversion and metadata tests
- `packaging/` — desktop entry, AppStream metadata, icon, licenses and AppImage
  assembly

## License

Alcor is MIT licensed. Bundled FFmpeg and yt-dlp are separate works under
their own licenses; see `packaging/THIRD_PARTY_NOTICES.md`.
