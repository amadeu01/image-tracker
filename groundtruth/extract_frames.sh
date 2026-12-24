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
  [ "$#" -ge 4 ] || {
    echo "usage: $0 [<video> <out-dir> <id> <frame>...]" >&2
    exit 2
  }
  video="$1" OUT="$(mkdir -p "$2" && cd "$2" && pwd)"
  shift 2
  grab "$video" "$@"
  exit 0
fi

cd "$ROOT"
mkdir -p "$OUT"

grab "test_videos/WhatsApp Video 2026-07-05 at 14.03.30.mp4" v1 \
  422 580 737 895 948 1053 1211 1369 1527 1685 1843 1948 2001
grab "test_videos/WhatsApp Video 2026-07-05 at 14.11.05.mp4" v2 \
  301 481 661 841 1021 1201 1301 1381 1561 1741 1921 2051 2101
grab "test_videos/WhatsApp Video 2026-07-08 at 22.55.51.mp4" v3 \
  300 520 740 961 1181 1401 1621 1842 2062 2282 2502 2702 2903 3103
grab "test_videos/WhatsApp Video 2026-07-08 at 22.56.32.mp4" v4 \
  299 599 619 939 1259 1579 1899 2219 2539 2859 3179 3399 3599 3749
# v5-v8 were sampled before frames were numbered the tracker's way: see
# "Labelling v5-v8" in README.md before labelling them.
grab "test_videos/WhatsApp Video 2026-10-27 at 21.03.36.mp4" v5 \
  60 87 115 142 170 197 225 253 280 308 \
  335 363 390 418 445 473 501 528 556 583 \
  611 638 666 693 721 749 776 804 831 859 \
  886 914 941 969 997 1024 1052 1079 1107 1134
grab "test_videos/WhatsApp Video 2026-10-27 at 21.14.51.mp4" v6 \
  89 131 172 213 255 296 337 378 420 461 \
  502 544 585 626 667 709 750 791 833 874 \
  915 956 998 1039 1080 1122 1163 1204 1245 1287 \
  1328 1369 1411 1452 1493 1534 1576 1617 1658 1700
grab "test_videos/WhatsApp Video 2026-10-27 at 21.58.17.mp4" v7 \
  74 108 142 176 210 245 279 313 347 381 \
  415 449 484 518 552 586 620 654 688 722 \
  757 791 825 859 893 927 961 995 1030 1064 \
  1098 1132 1166 1200 1234 1269 1303 1337 1371 1405
grab "test_videos/WhatsApp Video 2026-10-27 at 21.58.30.mp4" v8 \
  64 94 124 154 183 213 243 273 302 332 \
  362 392 421 451 481 511 540 570 600 630 \
  659 689 719 749 778 808 838 868 897 927 \
  957 987 1016 1046 1076 1106 1135 1165 1195 1225

echo "extracted frames into $OUT"
