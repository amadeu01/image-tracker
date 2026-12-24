#!/usr/bin/env bash
# Tests that a check which cannot run is a failure, not a pass: the end of
# scripts/check.sh, and scripts/check-file-sizes.sh. Each runs in a throwaway
# folder with stubs for everything it calls. Also that the release workflow runs
# the tests.
set -euo pipefail

SCRIPTS="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# An explicit template: macOS `mktemp -d` alone ignores TMPDIR.
WORK="$(mktemp -d "${TMPDIR:-/tmp}/test-check.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

mkdir -p "$WORK/repo/scripts" "$WORK/repo/crates" "$WORK/bin"
cp "$SCRIPTS/check.sh" "$SCRIPTS/check-file-sizes.sh" "$WORK/repo/scripts/"
printf '#!/bin/sh\nexit 0\n' >"$WORK/bin/cargo"
cp "$WORK/bin/cargo" "$WORK/bin/ffmpeg"
for name in $(sed -nE 's/^step .* \.\/scripts\/([a-z-]+\.sh).*/\1/p' "$SCRIPTS/check.sh") \
  smoke-report.sh; do
  if [ "$name" != check-file-sizes.sh ]; then
    cp "$WORK/bin/cargo" "$WORK/repo/scripts/$name"
  fi
done
chmod +x "$WORK/bin/"* "$WORK/repo/scripts/"*
echo 'fn a() {}' >"$WORK/repo/crates/a.rs"

FAILURES=0
# expect <exit: ok|fail> <text in the output> <what is tried> <command>...
expect() {
  local want="$1" text="$2" what="$3" status=0 got=ok
  shift 3
  PATH="$WORK/bin:$PATH" "$@" >"$WORK/out.txt" 2>&1 || status=$?
  [ "$status" -eq 0 ] || got=fail
  if [ "$got" = "$want" ] && grep -qF -- "$text" "$WORK/out.txt"; then
    echo "ok: $what"
  else
    echo "FAIL: $what: exit $status"
    sed 's/^/    | /' "$WORK/out.txt"
    FAILURES=$((FAILURES + 1))
  fi
}

echo 'print("EXCEPTIONS: none.")' >"$WORK/repo/scripts/list-exceptions.py"
expect ok "CHECK OK" "everything passes" "$WORK/repo/scripts/check.sh"
echo 'raise SystemExit("broken")' >"$WORK/repo/scripts/list-exceptions.py"
expect fail "CHECK FAILED: exceptions-list" "the list crashes" "$WORK/repo/scripts/check.sh"

printf '#!/bin/sh\nexit 1\n' >"$WORK/bin/find"
chmod +x "$WORK/bin/find"
expect fail "cannot list" "the files cannot be listed" "$WORK/repo/scripts/check-file-sizes.sh"

# A `v*` tag can be put on any commit, so the release cannot count on CI having
# run the tests.
expect ok "cargo test" "a release runs the tests" \
  grep -xE ' +run: cargo test --workspace' "$SCRIPTS/../.github/workflows/release.yml"

if [ "$FAILURES" -ne 0 ]; then
  echo "== check test FAILED: $FAILURES case(s) =="
  exit 1
fi
echo "== check test OK =="
