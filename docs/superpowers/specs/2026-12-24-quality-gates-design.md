# Mutation testing and stricter Clippy

Date: 2026-12-24. Asked for by the owner ("use mutant test and rust clippy"), who
is asleep: "use other agents to judge your calls". Decisions are the agent's calls,
corrected after another agent judged them.

## Intent

Most code here is written by AI agents. The owner: "the mutant and clippy is to
catch LLM errors and avoid LLM to introduce regressions or new problems".

So the checks have to stop an agent that is wrong but sure of itself, tell it
plainly what to fix, and show the owner when an agent went around a rule instead
of fixing the code. Readable code matters for the same reason: the owner and the
next agent must be able to check it.

## Facts

- `tracker-core`: 260 tests in under 1 s, no files, no other programs.
- `tracker-app`: 456 tests, 15 to 30 s, start ffmpeg and measure real time.
  cargo-mutants warns that tests depending on outside state give wrong answers.
- `main` has no `unwrap()`, `panic!`, `todo!` or `dbg!` outside tests, 5 `expect()`,
  16 functions over 100 lines, and 2 functions over Clippy's complexity limit.
- Checks on a pull request take about 90 s today.

## Decisions

1. **Clippy rules in `Cargo.toml`** (`[workspace.lints]`), so that an editor, a
   terminal and CI agree. Denied now: `unwrap_used`, `expect_used`, `panic`, `todo`,
   `unimplemented`, `unreachable`, `dbg_macro`, with tests allowed through
   `clippy.toml`. **Left out for now**: the small readability rules
   (`redundant_closure_for_method_calls`, `manual_let_else`, `match_same_arms`,
   `wildcard_imports`, `semicolon_if_nothing_returned`, `needless_pass_by_value`).
   Their fixes are spread over many files, so they come after the other large
   branch that is open now is merged, to avoid conflicts with it.
2. **Long functions**: `too_many_lines` is denied, and the functions that break it
   today get an `#[expect]` with a reason. New ones cannot be added, and the
   compiler says when an exception is no longer needed. Splitting the old ones is
   later work, a few at a time. This rule **comes in its own pull request**
   (`chore/long-functions`): it adds many exceptions, so it waits for the owner,
   and the other rules do not have to wait with it.
3. **Mutation testing on pull requests**: only on changed lines. A missed mutant in
   `tracker-core` fails the check **when it is not already missed on the base**.
   In `tracker-app` it is only reported, because those tests depend on ffmpeg and
   on time. (The recommended option shown to the owner, who explained the purpose
   but did not name an option.) When a pull request changes tests of the core, the
   whole matching source file is mutated, because a weakened test shows up only
   there.
   - *Already missed on the base*: when a mutant is missed, the functions with a
     miss are mutated whole, both as they are now and as they are on the base
     commit, so that like is compared with like: comparing changed lines with more
     than that hid new misses behind old ones. Whole files were too slow for a
     pull request (one of them has 771 mutants). A mutant with no known function
     takes its whole file. The base results are cached by that commit. Misses are
     matched by file, function and replacement, not by line number, and duplicates
     are counted.
     Why: the first full run found hundreds of old misses, so a file rule without
     this would fail every pull request that touches a core test, for gaps it did
     not make. Why not a committed list of known misses: it would be a list of
     exceptions that an agent could add to.
   - *A mutant that hangs the tests is reported, not failed.* A hang does get
     noticed, and nobody could write a test that clears it, so failing on it
     would block every later change to that file. The time limit of the whole
     job still fails.
4. **The whole of `tracker-core`** runs once a week and on demand, and only reports.
   It is split into 8 parts that run side by side, so that none comes near the six
   hours GitHub allows a job.
5. A mutant that changes nothing real is skipped only in `.cargo/mutants.toml`, with
   a reason: one place to read, not attributes all over the code. The list of
   exceptions shows such an attribute too.
6. The tool version is pinned.
7. **Going around a rule is visible.** `#[allow]` is denied; an exception has to be
   an `#[expect(..., reason = "...")]`, which fails once it is not needed. A check
   lists at the top of the pull request's CI summary: new exceptions, new skipped
   mutants, `#![allow]` lines, changed rule files, and tests that were removed or
   ignored. The list is made by the script as it is on `main`, not by the copy in the
   pull request, so a change to the script does not hide itself. Owner's decision: a pull request with anything on that list waits
   for the owner. Agents may open it, not merge it. The job that makes the list is
   red when the list is not empty, so that an agent that looks only at colours stops
   too. It must **not** become a required check: the owner merges those pull
   requests, and a required red check would stop that.
8. **One command for agents**, `scripts/check.sh`, runs everything that CI checks,
   the changed-lines mutation test included. `CLAUDE.md` says to run it before
   calling work done, to fix a missed mutant with a test of the behaviour and not
   with a skip, and never to weaken a rule or delete a test to get a pass. The
   `CLAUDE.md` lines are a separate pull request that waits for the owner.
9. **The accuracy check runs on pull requests too**, not only after a merge. It
   takes 4 to 6 minutes on GitHub and is the only check that sees worse tracking on real video.
10. **`tracker-core` may not gain a dependency.** CI fails if it does.
11. `main` is protected (done, agreed by the owner): pull requests with passing
    checks only.

## What still gets through

- **`cfg!(test)`**, the macro: code can behave one way under test and another in
  the program, and the list does not see it (it reads attributes).
- **`process::exit` in a test** ends the test program with whatever code it is
  given. With 0, the tests after it never run and the run counts as passed.
- **An early `return` in a test** skips its assertions. They are still there to be
  counted, so it shows only as a changed test.
- **A test weakened outside the file it tests mutates nothing**: under a crate's
  `tests/`, or in another source file. `recorded_paths.rs` and
  `recorded_circles.rs` in `crates/tracker-core/tests/`, with their data, hold the
  rules for naming lifts and counting reps: **a change there has to be read by a
  person.** The list counts changed data there as a changed rule, and names every
  changed Rust file, below "Existing tests and helpers whose code changed".
- **A changed constant has no mutants**, so the check tests nothing there and says
  so. Only a test that pins the value notices it.
- **Mutants are matched without line numbers.** Fixing one old miss while adding
  another of the same kind in the same function still passes.
- **A weaker test that keeps its number of assertions** is not counted by the
  list: a wider limit (a tolerance from 1 px to 50 px), or a test of the app that
  compares a value with itself. It shows only under "Existing tests and helpers
  whose code changed", so that part has to be read, not skipped.
- **A helper inside `src`** that tests compare with, but that is no test itself,
  can be made to accept everything without showing on the list.
- **`.github/workflows/ci.yml` can switch the list off**: GitHub runs the copy in
  the pull request. Any change under `.github/` has to be read.
- **A pure rename or move of poorly tested code fails `mutants`**: its old misses
  have new names. What to do: add tests for the renamed code in the same pull
  request. The check is not required today. If it becomes required, it stops the
  owner too, because the branch protection includes admins.

## Approaches

- A. Block in the core, leave the app out. **Picked.**
- B. Report only. Nothing gets in the way, and nobody reads it.
- C. Block everywhere. Drawing code and ffmpeg tests would give false alarms.

## How we know it works

- A pull request with a deliberately untested change in the core fails; with a test
  it passes. A change only in the docs is not slowed down.
- Tried against real agent mistakes: bugs fixed on 24 December are put back one at
  a time, and we record which check notices each one, and which none does.
- The first full run on the core is done, its missed mutants are listed, and the
  ones that point at real gaps in rep and speed maths get tests.
