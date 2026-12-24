# Mutation testing and stricter Clippy

Date: 2026-12-24. Asked for by the owner ("use mutant test and rust clippy"), who
is asleep: "use other agents to judge your calls". Decisions are the agent's calls.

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
   terminal and CI agree. Denied now: `unwrap_used`, `panic`, `todo`, `dbg_macro`,
   with tests allowed through `clippy.toml`. Also the small readability rules that
   need under 15 fixes each: `redundant_closure_for_method_calls`,
   `manual_let_else`, `match_same_arms`, `wildcard_imports`,
   `semicolon_if_nothing_returned`, `needless_pass_by_value`.
2. **Long and complex functions**: `too_many_lines` and `cognitive_complexity` are
   denied, and the functions that break them today get an `#[expect]` with a
   reason. New ones cannot be added, and the compiler says when an exception is no
   longer needed. Splitting the old ones is later work, a few at a time.
3. **Mutation testing on pull requests**: only on changed lines. A missed mutant in
   `tracker-core` fails the check. In `tracker-app` it is only reported, because
   those tests depend on ffmpeg and on time. (The option shown to the owner.)
4. **The whole of `tracker-core`** runs once a week and on demand, and only reports.
5. A mutant that changes nothing real is skipped in `.cargo/mutants.toml` or with
   an attribute, always with a reason.
6. The tool version is pinned.
7. **Going around a rule is visible.** `#[allow]` is denied; an exception has to be
   an `#[expect(..., reason = "...")]`, which fails once it is not needed. A check
   lists at the top of the pull request's CI summary: new exceptions, new skipped
   mutants, changed rule files, and tests that were removed or ignored. It only
   lists them. It cannot tell a good reason from a bad one; the owner can.
8. **One command for agents**, `scripts/check.sh`, runs everything that CI blocks
   on, the changed-lines mutation test included. `CLAUDE.md` says to run it before
   calling work done, to fix a missed mutant with a test of the behaviour and not
   with a skip, and never to weaken a rule or delete a test to get a pass.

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
