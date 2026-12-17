#!/bin/bash
set -euo pipefail

APP=alcor
APP_ID=org.siriusos.Alcor
ROOT=$(cd "$(dirname "$0")/.." && pwd)
TARGET=${CARGO_TARGET_DIR:-$ROOT/target}
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)
TOOLS=${ALCOR_TOOLS_CACHE:-$TARGET/alcor-tools}

bash "$ROOT/packaging/fetch-bundled-tools.sh" "$TOOLS"

APPDIR=$(mktemp -d)
chmod 755 "$APPDIR"
trap 'rm -rf "$APPDIR"' EXIT

mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/lib/alcor" \
  "$APPDIR/usr/share/applications" \
  "$APPDIR/usr/share/icons/hicolor/scalable/apps" \
  "$APPDIR/usr/share/icons/hicolor/256x256/apps" \
  "$APPDIR/usr/share/metainfo" \
  "$APPDIR/usr/share/doc/alcor"

install -m755 "$TARGET/release/$APP" "$APPDIR/usr/bin/$APP"
install -m755 "$TOOLS/ffmpeg" "$APPDIR/usr/lib/alcor/ffmpeg"
install -m755 "$TOOLS/ffprobe" "$APPDIR/usr/lib/alcor/ffprobe"
install -m755 "$TOOLS/yt-dlp" "$APPDIR/usr/lib/alcor/yt-dlp"
install -m644 "$ROOT/packaging/$APP_ID.desktop" "$APPDIR/usr/share/applications/$APP_ID.desktop"
install -m644 "$ROOT/packaging/$APP_ID.svg" "$APPDIR/usr/share/icons/hicolor/scalable/apps/$APP_ID.svg"
install -m644 "$ROOT/packaging/$APP_ID.png" "$APPDIR/usr/share/icons/hicolor/256x256/apps/$APP_ID.png"
install -m644 "$ROOT/packaging/$APP_ID.metainfo.xml" "$APPDIR/usr/share/metainfo/$APP_ID.metainfo.xml"
install -m644 "$ROOT/packaging/THIRD_PARTY_NOTICES.md" "$APPDIR/usr/share/doc/alcor/THIRD_PARTY_NOTICES.md"
install -m644 "$ROOT/packaging/licenses/FFmpeg-LGPLv3.txt" "$APPDIR/usr/share/doc/alcor/FFmpeg-LGPLv3.txt"
install -m644 "$ROOT/packaging/licenses/yt-dlp-Unlicense.txt" "$APPDIR/usr/share/doc/alcor/yt-dlp-Unlicense.txt"
cp "$APPDIR/usr/share/applications/$APP_ID.desktop" "$APPDIR/$APP_ID.desktop"
cp "$APPDIR/usr/share/icons/hicolor/scalable/apps/$APP_ID.svg" "$APPDIR/$APP_ID.svg"
cp "$APPDIR/usr/share/icons/hicolor/256x256/apps/$APP_ID.png" "$APPDIR/$APP_ID.png"
cp "$APPDIR/usr/share/icons/hicolor/256x256/apps/$APP_ID.png" "$APPDIR/.DirIcon"

cat > "$APPDIR/AppRun" <<'RUN'
#!/bin/sh
HERE=$(dirname "$(readlink -f "$0")")
exec "$HERE/usr/bin/alcor" "$@"
RUN
chmod +x "$APPDIR/AppRun"
chmod -R a+rX "$APPDIR"

TOOL="${APPIMAGETOOL:-$TARGET/appimagetool-x86_64.AppImage}"
if [ ! -x "$TOOL" ]; then
  curl -fsSL --retry 3 -o "$TOOL" https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage
  chmod +x "$TOOL"
fi
TOOL=$(readlink -f "$TOOL")
mkdir -p "$ROOT/dist"
(
  cd "$ROOT/dist"
  ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$TOOL" -n \
    -u "gh-releases-zsync|jonathonp3|sirius-os-audio-converter|latest|Alcor-*.AppImage.zsync" \
    "$APPDIR" "Alcor-$VERSION.AppImage"
)
IMAGE="$ROOT/dist/Alcor-$VERSION.AppImage"
if command -v zsyncmake >/dev/null 2>&1; then
  zsyncmake -u "gh-releases-zsync|jonathonp3|sirius-os-audio-converter|latest|Alcor-*.AppImage.zsync" \
    -o "$IMAGE.zsync" "$IMAGE"
fi
