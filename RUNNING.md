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

### Headless CLI (`track` subcommand)

Runs the same tracking pipeline the GUI drives, without a window, and writes
overlay video + CSV/JSON exports. Useful for scripting or CI. Build/run in
`--release` — debug builds are slow enough to make a full video track
painfully.

```bash
cargo run --release -p tracker-app -- track <video> \
  --seed-frame N --seed X,Y --out <dir> \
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
| `--seed-frame N` | yes | Frame index to seed the tracker on. |
| `--seed X,Y` | yes | Pixel coordinates of the seed point on that frame. |
| `--out <dir>` | yes | Output directory (created if missing). |
| `--tracker auto\|template\|color\|circle` | no | Which tracker to run; `auto` (default) suggests Template or Color from the seed patch (`circle` is opt-in only). |
| `--filter gaussian:<sigma>\|median:<k>` | no | Repeatable region preprocessor applied identically to reference and candidate patches in flag order (e.g. `--filter median:3 --filter gaussian:1.5`). |
| `--patch-radius N` | no | Template tracker patch radius override (default `12`, i.e. `25×25` px). |
| `--search-radius N` | no | Search-window radius override around the predicted position, for the Template and Color trackers. Left unset, Template uses `30` and Color `25`; Circle ignores it. |
| `--min-score F` | no | Minimum correlation score to accept a match (default `0.4`). |
| `--update-threshold F` | no | Score above which the tracker refreshes its adaptive template (default `0.7`). |
| `--anchor-floor F` | no | Minimum score against the immutable original Seed patch required for a candidate to be eligible (anchor veto against drift, default `0.3`). |
| `--coast-limit N` | no | Consecutive misses tolerated before pausing (`NeedsReseed`, default `5`). |
| `--reacquire-min-score F` | no | Stricter mid-gap match score required to close an open gap and reacquire (default `0.5`). Template tracker only (this flag and its GUI slider): Color and Circle scores are on a different scale. |
| `--cal x1,y1,x2,y2` | no | Two calibration pixel points (e.g. both edges of a plate). |
| `--cal-length-m M` | no | Real-world distance between the two `--cal` points, in meters. Both `--cal` and `--cal-length-m` are needed together — if only one is given, calibration is skipped (px units used) rather than the run failing. |

When calibration is given, velocity/rep output is in m/s and meters instead
of px/s and pixels.

Headless runs have no UI to place a new seed if the tracker loses the bar, so
`track` auto-resumes from the last known tracked position on every `NeedsReseed`
pause and counts the reseed events, rather than stopping the run.

Output written to `--out/<video-stem>.{csv,json,overlay.mp4}` and
`--out/<video-stem>.reps.{csv,json}`.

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

#### Ground-truth accuracy grading (`grade`)

Scores an exported per-frame points CSV against hand-labelled `bar_sleeve_end`
ground truth (`groundtruth/*.csv`; see [groundtruth/README.md](groundtruth/README.md)):

```bash
cargo run --release -p tracker-app -- grade <points.csv> <truth.csv> \
  [--plate-px 134] [--tolerance-dia 0.1]
```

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

Opens the real window five times at once and plays a script in each: track to
the results, pause and finish, calibrate, play a rep's clip, and close during
the overlay export. Each runs on its own copy of the first 20 s of a
`test_videos/` clip with its own `HOME`, so your exports and settings are left
alone. It takes about 40 s once built, exits non-zero if any script fails, and
leaves screenshots and logs under `target/gui-e2e/<script>/`. Look at the
screenshots too: a script checks texts and numbers, not how the window looks.

It needs `ffmpeg` on your `PATH` and a display that is awake and unlocked, so it
is run by hand and is not part of CI. The output folder is rewritten by every
run: name a new or empty one, or one an earlier run made. Ctrl-C stops the
windows and their ffmpegs.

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
   *Expected*: the window opens showing the first frame, and the right-hand
   side panel shows a 5-step usage guide with step 1 done and step 2 ("Place
   Seed") highlighted as current.
2. **Scrub the timeline** — drag the frame slider/scrubber.
   *Expected*: the displayed frame updates to match the scrub position, and
   status in the side panel reflects the current frame.
3. **Place a seed** — press `S` (or click "Place Seed"), then click the bar
   in the frame.
   *Expected*: a crosshair marker appears at the click point; the side
   panel's status section shows the seed position, and a suggested tracker
   type (template/color) appears; the guide advances to step 3 ("Calibrate").
4. **Calibrate** — press `C` (or click "Calibrate"), enter a known length in
   meters (e.g. `0.45` for a competition plate), then click both edges of a
   plate in the frame.
   *Expected*: after the second click, the status section shows a
   pixels-per-meter (or similar) calibration value.
5. **Track** — click "Track".
   *Expected*: a live crosshair follows the bar frame by frame; the side
   panel's events list appends entries (tracking started, any reseed
   pauses/resumes); the guide advances to step 4 while running, then step 5
   ("Review") once done.
6. **Occlusion / reseed** — use a clip known to lose tracking. By default
   tracking continues by itself from the last tracked position.
   *Expected*: the events list logs "auto-resumed" and the run goes on. Then
   untick "Auto-resume on brief loss" (Tracking settings) and track again.
   *Expected*: tracking pauses, the status turns to "paused" (yellow) and asks
   for a new seed; clicking a new seed point on the paused frame + "Resume"
   continues tracking and the events list logs the pause/resume.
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

   *Expected*: builds the release binary, runs the 5 scriptable checks (invalid
   CLI usage exit code, headless `track` accuracy graded against
   `groundtruth/v3.csv` >= 80% and `groundtruth/v4.csv` >= 90% within 0.1
   plate-diameters, all 5 export files present, and startup banner + log file
   presence), and writes a timestamped `docs/smoke/YYYY-MM-DD-HHMMSS.md` report
   with those results auto-filled and 8 empty GUI checkboxes. Walk through the
   GUI checklist by hand, check off the boxes, fill in tester/platform/notes,
   and commit the report. See [docs/smoke/README.md](docs/smoke/README.md) and
   [docs/smoke/](docs/smoke/) for prior runs.
