#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."

APP_NAME="ShotCraft"
APP_VERSION="$(grep -m1 '^version' Cargo.toml | sed -E 's/.*"([^"]+)".*/\1/')"
DIST_DIR="$(pwd)/dist"
APP_DIR="${DIST_DIR}/${APP_NAME}.app"
DMG_PATH="${DIST_DIR}/${APP_NAME}-v${APP_VERSION}.dmg"
ICONSET_DIR="${DIST_DIR}/AppIcon.iconset"
STAGE_DIR="${DIST_DIR}/dmg_stage"

export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-12.0}"

echo "==> Building release binary (v${APP_VERSION}, macOS ${MACOSX_DEPLOYMENT_TARGET}+)..."
cargo build --release

rm -rf "${APP_DIR}" "${ICONSET_DIR}" "${STAGE_DIR}" "${DMG_PATH}"
mkdir -p "${APP_DIR}/Contents/MacOS" "${APP_DIR}/Contents/Resources" "${ICONSET_DIR}" "${STAGE_DIR}"

cp "target/release/shotcraft" "${APP_DIR}/Contents/MacOS/${APP_NAME}"
chmod +x "${APP_DIR}/Contents/MacOS/${APP_NAME}"

echo "==> Generating AppIcon.icns from assets/app_icon.png..."
for sz in 16 32 128 256 512; do
  sips -z $sz $sz assets/app_icon.png --out "${ICONSET_DIR}/icon_${sz}x${sz}.png" >/dev/null
  sz2=$((sz * 2))
  sips -z $sz2 $sz2 assets/app_icon.png --out "${ICONSET_DIR}/icon_${sz}x${sz}@2x.png" >/dev/null
done
if command -v pngquant >/dev/null 2>&1; then
  pngquant --force --ext .png --quality=65-95 --skip-if-larger "${ICONSET_DIR}"/*.png >/dev/null 2>&1 || true
elif command -v python3 >/dev/null 2>&1 && python3 -c "import PIL" >/dev/null 2>&1; then
  python3 - "${ICONSET_DIR}"/*.png <<'PY'
import sys
from PIL import Image
for path in sys.argv[1:]:
    im = Image.open(path).convert("RGBA")
    q = im.quantize(colors=256, method=Image.Quantize.FASTOCTREE, dither=Image.Dither.NONE)
    q.save(path, format="PNG", optimize=True)
PY
fi
if command -v oxipng >/dev/null 2>&1; then
  oxipng -o 4 -s "${ICONSET_DIR}"/*.png >/dev/null 2>&1 || true
fi
iconutil -c icns "${ICONSET_DIR}" -o "${APP_DIR}/Contents/Resources/AppIcon.icns"
rm -rf "${ICONSET_DIR}"

cat > "${APP_DIR}/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>ShotCraft</string>
    <key>CFBundleDisplayName</key>
    <string>ShotCraft</string>
    <key>CFBundleIdentifier</key>
    <string>com.shotcraft.app</string>
    <key>CFBundleVersion</key>
    <string>${APP_VERSION}</string>
    <key>CFBundleShortVersionString</key>
    <string>${APP_VERSION}</string>
    <key>CFBundleExecutable</key>
    <string>ShotCraft</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>LSMinimumSystemVersion</key>
    <string>${MACOSX_DEPLOYMENT_TARGET}</string>
    <key>LSUIElement</key>
    <true/>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSScreenCaptureUsageDescription</key>
    <string>ShotCraft needs Screen Recording permission to capture screenshots.</string>
</dict>
</plist>
PLIST

echo "==> Signing ShotCraft.app (ad-hoc)..."
xattr -cr "${APP_DIR}" 2>/dev/null || true
codesign --force --sign - "${APP_DIR}"

"${APP_DIR}/Contents/MacOS/ShotCraft" --version
"${APP_DIR}/Contents/MacOS/ShotCraft" --smoke-test

echo "==> Creating ${DMG_PATH}..."
cp -R "${APP_DIR}" "${STAGE_DIR}/"
ln -s /Applications "${STAGE_DIR}/Applications"
hdiutil create -volname "${APP_NAME}" -srcfolder "${STAGE_DIR}" -ov -format ULMO "${DMG_PATH}" >/dev/null
rm -rf "${STAGE_DIR}"

ls -lh "${DMG_PATH}"
echo "==> Done! ${DMG_PATH}"
