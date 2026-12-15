#!/usr/bin/env bash
# A throwaway Photoshopper server for tests: its own Pictures (copies), DB, cache and luts, on
# port 8790, run from DIR so it never loads server/.env (R2 credentials). Never the real library.
#   scratch-p3k.sh DIR [ORIGINAL...]   (default originals: 4 a7 III ARWs + a JPEG)
set -euo pipefail
DIR=${1:?usage: scratch-p3k.sh DIR [files…]}; shift || true
SERVER=${P3K_SERVER:-$HOME/IdeaProjects/photo-edit/server}
mkdir -p "$DIR/Pictures/Shoot" "$DIR/cache" "$DIR/xdg"
if [ $# -eq 0 ]; then
  set -- "$HOME"/Pictures/originals/gaff26/4/DSC0058{5,7,9}.ARW "$HOME"/Pictures/originals/gaff26/4/DSC00590.ARW \
         "$HOME/Pictures/portal_citymap_y271_preview.jpg"
fi
for f in "$@"; do
  case "$f" in *.ARW|*.arw) dst="$DIR/Pictures/Shoot/$(basename "$f")" ;; *) dst="$DIR/Pictures/$(basename "$f")" ;; esac
  [ -e "$dst" ] || cp --reflink=auto "$f" "$dst"
done
[ -d "$DIR/luts" ] || cp -r --reflink=auto "$SERVER/luts" "$DIR/luts"
systemctl --user stop p3k-scratch.service 2>/dev/null || true
systemctl --user reset-failed p3k-scratch.service 2>/dev/null || true
systemd-run --user --unit p3k-scratch -p MemoryMax=3G -p WorkingDirectory="$DIR" \
  -E PHOTOEDIT_PHOTOS_ROOT="$DIR/Pictures" -E PHOTOEDIT_CACHE_DIR="$DIR/cache" -E PHOTOEDIT_DB_PATH="$DIR/p3k.db" \
  -E PHOTOEDIT_LUTS_DIR="$DIR/luts" -E PHOTOEDIT_LEAKS_DIR="$SERVER/leaks" -E PHOTOEDIT_BORDERS_DIR="$SERVER/borders" \
  -E PHOTOEDIT_PREVIEW_LONG_EDGE=2048 -E XDG_DATA_HOME="$DIR/xdg" -E PHOTOEDIT_PRERENDER=off \
  "$SERVER/.venv/bin/uvicorn" --app-dir "$SERVER" app.main:app --host 127.0.0.1 --port 8790 --log-level warning
for _ in $(seq 60); do curl -sf localhost:8790/api/health >/dev/null && break; sleep 1; done
curl -s localhost:8790/api/health; echo
