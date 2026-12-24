#!/usr/bin/env bash
# End-to-end checks of the real window, run by hand (not in CI: needs a
# display). Each script in crates/tracker-app/examples/gui_driver/scripts runs
# in its own window, all at once, on its own copy of a clip, with its own HOME,
# so that no export or setting touches yours.
#
# Usage: scripts/gui-e2e.sh [output-dir]    (default: target/gui-e2e)
# Screenshots and logs end up in <output-dir>/<script>/. The output folder is
# rewritten by every run, so it must be new, empty or from an earlier run.
# Needs ffmpeg.
set -euo pipefail

CALLER="$PWD"
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT="${1:-$ROOT/target/gui-e2e}"
case "$OUT" in
    /*) ;;
    *) OUT="$CALLER/$OUT" ;;
esac
cd "$ROOT"
command -v ffmpeg >/dev/null || {
    echo "ffmpeg is needed and not on the PATH" >&2
    exit 2
}
# Left in an output folder to say that its contents are ours to replace.
MARKER=.gui-e2e
if [ -e "$OUT" ] && [ ! -e "$OUT/$MARKER" ] &&
    { [ ! -d "$OUT" ] || [ -n "$(ls -A "$OUT")" ]; }; then
    echo "$OUT is not empty and was not made by this script; name a new folder" >&2
    exit 2
fi
SOURCE="test_videos/WhatsApp Video 2026-07-08 at 22.56.32.mp4"
SCRIPTS=crates/tracker-app/examples/gui_driver/scripts

cargo build --release -p tracker-app --example gui_driver
DRIVER="${CARGO_TARGET_DIR:-$ROOT/target}/release/examples/gui_driver"

# Linux looks here before HOME.
unset XDG_CONFIG_HOME XDG_DATA_HOME XDG_STATE_HOME XDG_CACHE_HOME

mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd)"
touch "$OUT/$MARKER"
# The first 20 s hold the seed (frame 300) and three reps. A stream copy from
# the start keeps the frame numbers.
ffmpeg -v error -y -t 20 -i "$SOURCE" -c copy -an "$OUT/clip.mp4"

pids=()
names=()
# Each run gets its own process group (`set -m`), so that stopping the group
# takes its ffmpegs with it, and only them.
stop_runs() {
    local pid
    for pid in ${pids[@]+"${pids[@]}"}; do
        if [ -n "$pid" ]; then kill -TERM -- "-$pid" 2>/dev/null || true; fi
    done
}
trap stop_runs EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
set -m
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
set +m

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
    pids[i]="" # ended: its number may be given to another process
    [ "$status" -eq 0 ] || fail "$name" "exit $status; see $dir/log.txt"
    [ -z "$(find "$dir/video" -name '*.partial*')" ] ||
        fail "$name" "unfinished file left in $dir/video"
    if [ "$name" = close-export ] && [ -e "$dir/video/clip.overlay.mp4" ]; then
        fail "$name" "the overlay finished before the window closed: nothing was checked"
    fi
    if [ "$ok" -eq 1 ]; then echo "ok   $name"; fi
done
# A fixed string, not a pattern: a path may hold characters a pattern reads.
# Not just "$OUT/", which this script's own argument may contain.
commands="$(ps -axww -o command=)"
for name in "${names[@]}"; do
    if grep -qF -- "$OUT/$name/video/" <<<"$commands"; then
        fail "$name" "a process still works on $OUT/$name/video"
    fi
done
echo "screenshots and logs: $OUT"
exit "$failed"
