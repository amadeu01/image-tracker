#!/usr/bin/env bash
# Install Image Tracker's .desktop launcher entry and icon on Linux
# (Wayland/X11, GNOME/KDE/etc.) for proper taskbar identity and "Open With".
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
ICON_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/128x128/apps"

mkdir -p "$APP_DIR" "$ICON_DIR"
cp "$ROOT/assets/image-tracker.desktop" "$APP_DIR/image-tracker.desktop"
cp "$ROOT/assets/icons/image-tracker.png" "$ICON_DIR/image-tracker.png"

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$APP_DIR" 2>/dev/null || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache "${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor" 2>/dev/null || true
fi

echo "Installed desktop entry -> $APP_DIR/image-tracker.desktop"
echo "Installed icon          -> $ICON_DIR/image-tracker.png"
if ! command -v tracker-app >/dev/null 2>&1; then
    echo "Note: 'tracker-app' is not yet on PATH. Run 'cargo install --path crates/tracker-app' first."
fi
