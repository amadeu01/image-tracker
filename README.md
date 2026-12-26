<p align="center">
  <img src="assets/banner.svg" alt="image-tracker — bar path tracking for lifters" width="880"/>
</p>

<p align="center">
  <a href="https://github.com/amadeu01/image-tracker/actions/workflows/ci.yml?query=branch%3Amain"><img alt="CI" src="https://github.com/amadeu01/image-tracker/actions/workflows/ci.yml/badge.svg?branch=main"></a>
  <a href="https://github.com/amadeu01/image-tracker/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/amadeu01/image-tracker"></a>
  <a href="LICENSE"><img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-green.svg"></a>
  <img alt="Rust" src="https://img.shields.io/badge/rust-2021-orange.svg">
  <img alt="Status" src="https://img.shields.io/badge/status-active-brightgreen.svg">
  <img alt="Tests" src="https://img.shields.io/badge/tests-passing-brightgreen.svg">
  <a href="https://amadeu01.github.io/image-tracker/"><img alt="Website" src="https://img.shields.io/badge/site-github%20pages-4f8fe8.svg"></a>
  <a href="docs/theory.md"><img alt="Docs" src="https://img.shields.io/badge/docs-theory.md-blue.svg"></a>
</p>

# image-tracker

Track your barbell from a phone video. **image-tracker** takes an ordinary MP4 of a squat, deadlift or bench press, follows the bar frame by frame, and gives you:

- 📈 **Bar path** — the bar's trajectory drawn over your video
- ⚡ **Velocity in m/s** — real units, calibrated from the known diameter of your plates (one click on each plate edge)
- 🔁 **Rep breakdown** — eccentric/concentric phases, depth, peak & mean concentric velocity (the numbers VBT devices sell you)
- 📊 **CSV/JSON export** — plot it, spreadsheet it, feed it to your coach

No special hardware. No subscription. A tripod, your phone, and `ffmpeg`.

<p align="center">
  <a href="https://amadeu01.github.io/image-tracker/guide.html#results-screen"><img src="site/assets/video/guide-results.jpg" alt="The app after tracking: the bar path over the video, the rep table and a card that says 8 reps in 31.1 s" width="880"/></a>
</p>

**[Download the latest release](https://github.com/amadeu01/image-tracker/releases/latest)** (macOS on Apple Silicon, Linux x86_64) · **[App manual with videos](https://amadeu01.github.io/image-tracker/guide.html#first-video)** · **[Command line manual](https://amadeu01.github.io/image-tracker/guide.html#cli)** · **[Troubleshooting](https://amadeu01.github.io/image-tracker/guide.html#troubleshooting)**

## New in 0.9.1

- **Squats with a pause count.** With squat chosen or named, a stop of up to 10 seconds at the bottom no longer loses the rep.
- **Fewer false reps.** Choose squat or bench press, and stepping back from the rack or picking up the phone mostly no longer counts.
- **A lost bar is noticed more often.** The path then has a gap. Before, it went on along the background more often. The card says if the bar was found again.
- **A closer path.** On our two hand-labelled videos the mean error went from 3.7 to 0.7 and from 3.3 to 1.6 pixels, over the places where both versions have a point.

From 0.9.0:

- **One card says what to do.** It sits beside the video and always shows the next step.
- **Every problem has a way out.** When the bar is lost, a video does not open or a file cannot be saved, the card says why and which button helps.
- **Save somewhere else.** If the app cannot write next to your video, you choose another folder. It asks before it replaces files there.

From 0.8.0:

- **It finds the bar.** The app looks for the plate, puts a ring on it and asks you to confirm.
- **Squat, deadlift and bench press.** Reps are counted by the rules of the lift. The app suggests squat or deadlift; you choose bench press by hand.
- **Live panel.** Reps and speed appear while the app follows the bar.
- **Better results.** Velocity loss, a chart and a clip of each rep.

**Check the count against your video.** The app can start after your first rep or lose the bar. Bench press was tried on only two videos so far. [What we measured](https://amadeu01.github.io/image-tracker/guide.html#counts).

## The window

One card beside the video says what to do next, and what to do when something goes wrong.

| Find the bar | Set the scale | Track |
| --- | --- | --- |
| [![The app with a ring on the plate and a card that asks: Is this your bar?](site/assets/video/guide-find.jpg)](https://amadeu01.github.io/image-tracker/guide.html#find-bar) | [![Clicking the edges of a plate, with a card that asks for the bottom edge](site/assets/video/guide-calibrate.jpg)](https://amadeu01.github.io/image-tracker/guide.html#calibrate) | [![Tracking, with a card that says 4 reps so far](site/assets/video/guide-track.jpg)](https://amadeu01.github.io/image-tracker/guide.html#track) |

Faces and parts of the gym are pixelated for privacy.

## Why

Velocity-based training tools (GymAware, Vitruve, …) are accurate but expensive, and phone apps lock your own lifting data behind subscriptions. The physics here is simple: a fixed camera, a known length in frame (a plate is a standard size), and decent tracking. That's a weekend of Rust, not a $500 device.

## How it works

1. **Open your video** — a native window (egui) lets you scrub to the frame where the bar is visible.
2. **Place a seed** — click the bar (or a colored marker on the sleeve, if you filmed with one). Or let the app propose it: it searches the clip for the moving plate, names the lift (squat / deadlift / unknown) and shows a ring for you to accept ("Yes, that's my bar") or reject ("Not the bar").
3. **Calibrate** — click both edges of a plate; competition plates are 450 mm (or type any known length).
4. **Track** — a template (ZNCC) or color tracker follows the bar; short occlusions are coasted over and flagged. After a longer one the app looks for the bar by itself around the last position, and the path has no points until it finds it; untick **Search on by itself after a loss** to be asked to click on the bar instead.
5. **Get results** — overlay video with the traced path + legend, and CSV/JSON of positions & velocities.

Headless: `track <video> --out <dir>` with **no seed** does the same search itself and prints `lift:`, `seed proposal:` and `UNVERIFIED` (nobody confirmed it); it writes `<stem>.run.json` beside the exports, and `grade --manifest groundtruth/clips.json --clip v5` checks the lift type and rep count against hand-entered expectations. Details in [RUNNING.md](RUNNING.md).

**Auto detection is new and not yet validated against hand labels.** It was tuned on four clips (two squats, two deadlifts); bench press is never auto-detected; the proposed Bar Point is the plate hub centre, which may sit a little off the true bar tip. Treat an `UNVERIFIED` run as a suggestion.

Bonus: the **Marker Color Advisor** analyses your video's palette and tells you which marker color would stand out best in your gym for next time.

## Status

Core tracking (dual-template ZNCC + motion model, single-ROI precomputed ZNCC, color & circle trackers), the dark-mode VBT desktop workspace (`egui`/`eframe` with off-thread frame decoding, per-rep clip loop, velocity-loss chart, and burned-in rep-clip overlays), CLI tools (`track`, `compare`, `grade`, `advise`), ground-truth accuracy grading (milestone 17 — graded against `groundtruth/`: within 0.1 plate-dia, 85% on `v3` (11 of 13 labels, the other two not covered by the run; mean error 0.7 px) and 100% on `v4` (10 of 10; mean error 1.6 px)), and the architecture remediation milestone (20.1–20.5) are in release 0.9.1. New in 0.9.1: a pause at the bottom no longer loses a squat, a movement that goes too far sideways is no squat or bench press rep, and when the bar gets lost, the spot that looks most like it takes its place much less often, and the path has a gap instead ([PLAN 17.7](PLAN.md)). It can still happen, and without a word: check the path against the video. Since 0.9.0 one card says what to do and explains every problem. Since 0.8.0 the app also finds the bar without a Seed, names a squat or a deadlift, and counts reps by the rules of the chosen lift ([design spec](docs/superpowers/specs/2026-10-28-auto-lift-detection-design.md)). This is not yet checked against hand labels, and bench press was tried on only two videos.

🌐 **Project website & interactive VBT preview:** [amadeu01.github.io/image-tracker](https://amadeu01.github.io/image-tracker/) (source under [`site/`](site/)). See [docs/design/tracking-audit-2026-07-21.md](docs/design/tracking-audit-2026-07-21.md) for the tracking-correctness audit writeup, [PLAN.md](PLAN.md) for the live task board, and [CONTEXT.md](CONTEXT.md) for the project's ubiquitous language. Manual smoke-test results are logged under [docs/smoke/](docs/smoke/).

## Requirements

- Rust (stable), only to build it yourself
- `ffmpeg` and `ffprobe` on your `PATH` (decode/encode is done via subprocess — see [ADR 0001](docs/adr/0001-shell-out-to-ffmpeg.md))

See [RUNNING.md](RUNNING.md) for full run/install instructions (dev, end user, `cargo install`) and a manual test script used to validate releases.

```bash
git clone https://github.com/amadeu01/image-tracker.git
cd image-tracker
cargo test        # all workspace tests
cargo run -p tracker-app -- path/to/video.mp4
```

## Architecture

Cargo workspace, ports-and-adapters with a light DDD core:

```
crates/
├── tracker-core   # pure domain — ZERO dependencies, 24 flat modules
│   ├── geometry       # Point, Frame                      ← value objects
│   ├── patch          # grayscale patch & ROI extraction
│   ├── metric         # CorrelationMetric trait, ZNCC     ← port
│   ├── preprocessor   # GaussianBlur/Median filters ahead of matching
│   ├── tracker        # Tracker trait + TemplateTracker   ← port + impl
│   ├── color          # HSV color model learned from a Seed patch
│   ├── color_tracker  # HSV threshold + centroid tracker for physical Markers
│   ├── color_advisor  # scene hue histogram + high-contrast marker suggestion
│   ├── circle_tracker # Hough rim circle-fit tracker (documented baseline)
│   ├── motion         # Track constant-velocity prediction & reachability gate
│   ├── session        # TrackingSession state machine: gap coasting, reseed, Lost
│   ├── tuning         # shared default tracking thresholds & window sizes
│   ├── calibration    # pixel↔metric scale from a known plate length
│   ├── smoothing      # moving-average positional smoothing
│   ├── velocity       # central-difference kinematics (px/s or m/s)
│   ├── rep            # eccentric/concentric phase segmentation
│   ├── rep_metrics    # per-rep depth, peak speed & mean concentric velocity
│   ├── accuracy       # ground-truth grading against Bar Point labels
│   ├── overlay        # burned-in bar path & rep-bottom tick renderer
│   ├── export         # dependency-free CSV/JSON serialization
│   ├── suggest        # tracker-type suggestion from a seed patch
│   ├── frame_source   # FrameSource trait                 ← port
│   ├── video_sink     # VideoSink trait                   ← port
│   └── bar_path       # BarPath AGGREGATE, rational-fps Timebase
└── tracker-app    # adapters — ffmpeg subprocess IO, egui UI, workers, CLI
    ├── app/           # egui presentation (state/{jobs,review,session}, results/*, panels)
    ├── tracking/      # tracking worker thread, run loop, reducer & config
    ├── *_worker.rs    # dedicated threads owning a resource (decode, thumbnails)
    ├── *_job.rs       # one-shot background work (overlay & rep-clip export)
    ├── bench/         # 7-strategy shootout benchmark (compare)
    ├── grade.rs       # CLI ground-truth accuracy grader
    └── ffmpeg_*.rs    # subprocess adapters behind the core's ports
```

**The one rule: dependencies point inward.** `tracker-core`'s
`[dependencies]` table is empty and stays empty, so the compiler makes it
impossible for domain code to reach for `egui`, `serde` or the filesystem.
Everything crosses the boundary through four dependency-free traits —
`FrameSource`, `VideoSink`, `CorrelationMetric`, `Tracker` — which is why the
domain tests are pure: they run quickly, with no `ffmpeg` on the `PATH`.

`BarPath` is the single aggregate root, and it is the seam of the whole system:
everything left of it is tracking, everything right of it (reps, velocities,
overlay, CSV/JSON, the accuracy grade) is a pure function of it.

📐 **[docs/architecture.md](docs/architecture.md)** has the full picture — module
dependency graph and data-flow diagrams (Mermaid), the layer table, how DDD is
applied (and deliberately *not* applied), naming conventions that encode the
concurrency model, and the live structural-debt list from the latest
architecture audit.

🧭 **[docs/code-map.md](docs/code-map.md)** is the guided tour for reading the
code — the mental model, how the GUI talks to the core over a channel, the
tracking state machine, the algorithm box by box (search → ZNCC → trust → bar
path → velocity → reps), and an "I want to change X, open Y" navigation table.
Start here if you're new.

The reasoning behind the pipeline — decode/grayscale/matching/gap/smoothing/velocity/rep
stages, why ZNCC and dual-template tracking, noise sources and filter theory — is
written up in [docs/theory.md](docs/theory.md). For a per-strategy deep-dive
(Template/ZNCC, Color model, Gaussian/Median filters — each with an ELI5
paragraph, the actual math, the Rust implementation walkthrough, and a worked
numeric example, plus what the "Test strategies" benchmark measures), see
[theory.md §7, "Strategy deep-dive"](docs/theory.md#7-strategy-deep-dive). For
the physiology and evidence behind the velocity numbers themselves (why
velocity, which variable, loss-threshold ranges, where a phone camera sits
among VBT instruments), see
[theory.md §9, "The sports science behind the numbers"](docs/theory.md#9-the-sports-science-behind-the-numbers-vbt).

Domain language lives in [CONTEXT.md](CONTEXT.md) — every term there appears
verbatim as a Rust type, field or test name, and adding a concept means adding
it to CONTEXT.md in the same commit. Architectural decisions are recorded in
[docs/adr/](docs/adr/); the render-loop rules in
[docs/gui-threading.md](docs/gui-threading.md).

### Correctness & accuracy

All five of the tracker's own metrics — tracked %, gaps, reseeds, mean
score, mean jitter — measure its *self-confidence*, not whether it's
actually on the bar; a confident false lock onto rack steel maximises every
one of them. The `grade` CLI subcommand instead scores an exported run
against hand-labelled ground truth (see [groundtruth/README.md](groundtruth/README.md)
and [PLAN 17.1](PLAN.md)).

On the two labelled clips the tracker is within 0.1 plate diameters (45 mm) of
the bar at 11 of 13 labels on `v3`, with a mean error of 0.7 px over them, and at 10
of 10 on `v4`, with 1.6 px. The path has no point at the other two labels on `v3`: the
bar was lost before them and not found again. A match counts only if it was
at the bar in the last picture and if its place looked different before the bar
came. Otherwise the bar is missing: that is a gap in the path, and after a longer
one the app goes on only with a click on the bar, or with a strong match that still
looks a little like the Seed.

This makes a wrong path much rarer, not impossible. On `v1`, tracked from the label
on frame 737, the point is later on the rack, on a knee and on the machines behind
them, without a gap, and a rep is counted that nobody did. So check the path against
the video.

The image below shows an earlier step, task 17.3 of the milestone 17 audit: left,
the tracker walks off the bar towards the rack; right, the same clip with the
anchor veto of 17.3 holds the bar through the whole set. The veto is off by
default since task 17.7, because it could also reject the bar itself.

<p align="center">
  <img src="docs/design/17.3-veto-before-after.png" alt="Before/after the 17.3 anchor-veto fix: left drifts onto the rack, right holds the bar" width="720"/>
</p>

## Contributing

Contributions welcome! The project is built strictly test-first:

1. Pick a `todo` task from [PLAN.md](PLAN.md) (tasks are sized S/M — anything bigger gets split first).
2. TDD it: one failing test → minimal code to green → refactor. Tests target public behavior, never internals.
3. No `unwrap()` outside tests. `tracker-core` stays dependency-free. GUI changes must obey the [GUI threading rules](docs/gui-threading.md) — never block the eframe `update` thread (no synchronous decode/subprocess/dialog in the render loop).
4. Use the vocabulary from [CONTEXT.md](CONTEXT.md) in names and tests; if you introduce a term, add it there. Know which layer you're in — [docs/architecture.md](docs/architecture.md) §3 has the dependency rule and §5 the file/naming conventions.
5. Changing tracking behaviour? Prove it by **grading against ground truth**, not by watching a self-reported metric improve — see [docs/architecture.md §5](docs/architecture.md#5-how-the-code-is-organised).
6. Update your task's status row in PLAN.md in the same commit, and open a PR.

Found a bug or have a video the tracker chokes on? Open an issue with the clip (or a few frames) attached.

## License

[MIT](LICENSE) © Amadeu Cavalcante Filho
