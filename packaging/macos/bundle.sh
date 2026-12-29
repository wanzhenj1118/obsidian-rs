#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/../.." && pwd)"
INSTALL_DIR="${1:-/Applications}"
APP_NAME="Obsidian-RS.app"
APP_BUNDLE="$INSTALL_DIR/$APP_NAME"
TMP_ICON_DIR="/tmp/agy-scratch/obsidian-rs-icon"

echo "==> Building release binary..."
cd "$ROOT_DIR"
cargo build --release

echo "==> Generating macOS AppIcon.icns..."
rm -rf "$TMP_ICON_DIR"
mkdir -p "$TMP_ICON_DIR/AppIcon.iconset"
BASE_PNG="$TMP_ICON_DIR/icon_1024.png"

if command -v rsvg-convert >/dev/null 2>&1; then
    rsvg-convert -w 1024 -h 1024 "$SCRIPT_DIR/AppIcon.svg" -o "$BASE_PNG"
else
    echo "Error: rsvg-convert is required to regenerate AppIcon.icns from AppIcon.svg (brew install librsvg)." >&2
    if [[ -f "$SCRIPT_DIR/AppIcon.icns" ]]; then
        echo "Using existing $SCRIPT_DIR/AppIcon.icns"
        BASE_PNG=""
    else
        exit 1
    fi
fi

if [[ -n "$BASE_PNG" ]]; then
    for size in 16 32 128 256 512; do
        sips -z "$size" "$size" "$BASE_PNG" --out "$TMP_ICON_DIR/AppIcon.iconset/icon_${size}x${size}.png" >/dev/null
        double=$((size * 2))
        sips -z "$double" "$double" "$BASE_PNG" --out "$TMP_ICON_DIR/AppIcon.iconset/icon_${size}x${size}@2x.png" >/dev/null
    done
    iconutil -c icns "$TMP_ICON_DIR/AppIcon.iconset" -o "$SCRIPT_DIR/AppIcon.icns"
fi

echo "==> Assembling $APP_BUNDLE..."
rm -rf "$APP_BUNDLE"
mkdir -p "$APP_BUNDLE/Contents/MacOS" "$APP_BUNDLE/Contents/Resources"
cp "$ROOT_DIR/target/release/obsidian-rs" "$APP_BUNDLE/Contents/MacOS/obsidian-rs"
chmod +x "$APP_BUNDLE/Contents/MacOS/obsidian-rs"
cp "$SCRIPT_DIR/Info.plist" "$APP_BUNDLE/Contents/Info.plist"
plutil -lint "$APP_BUNDLE/Contents/Info.plist"
cp "$SCRIPT_DIR/AppIcon.icns" "$APP_BUNDLE/Contents/Resources/AppIcon.icns"

echo "==> Ad-hoc signing $APP_BUNDLE..."
codesign --force --deep --sign - "$APP_BUNDLE"
codesign --verify --deep --strict "$APP_BUNDLE"

LSREGISTER="/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
if [[ -x "$LSREGISTER" ]]; then
    echo "==> Registering $APP_BUNDLE with LaunchServices..."
    "$LSREGISTER" -f "$APP_BUNDLE"
fi

echo "==> Done:"
du -sh "$APP_BUNDLE"
ls -la "$APP_BUNDLE/Contents/MacOS" "$APP_BUNDLE/Contents/Resources"
