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
if [ "${1:-}" != "track" ] || [ -z "$out" ]; then exec "$REAL_BIN" "$@"; fi

case "$2" in
  *22.55.51*) truth="$FAKE_ROOT/groundtruth/v3.csv" ;;
  *) truth="$FAKE_ROOT/groundtruth/v4.csv" ;;
esac
header="frame_index,x_px,y_px,gap_flag"
if [ "$STUB_POINTS" = "broken" ]; then header="x_px,y_px"; fi
{
  echo "$header"
  case "$STUB_POINTS" in
    all) awk -F, 'NR > 1 && $3 != "" { print $2 "," $3 "," $4 ",false" }' "$truth" ;;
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

# expect <stub-points> <exit-code> <PASS|FAIL> <v3-detail> <v4-detail>
expect() {
  local points="$1" want_exit="$2" result="$3"
  echo "== points: $points =="
  rm -rf "$FAKE/docs"
  local status=0
  env PATH="$WORK/bin:$PATH" HOME="$WORK/home" XDG_STATE_HOME="$WORK/state" \
    TMPDIR="$WORK/tmp" SMOKE_TESTER="smoke gate test" \
    REAL_BIN="$REAL_BIN" FAKE_ROOT="$FAKE" STUB_POINTS="$points" \
    bash "$FAKE/scripts/smoke-report.sh" > "$WORK/out.txt" 2>&1 || status=$?
  if [ "$status" -ne "$want_exit" ]; then
    fail "exit $status, expected $want_exit"
    sed 's/^/    | /' "$WORK/out.txt"
  fi

  local report
  report="$(find "$FAKE/docs/smoke" -name '*.md' 2>/dev/null | head -n1)"
  if [ -z "$report" ]; then
    fail "no report written"
    return
  fi
  local check row detail
  for check in 2 3; do
    if [ "$check" -eq 2 ]; then detail="$4"; else detail="$5"; fi
    row="$(grep "^| $check |" "$report" || true)"
    case "$row" in
      *"| $result |"*"$detail"*) echo "  ok: check $check $result, $detail" ;;
      *) fail "check $check: expected $result with \"$detail\", got: $row" ;;
    esac
  done
}

visible() {
  awk -F, 'NR > 1 && $5 == "visible"' "$1" | wc -l | tr -d ' '
}
N3="$(visible groundtruth/v3.csv)"
N4="$(visible groundtruth/v4.csv)"

expect all 0 PASS "($N3/$N3 labels" "($N4/$N4 labels"
# A run cut short must not pass on the few labels it did cover.
expect one 1 FAIL "(1/$N3 labels, $((N3 - 1)) not covered" "(1/$N4 labels, $((N4 - 1)) not covered"
expect none 1 FAIL "no label scored ($N3 not covered)" "no label scored ($N4 not covered)"
expect broken 1 FAIL "grade failed: error:" "grade failed: error:"

if [ "$FAILURES" -ne 0 ]; then
  echo "== smoke gate test FAILED: $FAILURES assertion(s) =="
  exit 1
fi
echo "== smoke gate test OK =="
