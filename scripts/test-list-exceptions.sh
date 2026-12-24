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
        assert_eq!(1, 1);
    }

    #[test]
    fn goes() {}

    #[test]
    fn gets_ignored() {}
}
RS
echo 'fn a() {}' > crates/core/src/other.rs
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

# A comment, a string and a moved exception are not news.
cat >> crates/core/src/other.rs <<'RS'
// #![allow(dead_code)]
/* #[ignore] /* nested */ #[allow(x)] */
const TEXT: &str = "#[allow(dead_code)]";
const RAW: &str = r#"#![allow(dead_code)] ""#;
const QUOTE: char = '"';
RS
run
want "EXCEPTIONS: none."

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
want "EXCEPTIONS: 7 found. This change waits for the owner."
want '`#![allow(dead_code, reason = "no")]`'
want 'clippy::expect_used, reason = "new" )]` on `fn fresh`'
want '`#[mutants::skip]` on `fn skipped`'
want '`.cargo/mutants.toml`'
want 'test `goes` removed or renamed'
want 'test `gets_ignored` is now ignored'
want '`mod other;` is gone'
want '`crates/core/src/lib.rs`: test `stays`'

if [ "$FAILURES" -ne 0 ]; then
  cat out.md
  echo "== list-exceptions test FAILED: $FAILURES assertion(s) =="
  exit 1
fi
echo "== list-exceptions test OK =="
