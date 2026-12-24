#!/usr/bin/env bash
# Tests how scripts/mutants-diff.sh decides, without mutating anything: a stub
# `cargo` writes the results a run would give: one set for the changed lines,
# one for the whole files of the change and one for the whole files of the base.
set -euo pipefail

SCRIPT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/mutants-diff.sh"
# An explicit template: macOS `mktemp -d` alone ignores TMPDIR.
WORK="$(mktemp -d "${TMPDIR:-/tmp}/mutants-diff.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

mkdir -p "$WORK/bin" "$WORK/repo/scripts" "$WORK/repo/.cargo" "$WORK/repo/crates/tracker-core/src"
cp "$SCRIPT" "$(dirname "$SCRIPT")/mutants-summary.sh" "$WORK/repo/scripts/"
cd "$WORK/repo"
git_() { git -c user.name=t -c user.email=t@example.invalid -c commit.gpgsign=false "$@"; }

cat >"$WORK/bin/cargo" <<'STUB'
#!/usr/bin/env bash
if [ "${2:-}" = "--version" ]; then echo "cargo-mutants 27.1.0"; exit 0; fi
results=head
out=""
while [ $# -gt 0 ]; do
  case "$1" in
    --dir) results=base; shift ;;
    --file) [ "$results" = base ] || results=whole; shift ;;
    --output) out="$2"; shift ;;
  esac
  shift
done
echo "$results" >>"$STUB/runs"
mkdir -p "$out/mutants.out"
cp "$STUB/$results.missed" "$out/mutants.out/missed.txt"
cp "$STUB/timeout" "$out/mutants.out/timeout.txt"
exit "$(cat "$STUB/$results.status")"
STUB
chmod +x "$WORK/bin/cargo"

f=crates/tracker-core/src/a.rs
touch Cargo.toml Cargo.lock .cargo/mutants.toml
echo 'fn a() {}' >"$f"
git_ init -q
git_ add -A
git_ commit -qm base
git branch -q base
echo 'fn a() { 1 + 1; }' >"$f"

export STUB="$WORK/stub"
FAILURES=0
# case_ <name> <expected exit> <status> <missed in the changed lines> \
#   <missed on the base> [<missed in the whole files now, if not the same>]
case_() {
  rm -rf "$STUB" target
  mkdir -p "$STUB"
  echo "$3" >"$STUB/head.status"
  echo 2 >"$STUB/base.status"
  echo "$3" >"$STUB/whole.status"
  printf '%b' "$4" >"$STUB/head.missed"
  printf '%b' "$5" >"$STUB/base.missed"
  printf '%b' "${6-$4}" >"$STUB/whole.missed"
  : >"$STUB/timeout"
  local status=0
  PATH="$WORK/bin:$PATH" scripts/mutants-diff.sh core base >"$WORK/out.txt" 2>&1 || status=$?
  if [ "$status" -eq "$2" ]; then
    echo "  ok: $1"
  else
    echo "  FAIL: $1: exit $status, expected $2"
    sed 's/^/    | /' "$WORK/out.txt"
    FAILURES=$((FAILURES + 1))
  fi
}

m() { printf '%s:%s:5: replace + with - in %s\\n' "$f" "$1" "$2"; }

case_ "nothing missed" 0 0 "" ""
case_ "an old miss that moved to another line" 0 2 "$(m 9 a)" "$(m 3 a)"
case_ "a miss in another function is new" 2 2 "$(m 9 b)" "$(m 3 a)"
case_ "a second miss of the same kind is new" 2 2 "$(m 3 a)$(m 9 a)" "$(m 3 a)"
# The change is mutated on its lines, the base on whole files: the old miss on
# an unchanged line must not stand in for the new one.
case_ "a new miss of the same kind as an old one on an unchanged line" 2 2 \
  "$(m 9 a)" "$(m 3 a)" "$(m 3 a)$(m 9 a)"
case_ "a new miss says that a rename or a move looks the same" 2 2 "$(m 9 b)" "$(m 3 a)"
if ! grep -q 'renamed function or a' "$WORK/out.txt"; then
  echo "  FAIL: the message does not name renames and moves"
  FAILURES=$((FAILURES + 1))
fi
case_ "a timeout does not fail" 0 3 "" ""
case_ "a broken run fails" 4 4 "" ""
# The base is mutated once, then read from the cache.
case_ "old miss, first run" 0 2 "$(m 1 a)" "$(m 1 a)"
PATH="$WORK/bin:$PATH" scripts/mutants-diff.sh core base >"$WORK/out.txt" 2>&1 || true
if [ "$(grep -c base "$STUB/runs")" -eq 1 ]; then
  echo "  ok: the base result is cached"
else
  echo "  FAIL: the base was mutated again"
  FAILURES=$((FAILURES + 1))
fi

# A file that is mutated whole already is not mutated a second time.
printf 'fn a() {}\n#[cfg(test)]\nmod tests {}\n' >"$f"
case_ "a change of tests" 2 2 "$(m 9 b)" "$(m 3 a)"
if grep -q whole "$STUB/runs"; then
  echo "  FAIL: the whole file was mutated twice"
  FAILURES=$((FAILURES + 1))
fi

# The summary says when a run was cut short, so that a short list is not read as
# a clean one. CI limits the app's run to 15 minutes.
says_unfinished() {
  # No pipe: `grep -q` closing it early would fail the pipeline.
  [[ "$(scripts/mutants-summary.sh target/mutants-core)" == *"did not finish"* ]]
}
case_ "a finished run" 2 2 "$(m 9 b)" ""
if says_unfinished; then
  echo "  FAIL: a finished run is called unfinished"
  FAILURES=$((FAILURES + 1))
fi
rm target/mutants-core/finished 2>/dev/null || true
case_ "a broken run" 4 4 "" ""
if ! says_unfinished; then
  echo "  FAIL: a run that did not finish is not named so"
  FAILURES=$((FAILURES + 1))
fi

# A list longer than the summary shows must not fail the summary.
awk 'BEGIN { for (i = 0; i < 5000; i++) print "a.rs:1:1: replace + with - in f" }' \
  >target/mutants-core/mutants.out/missed.txt
if ! scripts/mutants-summary.sh target/mutants-core >"$WORK/out.txt" 2>&1; then
  echo "  FAIL: a long list fails the summary"
  FAILURES=$((FAILURES + 1))
fi

if [ "$FAILURES" -ne 0 ]; then
  echo "== mutants-diff test FAILED: $FAILURES =="
  exit 1
fi
echo "== mutants-diff test OK =="
