#!/usr/bin/env bash
# Lumen Photos in a headless Lumen against the scratch server, with scripted input + screenshots:
#   shot.sh OUTDIR --shot SECS:PATH --shot SECS:click:X,Y --shot SECS:key:COMBO …
# (lumen-comp --shot syntax: click/rclick/move/down/up X,Y, drag, wheel X,Y,AMOUNT, type:, key:).
# Screen 1920x1200; the window sits at about x 370–1550, y 175–935.
set -euo pipefail
O=${1:?usage: shot.sh OUTDIR --shot …}; shift
mkdir -p "$O/cfg" "$O/cache" "$O/state"
exec timeout 120 systemd-run --user --scope -q -p MemoryMax=3G env XDG_CONFIG_HOME="$O/cfg" XDG_CACHE_HOME="$O/cache" XDG_STATE_HOME="$O/state" \
  P3K_URL=${P3K_URL:-http://127.0.0.1:8790} \
  "$HOME/IdeaProjects/lumen/target/release/lumen-comp" --backend headless --shell \
  --spawn "$HOME/IdeaProjects/lumen-apps/target/release/lumen-photos" "$@"
