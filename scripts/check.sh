#!/usr/bin/env bash
# Everything that CI checks on a pull request, in one command. Run it before
# calling work done.
#
#     scripts/check.sh
#
# One line per step. The output of each step is in target/check/<step>.log, and
# the end of it is printed when a step fails. Every step runs, even after a
# failure. The exit code is 0 only if all of them passed. Needs ffmpeg and
# cargo-mutants 27.1.0 (cargo install --locked cargo-mutants --version 27.1.0).
#
# Keep the steps in line with .github/workflows/ci.yml. CI uses the latest
# stable Rust: an older local one can miss a newer Clippy warning.
set -uo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
command -v ffmpeg >/dev/null || {
  echo "ffmpeg is needed and not on the PATH" >&2
  exit 2
}

OUT="$PWD/target/check"
rm -rf "$OUT"
mkdir -p "$OUT/home"

FAILED=()

step() {
  local name="$1" start=$SECONDS
  shift
  if "$@" >"$OUT/$name.log" 2>&1; then
    printf 'PASS  %-20s %4ss\n' "$name" $((SECONDS - start))
  else
    printf 'FAIL  %-20s %4ss  %s\n' "$name" $((SECONDS - start)) "$OUT/$name.log"
    tail -n 40 "$OUT/$name.log" | sed 's/^/      | /'
    FAILED+=("$name")
  fi
}

# The smoke run tracks two real videos. Its report and the program's log stay
# under target/, not in the tree or in your home folder.
smoke() {
  SMOKE_REPORT_DIR="$OUT/smoke" SMOKE_TESTER="scripts/check.sh" \
    CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" \
    RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}" \
    HOME="$OUT/home" XDG_STATE_HOME="$OUT/home/state" \
    ./scripts/smoke-report.sh
}

step format cargo fmt --all --check
step file-sizes ./scripts/check-file-sizes.sh
step core-dependencies ./scripts/check-core-deps.sh
step clippy cargo clippy --locked --workspace --all-targets -- -D warnings
step test ./scripts/check-clean.sh cargo test --workspace
step build-release cargo build --workspace --release
step smoke-gate-test ./scripts/test-smoke-gate.sh
step exceptions-test ./scripts/test-list-exceptions.sh
step mutants-diff-test ./scripts/test-mutants-diff.sh
step check-test ./scripts/test-check.sh
step smoke-accuracy smoke

# What this change does to get around the rules. A list that is not empty is not
# a failure here: the pull request waits for the owner. No list is a failure.
echo
if ! python3 -I scripts/list-exceptions.py origin/main; then
  FAILED+=(exceptions-list)
fi
echo

# Last, because it can take up to an hour when the core changed.
step mutants-core ./scripts/mutants-diff.sh core origin/main

echo
if [ "${#FAILED[@]}" -ne 0 ]; then
  echo "CHECK FAILED: ${FAILED[*]}"
  exit 1
fi
echo "CHECK OK"
