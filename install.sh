#!/bin/bash
# Installs the built apps for this user: binaries in ~/.local/bin, launcher entries with absolute
# paths (Lumen's session PATH has no ~/.local/bin) and icons. Build first: cargo build --release
set -e
here="$(cd "$(dirname "$0")" && pwd)"
bin="$HOME/.local/bin"; apps="$HOME/.local/share/applications"
icons="$HOME/.local/share/icons/hicolor/scalable/apps"
mkdir -p "$bin" "$apps" "$icons"
for pair in files:Files settings:Settings photos:Photos; do
    name="lumen-${pair%%:*}"; id="dev.lumen.${pair##*:}"
    [ -x "$here/target/release/$name" ] || { echo "skipped $name (not built)"; continue; }
    # Copied next to the old binary, then renamed over it: a running copy keeps working.
    install -Dm755 "$here/target/release/$name" "$bin/.$name.new"
    mv -f "$bin/.$name.new" "$bin/$name"
    sed "s|@BIN@|$bin|" "$here/data/$id.desktop" > "$apps/$id.desktop"
    install -Dm644 "$here/data/icons/$id.svg" "$icons/$id.svg"
    echo "installed $name"
done
if [ -x "$here/target/release/photoshopper-engine" ]; then
    install -Dm755 "$here/target/release/photoshopper-engine" "$bin/.photoshopper-engine.new"
    mv -f "$bin/.photoshopper-engine.new" "$bin/photoshopper-engine"
    # The basic looks; what is there already stays.
    for kind in luts leaks borders; do
        mkdir -p "$HOME/.local/share/photoshopper3000/$kind"
        cp -n "$here/data/looks/$kind/"* "$HOME/.local/share/photoshopper3000/$kind/" 2>/dev/null || true
    done
    # Run as a service, it comes back by itself; else the next window starts the new one.
    systemctl --user try-restart photoshopper3000 2>/dev/null || true
    echo "installed photoshopper-engine"
fi
gtk-update-icon-cache -q -t "$HOME/.local/share/icons/hicolor" 2>/dev/null || true
update-desktop-database -q "$apps" 2>/dev/null || true
