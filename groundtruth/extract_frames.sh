#!/usr/bin/env bash
# Regenerates groundtruth/frames/*.png — the sampled frames the labelling
# tool (label.html) and the accuracy grader reference by frame index.
#
# Frames are derived artifacts (gitignored); the hand labels in v*.csv are
# the source of truth and ARE committed. Run from the repo root after a
# fresh clone so the browser tool has images to show:
#     ./groundtruth/extract_frames.sh
#
# Frame indices are the TRACKER's: frame N is the picture on screen at time
# N / fps, not the Nth picture stored in the file. The ffmpeg options below
# mirror crates/tracker-app/src/timeline.rs; the test
# crates/tracker-app/tests/extract_frames.rs fails if the pictures differ.
#
# To extract from another video:
#     ./groundtruth/extract_frames.sh <video> <out-dir> <id> <frame>...
#
# Frame indices here MUST match the frame_index column in v*.csv.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT="$ROOT/groundtruth/frames"

probe() { # video, stream entry
  ffprobe -v error -select_streams v:0 -show_entries "stream=$2" \
    -of default=nw=1:nk=1 "file:$1" | sed -n 1p
}

# The rate frame indices are counted at (timeline::chosen_rate): the base
# rate, unless it is only the container clock (above 240 and more than twice
# the average).
frame_rate() { # video
  local base avg
  base="$(probe "$1" r_frame_rate)"
  avg="$(probe "$1" avg_frame_rate)"
  local bn="${base%/*}" bd="${base#*/}" an="${avg%/*}" ad="${avg#*/}"
  if [[ "$avg" =~ ^[1-9][0-9]*/[1-9][0-9]*$ ]] \
    && ((bn > 240 * bd && bn * ad > 2 * an * bd)); then
    echo "$avg"
  else
    echo "$base"
  fi
}

grab() { # video, id, frames...
  local video="$1" id="$2" rate f png; shift 2
  rate="$(frame_rate "$video")"
  for f in "$@"; do
    png="$OUT/${id}_$f.png"
    rm -f "$png"
    ffmpeg -v error -i "file:$video" -map 0:v:0 \
      -vf "fps=$rate:start_time=0,select=eq(n\\,$f)" \
      -frames:v 1 -pix_fmt rgb24 -y "file:$png"
    [ -f "$png" ] || { echo "error: $video has no frame $f" >&2; exit 1; }
  done
}

if [ "$#" -gt 0 ]; then
  video="$1" OUT="$(mkdir -p "$2" && cd "$2" && pwd)"
  shift 2
  grab "$video" "$@"
  exit 0
fi

cd "$ROOT"
mkdir -p "$OUT"

grab "test_videos/WhatsApp Video 2026-07-05 at 14.03.30.mp4" v1 \
  400 550 700 850 900 1000 1150 1300 1450 1600 1750 1850 1900
grab "test_videos/WhatsApp Video 2026-07-05 at 14.11.05.mp4" v2 \
  300 480 660 840 1020 1200 1300 1380 1560 1740 1920 2050 2100
grab "test_videos/WhatsApp Video 2026-07-08 at 22.55.51.mp4" v3 \
  300 520 740 960 1180 1400 1620 1840 2060 2280 2500 2700 2900 3100
grab "test_videos/WhatsApp Video 2026-07-08 at 22.56.32.mp4" v4 \
  300 620 940 1260 1580 1900 2220 2540 2860 3180 3400 3600 3750

echo "extracted frames into $OUT"
