#!/usr/bin/env bash
# Tests the accuracy gate of scripts/smoke-report.sh without tracking anything.
#
# smoke-report.sh runs inside a throwaway copy of the repo, with a stub `cargo`
# and a stub `track` that writes a points CSV built from the ground truth.
# `grade` and the CLI checks go to the real release binary, which this script
# builds first.
#
#     ./scripts/test-smoke-gate.sh
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

cargo build --release -p tracker-app
REAL_BIN="${CARGO_TARGET_DIR:-$REPO_ROOT/target}/release/tracker-app"

# An explicit template: macOS `mktemp -d` alone ignores TMPDIR.
WORK="$(mktemp -d "${TMPDIR:-/tmp}/smoke-gate.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

FAKE="$WORK/repo"
mkdir -p "$FAKE/scripts" "$FAKE/groundtruth" "$FAKE/target/release" \
  "$WORK/bin" "$WORK/home" "$WORK/state" "$WORK/tmp"
cp scripts/smoke-report.sh "$FAKE/scripts/"
cp groundtruth/v3.csv groundtruth/v4.csv "$FAKE/groundtruth/"

cat > "$WORK/bin/cargo" <<'STUB'
#!/usr/bin/env bash
if [ "${1:-}" = "metadata" ]; then echo '{"version":"0.0.0"}'; fi
STUB

# STUB_POINTS: all | one | none (header only) | broken (no frame_index column).
# STUB_AUTO_LIFT / STUB_AUTO_REPS: what a `track` run without a seed answers.
# STUB_OFFSET: how far off, in px, the drifted positions are (default 100).
# STUB_CHATTY: the usage error is followed by far more than a pipe holds.
# `grade` runs with a plate and a tolerance that are not the usual ones unless
# the script names them, as if the program's defaults had changed.
# STUB_DRIFT: with `all`, how many of the video's visible labels to report
# 100 px off, far past 0.10 plate diameters (13.4 px).
cat > "$FAKE/target/release/tracker-app" <<'STUB'
#!/usr/bin/env bash
set -euo pipefail
# Only a complete `track` run (one with --out) is stubbed.
out=""
prev=""
for a in "$@"; do
  if [ "$prev" = "--out" ]; then out="$a"; fi
  prev="$a"
done
if [ "${1:-}" = "grade" ]; then
  case " $* " in *" --plate-px "*) ;; *) set -- "$@" --plate-px 268 ;; esac
  case " $* " in *" --tolerance-dia "*) ;; *) set -- "$@" --tolerance-dia 1 ;; esac
fi
if [ "${1:-}" = "track" ] && [ -z "$out" ] && [ -n "${STUB_CHATTY:-}" ]; then
  status=0
  "$REAL_BIN" "$@" || status=$?
  awk 'BEGIN { for (i = 0; i < 40000; i++) print "more output" }'
  exit "$status"
fi
if [ "${1:-}" != "track" ] || [ -z "$out" ]; then exec "$REAL_BIN" "$@"; fi

# A run without a seed: the automatic mode.
case " $* " in
  *" --seed "*) ;;
  *)
    printf '{\n  "lift": "%s",\n  "seed_frame": 1\n}\n' "$STUB_AUTO_LIFT" > "$out/clip.run.json"
    {
      echo "rep_index,start_t"
      for ((i = 0; i < STUB_AUTO_REPS; i++)); do echo "$i,0"; done
    } > "$out/clip.reps.csv"
    exit 0
    ;;
esac

case "$2" in
  *22.55.51*) truth="$FAKE_ROOT/groundtruth/v3.csv" drift="$STUB_DRIFT_V3" ;;
  *) truth="$FAKE_ROOT/groundtruth/v4.csv" drift="$STUB_DRIFT_V4" ;;
esac
header="frame_index,x_px,y_px,gap_flag"
if [ "$STUB_POINTS" = "broken" ]; then header="x_px,y_px"; fi
{
  echo "$header"
  case "$STUB_POINTS" in
    all)
      awk -F, -v drift="$drift" -v off="${STUB_OFFSET:-100}" 'NR > 1 && $3 != "" {
        x = $3
        if ($5 == "visible" && moved < drift) { x += off; moved++ }
        print $2 "," x "," $4 ",false"
      }' "$truth"
      ;;
    one) awk -F, 'NR > 1 && $5 == "visible" { print $2 "," $3 "," $4 ",false"; exit }' "$truth" ;;
  esac
} > "$out/clip.csv"
for ext in json reps.csv reps.json overlay.mp4; do : > "$out/clip.$ext"; done
STUB
chmod +x "$WORK/bin/cargo" "$FAKE/target/release/tracker-app"

FAILURES=0
fail() {
  echo "  FAIL: $1"
  FAILURES=$((FAILURES + 1))
}

# expect <stub-points> <v3-drift> <v4-drift> <exit-code> \
#   <v3 PASS|FAIL> <v3-detail> <v4 PASS|FAIL> <v4-detail>
expect() {
  local points="$1" drift3="$2" drift4="$3" want_exit="$4"
  echo "== points: $points, drifted: v3 $drift3, v4 $drift4 =="
  shift 4
  rm -rf "$FAKE/docs"
  local status=0
  env -u CARGO_TARGET_DIR PATH="$WORK/bin:$PATH" HOME="$WORK/home" XDG_STATE_HOME="$WORK/state" \
    TMPDIR="$WORK/tmp" SMOKE_TESTER="smoke gate test" \
    REAL_BIN="$REAL_BIN" FAKE_ROOT="$FAKE" STUB_POINTS="$points" \
    STUB_DRIFT_V3="$drift3" STUB_DRIFT_V4="$drift4" \
    STUB_AUTO_LIFT="${AUTO_LIFT:-squat}" STUB_AUTO_REPS="${AUTO_REPS:-8}" \
    STUB_OFFSET="${STUB_OFFSET:-100}" STUB_CHATTY="${STUB_CHATTY:-}" \
    bash "$FAKE/scripts/smoke-report.sh" > "$WORK/out.txt" 2>&1 || status=$?
  if [ "$status" -ne "$want_exit" ]; then
    fail "exit $status, expected $want_exit"
    sed 's/^/    | /' "$WORK/out.txt"
  fi

  local report
  report="$(find "$FAKE/docs/smoke" -name '*.md' 2>/dev/null | sed -n 1p)"
  if [ -z "$report" ]; then
    fail "no report written"
    return
  fi
  local check row
  for check in 2 3; do
    row="$(grep "^| $check |" "$report" || true)"
    case "$row" in
      *"| $1 |"*"$2"*) echo "  ok: check $check $1, $2" ;;
      *) fail "check $check: expected $1 with \"$2\", got: $row" ;;
    esac
    shift 2
  done
}

visible() {
  awk -F, 'NR > 1 && $5 == "visible"' "$1" | wc -l | tr -d ' '
}
N3="$(visible groundtruth/v3.csv)"
N4="$(visible groundtruth/v4.csv)"

expect all 0 0 0 PASS "($N3/$N3 labels" PASS "($N4/$N4 labels"
# A run cut short must not pass on the few labels it did cover.
expect one 0 0 1 FAIL "(1/$N3 labels, $((N3 - 1)) not covered" \
  FAIL "(1/$N4 labels, $((N4 - 1)) not covered"
expect none 0 0 1 FAIL "no label scored ($N3 not covered)" FAIL "no label scored ($N4 not covered)"
expect broken 0 0 1 FAIL "grade failed: error:" FAIL "grade failed: error:"

# Every label covered but every position off the bar.
expect all "$N3" "$N4" 1 FAIL "(0/$N3 labels, 0 not covered" FAIL "(0/$N4 labels, 0 not covered"

# The thresholds, from both sides: v3 needs 80% (11 of 13 labels), v4 needs 90%
# (9 of 10, exactly on the threshold). Spelled out so that moving a threshold
# fails here; a change to the labels moves these numbers too.
expect all 2 1 0 PASS "(11/13 labels" PASS "(9/10 labels"
expect all 3 1 1 FAIL "(10/13 labels" PASS "(9/10 labels"
expect all 2 2 1 PASS "(11/13 labels" FAIL "(8/10 labels"

# 20 px is off the bar on a 134 px plate, whatever the program's default is.
STUB_OFFSET=20 expect all "$N3" "$N4" 1 \
  FAIL "(0/$N3 labels, 0 not covered" FAIL "(0/$N4 labels, 0 not covered"

# Much output after the usage line must not fail the check of it.
echo "== points: all, much output after the usage line =="
STUB_CHATTY=1 expect all 0 0 0 PASS "labels" PASS "labels"

# The automatic mode on v3: a squat of 8 reps, and nothing else passes.
# expect_auto <lift> <reps> <exit-code> PASS|FAIL
expect_auto() {
  echo "== without a seed: $1, $2 reps =="
  local status=0 row
  AUTO_LIFT="$1" AUTO_REPS="$2" expect all 0 0 "$3" PASS "labels" PASS "labels" >/dev/null || status=$?
  row="$(grep "^| 6 |" "$FAKE"/docs/smoke/*.md || true)"
  case "$row" in
    *"| $4 |"*"$1, $2 reps"*) echo "  ok: check 6 $4" ;;
    *) fail "check 6: expected $4 with \"$1, $2 reps\", got: $row" ;;
  esac
}
expect_auto squat 8 0 PASS
expect_auto squat 7 1 FAIL
expect_auto deadlift 8 1 FAIL

if [ "$FAILURES" -ne 0 ]; then
  echo "== smoke gate test FAILED: $FAILURES assertion(s) =="
  exit 1
fi
echo "== smoke gate test OK =="
