#!/usr/bin/env bash
# The missed and timed-out mutants of a cargo-mutants run, as Markdown for a
# CI summary.
#
#     scripts/mutants-summary.sh <the run's --output folder>
set -euo pipefail

dir="${1:?usage: scripts/mutants-summary.sh <output folder>}/mutants.out"
echo "## Mutation testing"
echo
if [ ! -f "$1/finished" ]; then
  echo "**The run did not finish** (the time limit, or it failed). What follows is incomplete."
  echo
fi
if [ ! -f "$dir/missed.txt" ]; then
  echo "No mutants were tested."
  exit 0
fi
# $1 heading, $2 file of mutant names.
show() {
  [ -f "$2" ] || return 0
  echo "### $1: $(wc -l <"$2" | tr -d ' ')"
  echo
  if [ -s "$2" ]; then
    # The names hold code from the change: keep it inside the block.
    echo '```text'
    tr -d '`' <"$2" | sed -n '1,300p'
    echo '```'
  fi
}

out="${1}"
show "New missed mutants (these fail)" "$out/new-missed.txt"
show "All missed mutants, old ones included" "$dir/missed.txt"
show "Hung the tests (reported, not a failure)" "$dir/timeout.txt"
echo "caught: $(wc -l <"$dir/caught.txt" | tr -d ' ')"
