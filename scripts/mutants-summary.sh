#!/usr/bin/env bash
# The missed and timed-out mutants of a cargo-mutants run, as Markdown for a
# CI summary.
#
#     scripts/mutants-summary.sh <the run's --output folder>
set -euo pipefail

dir="${1:?usage: scripts/mutants-summary.sh <output folder>}/mutants.out"
echo "## Mutation testing"
echo
if [ ! -f "$dir/missed.txt" ]; then
  echo "No mutants were tested."
  exit 0
fi
for kind in missed timeout; do
  echo "### $kind: $(wc -l <"$dir/$kind.txt" | tr -d ' ')"
  echo
  if [ -s "$dir/$kind.txt" ]; then
    # The names hold code from the change: keep it inside the block.
    echo '```text'
    tr -d '`' <"$dir/$kind.txt" | head -n 300
    echo '```'
  fi
done
echo "caught: $(wc -l <"$dir/caught.txt" | tr -d ' ')"
