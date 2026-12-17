# Third-party notices for bundled tools

Alcor itself is licensed under the MIT License. The AppImage additionally
bundles the following programs, which are separate works and retain their own
licenses:

## FFmpeg and FFprobe

- Version: FFmpeg n9.1 development build (n9.1-53-gc00b149001)
- Build: static Linux x86_64 LGPL build from
  [FFmpeg-Builds](https://github.com/FFmpeg-Builds/FFmpeg-Builds)
- Source: <https://github.com/FFmpeg/FFmpeg>
- License: GNU Lesser General Public License version 3. See
  `FFmpeg-LGPLv3.txt` in this directory.

The host `ffmpeg` and `ffprobe` are preferred when present and capable. The
bundled copies are the fallback.

## yt-dlp

- Version: 2026.12.12
- Source: <https://github.com/yt-dlp/yt-dlp>
- License: The Unlicense, with dependency licenses as documented by the
  upstream project. See `yt-dlp-Unlicense.txt` in this directory.

The host `yt-dlp` is preferred when present. The bundled copy is the fallback.
URL import is only used for content the user is permitted to download.
