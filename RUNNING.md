# Running image-tracker

This document covers how to run image-tracker as a developer or as an end user,
how to install it, how to hand it to someone else, and a manual test script
used to validate builds by hand before a release.

## Prerequisites

- **Rust (stable)** — only needed if you're building from source. Install via
  [rustup](https://rustup.rs/).
- **`ffmpeg` and `ffprobe` on your `PATH`** — image-tracker shells out to both
  for video decode/encode and metadata probing (see
  [ADR 0001](docs/adr/0001-shell-out-to-ffmpeg.md)). Needed whether you build
  from source or run a downloaded binary.

  ```bash
  # Debian/Ubuntu
  sudo apt install ffmpeg

  # Arch/Manjaro
  sudo pacman -S ffmpeg

  # macOS (Homebrew)
  brew install ffmpeg
  ```

  Verify with `ffmpeg -version` and `ffprobe -version`.

## Run as a developer

Clone the repo, then run from the workspace root:

```bash
git clone https://github.com/amadeu01/image-tracker.git
cd image-tracker
```

### GUI

```bash
cargo run -p tracker-app -- path/to/video.mp4
```

Opens the egui window on the given video, ready for seed placement,
calibration, and tracking (see the manual test script below for the
walkthrough).

The video path is optional (task 10.5): `cargo run -p tracker-app` with no
arguments opens straight to an empty-state window ("Open a video to begin").
Use the **Open video…** toolbar button, the **Ctrl+O** shortcut, or the
`video-path` argument to load one — all three go through the same code path,
so opening a second video mid-session resets the workspace (seed,
calibration, tracking run) exactly the way a fresh launch on that video
would.

#### Auto bar finding in the GUI

When a video opens (and no Seed exists yet), the app searches for the bar in
the background; the window stays responsive.

1. The card at the top of the side panel reads **"Looking for your bar"**, with
   a progress bar and a **Cancel** button. Cancelling (or placing a seed by
   hand) stops the search and returns to manual seeding. **Place Seed** in the
   toolbar, or **Move the bar** while you set the scale, asks for the bar once
   more; there **Keep the bar** leaves it where it is and **Search again** removes
   it and starts the search.
2. If it finds a moving plate, the card asks **"Is this your bar?"** and a ring
   is drawn on the frame at the proposed spot, with a label that says how sure
   the app is and which lift it sees. Nothing is a Seed yet. If you were
   already doing something else (scrubbing, setting the scale, placing a seed),
   the picture stays where it is and the card says **"The app found a bar"**
   and offers **Show the bar** first.
   - **Yes, that's my bar** makes the proposal the Seed (jumping to its frame)
     and keeps the lift type for rep counting. Then set the scale and track.
   - **Not the bar** discards it and arms click-to-seed.
3. If the lift is unknown the card then asks **"Which lift is this?"**. If
   nothing is found (or the clip length is unknown) it says **"Click the end of
   your bar"**.

While the search runs, Track and the benchmark are refused. While a track is
running or paused by you, clicking a new seed is refused too; after the
tracker loses the bar (the reseed prompt) a click is accepted as before, but not
closer to the edge of the picture than the patch reaches (12 px by default, 5 px
when the run follows a colour marker): the tracker can't learn from less than a
whole patch, so the card says so and waits for another click.

**Yes, that's my bar** is offered only while the proposed bar is in view; after scrubbing,
zooming or panning away, **Show the bar** brings it back.

Status: implemented and unit-tested. The ring and its label have been
looked at on eight clips, the card on four; step 9 of the manual test script below is the
check for a new one.

### Headless CLI (`track` subcommand)

Runs the same tracking pipeline the GUI drives, without a window, and writes
overlay video + CSV/JSON exports. Useful for scripting or CI. Build/run in
`--release` — debug builds are slow enough to make a full video track
painfully.

```bash
cargo run --release -p tracker-app -- track <video> \
  [--seed-frame N --seed X,Y] [--lift squat|bench|deadlift] --out <dir> \
  [--tracker auto|template|color|circle] \
  [--filter gaussian:<sigma>|median:<k>]... \
  [--patch-radius N] [--search-radius N] [--min-score F] \
  [--update-threshold F] [--anchor-floor F] \
  [--coast-limit N] [--reacquire-min-score F] \
  [--cal x1,y1,x2,y2 --cal-length-m M]
```

Flags:

| Flag | Required | Meaning |
|------|----------|---------|
| `<video>` | yes | Positional path to the input video. |
| `--seed-frame N` | with `--seed` | Frame index to seed the tracker on. Omit both seed flags for auto mode (below). |
| `--seed X,Y` | with `--seed-frame` | Pixel coordinates of the seed point on that frame. |
| `--lift squat\|bench\|deadlift` | no | Say which lift it is: Squat, Bench press or Deadlift. Works with and without a seed, and wins over the automatic answer. Bench press was tried on only two videos so far. |
| `--out <dir>` | yes | Output directory (created if missing). |
| `--tracker auto\|template\|color\|circle` | no | Which tracker to run; `auto` (default) suggests Template or Color from the seed patch (`circle` is opt-in only). |
| `--filter gaussian:<sigma>\|median:<k>` | no | Repeatable region preprocessor applied identically to reference and candidate patches in flag order (e.g. `--filter median:3 --filter gaussian:1.5`). |
| `--patch-radius N` | no | Template tracker patch radius override (default `12`, i.e. `25×25` px). |
| `--search-radius N` | no | Search-window radius override around the predicted position, for the Template and Color trackers. Left unset, Template uses `30` and Color `25`; Circle ignores it. |
| `--min-score F` | no | Minimum correlation score to accept a match (default `0.4`). |
| `--update-threshold F` | no | Score above which the tracker refreshes its adaptive template (default `0.7`). |
| `--anchor-floor F` | no | Minimum score against the immutable original Seed patch required for a candidate to be eligible (anchor veto; off by default, `-1`: it also rejects a bar that has turned). |
| `--coast-limit N` | no | Consecutive misses tolerated before pausing (`NeedsReseed`, default `5`). |
| `--reacquire-min-score F` | no | Stricter mid-gap match score required to close an open gap and reacquire (default `0.5`). Template tracker only (this flag and its GUI slider): Color and Circle scores are on a different scale. |
| `--cal x1,y1,x2,y2` | no | Two calibration pixel points (e.g. both edges of a plate). |
| `--cal-length-m M` | no | Real-world distance between the two `--cal` points, in meters. Both `--cal` and `--cal-length-m` are needed together — if only one is given, calibration is skipped (px units used) rather than the run failing. |

When calibration is given, velocity/rep output is in m/s and meters instead
of px/s and pixels.

Headless runs have no UI to click on the bar if the tracker loses it, so on a
`NeedsReseed` pause `track` searches on around the last known tracked position,
until it finds the bar or the video ends, rather than stopping the run. The
pictures in between have no row in the files. The summary counts every such loss
once, however long it is: "N gap(s), M reseed event(s) needed" are N losses, of
which M were too long to fill in. For a run without `--seed` it also says how
often the bar was lost, and whether it was found again after the last time.

Output written to `--out/<video-stem>.{csv,json,overlay.mp4}`,
`--out/<video-stem>.reps.{csv,json}` and `--out/<video-stem>.run.json`.

#### Auto mode: no seed

Leave out **both** `--seed-frame` and `--seed` and `track` finds the bar
itself:

```bash
cargo run --release -p tracker-app -- track <video> --out <dir>
```

It samples the clip (every 4th frame), looks for plate-like circles, picks the
moving plate, names the lift, and then tracks from there. Progress goes to
stderr (`pre-pass: 10% (…)`); stdout gets three lines:

```
seed proposal: frame 0 at (178.3, 664.2), plate 196.2 px, confidence 0.84
UNVERIFIED: seed was auto-proposed; confirm or pass --seed-frame/--seed
lift: Deadlift (starts at its lowest point and rises 1.32 plate diameters)
```

- `lift:` is printed once the bar has been tracked. The plate search cannot
  see a plate that the top edge cuts off, so the whole tracked path is judged
  again. It may name a squat or a deadlift, or ask you to choose between squat
  and bench press: `lift: Squat (from the tracked path: …; use --lift to change
  it)`. When the path does not show the lift, the answer from before tracking
  stays. It never changes a lift given with `--lift`, and it needs the plate
  size, so it does not run with a manual seed. The window does the same when
  tracking ends.
- `lift:` is `Squat`, `Deadlift` or `Not chosen`, with the reason in brackets
  (bench press is never auto-detected). Deadlift reps are segmented
  pull-first, each pull is one rep, and a rep ends when the bar returns to
  the floor (with or without rest, tiny upward blips during a lowering do not
  split it). A pull at the end of the clip counts even if its lowering is cut
  off, but not while the bar is still going up at the last sample.
- `seed proposal:` is the frame, Bar Point (pixels), apparent plate diameter in
  pixels and a 0-1 confidence. Low confidence or `unknown` means: check the
  overlay, or rerun with a manual seed.
- `UNVERIFIED` is always printed: the CLI accepts the proposal without a
  human looking at it. Check `<stem>.overlay.mp4` before trusting the numbers.
- If no moving plate is found, the command exits with status 1 and
  `error: no bar could be found automatically (no moving plate-like circle);
  pass --seed-frame and --seed to track manually`. A seed given on only one of
  the two flags is a usage error (exit 2).
- A seed you give always wins: no pre-pass runs.
- An unknown lift asks you to choose one with `--lift`.

Every run writes `--out/<stem>.run.json` (auto runs print
`run info (UNVERIFIED) -> <path>`):

| Field | Meaning |
|-------|---------|
| `lift` | `deadlift`, `squat`, `bench` or `unknown` |
| `lift_reason` | why the classifier said so (also the reason for `unknown`) |
| `lift_chosen_by` | `person` (`--lift`, or chosen in the window) or `app` |
| `verified` | `false` for CLI auto runs (nobody confirmed the proposal) |
| `seed_frame` | frame the proposal was made on and tracking started from |
| `seed` | `[x, y]` Bar Point in pixels |
| `detected_plate_px` | absent for a seed placed by hand; else the apparent plate diameter in pixels, from the detections (the detector's estimate; never the grading scale, which is the owner's manifest `plate_px`) |

The export `<stem>.json` is unchanged (still a top-level array); `grade` reads
the lift from this sidecar.

The "unverified" marker lives only in the sidecar (`verified: false`) and on
stdout; the exported `.csv`, `.json` and `.reps.json` carry nothing about it.

Sidecars written before the field rename (key `plate_px`, now
`detected_plate_px`) no longer parse; regenerate them by re-running auto
tracking on the clip.

Known limit: tracking runs forward from the proposed frame, so a proposal made
late in the clip drops the reps before it. The thresholds behind auto mode
were tuned on four clips and have not yet been checked against hand labels
(see [docs/architecture.md section 6b](docs/architecture.md)).

### Other CLI subcommands (`compare`, `grade`, `advise`)

#### Strategy shootout (`compare`)

Benchmarks the filter × tracker strategy matrix across a ~200-frame segment (or
the entire remainder of the clip with `--full`), printing tracked %, gaps,
reseeds, mean score, jitter, gating notes, and a recommended winner:

```bash
cargo run --release -p tracker-app -- compare <video> \
  --seed-frame N --seed X,Y \
  [--frames 200] [--full] [--out results.json] \
  [--export-overlays] [--out-dir <dir>]
```

A strategy that fails, or tracks less than half of the frames, is never
recommended. When none processed a frame,
`compare` exits non-zero and leaves any earlier `--out` file as it was.

With `--export-overlays`, renders `<stem>.<strategy-slug>.overlay.mp4` per
strategy into `--out-dir` (or beside the source video if omitted) for visual
side-by-side inspection.

#### Grading a run: `grade`

```bash
cargo run -p tracker-app -- grade <export.csv> [<truth.csv>] \
  [--plate-px N] [--tolerance-dia F] [--manifest groundtruth/clips.json --clip v5]
```

Without `--manifest` it prints the positional accuracy against the truth CSV
(`--plate-px` default 134, `--tolerance-dia` default 0.1).

With `--manifest` and `--clip` (both, or neither) it also reads the clip's
entry in `clips.json`: `plate_px` becomes the plate diameter (an explicit
`--plate-px` overrides it; a missing or non-positive `plate_px` is an error,
there is no default), the truth CSV defaults to `groundtruth/<clip>.csv` next
to the manifest, and two run checks are printed:

| Check | PASS | MISS | UNKNOWN |
|-------|------|------|---------|
| `LIFT TYPE` | the run's `<stem>.run.json` lift equals the manifest `lift` | a different lift, or the run said `unknown` | no sidecar, an unreadable one, a lift chosen by hand, or a manual seed with no lift looked for |
| `REP COUNT` | `<stem>.reps.json` has exactly the manifest `reps` | a different count | manifest `reps` is `null` (owner has not counted yet) or no `.reps.json` |

Every report starts with `plate_px: <value> (source: manifest | --plate-px |
default 134)`, so the plate scale behind the numbers is always visible. In
manifest mode the report ends with the pass bar, judged on all labelled
visible frames (a visible label the run never covered counts as a miss, so a
late seed cannot hide the untracked part of the clip):

```
visible labels covered: 5/10 (50.0%)
pass bar: MISS (50.0% of visible labels within tolerance, need 90%)
```

The legacy `within <tol> plate-dia` line is unchanged (scored frames only).

UNKNOWN means "cannot be judged", not "wrong". The manifest is filled in by
hand; see [groundtruth/README.md](groundtruth/README.md).

Reports the percentage of visible labelled frames within `--tolerance-dia` plate
diameters (default `0.1` = 45 mm on a 450 mm competition plate), mean/max pixel
and plate-diameter error, and any false-confidence detections on occluded frames.

#### Marker Color Advisor (`advise`)

Samples frames evenly across a video, builds an HSV hue histogram of the gym
scene, and recommends physical marker tape colors with minimal background
presence:

```bash
cargo run --release -p tracker-app -- advise <video> [--top-n 3]
```

### Tests

```bash
cargo test
```

Runs the full workspace (`tracker-core` + `tracker-app` + doc-tests).

### Logging

Both the GUI and CLI print a startup banner (`tracker-app <version>
(<os>/<arch>); ffmpeg: <version>`) and the path they're logging to. Set
`RUST_LOG` to control verbosity (defaults are reasonable for normal use;
`RUST_LOG=debug` or `RUST_LOG=tracker_app=trace` for more detail):

```bash
RUST_LOG=debug cargo run -p tracker-app -- path/to/video.mp4
```

Logs are written to a rotating file under your OS's standard data directory
(via the `directories` crate) plus a `logs` subfolder — printed on startup as
`logging to <path>` — in addition to console output.

## Run as a user (no Rust toolchain)

1. Go to the project's [GitHub Releases](https://github.com/amadeu01/image-tracker/releases)
   page and download the tarball for your platform (Linux or macOS).
2. Extract it:

   ```bash
   tar xzf image-tracker-<version>-<target>.tar.gz
   cd image-tracker-<version>-<target>
   ```
3. Run the extracted binary directly:

   ```bash
   ./tracker-app path/to/video.mp4
   ```

   Make sure `ffmpeg`/`ffprobe` are installed and on `PATH` (see
   Prerequisites above) — the binary itself doesn't bundle them.

**macOS note**: the binary is not code-signed/notarized. Gatekeeper will
refuse to open it with a plain double-click or `./tracker-app`, saying it's
from an "unidentified developer" / damaged. Either:

- Right-click (or Control-click) the binary in Finder → **Open** → confirm in
  the dialog that appears (only needs to be done once), or
- Clear the quarantine attribute from the terminal:

  ```bash
  xattr -d com.apple.quarantine ./tracker-app
  ```

## Install on your machine

From a source checkout:

```bash
cargo install --path crates/tracker-app
```

Installs a `tracker-app` binary to `~/.cargo/bin` (or wherever
`CARGO_INSTALL_ROOT`/`cargo install` is configured to place binaries). Make
sure that directory is on your `PATH` — `rustup`-managed installs usually add
it automatically. After that:

```bash
tracker-app path/to/video.mp4
tracker-app track <video> --seed-frame N --seed X,Y --out <dir>
```

### Desktop integration (Linux)

`cargo install`/a downloaded binary puts `tracker-app` on your `PATH`, but
Linux desktop launchers (GNOME, KDE, etc.) don't know about it until you
register a `.desktop` file — without one the app shows up as "unknown" with
no icon if it's ever launched from outside a terminal. From a source
checkout:

```bash
mkdir -p ~/.local/share/applications ~/.local/share/icons/hicolor/128x128/apps
cp assets/image-tracker.desktop ~/.local/share/applications/
cp assets/icons/image-tracker.png ~/.local/share/icons/hicolor/128x128/apps/
update-desktop-database ~/.local/share/applications 2>/dev/null || true
gtk-update-icon-cache ~/.local/share/icons/hicolor 2>/dev/null || true
```

After that, "Image Tracker" shows up in your application launcher with its
icon, and (on file managers/portals that respect `MimeType=`) as an "Open
With" option for video files. `Exec=tracker-app %f` passes the picked file
straight through as the CLI video-path argument; launching with no file
still works — it opens the empty-state window described above.

## Give it to others

- **Easiest**: point them at the [Releases](https://github.com/amadeu01/image-tracker/releases)
  page and the "Run as a user" instructions above.
- **From source**: point them at this file's "Run as a developer" or "Install
  on your machine" sections — they'll need Rust and `ffmpeg`/`ffprobe`.

## GUI end-to-end check

```bash
./scripts/gui-e2e.sh            # or: ./scripts/gui-e2e.sh <output-dir>
```

Opens the real window once for each script, one after the other: go from the
open video to the saved files with the card alone, track to the results, pause
and finish, calibrate, change the lift, place a Seed while the search ends, play
a rep's clip, and close during the overlay export. Each runs on its own copy of
the first 20 s of a `test_videos/` clip with its own `HOME`, so your exports and
settings are left alone. It takes a few minutes, exits non-zero if any script fails, and
leaves screenshots and logs under `target/gui-e2e/<script>/`. Look at the
screenshots too: a script checks texts and numbers, not how the window looks.

It needs `ffmpeg` on your `PATH` and a display that is awake and unlocked, so it
is run by hand and is not part of CI. The output folder is rewritten by every
run: name a new or empty one, or one an earlier run made. Ctrl-C stops the
window and its ffmpegs. A window that is still open after five minutes
(`GUI_RUN_TIMEOUT=<seconds>`), or whose script is gone, closes itself.

The scripts are in `crates/tracker-app/examples/gui_driver/scripts/`, one
command per line (`script.rs` lists them). To write one, put `texts` where you
want a list of everything on screen. A step gives up after 180 s;
`GUI_STEP_TIMEOUT=<seconds>` changes that.

One script can also be run alone. The app writes its exports beside the video
and its settings under `HOME`, so give it a copy of both (build first: `cargo`
itself needs your real `HOME`):

```bash
cargo build --release -p tracker-app --example gui_driver
mkdir -p target/gui-one/home
ffmpeg -y -t 20 -i "test_videos/WhatsApp Video 2026-07-08 at 22.56.32.mp4" \
  -c copy -an target/gui-one/clip.mp4
env -u XDG_CONFIG_HOME -u XDG_DATA_HOME -u XDG_STATE_HOME -u XDG_CACHE_HOME \
  HOME="$PWD/target/gui-one/home" target/release/examples/gui_driver \
  target/gui-one/clip.mp4 \
  crates/tracker-app/examples/gui_driver/scripts/track.txt target/gui-one/shots
```

## Manual test script

Use this checklist to validate a build by hand (e.g. before cutting a
release, or after a GUI change). Each step lists the action and the expected
result.

1. **Open a video** — `cargo run -p tracker-app -- path/to/video.mp4` (or
   launch the installed/downloaded binary the same way).
   *Expected*: the window opens showing the first frame. Under the toolbar are
   four steps, with **Bar** as the current one. The card at the top of the
   right-hand panel says what the app is doing: "Looking for your bar".
2. **Scrub the timeline** — drag the frame slider/scrubber.
   *Expected*: the displayed frame updates to match the scrub position, and the
   status bar at the bottom shows its number.
3. **Place a seed** — press `S` (or click "Place Seed"), then click the bar
   in the frame.
   *Expected*: a crosshair marker appears at the click point; the status bar
   shows the seed position and a suggested tracker type (template/color); the
   card asks "Which lift is this?" and, once answered, to set the scale.
4. **Calibrate** — press "Set the scale" on the card (or `C`, or "Calibrate"),
   enter the size of the plate in meters (`0.45` for a competition plate), then
   click its top edge and its bottom edge in the frame.
   *Expected*: the card asks for one edge after the other and the second click
   ends it: "Scale set: 0.450 m is N px", with a line between the two clicks.
   Clicks less than 10 px apart are refused with a reason.
   The **Lift** card below it chooses Squat, Bench press or Deadlift (mouse, or Tab then Enter), before tracking or afterwards in
   Results. Changing it afterwards counts the reps again at once and marks the
   files written before as out of date.
5. **Track** — click "Track the set" on the card, or "Track".
   *Expected*: a live crosshair follows the bar frame by frame and the card
   counts the reps so far; the events under "Technical details" get entries
   (tracking started, the bar lost). At the end the card gives the
   number of reps and the time, or the first thing to check. If the files can't
   be written it says so and offers another folder.
6. **Occlusion / reseed** — use a clip known to lose tracking. By default
   the app searches on by itself around the last tracked position.
   *Expected*: the events list logs "bar lost, searching on" once for each loss
   and the run goes on. Until the bar is found again the card says "The bar has
   been lost since M:SS.s. The app is looking for it." Then untick "Search on by
   itself after a loss" (Tracking settings) and track again.
   *Expected*: tracking pauses and the card says "The bar is lost at M:SS.s". A
   click on the bar in that picture goes on at once, unless it is too close to
   the edge of the picture, which the card then says. "Search on" goes on without
   a click, and does not ask again until the bar was found; "Finish here" keeps
   what there is. The timeline marks the place with "Bar lost". A click tells the
   tracker what the bar looks like now, but it can lose it again. If the bar was
   not found again after the last loss, the card about the results says so.
7. **CLI track** — run the headless command from a terminal, e.g.:

   ```bash
   cargo run --release -p tracker-app -- track path/to/video.mp4 \
     --seed-frame 300 --seed 260,120 --out /tmp/track-out
   ```

   *Expected*: exits 0; `/tmp/track-out/` contains `<stem>.overlay.mp4`,
   `<stem>.csv`, `<stem>.json`, `<stem>.reps.csv`, and `<stem>.reps.json`;
   console output summarizes points/gaps/reseed events and any detected reps.
8. **Smoke kit** — from the repo root:

   ```bash
   ./scripts/smoke-report.sh
   ```

   *Expected*: builds the release binary, runs the 6 scriptable checks (invalid
   CLI usage exit code, headless `track` accuracy graded against
   `groundtruth/v3.csv` >= 80% and `groundtruth/v4.csv` >= 90% within 0.1
   plate-diameters, all 5 export files present, startup banner + log file
   presence, and `track` on v3 without a seed saying squat and 8 reps), and writes a timestamped `docs/smoke/YYYY-MM-DD-HHMMSS.md` report
   with those results auto-filled and 8 empty GUI checkboxes. Walk through the
   GUI checklist by hand, check off the boxes, fill in tester/platform/notes,
   and commit the report. See [docs/smoke/README.md](docs/smoke/README.md) and
   [docs/smoke/](docs/smoke/) for prior runs.
9. **Auto bar finding (GUI)** — open a clip of a squat or deadlift (not yet
   seeded) and watch.
   *Expected*: the card shows "Looking for your bar" with Cancel; then "Is this
   your bar?" with a ring on the plate, plus "Yes, that's my bar" and "Not the
   bar". Look at it: is the ring on the moving plate, is its label readable?
   Say yes, set the scale, track: the reps should be counted pull-first for a
   deadlift. Also try Cancel mid-search and "Not the bar" (click-to-seed should
   arm).
10. **CLI auto mode** — run `track` with no seed:

    ```bash
    cargo run --release -p tracker-app -- track path/to/video.mp4 --out /tmp/auto-out
    ```

    *Expected*: prints `lift:`, `seed proposal:` and `UNVERIFIED`; exits 0;
    `/tmp/auto-out/` has the usual files plus `<stem>.run.json`. On a clip with
    no moving plate it exits 1 with "no bar could be found automatically".
