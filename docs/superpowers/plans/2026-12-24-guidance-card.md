# Guidance Card Implementation Plan

> **For agentic workers:** implement task by task, test first, one commit per task.

**Goal:** One card tells the person what to do next and explains every error.

**Architecture:** A pure function turns `TrackerApp`/`AppState` into a `Guidance`
value. One module draws it and returns the pressed `GuidanceAction`, which
`TrackerApp` carries out. Nothing outside `app/guidance/` writes user-facing guidance.

**Tech Stack:** Rust, egui (existing versions). No new dependencies.

**Spec:** docs/superpowers/specs/2026-12-24-guidance-card-design.md

## Global Constraints

- Texts exactly as in the spec's table; numbers and times come from the state.
- `scripts/check.sh` passes. No `#[allow]`, no new `#[expect]`, no skipped test.
- Tests of the old banner are rewritten to check the same behaviour in the card, not dropped.
- `tracker-core` unchanged.
- No file or network access and no waiting on the UI thread (`docs/gui-threading.md`).
- Colours readable in light and dark (contrast tests in `palette.rs`), never colour alone.

## Review Focus

- Two problems at once (files not saved and no scale): both visible, the worse one is the card.
- An error from an earlier video or run is gone once a new one starts.
- A very long file name or error text stays inside the panel at 900x600.
- A video opened badly while another one is loaded: the loaded one stays usable.
- Choosing a folder that can't be written either: the card comes back with the new error.

### Task 1: The pure guidance

**Files:** create `app/guidance/mod.rs`, `app/guidance/tests.rs`.

**Produces:**
```rust
pub enum Kind { YourTurn, Working, CheckThis, Stopped, Done }
pub struct Guidance { pub kind: Kind, pub title: String, pub text: String, pub steps: Vec<String>,
    pub buttons: Vec<(String, GuidanceAction)>, pub technical: Option<String>, pub progress: Option<f32>,
    pub command: Option<&'static str>, pub also: Vec<Check> }
pub struct Check { pub title: String, pub button: Option<(String, GuidanceAction)>, pub technical: Option<String> }
pub(super) fn guidance(app: &TrackerApp) -> Guidance
pub(super) fn steps(app: &TrackerApp) -> [Step; 4]   // label, StepState { Todo, Current(Kind), Done, Skipped }
```
`GuidanceAction` has one variant per different button in the spec's table.

- [ ] One failing test per row of the table (kind, title, text, button labels), built with the helpers in `state/test_support.rs`.
- [ ] Tests for the order of importance, for `also`, and that raw error text appears only in `technical`.
- [ ] Implement; run `cargo test -p tracker-app guidance`; commit.

### Task 2: Draw it, and remove the old places

**Files:** create `app/guidance/card.rs`, `app/guidance/step_strip.rs`; modify `app/mod.rs`,
`side_panel.rs`, `bottom_bar.rs`, `palette.rs`, `video_panel.rs`; delete `banner.rs` and `banner_text`.

- [ ] Failing window tests (as in `late_proposal_tests.rs`): the card is the first thing in the panel in every state; each button does its action; the video's rectangle is the same before and after a message; the panel does not overflow at 900x600 with a 300-character error.
- [ ] Implement. Buttons at least 28 px high, main button first and filled, icon and word for each kind. The lift choice stays in the card below.
- [ ] Rewrite the old banner tests for the card; commit.

### Task 3: New behaviour

**Files:** `state/session.rs`, `state/jobs.rs`, `state/rewrite.rs`, `state/review.rs`, `export_job.rs`, `app/mod.rs`, `thumbnail_panel.rs` or `bottom_bar.rs`.

- [ ] Test and implement, one by one: scale mode ends after a valid second click; a click on the lost bar continues the run; Try again for opening; next picture; Try again for saving; Choose another folder (native dialog as for opening a video, `AppState::set_export_folder(PathBuf)`, all six files and the rep clips go there); Start earlier; Go to the first lost moment; "Bar lost" marks on the timeline.
- [ ] Commit per behaviour.

### Task 4: Docs in the repo and pictures

- [ ] Update `docs/architecture.md`, `docs/code-map.md`, `CONTEXT.md` where they name the banner or the Guide card.
- [ ] Take pictures of the real window for: no video, bar found, first and second scale click, scale set, tracking, bar lost, results, no squats found, not saved, ffmpeg missing; light and dark, 1280x820 and 900x600. Look at each one and fix what is cut off or unclear.
