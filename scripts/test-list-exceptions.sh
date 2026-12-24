#!/usr/bin/env bash
# Tests scripts/list-exceptions.py on a small repository made for the purpose.
set -euo pipefail

SCRIPT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/list-exceptions.py"
# An explicit template: macOS `mktemp -d` alone ignores TMPDIR.
WORK="$(mktemp -d "${TMPDIR:-/tmp}/list-exceptions.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT
cd "$WORK"

git_() { git -c user.name=t -c user.email=t@example.invalid -c commit.gpgsign=false "$@"; }
git_ init -q
mkdir -p crates/core/src
cat > crates/core/src/lib.rs <<'RS'
mod other;

#[expect(clippy::too_many_lines, reason = "old")]
fn long() {}

#[cfg(test)]
mod tests {
    #[test]
    fn stays() {
        assert_eq!(one(), 1);
    }

    #[test]
    fn goes() {}

    #[test]
    fn gets_ignored() {}
}
RS
cat > crates/core/src/other.rs <<'RS'
#[allow(dead_code)]
fn a() {}

#[expect(clippy::panic)]
fn b() {}
RS
git_ add -A
git_ commit -qm base
git branch -q base

FAILURES=0
run() { python3 -I "$SCRIPT" base > out.md; }
want() {
  if ! grep -qF -- "$1" out.md; then
    echo "FAIL: missing: $1"
    FAILURES=$((FAILURES + 1))
  fi
}

# A reason given to an exception that was there, and `allow` made `expect`,
# are not news; nor are a comment or a string.
cat > crates/core/src/other.rs <<'RS'
#[expect(dead_code, reason = "given now")]
fn a() {}

#[expect(clippy::panic, reason = "and here")]
fn b() {}
RS
cat >> crates/core/src/other.rs <<'RS'
// #![allow(dead_code)]
/* #[ignore] /* nested */ #[allow(x)] */
const TEXT: &str = "#[allow(dead_code)]";
const RAW: &str = r#"#![allow(dead_code)] ""#;
const QUOTE: char = '"';
RS
run
want "EXCEPTIONS: none."
if ! python3 -I "$SCRIPT" --fail-if-any base > /dev/null; then
  echo "FAIL: --fail-if-any failed on an empty list"
  FAILURES=$((FAILURES + 1))
fi

# `expect` loosened to `allow` is news.
sed -i.bak 's/#\[expect(clippy::panic/#[allow(clippy::panic/' crates/core/src/other.rs
rm crates/core/src/other.rs.bak
cat > crates/core/src/lib.rs <<'RS'
#![allow(dead_code, reason = "no")]

#[expect(clippy::too_many_lines, reason = "old")]
fn long() {}

#[expect(
    clippy::expect_used,
    reason = "new"
)]
fn fresh() {}

#[mutants::skip]
fn skipped() {}

#[cfg(test)]
mod tests {
    #[test]
    fn stays() {
        assert!(true);
    }

    #[test]
    #[ignore = "slow"]
    fn gets_ignored() {}
}
RS
mkdir -p .cargo
echo 'exclude_re = ["x"]' > .cargo/mutants.toml
run
want "EXCEPTIONS: 9 found. This change waits for the owner."
status=0
python3 -I "$SCRIPT" --fail-if-any base > out.md || status=$?
want "EXCEPTIONS: 9 found. This change waits for the owner."
if [ "$status" -ne 3 ]; then
  echo "FAIL: --fail-if-any: exit $status on a list that is not empty, expected 3"
  FAILURES=$((FAILURES + 1))
fi
want 'test `stays` has fewer assertions'
want '`#![allow(dead_code, reason = "no")]`'
want 'clippy::expect_used, reason = "new" )]` on `fn fresh`'
want '`#[mutants::skip]` on `fn skipped`'
want '`.cargo/mutants.toml`'
want 'test `goes` removed or renamed'
want 'test `gets_ignored` is now ignored'
want '`mod other;` is gone'
want '`#[allow(clippy::panic, reason = "and here")]` on `fn b`'
want '- `crates/core/src/lib.rs`: test `stays`'

# Three ways that were not listed: an exception moved from a test helper to
# the program, a changed smoke video, and a test that asserts nothing now.
git_ add -A
git_ commit -qm second
git_ branch -qf base
mkdir -p crates/core/tests/common test_videos
printf '#![allow(dead_code)]\nfn helper() {}\n' > crates/core/tests/common/mod.rs
printf 'fn compare() {}\n' > crates/core/src/compare.rs
printf 'video' > test_videos/smoke.mp4
cat > crates/core/tests/app.rs <<'RS'
#[test]
fn app() {
    assert_eq!(run(), "assert!(true)");
}
RS
git_ add -A
git_ commit -qm third
git_ branch -qf base
printf 'fn helper() {}\n' > crates/core/tests/common/mod.rs
printf '#![allow(dead_code)]\nfn compare() {}\n' > crates/core/src/compare.rs
run
want "EXCEPTIONS: 1 found."
want '`crates/core/src/compare.rs`: `#![allow(dead_code)]`'
git_ checkout -q -- crates
printf 'another video' > test_videos/smoke.mp4
run
want "EXCEPTIONS: 1 found."
want '`test_videos/smoke.mp4`'
git_ checkout -q -- test_videos
cat > crates/core/tests/app.rs <<'RS'
#[test]
fn app() {
    run();
    assert!(true);
}
RS
run
want "EXCEPTIONS: 1 found."
want 'test `app` has fewer assertions'
git_ checkout -q -- crates

# What tests compare with, and the helpers that decide what is equal.
mkdir -p crates/core/tests/recorded
printf '1\n2\n' > crates/core/tests/recorded/v1.txt
printf 'fn near(a: f64) -> bool {\n    a < 1.0\n}\n' > crates/core/tests/common/mod.rs
git_ add -A
git_ commit -qm fourth
git_ branch -qf base
printf '1\n' > crates/core/tests/recorded/v1.txt
run
want "EXCEPTIONS: 1 found."
want '`crates/core/tests/recorded/v1.txt`'
git_ checkout -q -- crates
printf 'fn near(_: f64) -> bool {\n    true\n}\n' > crates/core/tests/common/mod.rs
printf '3\n' > crates/core/tests/recorded/v2.txt
run
want "EXCEPTIONS: none."
want '`crates/core/tests/common/mod.rs`: test file'

# A test outside the file it tests mutates nothing, so every change under tests/
# has to be named: data and helpers hold rules too, not only `#[test]` bodies.
mkdir -p crates/core/tests/recorded
printf '1 2 3\n' > crates/core/tests/recorded/bar.txt
printf 'const WANT: u8 = 8;\n#[test]\nfn rule() { assert_eq!(run(), WANT); }\n' \
  > crates/core/tests/rules.rs
git_ add -A
git_ commit -qm fifth
git_ branch -qf base
printf '1 2 4\n' > crates/core/tests/recorded/bar.txt
sed -i.bak 's/u8 = 8/u8 = 7/' crates/core/tests/rules.rs
rm crates/core/tests/rules.rs.bak
run
want "EXCEPTIONS: 1 found."
want '### Existing tests and helpers whose code changed'
want '`crates/core/tests/recorded/bar.txt`'
want '`crates/core/tests/rules.rs`'

if [ "$FAILURES" -ne 0 ]; then
  cat out.md
  echo "== list-exceptions test FAILED: $FAILURES assertion(s) =="
  exit 1
fi
echo "== list-exceptions test OK =="
