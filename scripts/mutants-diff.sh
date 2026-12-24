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
# For `core`, a mutant fails the run only if the change made it a miss. When
# anything is missed, the files with a miss are mutated whole, both as they are
# now and as they are on the base, and what was missed on the base is taken off,
# matching by file, function and replacement (not by line number) and counting
# duplicates. A renamed function or a moved file therefore makes its old misses
# look new: the run fails and says so. The base results are kept in target/mutants-base/<commit>,
# so they are worked out once per base. There is no committed list of known
# misses: it would be a list of exceptions.
#
# A mutant that times out is reported and does not fail: a test that hangs has
# noticed it, and no test could be written that clears it. The time limit of the
# whole CI job still fails.
#
# Exit code of `core`: 0 when the change adds no miss, 2 when it does, anything
# else when the run itself failed (4: the tests fail without a mutant).
# `app` gives cargo-mutants' own exit code and is only reported by CI, because
# its tests depend on ffmpeg and on time.
#
# The output folder gets a file `finished` when the run came to its end.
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
OUT="$PWD/target/mutants-$1"
rm -rf "$OUT"
mkdir -p "$OUT"

# The end of a run that came to a result. Not a trap: that would also mark a run
# that was killed.
finish() {
  : >"$OUT/finished"
  exit "$1"
}

# Changed and new Rust files of the crate that still exist.
# `&&`: a failure of the first command inside `$(...)` would otherwise be lost.
changed="$(
  {
    git -c core.quotePath=false diff --name-only --no-renames --diff-filter=d \
      "$BASE" -- "$CRATE" &&
      git -c core.quotePath=false ls-files --others --exclude-standard -- "$CRATE"
  } | { grep '\.rs$' || true; } | sort -u
)"
if [ -z "$changed" ]; then
  echo "No Rust file of $PACKAGE changed: nothing to mutate."
  finish 0
fi

found="$(cargo mutants --version 2>/dev/null || true)"
if [ "$found" != "cargo-mutants $VERSION" ]; then
  echo "cargo-mutants $VERSION is needed, found: ${found:-none}." >&2
  echo "Install it with: cargo install --locked cargo-mutants --version $VERSION" >&2
  exit 69
fi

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
# The files that are mutated whole already.
: >"$OUT/whole.txt"
while IFS= read -r file; do
  old="$(git show "$BASE:$file" 2>/dev/null || true)"
  if [ -z "$old" ]; then
    echo "$file" >>"$OUT/whole.txt"
    whole_file "$file" >>"$DIFF"
  elif [ "$1" = core ] &&
    [ "$(printf '%s\n' "$old" | test_part)" != "$(test_part <"$file")" ]; then
    echo "Tests changed in $file: mutating the whole file."
    echo "$file" >>"$OUT/whole.txt"
    whole_file "$file" >>"$DIFF"
  else
    git -c core.quotePath=false diff --no-ext-diff --no-renames \
      --src-prefix=a/ --dst-prefix=b/ "$BASE" -- "$file" >>"$DIFF"
  fi
done <<<"$changed"

# `cargo mutants` ran to the end: all caught, some missed, or some timed out.
finished() {
  case "$1" in
    0 | 2 | 3) return 0 ;;
    *) return 1 ;;
  esac
}

# A mutant's name without its line and column.
key() {
  sed -E 's/^([^:]+):[0-9]+:[0-9]+: /\1: /'
}

status=0
cargo mutants --package "$PACKAGE" --in-diff "$DIFF" \
  --jobs "${MUTANTS_JOBS:-2}" --output "$OUT" || status=$?
if ! finished "$status"; then
  echo "cargo mutants failed (exit $status)."
  exit "$status"
fi
if [ -s "$OUT/mutants.out/timeout.txt" ]; then
  echo "Mutants that hung the tests (noticed, so not a failure): $OUT/mutants.out/timeout.txt"
fi

MISSED="$OUT/mutants.out/missed.txt"
if [ "$1" = app ]; then
  finish "$status"
fi
if [ ! -s "$MISSED" ]; then
  echo "No mutant was missed."
  finish 0
fi

files="$(cut -d: -f1 "$MISSED" | sort -u)"

# Whole is compared with whole: a new miss on a changed line must not be hidden
# by an old one of the same kind on a line that did not change.
args=()
partly=false
while IFS= read -r file; do
  args+=(--file "$file")
  grep -qxF -- "$file" "$OUT/whole.txt" || partly=true
done <<<"$files"
if [ "$partly" = true ]; then
  echo "Mutating the whole of the files with a miss."
  whole_status=0
  cargo mutants --package "$PACKAGE" "${args[@]}" \
    --jobs "${MUTANTS_JOBS:-2}" --output "$OUT/whole-run" || whole_status=$?
  if ! finished "$whole_status"; then
    echo "cargo mutants failed on the whole files (exit $whole_status)."
    exit "$whole_status"
  fi
  MISSED="$OUT/whole-run/mutants.out/missed.txt"
fi

# What the base already misses in those files.
CACHE="$PWD/target/mutants-base/$BASE"
mkdir -p "$CACHE"
todo=()
while IFS= read -r file; do
  if git cat-file -e "$BASE:$file" 2>/dev/null &&
    [ ! -f "$CACHE/${file//\//__}.missed" ]; then
    todo+=("$file")
  fi
done <<<"$files"

if [ "${#todo[@]}" -ne 0 ]; then
  echo "Mutating the same files on the base, to see what was missed already."
  mkdir -p "$OUT/base-tree"
  git archive "$BASE" -- Cargo.toml Cargo.lock crates | tar -x -C "$OUT/base-tree"
  args=()
  for file in "${todo[@]}"; do
    args+=(--file "$file")
  done
  base_status=0
  cargo mutants --dir "$OUT/base-tree" --package "$PACKAGE" "${args[@]}" \
    --config "$PWD/.cargo/mutants.toml" \
    --jobs "${MUTANTS_JOBS:-2}" --output "$OUT/base-run" || base_status=$?
  if ! finished "$base_status"; then
    echo "cargo mutants failed on the base (exit $base_status)."
    exit "$base_status"
  fi
  for file in "${todo[@]}"; do
    awk -v prefix="$file:" 'index($0, prefix) == 1' \
      "$OUT/base-run/mutants.out/missed.txt" >"$CACHE/${file//\//__}.missed"
  done
fi

: >"$OUT/base-missed.txt"
while IFS= read -r file; do
  cached="$CACHE/${file//\//__}.missed"
  if [ -f "$cached" ]; then
    cat "$cached" >>"$OUT/base-missed.txt"
  fi
done <<<"$files"

# `comm` pairs lines one to one, so a second miss of the same kind is new. The
# sorted lists go to files: a failure inside `<(...)` would be lost.
key <"$MISSED" | LC_ALL=C sort >"$OUT/now-keys.txt"
key <"$OUT/base-missed.txt" | LC_ALL=C sort >"$OUT/base-keys.txt"
LC_ALL=C comm -23 "$OUT/now-keys.txt" "$OUT/base-keys.txt" >"$OUT/new-keys.txt"
# The lines of this run that carry a new key, with their line numbers.
awk 'NR == FNR { new[$0] = 1; next }
     { k = $0; sub(/:[0-9]+:[0-9]+:/, ":", k); if (k in new) print }' \
  "$OUT/new-keys.txt" "$MISSED" >"$OUT/new-missed.txt"

missed="$(wc -l <"$MISSED" | tr -d ' ')"
new="$(wc -l <"$OUT/new-keys.txt" | tr -d ' ')"
echo "Missed: $missed, of which already missed on the base: $((missed - new)), new: $new."
if [ "$new" -ne 0 ]; then
  cat "$OUT/new-missed.txt"
  echo "Add a test of the behaviour for each new one. A line can appear more than"
  echo "once when the base already missed some mutants of the same kind."
  echo "Misses are matched by file and function name, so a renamed function or a"
  echo "moved file makes old ones look new. If that is the reason, say so in the"
  echo "pull request, with the names before and after. The owner cannot merge past"
  echo "a required check either: adding the tests is the better way out (see \"What"
  echo "still gets through\" in the quality gates design)."
  finish 2
fi
finish 0
