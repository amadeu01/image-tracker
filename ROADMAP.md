# Roadmap

Features we've agreed on but deliberately deferred, so nothing gets lost. Near-term work lives in [PLAN.md](PLAN.md); this file is the longer horizon. When an item graduates, it moves into PLAN.md as sized tasks and gets a link here.

## Near-term (graduated to [PLAN.md](PLAN.md))

*(Note: the original v1 polish backlog — Review state + Results panel, stop-at-EOF fix, lost-object honesty, in-app calibration guidance, thumbnail filmstrip, live phase counter, velocity-loss chart, and per-rep clip overlays — shipped across Milestones 10, 13, 15, 17, 18.1, and 19.)*

- **Auto lift detection & unseeded bar finding** ([design spec](docs/superpowers/specs/2026-10-28-auto-lift-detection-design.md)): whole-frame plate detection, automatic `SeedProposal` with GUI confirm/reject, and lift-aware rep segmentation (squat, deadlift, bench press).
- **Results dashboard from existing exports** (PLAN 16.3 / 16.4): open `<video>.csv` / `.json` / `.reps.json` directly in the GUI without re-tracking, plus 2D bar-path and full-set velocity-vs-time plots.
- **Off-thread file dialog & `ffprobe` on video open** (PLAN 18.2) and live in-progress path polyline while tracking (PLAN 15.5).

## Post-v1

- **Session history**: persist tracked sessions (`~/.local/share/image-tracker/sessions/`), re-open past results without re-tracking, compare sets over time.
- **Export file dialogs** (choose destination/name) as alternative to auto-write next to source.
- **End-of-set detection**: auto-trim tracking noise after the bar is racked (known limitation from 3.6 review).
- **Burned-in text on overlay video** (rep numbers, velocity) — needs font rendering; currently ticks/lines only.
- **Joint/pose tracking** (hip, knee, ankle angles) as a new `Tracker` via ONNX pose models — original phase-2 idea from the first grilling session.
- **Perspective correction** for non-perpendicular camera angles.
- **Non-square pixels**: the decoders ignore a video's sample aspect ratio, so a clip with non-square pixels is shown and measured stretched (rare in phone footage).
- **Self-hosted runner GUI smoke** in CI (PLAN 9.5, security prerequisites documented).
- **cargo-dist / homebrew tap** distribution polish (PLAN 7.3).
- **Sentry/Datadog telemetry layer** — slot into the existing `tracing` Layer stack.
- **Bar-only velocity zones / VBT targets**: configurable velocity thresholds with visual feedback per rep.
- **Full strategy parameter sweep / auto-tune** (beyond milestone 11's fixed-matrix `compare`): search over filter params + thresholds per video.
- **CLAHE / histogram equalization preprocessor**: deliberately skipped in milestone 11 (ZNCC is already contrast-invariant — see docs/theory.md); revisit only if a tracker that isn't contrast-invariant lands.
- **User-facing "how it works" explainer** (blog-style distillation of docs/theory.md).
