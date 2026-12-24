#!/usr/bin/env bash
# Mutation testing of what a change touches, with cargo-mutants.
#
#     scripts/mutants-diff.sh core|app [BASE]     BASE defaults to origin/main
#
# A mutant is a small deliberate bug. A "missed" mutant is one that no test
# noticed: the behaviour of that line is not tested. Fix it with a test of the
# behaviour, not with a skip.
#
# Mutated: the lines that differ between the working tree and the commit where
# it left BASE. When the tests of a tracker-core file change, the whole of that
# file, because a weakened test shows up only there.
#
# The exit code is cargo-mutants' own: 0 when every mutant was caught (or there
# was none), 2 for missed mutants, 3 for timeouts, 4 when the tests already fail
# without a mutant. CI blocks on `core` and only reports `app`, whose tests
# depend on ffmpeg and on time.
#
# MUTANTS_JOBS (default 2) is the number of mutants tested at once.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

# Keep in line with .github/workflows/ci.yml and mutants.yml.
VERSION=27.1.0

case "${1:-}" in
  core | app) PACKAGE="tracker-$1" ;;
  *)
    echo "usage: scripts/mutants-diff.sh core|app [BASE]" >&2
    exit 64
    ;;
esac
BASE="$(git merge-base "${2:-origin/main}" HEAD)"
CRATE="crates/$PACKAGE"

# Changed and new Rust files of the crate that still exist.
changed="$(
  {
    git -c core.quotePath=false diff --name-only --no-renames --diff-filter=d \
      "$BASE" -- "$CRATE"
    git -c core.quotePath=false ls-files --others --exclude-standard -- "$CRATE"
  } | { grep '\.rs$' || true; } | sort -u
)"
if [ -z "$changed" ]; then
  echo "No Rust file of $PACKAGE changed: nothing to mutate."
  exit 0
fi

found="$(cargo mutants --version 2>/dev/null || true)"
if [ "$found" != "cargo-mutants $VERSION" ]; then
  echo "cargo-mutants $VERSION is needed, found: ${found:-none}." >&2
  echo "Install it with: cargo install --locked cargo-mutants --version $VERSION" >&2
  exit 69
fi

OUT="$PWD/target/mutants-$1"
rm -rf "$OUT"
mkdir -p "$OUT"
DIFF="$OUT/changes.diff"

# From the first `#[cfg(test)]` or `mod tests` to the end.
test_part() {
  awk '/^[[:space:]]*#\[cfg\(test\)\]/ || /^mod tests/ { found = 1 } found'
}

# A diff that says every line of the file is new.
whole_file() {
  local lines
  lines="$(awk 'END { print NR }' "$1")"
  printf -- '--- /dev/null\n+++ b/%s\n@@ -0,0 +1,%s @@\n' "$1" "$lines"
  awk '{ print "+" $0 }' "$1"
}

: >"$DIFF"
while IFS= read -r file; do
  old="$(git show "$BASE:$file" 2>/dev/null || true)"
  if [ -z "$old" ]; then
    whole_file "$file" >>"$DIFF"
  elif [ "$1" = core ] &&
    [ "$(printf '%s\n' "$old" | test_part)" != "$(test_part <"$file")" ]; then
    echo "Tests changed in $file: mutating the whole file."
    whole_file "$file" >>"$DIFF"
  else
    git -c core.quotePath=false diff --no-ext-diff --no-renames \
      --src-prefix=a/ --dst-prefix=b/ "$BASE" -- "$file" >>"$DIFF"
  fi
done <<<"$changed"

status=0
cargo mutants --package "$PACKAGE" --in-diff "$DIFF" \
  --jobs "${MUTANTS_JOBS:-2}" --output "$OUT" || status=$?

case "$status" in
  0) ;;
  2) echo "Missed mutants: see $OUT/mutants.out/missed.txt. Add a test of the behaviour." ;;
  3) echo "Mutants timed out, which counts as a failure: see $OUT/mutants.out/timeout.txt." ;;
  *) echo "cargo mutants failed (exit $status)." ;;
esac
exit "$status"
