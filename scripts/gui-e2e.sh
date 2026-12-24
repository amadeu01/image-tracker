#!/usr/bin/env bash
# End-to-end checks of the real window, run by hand (not in CI: needs a
# display). Each script in crates/tracker-app/examples/gui_driver/scripts runs
# in its own window, all at once, on its own copy of a clip, with its own HOME,
# so that no export or setting touches yours.
#
# Usage: scripts/gui-e2e.sh [output-dir]    (default: target/gui-e2e)
# Screenshots and logs end up in <output-dir>/<script>/.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
OUT="${1:-$ROOT/target/gui-e2e}"
SOURCE="test_videos/WhatsApp Video 2026-07-08 at 22.56.32.mp4"
SCRIPTS=crates/tracker-app/examples/gui_driver/scripts

cargo build --release -p tracker-app --example gui_driver
DRIVER="${CARGO_TARGET_DIR:-$ROOT/target}/release/examples/gui_driver"

mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd)"
# The first 20 s hold the seed (frame 300) and three reps. A stream copy from
# the start keeps the frame numbers.
ffmpeg -v error -y -t 20 -i "$SOURCE" -c copy -an "$OUT/clip.mp4"

pids=()
names=()
for script in "$SCRIPTS"/*.txt; do
    name="$(basename "$script" .txt)"
    dir="$OUT/$name"
    rm -rf "${dir:?}"
    mkdir -p "$dir/home" "$dir/video" "$dir/shots"
    cp "$OUT/clip.mp4" "$dir/video/clip.mp4"
    HOME="$dir/home" "$DRIVER" "$dir/video/clip.mp4" "$script" "$dir/shots" \
        >"$dir/log.txt" 2>&1 &
    pids+=("$!")
    names+=("$name")
done

failed=0
fail() {
    echo "FAIL $1: $2"
    failed=1
    ok=0
}
for i in "${!pids[@]}"; do
    name="${names[$i]}"
    dir="$OUT/$name"
    ok=1
    status=0
    wait "${pids[$i]}" || status=$?
    [ "$status" -eq 0 ] || fail "$name" "exit $status; see $dir/log.txt"
    [ -z "$(find "$dir/video" -name '*.partial*')" ] ||
        fail "$name" "unfinished file left in $dir/video"
    if [ "$name" = close-export ] && [ -e "$dir/video/clip.overlay.mp4" ]; then
        fail "$name" "the overlay finished before the window closed: nothing was checked"
    fi
    if [ "$ok" -eq 1 ]; then echo "ok   $name"; fi
done
if pgrep -f "$OUT/" >/dev/null; then
    fail all "a process still works on $OUT"
fi
echo "screenshots and logs: $OUT"
exit "$failed"
