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
# For `core`, a mutant fails the run only if the change made it a miss. The same
# files are mutated as they are on the base, and what is already missed there is
# taken off, matching by file, function and replacement (not by line number) and
# counting duplicates. The base results are kept in target/mutants-base/<commit>,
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
  exit "$status"
fi
if [ ! -s "$MISSED" ]; then
  echo "No mutant was missed."
  exit 0
fi

# What the base already misses in the files with a miss now.
CACHE="$PWD/target/mutants-base/$BASE"
mkdir -p "$CACHE"
files="$(cut -d: -f1 "$MISSED" | sort -u)"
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

# `comm` pairs lines one to one, so a second miss of the same kind is new.
LC_ALL=C comm -23 \
  <(key <"$MISSED" | LC_ALL=C sort) \
  <(key <"$OUT/base-missed.txt" | LC_ALL=C sort) >"$OUT/new-keys.txt"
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
  exit 2
fi
