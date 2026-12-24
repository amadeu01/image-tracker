#!/usr/bin/env python3
"""Lists what a change does to get around the quality rules.

    scripts/list-exceptions.py [--fail-if-any] [BASE]    BASE: origin/main

It compares the working tree with the commit where it left BASE and reports, in
Markdown:

  * new `#[expect]` / `#[allow]` / `#![allow]` attributes, and others that
    switch a check off (`mutants::skip`, `#[cfg(...)]` other than `cfg(test)`);
  * changes to the files that hold the rules or the data tests compare with;
  * tests that were removed or newly ignored or that assert less, and modules
    no longer compiled;
  * for information only, existing tests and test helpers whose code changed.

Anything in the first three groups means that the pull request waits for the
owner. That is said on the marker line, which starts with `EXCEPTIONS:`. The
exit code is 0 either way, unless `--fail-if-any` is given: then it is 3 when
the list is not empty. CI uses that, so that the job is red and someone who
reads only the colours stops too. Any other exit code means that the list could
not be made.

CI runs the copy of this file that is on `main`, so that a change to this file
does not hide itself. The workflow that starts it comes from the pull request
and could leave it out: read every change under `.github/`. It uses the standard
library only.
"""

import collections
import fnmatch
import os
import re
import subprocess
import sys

# Files that decide what is checked, or what counts as a pass.
RULE_FILES = [
    "Cargo.toml",
    "*/Cargo.toml",
    "clippy.toml",
    "*/clippy.toml",
    ".clippy.toml",
    "*/.clippy.toml",
    "rustfmt.toml",
    ".rustfmt.toml",
    "rust-toolchain",
    "rust-toolchain.toml",
    ".cargo/*",
    "*/.cargo/*",
    "build.rs",
    "*/build.rs",
    ".github/*",
    "scripts/*",
    "groundtruth/*",
    "test_videos/*",
    ".gitignore",
    "CLAUDE.md",
    ".claude/*",
]


# Tests that are files of their own, with their helpers and data.
TEST_FILES = "crates/*/tests/*"


def git(*args):
    return subprocess.run(
        ["git", *args], check=True, capture_output=True
    ).stdout.decode("utf-8", "replace")


# --- reading Rust -----------------------------------------------------------

# Comments and literals, so that text inside them is not read as code. A `'`
# that starts a lifetime matches none of these.
TOKEN = re.compile(
    r"""
      (?P<line>//[^\n]*)
    | (?P<block>/\*)
    | (?P<raw>\bb?r(?P<hashes>\#*)".*?"(?P=hashes))
    | (?P<string>b?"(?:\\.|[^"\\])*")
    | (?P<char>b?'(?:\\(?:u\{[0-9a-fA-F_]*\}|x[0-9a-fA-F]{2}|.)|[^\\'\n])')
    """,
    re.VERBOSE | re.DOTALL,
)


def blank(text):
    return re.sub(r"[^\n]", " ", text)


def strip(source):
    """Returns (without comments, without comments and literals), both with
    every character still at its place in `source`."""
    no_comments, code = [], []
    pos = 0
    while True:
        match = TOKEN.search(source, pos)
        if not match:
            break
        between = source[pos : match.start()]
        no_comments.append(between)
        code.append(between)
        text = match.group()
        end = match.end()
        if match.group("block"):
            depth, end = 1, match.end()
            for mark in re.finditer(r"/\*|\*/", source[match.end() :]):
                depth += 1 if mark.group() == "/*" else -1
                if depth == 0:
                    end = match.end() + mark.end()
                    break
            else:
                end = len(source)
            text = source[match.start() : end]
            no_comments.append(blank(text))
            code.append(blank(text))
        elif match.group("line"):
            no_comments.append(blank(text))
            code.append(blank(text))
        else:
            no_comments.append(text)
            code.append(blank(text))
        pos = end
    no_comments.append(source[pos:])
    code.append(source[pos:])
    return "".join(no_comments), "".join(code)


def closing(code, start, opening, closer):
    """The index just after the bracket that closes the one at `start`."""
    depth = 0
    for i in range(start, len(code)):
        if code[i] == opening:
            depth += 1
        elif code[i] == closer:
            depth -= 1
            if depth == 0:
                return i + 1
    return len(code)


def squash(text):
    return re.sub(r"\s+", " ", text).strip()


ITEM = re.compile(
    r"\b(fn|mod|struct|enum|union|trait|impl|type|const|static|use|macro_rules!)"
    r"\s*([A-Za-z_]\w*)?"
)
ATTRIBUTE = re.compile(r"#!?\[")
# An assertion that can fail: `assert!(true)` and `assert_eq!(1, 1)` cannot.
ASSERTION = re.compile(
    r"\b\w*assert\w*!(?!\s*\(\s*(?:true\s*[,)]|(\w+)\s*,\s*\1\s*[,)]))"
)


class Source:
    """What one Rust file says about checks and tests."""

    def __init__(self, text):
        self.exceptions = []  # (attribute, item it is on)
        self.tests = []  # (name, code of the test, assertions in it)
        self.ignored = []  # names of ignored tests
        self.modules = []  # `mod name;` lines
        self._read(text)

    def _read(self, text):
        no_comments, code = strip(text)
        attributes = []
        pos = 0
        while True:
            match = ATTRIBUTE.search(code, pos)
            if not match:
                break
            end = closing(code, match.end() - 1, "[", "]")
            attributes.append((match.start(), end))
            pos = end

        groups = []
        for start, end in attributes:
            inner = code[start + 1] == "!"
            last = groups[-1] if groups else None
            if last and not inner and not last[0] and not code[last[2] : start].strip():
                last[1].append((start, end))
                last[2] = end
            else:
                groups.append([inner, [(start, end)], end])

        for inner, spans, end in groups:
            texts = [squash(no_comments[a:b]) for a, b in spans]
            item, name = "the whole file or module", None
            if not inner:
                brace = re.compile(r"[{;]").search(code, end)
                head = code[end : brace.start() if brace else len(code)]
                found = ITEM.search(head)
                if found:
                    name = found.group(2)
                    item = f"{found.group(1)} {name or ''}".strip()
                else:
                    item = squash(head)[:80]
            for attribute in texts:
                if is_exception(attribute):
                    self.exceptions.append((attribute, item))
            is_test = any(re.match(r"#\[(\w+::)*test\b", t) for t in texts)
            if is_test and name:
                brace = code.find("{", end)
                body_end = closing(code, brace, "{", "}") if brace >= 0 else end
                body = squash(" ".join(texts) + no_comments[end:body_end])
                asserts = len(ASSERTION.findall(code[end:body_end]))
                self.tests.append((name, body, asserts))
                if any(re.search(r"\bignore\b", t) for t in texts):
                    self.ignored.append(name)

        self.modules = re.findall(r"^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*;", code, re.M)


def is_exception(attribute):
    """Does this attribute switch a check, or a piece of code, off?"""
    words = re.sub(r'"(?:\\.|[^"\\])*"', '""', attribute)
    if re.search(r"\b(allow|expect)\s*\(", words):
        return True
    if "mutants" in words:
        return True
    if re.match(r"#!?\[\s*cfg(_attr)?\s*\(", words):
        return not re.match(r"#!?\[\s*cfg\s*\(\s*test\s*\)\s*\]$", words)
    return bool(re.match(r"#!?\[\s*path\b", words))


def normal(attribute):
    """An exception without its reason and layout: giving a reason to one that
    was there before, or rewording it, switches nothing further off."""
    text = re.sub(r',\s*reason\s*=\s*"(?:\\.|[^"\\])*"', "", attribute)
    return re.sub(r",(?=\))", "", re.sub(r"\s+", "", text))


def new_exceptions_of(old, new):
    """What `new` switches off that `old` did not. An `#[allow]` turned into an
    `#[expect]` of the same lints on the same item is stricter, not new; the
    other way round is news."""
    added, gone = new - old, old - new
    for key in list(added.elements()):
        crate, attribute, item = key
        looser = (crate, attribute.replace("[expect(", "[allow(", 1), item)
        if looser != key and gone[looser] > 0:
            gone[looser] -= 1
            added[key] -= 1
    return +added


# --- comparing --------------------------------------------------------------


def changed_paths(base):
    """Paths that differ between `base` and the working tree."""
    tracked = git("diff", "--name-only", "--no-renames", "-z", base, "--")
    untracked = git("ls-files", "--others", "--exclude-standard", "-z")
    return sorted({p for p in (tracked + untracked).split("\0") if p})


def before(base, path):
    try:
        return git("show", f"{base}:{path}")
    except subprocess.CalledProcessError:
        return ""


def after(path):
    try:
        with open(path, encoding="utf-8", errors="replace") as handle:
            return handle.read()
    except OSError:
        return ""


def crate_of(path):
    parts = path.split("/")
    return parts[1] if parts[0] == "crates" and len(parts) > 2 else "."


def show(text):
    """Text from the change, made safe to put in Markdown."""
    text = "".join(c if c.isprintable() else "?" for c in text).replace("`", "'")
    return f"`{text[:200]}`"


def compare(base):
    paths = changed_paths(base)
    # Mutation testing does not see a weaker test, helper or recording here.
    test_files = [
        p for p in paths if fnmatch.fnmatchcase(p, TEST_FILES) and before(base, p)
    ]
    rules = [
        p
        for p in paths
        if any(fnmatch.fnmatchcase(p, r) for r in RULE_FILES)
        or (p in test_files and not p.endswith(".rs"))
    ]

    # Tests are counted over all changed files, so that moving one is not news.
    # An exception belongs to its file: the same words on an item of the same
    # name elsewhere switch off a check on other code.
    old_exceptions, new_exceptions = collections.Counter(), collections.Counter()
    old_tests, new_tests = collections.defaultdict(list), collections.defaultdict(list)
    old_ignored, new_ignored = collections.Counter(), collections.Counter()
    old_modules, new_modules = collections.Counter(), collections.Counter()
    where = {}
    for path in paths:
        if not path.endswith(".rs"):
            continue
        crate = crate_of(path)
        for text, exceptions, tests, ignored, modules in (
            (before(base, path), old_exceptions, old_tests, old_ignored, old_modules),
            (after(path), new_exceptions, new_tests, new_ignored, new_modules),
        ):
            source = Source(text)
            for attribute, item in source.exceptions:
                key = (crate, normal(attribute), f"{item} in {path}")
                exceptions[key] += 1
                if exceptions is new_exceptions:
                    where[key] = (path, attribute, item)
            for name, body, asserts in source.tests:
                tests[(crate, name)].append((path, body, asserts))
            ignored.update((crate, name) for name in source.ignored)
            modules.update((crate, name) for name in source.modules)

    added = [
        f"{show(where[key][0])}: {show(where[key][1])} on {show(where[key][2])}"
        for key in sorted(new_exceptions_of(old_exceptions, new_exceptions))
    ]
    removed, changed = [], []
    for key, olds in sorted(old_tests.items()):
        news = new_tests.get(key, [])
        for path, _, _ in olds[len(news) :]:
            removed.append(f"{show(path)}: test {show(key[1])} removed or renamed")
        if news and not collections.Counter(b for _, b, _ in olds) <= collections.Counter(
            b for _, b, _ in news
        ):
            changed.append(f"{show(news[0][0])}: test {show(key[1])}")
            if sum(n for _, _, n in news) < sum(n for _, _, n in olds):
                removed.append(f"{show(news[0][0])}: test {show(key[1])} has fewer assertions")
    removed += [
        f"{crate}: test {show(name)} is now ignored"
        for crate, name in sorted(new_ignored - old_ignored)
    ]
    removed += [
        f"{crate}: {show('mod ' + name + ';')} is gone, so its file may not be compiled"
        for crate, name in sorted(old_modules - new_modules)
    ]
    return (
        [
            ("New exceptions and switched-off code", added),
            ("Changed rule files", [show(p) for p in rules]),
            ("Tests removed, weakened, ignored or no longer compiled", removed),
        ],
        changed + [f"{show(p)}: test file" for p in test_files if p.endswith(".rs")],
    )


def main(argv):
    args = [a for a in argv[1:] if a != "--fail-if-any"]
    if len(args) > 1:
        sys.exit(__doc__)
    base_ref = args[0] if args else "origin/main"
    top = git("rev-parse", "--show-toplevel").strip()
    os.chdir(top)
    base = git("merge-base", base_ref, "HEAD").strip()
    groups, changed_tests = compare(base)

    total = sum(len(items) for _, items in groups)
    print("## Ways around the rules\n")
    if total:
        print(f"EXCEPTIONS: {total} found. This change waits for the owner.")
    else:
        print("EXCEPTIONS: none.")
    for title, items in groups:
        if items:
            print(f"\n### {title}\n")
            print("\n".join(f"- {item}" for item in items))
    if changed_tests:
        print("\n### Existing tests and helpers whose code changed (for review, not counted)\n")
        print("\n".join(f"- {item}" for item in changed_tests))
    return total


if __name__ == "__main__":
    fail_if_any = "--fail-if-any" in sys.argv[1:]
    found = main(sys.argv)
    sys.exit(3 if fail_if_any and found else 0)
