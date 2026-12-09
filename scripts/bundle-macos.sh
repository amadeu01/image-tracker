#!/usr/bin/env bash
# Package tracker-app as a native macOS application bundle (Image Tracker.app)
# with Retina HiDPI support, Dock icon (.icns), Homebrew PATH discovery for
# ffmpeg/ffprobe when launched from Finder/Spotlight, and video document types.
#
# Note: Finder "Open With" delivers macOS AppleEvents rather than argv;
# launching via `open "Image Tracker.app" --args <video>` or dragging a video
# onto the open window opens it immediately.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

VERSION="$(awk -F '"' '/^version =/{print $2; exit}' crates/tracker-app/Cargo.toml)"
APP_NAME="Image Tracker"
BUNDLE_DIR="target/release/${APP_NAME}.app"
CONTENTS="${BUNDLE_DIR}/Contents"
MACOS_DIR="${CONTENTS}/MacOS"
RES_DIR="${CONTENTS}/Resources"

echo "Building tracker-app ${VERSION} (--release)..."
cargo build --release -p tracker-app

rm -rf "$BUNDLE_DIR"
mkdir -p "$MACOS_DIR" "$RES_DIR"
cp target/release/tracker-app "${MACOS_DIR}/tracker-app-bin"

# Wrapper ensures Finder/Spotlight launches inherit Homebrew/MacPorts PATH so
# ffmpeg and ffprobe are found without launching from a terminal.
cat > "${MACOS_DIR}/tracker-app" <<'WRAPPER'
#!/usr/bin/env bash
export PATH="/opt/homebrew/bin:/usr/local/bin:/opt/local/bin:${PATH:-/usr/bin:/bin:/usr/sbin:/sbin}"
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
exec "${DIR}/tracker-app-bin" "$@"
WRAPPER
chmod +x "${MACOS_DIR}/tracker-app"

# Generate .icns from assets/icons/image-tracker.png using Apple's standard
# iconset sizes (16, 32, 128, 256, 512 and @2x variants).
if command -v sips >/dev/null 2>&1 && command -v iconutil >/dev/null 2>&1; then
    ICONSET="$(mktemp -d)/image-tracker.iconset"
    mkdir -p "$ICONSET"
    SRC_ICON="assets/icons/image-tracker.png"
    for sz in 16 32 128 256 512; do
        sips -z "$sz" "$sz" "$SRC_ICON" --out "${ICONSET}/icon_${sz}x${sz}.png" >/dev/null
        sz2=$((sz * 2))
        sips -z "$sz2" "$sz2" "$SRC_ICON" --out "${ICONSET}/icon_${sz}x${sz}@2x.png" >/dev/null
    done
    iconutil -c icns "$ICONSET" -o "${RES_DIR}/image-tracker.icns"
    rm -rf "$(dirname "$ICONSET")"
fi

cat > "${CONTENTS}/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>${APP_NAME}</string>
    <key>CFBundleDisplayName</key>
    <string>${APP_NAME}</string>
    <key>CFBundleIdentifier</key>
    <string>io.github.amadeu01.image-tracker</string>
    <key>CFBundleVersion</key>
    <string>${VERSION}</string>
    <key>CFBundleShortVersionString</key>
    <string>${VERSION}</string>
    <key>CFBundleExecutable</key>
    <string>tracker-app</string>
    <key>CFBundleIconFile</key>
    <string>image-tracker</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>CFBundleDocumentTypes</key>
    <array>
        <dict>
            <key>CFBundleTypeName</key>
            <string>Video</string>
            <key>CFBundleTypeRole</key>
            <string>Viewer</string>
            <key>CFBundleTypeExtensions</key>
            <array>
                <string>mp4</string>
                <string>mov</string>
                <string>mkv</string>
                <string>avi</string>
                <string>webm</string>
            </array>
            <key>LSItemContentTypes</key>
            <array>
                <string>public.mpeg-4</string>
                <string>com.apple.quicktime-movie</string>
                <string>public.movie</string>
            </array>
        </dict>
    </array>
</dict>
</plist>
PLIST

echo "Created ${BUNDLE_DIR}"
echo "Launch with: open \"${BUNDLE_DIR}\""
