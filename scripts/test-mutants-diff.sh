#!/usr/bin/env bash
# Tests how scripts/mutants-diff.sh decides, without mutating anything: a stub
# `cargo` knows which mutants each side has and which of them its tests miss.
#
# A mutant is written `function/replacement/line/verdict`, the verdict being
# `missed`, `caught`, or `flaky` (missed on the changed lines, caught when the
# function is run again), with `*` after the line's number when it is on a changed
# line: `rep/+ with -/9*/missed`.
set -euo pipefail

SCRIPTS="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# An explicit template: macOS `mktemp -d` alone ignores TMPDIR.
WORK="$(mktemp -d "${TMPDIR:-/tmp}/mutants-diff.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

mkdir -p "$WORK/bin" "$WORK/repo/scripts" "$WORK/repo/.cargo" "$WORK/repo/crates/tracker-core/src"
cp "$SCRIPTS/mutants-diff.sh" "$SCRIPTS/mutants-select.py" "$SCRIPTS/mutants-summary.sh" \
  "$WORK/repo/scripts/"
cd "$WORK/repo"
git_() { git -c user.name=t -c user.email=t@example.invalid -c commit.gpgsign=false "$@"; }

cat >"$WORK/bin/cargo" <<'STUB'
#!/usr/bin/env python3
import json, os, re, sys

stub = os.environ["STUB"]
args = sys.argv[1:]
if "--version" in args:
    print("cargo-mutants 27.1.0")
    sys.exit(0)


def values(flag):
    return [args[i + 1] for i, a in enumerate(args) if a == flag]


side = "base" if values("--dir") else "head"
file = "crates/tracker-core/src/a.rs"
mutants = []
with open(f"{stub}/{side}") as handle:
    for line in filter(None, handle.read().split("\n")):
        function, what, at, verdict = line.split("/")
        number = at.rstrip("*")
        mutant = {
            "name": f"{file}:{number}:5: replace {what} in {function}",
            "file": file,
            "function": {"function_name": function},
        }
        if function == "-":
            del mutant["function"]
        mutants.append((mutant, at.endswith("*"), verdict))
in_diff = values("--in-diff")
if in_diff:
    with open(in_diff[0]) as handle:
        whole = "--- /dev/null" in handle.read()
    mutants = [m for m in mutants if m[1] or whole]
wanted = values("--re")
if wanted:
    # As cargo-mutants 27.1.0 does: `--re` does not filter "delete field".
    mutants = [m for m in mutants if "delete field" in m[0]["name"]
               or any(re.search(w, m[0]["name"]) for w in wanted)]
elif not in_diff and "--list" not in args:
    sys.exit("stub: a run without any filter")

if "--list" in args:
    print(json.dumps([m[0] for m in mutants]))
    sys.exit(0)

run = side if side == "base" else ("changed" if in_diff else "functions")
if run == "functions" and os.path.exists(f"{stub}/nothing"):
    mutants = []
with open(f"{stub}/runs", "a") as handle:
    for m in mutants:
        handle.write(f"{run}: {m[0]['name']}\n")
if run == "changed" and not mutants:
    # As cargo-mutants does: it writes nothing.
    print("No mutants found under the active filters")
    sys.exit(0)
out = values("--output")[0] + "/mutants.out"
os.makedirs(out, exist_ok=True)
bad = ("missed", "flaky") if run == "changed" else ("missed",)
missed = [m[0]["name"] for m in mutants if m[2] in bad]
with open(f"{out}/missed.txt", "w") as handle:
    handle.write("".join(f"{n}\n" for n in missed))
with open(f"{out}/mutants.json", "w") as handle:
    json.dump([m[0] for m in mutants], handle)
open(f"{out}/timeout.txt", "w").close()
open(f"{out}/caught.txt", "w").close()
with open(f"{stub}/status") as handle:
    status = int(handle.read())
sys.exit(status if status not in (0, 2) else (2 if missed else 0))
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
fail() {
  echo "  FAIL: $1"
  [ ! -f "$WORK/out.txt" ] || sed 's/^/    | /' "$WORK/out.txt"
  FAILURES=$((FAILURES + 1))
}
run() {
  local status=0
  PATH="$WORK/bin:$PATH" scripts/mutants-diff.sh core base >"$WORK/out.txt" 2>&1 || status=$?
  return "$status"
}
# case_ <name> <expected exit> <mutants now> <mutants on the base> [<status>]
case_() {
  rm -rf "$STUB" target
  mkdir -p "$STUB"
  printf '%s\n' "$3" | tr ';' '\n' >"$STUB/head"
  printf '%s\n' "$4" | tr ';' '\n' >"$STUB/base"
  echo "${5:-0}" >"$STUB/status"
  : >"$STUB/runs"
  local status=0
  run || status=$?
  if [ "$status" -eq "$2" ]; then
    echo "  ok: $1"
  else
    fail "$1: exit $status, expected $2"
  fi
}
# ran <run> <function>: did that run test a mutant of that function?
ran() { grep -q "^$1: .* in $2\$" "$STUB/runs"; }

case_ "nothing missed" 0 "a/+ with -/9*/caught" ""
case_ "no mutants in the changed lines" 0 "a/+ with -/3/caught" ""
if ! grep -q 'nothing was tested' "$WORK/out.txt"; then fail "a run without mutants looks like a pass"; fi
case_ "an old miss that moved to another line" 0 \
  "a/+ with -/9*/missed" "a/+ with -/3/missed"
case_ "a miss in a function that had none" 2 \
  "b/+ with -/9*/missed" "b/+ with -/9/caught;a/+ with -/3/missed"
case_ "a second miss of the same kind in one function" 2 \
  "a/+ with -/3*/missed;a/+ with -/9*/missed" "a/+ with -/3/missed"
# Only line 5 changed: the old miss on line 2 must not stand in for the new one.
case_ "a new miss next to an old one on an unchanged line" 2 \
  "a/+ with -/2/missed;a/+ with -/5*/missed" "a/+ with -/2/missed;a/+ with -/5/caught"
case_ "a new miss next to an old one in another function" 2 \
  "a/+ with -/2/missed;b/+ with -/9*/missed" "a/+ with -/2/missed;b/+ with -/9/caught"
if ran functions a || ran base a; then fail "a function without a miss was mutated"; fi
case_ "an old miss on a changed line, another function left alone" 0 \
  "a/+ with -/2/missed;b/+ with -/9*/missed" "a/+ with -/2/missed;b/+ with -/9/missed"
if ran base a; then fail "a function without a miss was mutated on the base"; fi
case_ "a new or renamed function: all its misses are new" 2 \
  "c/+ with -/9*/missed" "a/+ with -/9/missed"
if ran base a; then fail "a new function: the base was mutated"; fi
if ! grep -q 'renamed function or a' "$WORK/out.txt"; then
  fail "the message does not name renames and moves"
fi
# Names with characters that a pattern reads, and one name inside another.
odd='<impl std::fmt::Display for E>::fmt'
case_ "a trait implementation and a generic type" 2 \
  "$odd/| with ^/2/missed;$odd/| with ^/5*/missed;S<T>::f/* with +/7*/missed" \
  "$odd/| with ^/2/missed;S<T>::f/* with +/7/missed"
if ! grep -q 'new: 1\.' "$WORK/out.txt"; then fail "expected exactly one new miss"; fi
case_ "a mutant without a function takes the whole file" 2 \
  "-/1 with 2/1*/missed;a/+ with -/9/missed" "a/+ with -/9/missed"
if ! grep -q 'taking the whole of' "$WORK/out.txt"; then
  fail "the fallback is not named in the log"
fi
if ! ran functions a || ! ran base a; then fail "the whole file was not mutated"; fi
case_ "a timeout does not fail" 0 "a/+ with -/9*/caught" "" 3
case_ "a broken run fails" 4 "a/+ with -/9*/caught" "" 4

case_ "an old miss, first run" 0 "a/+ with -/1*/missed" "a/+ with -/1/missed"
: >"$STUB/runs"
run || true
if ran base a; then fail "the base was mutated again"; else echo "  ok: the base result is cached"; fi

# The second run adds to the first: it must not wipe out a miss.
case_ "a miss that the second run catches by chance" 2 \
  "a/+ with -/9*/flaky;a/+ with -/3/caught" "a/+ with -/3/caught"
rm -rf "$STUB" target
mkdir -p "$STUB"
printf 'a/+ with -/9*/missed\na/+ with -/3/caught\n' >"$STUB/head"
printf 'a/+ with -/3/caught\n' >"$STUB/base"
echo 0 >"$STUB/status"
touch "$STUB/nothing"
status=0
run || status=$?
if [ "$status" -ne 0 ] && grep -q 'did not test' "$WORK/out.txt"; then
  echo "  ok: a second run that tests nothing fails"
else
  fail "a second run that tests nothing: exit $status"
fi

# `--re` lets "delete field" through: one in a function without a miss is not new.
case_ "an old delete-field miss in a function left alone" 0 \
  "a/+ with -/9*/missed;a/+ with -/3/caught;z/delete field f/40/missed" \
  "a/+ with -/9/missed;a/+ with -/3/caught;z/delete field f/40/missed"

# The summary says when a run was cut short, so that a short list is not read as
# a clean one. CI limits the app's run to 15 minutes.
says_unfinished() {
  # No pipe: `grep -q` closing it early would fail the pipeline.
  [[ "$(scripts/mutants-summary.sh target/mutants-core)" == *"did not finish"* ]]
}
case_ "a finished run" 2 "b/+ with -/9*/missed" ""
if says_unfinished; then fail "a finished run is called unfinished"; fi
rm target/mutants-core/finished
case_ "a broken run again" 4 "a/+ with -/9*/caught" "" 4
if ! says_unfinished; then fail "a run that did not finish is not named so"; fi

# With its tests changed a file is mutated whole at once, and not again.
printf 'fn a() {}\n#[cfg(test)]\nmod tests {}\n' >"$f"
case_ "a change of tests" 2 "b/+ with -/9/missed" "b/+ with -/9/caught"
if ran functions b; then fail "the functions were mutated a second time"; fi
if ! ran base b; then fail "the base was not mutated"; fi

# A list longer than the summary shows must not fail the summary.
awk 'BEGIN { for (i = 0; i < 5000; i++) print "a.rs:1:1: replace + with - in f" }' \
  >target/mutants-core/mutants.out/missed.txt
if ! scripts/mutants-summary.sh target/mutants-core >"$WORK/out.txt" 2>&1; then
  fail "a long list fails the summary"
fi

if [ "$FAILURES" -ne 0 ]; then
  echo "== mutants-diff test FAILED: $FAILURES =="
  exit 1
fi
echo "== mutants-diff test OK =="
