#!/bin/bash
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
CACHE=${1:-${ALCOR_TOOLS_CACHE:-$ROOT/target/alcor-tools}}
FFMPEG_ASSET=ffmpeg-n9.1-latest-linux64-lgpl-9.1.tar.xz
FFMPEG_BASE=https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/latest
YTDLP_VERSION=2026.12.12
YTDLP_BASE=https://github.com/yt-dlp/yt-dlp/releases/download/$YTDLP_VERSION

mkdir -p "$CACHE"
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

download() {
  curl -fsSL --retry 3 --retry-delay 2 -o "$2" "$1"
}

if [ ! -x "$CACHE/ffmpeg" ] || [ ! -x "$CACHE/ffprobe" ]; then
  echo "Fetching static FFmpeg ($FFMPEG_ASSET)…"
  download "$FFMPEG_BASE/$FFMPEG_ASSET" "$WORK/$FFMPEG_ASSET"
  download "$FFMPEG_BASE/checksums.sha256" "$WORK/ffmpeg-checksums.sha256"
  expected=$(awk -v name="$FFMPEG_ASSET" '$2 == name {print $1; exit}' "$WORK/ffmpeg-checksums.sha256")
  if [ -z "$expected" ]; then
    echo "FFmpeg checksum not found for $FFMPEG_ASSET" >&2
    exit 1
  fi
  echo "$expected  $WORK/$FFMPEG_ASSET" | sha256sum -c -
  mkdir -p "$WORK/ffmpeg"
  tar -xJf "$WORK/$FFMPEG_ASSET" -C "$WORK/ffmpeg" --strip-components=1
  install -m755 "$WORK/ffmpeg/bin/ffmpeg" "$CACHE/ffmpeg"
  install -m755 "$WORK/ffmpeg/bin/ffprobe" "$CACHE/ffprobe"
  if [ -f "$WORK/ffmpeg/LICENSE.txt" ]; then
    install -m644 "$WORK/ffmpeg/LICENSE.txt" "$CACHE/LICENSE.ffmpeg.txt"
  fi
fi

if [ ! -x "$CACHE/yt-dlp" ]; then
  echo "Fetching standalone yt-dlp ($YTDLP_VERSION)…"
  download "$YTDLP_BASE/yt-dlp_linux" "$WORK/yt-dlp_linux"
  download "$YTDLP_BASE/SHA2-256SUMS" "$WORK/yt-dlp-SHA2-256SUMS"
  expected=$(awk '$2 == "yt-dlp_linux" {print $1; exit}' "$WORK/yt-dlp-SHA2-256SUMS")
  if [ -z "$expected" ]; then
    echo "yt-dlp checksum not found" >&2
    exit 1
  fi
  echo "$expected  $WORK/yt-dlp_linux" | sha256sum -c -
  install -m755 "$WORK/yt-dlp_linux" "$CACHE/yt-dlp"
fi

echo "Bundled tool cache ready: $CACHE"
