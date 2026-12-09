#!/bin/bash
# Installs the built apps for this user: binaries in ~/.local/bin, launcher entries with absolute
# paths (Lumen's session PATH has no ~/.local/bin) and icons. Build first: cargo build --release
set -e
here="$(cd "$(dirname "$0")" && pwd)"
bin="$HOME/.local/bin"; apps="$HOME/.local/share/applications"
icons="$HOME/.local/share/icons/hicolor/scalable/apps"
install -Dm755 "$here/target/release/lumen-files" "$bin/lumen-files"
mkdir -p "$apps" "$icons"
sed "s|@BIN@|$bin|" "$here/data/dev.lumen.Files.desktop" > "$apps/dev.lumen.Files.desktop"
install -Dm644 "$here/data/icons/dev.lumen.Files.svg" "$icons/dev.lumen.Files.svg"
gtk-update-icon-cache -q -t "$HOME/.local/share/icons/hicolor" 2>/dev/null || true
update-desktop-database -q "$apps" 2>/dev/null || true
echo "installed lumen-files"
