#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(cd "$SCRIPT_DIR/../.." && pwd)"
INSTALL_DIR="${1:-/Applications}"
APP_NAME="Obsidian-RS.app"
APP_BUNDLE="$INSTALL_DIR/$APP_NAME"
QL_DIR="$SCRIPT_DIR/quicklook"
APPEX_NAME="ObsidianRSQuickLook.appex"
APPEX_BUNDLE="$APP_BUNDLE/Contents/PlugIns/$APPEX_NAME"
TMP_ICON_DIR="/tmp/agy-scratch/obsidian-rs-icon"
TMP_QL_DIR="/tmp/agy-scratch/obsidian-rs-ql"

echo "==> Building release binary..."
cd "$ROOT_DIR"
cargo build --release

echo "==> Building headless Quick Look static library..."
cargo rustc --release --no-default-features --lib --crate-type staticlib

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

echo "==> Building Quick Look Preview Extension ($APPEX_NAME)..."
rm -rf "$TMP_QL_DIR"
mkdir -p "$TMP_QL_DIR"
ARCH="$(uname -m)"
SWIFT_TARGET="${ARCH}-apple-macos13.0"
swiftc \
    -O \
    -parse-as-library \
    -target "$SWIFT_TARGET" \
    -application-extension \
    -import-objc-header "$QL_DIR/obsidian_rs_ql.h" \
    "$QL_DIR/PreviewProvider.swift" \
    "$ROOT_DIR/target/release/libobsidian_rs.a" \
    -framework Foundation \
    -framework QuickLookUI \
    -framework QuickLook \
    -framework UniformTypeIdentifiers \
    -framework CoreFoundation \
    -framework CoreGraphics \
    -framework CoreText \
    -framework ImageIO \
    -framework PDFKit \
    -liconv \
    -Xlinker -e -Xlinker _NSExtensionMain \
    -o "$TMP_QL_DIR/ObsidianRSQuickLook"

echo "==> Assembling $APP_BUNDLE..."
rm -rf "$APP_BUNDLE"
mkdir -p "$APP_BUNDLE/Contents/MacOS" "$APP_BUNDLE/Contents/Resources" "$APPEX_BUNDLE/Contents/MacOS"
cp "$ROOT_DIR/target/release/obsidian-rs" "$APP_BUNDLE/Contents/MacOS/obsidian-rs"
chmod +x "$APP_BUNDLE/Contents/MacOS/obsidian-rs"
cp "$SCRIPT_DIR/Info.plist" "$APP_BUNDLE/Contents/Info.plist"
plutil -lint "$APP_BUNDLE/Contents/Info.plist"
cp "$SCRIPT_DIR/AppIcon.icns" "$APP_BUNDLE/Contents/Resources/AppIcon.icns"

cp "$TMP_QL_DIR/ObsidianRSQuickLook" "$APPEX_BUNDLE/Contents/MacOS/ObsidianRSQuickLook"
chmod +x "$APPEX_BUNDLE/Contents/MacOS/ObsidianRSQuickLook"
cp "$QL_DIR/Info.plist" "$APPEX_BUNDLE/Contents/Info.plist"
plutil -lint "$APPEX_BUNDLE/Contents/Info.plist"

echo "==> Ad-hoc signing Quick Look extension and host app..."
codesign --force --sign - --entitlements "$QL_DIR/ObsidianRSQuickLook.entitlements" "$APPEX_BUNDLE"
codesign --verify --strict "$APPEX_BUNDLE"
codesign --force --sign - "$APP_BUNDLE"
codesign --verify --deep --strict "$APP_BUNDLE"

LSREGISTER="/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
if [[ -x "$LSREGISTER" ]]; then
    echo "==> Registering $APP_BUNDLE with LaunchServices..."
    "$LSREGISTER" -f "$APP_BUNDLE"
fi

if command -v pluginkit >/dev/null 2>&1; then
    echo "==> Registering Quick Look extension with pluginkit..."
    pluginkit -a "$APPEX_BUNDLE" || true
    pluginkit -e use -i dev.obsidian-rs.app.quicklook || true
fi

if command -v qlmanage >/dev/null 2>&1; then
    echo "==> Resetting Quick Look cache..."
    qlmanage -r >/dev/null 2>&1 || true
    qlmanage -r cache >/dev/null 2>&1 || true
fi

echo "==> Done:"
du -sh "$APP_BUNDLE" "$APPEX_BUNDLE"
ls -la "$APP_BUNDLE/Contents/MacOS" "$APP_BUNDLE/Contents/Resources" "$APPEX_BUNDLE/Contents/MacOS"
