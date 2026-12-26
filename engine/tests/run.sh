#!/bin/sh
# Builds the engine and runs its checks side by side. usage: run.sh WORK_DIR RAW RAW RAW RAW
set -e
cd "$(dirname "$0")/../.."
W=$1/$(date +%s); shift; mkdir -p "$W"
nice cargo build --release -p photoshopper-engine 2>&1 | grep -E "^(error|warning)" -A12 | head -80 || true
B=$PWD/target/release/photoshopper-engine
python3 engine/tests/flows.py "$B" "$W/flows" "$@" > "$W/flows.txt" 2>&1 & a=$!
python3 engine/tests/net.py "$B" "$W/net" "$@" > "$W/net.txt" 2>&1 & b=$!
r=0; wait $a || r=1; wait $b || r=1
# On its own: it takes every core.
python3 engine/tests/denoise.py "$B" "$W/denoise" "$@" > "$W/denoise.txt" 2>&1 || r=1
tail -n 40 "$W"/*.txt
[ $r = 0 ] || tail -n 12 "$W"/*/log
exit $r
