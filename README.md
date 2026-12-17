# Sirius OS Audio Converter — Alcor

**Alcor** is the audio converter for Sirius OS, distributed as an AppImage.
It is part of the same astronomical family as Rigel, Bellatrix, Pictor and Mira.

Alcor is the companion of Mizar in Ursa Major and part of a multiple-star
system. The name fits the Sirius OS star naming family and keeps the converter
distinct from the Orion names and Mira.

## Purpose

Alcor converts audio between AAC, M4A (AAC or ALAC), MP3, FLAC, Ogg Vorbis,
Opus and WAV. It is designed around high-quality, safe conversion:

- Maximum-quality AAC-LC 320 kb/s preset
- Lossless FLAC and ALAC output
- Custom codec, bitrate, sample-rate, channel, and stream-copy settings
- Audio extraction from M4V
- Metadata and album-art preservation and editing
- Folder structure preservation, tag-based Artist/Album organization, filename
  patterns and output previews
- Safe conflict handling that never overwrites silently
- Queue progress, cancellation and retry
- URL import through `yt-dlp`, preserving Opus/WebM without re-encoding

## Packaging

Alcor is distributed as an AppImage. At runtime it prefers the host `ffmpeg`
and `ffprobe` when they are present and capable, and falls back to binaries
bundled in the AppImage. URL import prefers host `yt-dlp` and can fall back to a
bundled copy.

The AppImage uses the host GTK4 and libadwaita libraries, consistent with the
other Sirius OS apps.

## App identity

- App ID: `org.siriusos.Alcor`
- Desktop name: **Alcor**
- Generic name: **Audio Converter**
- Repository: `sirius-os-audio-converter`
- Binary: `alcor`

## Status

Initial implementation in progress.
