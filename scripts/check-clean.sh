#!/usr/bin/env bash
# Runs a command, then fails if it changed the checkout: a test that writes
# into the tree leaves files that get committed by mistake.
#
#     scripts/check-clean.sh <command>...
#
# Compares `git status` before and after, so what was changed already does not
# count. Ignored files are not seen. The exit code is the command's when it
# fails.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
changes() { git status --porcelain --untracked-files=all; }

before="$(changes)"
"$@"
after="$(changes)"

# Lines of `after` that are not in `before`.
new="$(grep -vxF -f <(printf '%s\n' "$before") <<<"$after" || true)"
if [ -n "$new" ]; then
  echo "FAIL: the command left changes in the checkout:" >&2
  echo "$new" >&2
  echo "Write to a temporary folder (std::env::temp_dir), not into the tree." >&2
  exit 1
fi
