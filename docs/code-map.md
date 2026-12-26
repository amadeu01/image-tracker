# Code Map — how to read this codebase

A guided tour for someone opening this repo for the first time. It answers:
where does a tracking run start, how does a frame become a velocity number,
how does the GUI talk to the domain, and which file do I open to change X.

Companion docs — read in this order if you're new:
1. [CONTEXT.md](../CONTEXT.md) — the vocabulary (Bar Path, Seed, Gap, Lost, Rep…). Every term is a real type name.
2. **This file** — the mental model and the navigation map.
3. [docs/architecture.md](architecture.md) — the layer rules, DDD application, dependency graph.
4. [docs/theory.md](theory.md) — the maths (ZNCC, smoothing, velocity) and the sports science.

---

## 1. The one-paragraph mental model

A **worker thread** decodes the video one frame at a time and, for each frame,
asks a **tracker** "where did the bar go?" — a small template-matching search
scored by **ZNCC**. A **session state machine** decides whether to trust each
answer (accept it, coast over a short gap, or pause for a reseed). Accepted
positions accumulate into the **`BarPath` aggregate** — a time-stamped list of
points. Once the run finishes, `BarPath` is pure input to offline maths:
**velocity** (difference neighbouring points ÷ time), **reps** (segment by
up/down direction), and **exports** (CSV/overlay). The **GUI never touches the
tracker directly** — it spawns the worker and reads progress messages off a
channel. That thread split is deliberate (the render loop must never block).

```mermaid
graph LR
    subgraph GUI["GUI thread (egui update loop)"]
        A["AppState<br/>start_tracking()"]
        P["poll_tracking()<br/>drains messages"]
    end
    subgraph Worker["Worker thread"]
        W["decode -> track -> emit"]
    end
    A -->|spawn + TrackingJob| W
    W -->|"channel: TrackerChosen / Progress / Done / Error"| P
    P --> BP["BarPath"]
    BP --> Der["velocity + reps + export"]
```

---

## 2. How the GUI talks to the core (the boundary)

Three layers, dependencies point inward (see architecture.md §3):

```
egui panels  ─read/write─►  AppState  ─spawns─►  worker thread  ─calls─►  tracker-core (domain)
(app/*.rs)                 (app/state/*)         (tracking/)              (session.rs, tracker.rs, …)
```

- **The GUI never calls `Tracker::step` or `TrackingSession::step` directly.**
  It calls `AppState::start_tracking()`, which spawns the worker and returns a
  `TrackingHandle` (a channel sender + receiver).
- Communication is **one channel, four message types** (`tracking/state.rs`, `TrackingMessage`):

```rust
pub enum TrackingMessage {
    TrackerChosen(TrackerSelection),                          // what `Auto` stands for, once
    Progress { video_frame_index, position, source, state },  // one per frame
    Done(BarPath),                                            // run finished, here's the result
    Error(String),                                            // ffmpeg/decode failure
}
```

- Every UI frame, `poll_tracking()` (`app/state/jobs.rs:166`) drains the channel
  with `try_recv` (never blocks), advances the displayed frame, and on `Done`
  stores the `BarPath` and kicks off `SessionResults` derivation.

**Why a thread at all:** a squat is thousands of frames; decoding + tracking
takes seconds. Doing it in the egui `update()` loop freezes the window. The
worker owns the ffmpeg subprocess and the decoder; the GUI only ever sees
messages. Full rules: [docs/gui-threading.md](gui-threading.md).

### The mirror image: the display decoder

Separate from tracking, scrubbing the video needs single frames on demand.
That's a *second* worker (`decode_worker.rs`) with its own tiny 16-frame cache.
Don't confuse the two:
- `tracking/` worker (`tracking/worker.rs` + `tracking/run_loop.rs`) = sequential decode for a whole run (fast, streaming).
- `decode_worker.rs` = random-access single-frame decode for the scrub bar.
- `clip_playback.rs` = one streaming decode per pass of a rep clip, shown by the clock.

---

## 3. The domains (this app bridges two)

This is a barbell-velocity tracker, so its ubiquitous language spans **computer
vision** and **strength training**. Half the vocabulary comes from each — that's
correct, not confusion (architecture.md §4).

| Domain | Terms | Where |
|--------|-------|-------|
| Computer vision | Seed, Template, ZNCC, Patch, Gap, Occlusion, Drift, Calibration, Marker | `tracker.rs`, `metric.rs`, `patch.rs`, `session.rs` |
| Strength training (VBT) | Rep, eccentric/concentric, depth, mean/peak velocity, velocity loss | `rep.rs`, `rep_metrics.rs`, `velocity.rs` |

**Standard terms** (ZNCC, jitter, drift, ground truth, calibration) any CV
engineer knows — no glossary needed. **Project-local coinages**
(NeedsReseed, Lost, coasting, Marker Color Advisor) are defined in CONTEXT.md —
if you'd have to explain it to a CV hire, it lives there.

---

## 4. The state machine

`TrackingSession` (`session.rs`) is the behavioural core. Three states
(`session.rs:271`):

```rust
pub enum SessionState {
    Tracking,      // normal: following the bar
    NeedsReseed,   // recoverable pause: lost the bar too long, waiting for a human/CLI to re-point it
    Lost,          // terminal: "tracked but wrong" for too long — OPT-IN, default OFF
}
```

```mermaid
stateDiagram-v2
    [*] --> Tracking: seed placed
    Tracking --> Tracking: Found accepted
    Tracking --> Tracking: Miss - short gap, coast + interpolate
    Tracking --> NeedsReseed: gap exceeds coast_limit - bar MISSING
    NeedsReseed --> Tracking: reseed - a click on the bar
    NeedsReseed --> Tracking: search on - same gap, no new position
    NeedsReseed --> [*]: user Stop - Done with partial BarPath
    Tracking --> [*]: Lost - sustained low confidence, bar WRONG, opt-in
    Tracking --> [*]: video EOF - Done with full BarPath
```

### The two "lost the bar" outcomes — they are opposites, don't conflate them

They fire on *different failures* and do *opposite things*. This is the single
most common point of confusion (PLAN 17.4b):

| | `NeedsReseed` | `Lost` |
|---|---|---|
| **What went wrong** | bar is **missing** (occlusion, blur, left frame) | bar is **wrong** (tracker confidently on the rack/mirror) |
| **Tracker has a position?** | no — the search found nothing | yes — but its anchor confidence is untrustworthy |
| **Trigger** | `miss_count > coast_limit` (a gap outlasts the coast budget) | `identity_confidence < lost_confidence` for `sustained_suspect_limit` frames in a row |
| **What it does** | **pauses**, waits for a click or to search on, run continues | **terminates** the run, emits the partial `BarPath` |
| **Ends the run?** | **no** (recoverable) | **yes** (terminal) |
| **Default** | always on | **OFF** (opt-in) |

So, answering the obvious question directly:

- **`Lost` DOES terminate.** It is *not* the state that keeps asking you to
  reseed — that's `NeedsReseed`. When Lost fires, the worker ends the run right
  there (`tracking/run_loop.rs`, "terminal, unlike NeedsReseed below") and hands back
  whatever bar path it had up to that frame. No reseed prompt.
- **`NeedsReseed` is the one that pauses and asks**, and never terminates on its
  own — it waits on the reseed channel (a user Stop is the only thing that ends
  it, via the same partial-`Done` path).

There are two ways out of `NeedsReseed`. `TrackingSession::reseed` is a click: a
person says where the bar is, so it closes the gap and adds a `Tracked` sample.
`TrackingSession::search_on` is not: the CLI, the window with auto-resume and its
"Search on" button only let the session look on around the last place. Nobody has
seen the bar, so it adds no sample, and the gap stays the same one until the bar is
found or the video ends, without another pause. A gap that was too long to coast over
is never filled in; its frames have no point.

### What "Lost is default OFF" actually means for a run

Because Lost is the terminal one, a *wrong* Lost trigger is expensive — it kills
a good run early. And confidence can't reliably tell a correct-but-dim track
(~0.3–0.6 on a shiny plate) from a genuine false lock (~0.4–0.46) — the bands
overlap. So Lost is **off by default**:

- **Lost OFF (default):** the run *never* self-terminates on low confidence. The
  only "lost the bar" path that can fire is `NeedsReseed` → pause + ask. The run
  ends only on video EOF or a user Stop. This is why a genuine loss "pauses
  instead of dead-ending."
- **Lost ON (opt-in, for footage with reliable confidence — e.g. a real colored
  Marker):** a sustained false lock terminates the run with partial results,
  rather than letting it keep exporting confident-looking samples off the wrong
  object (audit F5, "tracked but wrong").

### Coasting (the third, milder failure response)

- **Coasting** — a *short* `Miss` streak (still within `coast_limit`) doesn't
  stop or pause anything. The session predicts forward along the velocity
  estimate (`Track::coasted`, widening the search gate as it goes) and, once the
  bar reappears, interpolates across the gap — marking those filled-in points
  `Source::Interpolated` so velocity/exports can exclude them honestly. Coasting
  is what a gap does *before* it grows long enough to become `NeedsReseed`.

---

## 5. The main algorithm, box by box

### 5.1 The run loop — `tracking/worker.rs` & `tracking/run_loop.rs`

`run_tracking_worker` (`tracking/worker.rs`) sets up ffmpeg, decodes to the seed
frame, builds the tracker, then `finish_tracking_run` → `run_tracking_loop`
(`tracking/run_loop.rs`) does the cycle:

```rust
loop {
    // 1. honour Pause/Stop before touching the next frame
    match control_rx.try_recv() { Stop => return Stopped, Pause => …, _ => {} }

    // 2. pull ONE frame (streaming — never buffer the whole video)
    match source.next_frame()? {
        Some(frame) => {
            session.step(&frame, dt);   // the decision (5.2 + 5.3)
            tx.send(TrackingMessage::Progress { … });   // tell the GUI
        }
        None => return Ok(LoopOutcome::Completed),   // EOF → build BarPath
    }
}
```

`dt` = seconds per frame = `1/fps`, fed to every `step` so the motion model
knows how much time passed.

### 5.2 The search — `tracker.rs`, `TemplateTracker::step`

"Where did the bar go?" = scan the box between where it was and where the motion
model expects it, score each spot with ZNCC, keep the best, and check that the
best spot really is the bar.

```rust
// The bar may be farther on, or it may have stopped dead on the floor.
let area = /* between track.last_observed and track.predicted(dt), +/- search_radius */;
let (position, score) = area.best(|x, y| self.score(&region, x, y)); // max(anchor, adaptive)
if score < min_score || distance(position, track.last_observed) > reach {
    return Miss;
}
let is_the_bar = if misses > SIGHT_HOLDS {      // out of sight for a while (5)
    score >= update_threshold && /* anchor score at position */ >= min_score
} else {
    self.comes_from_the_bar(&region, position)
};
if !is_the_bar || self.was_there_before_the_bar(&region, position) {
    return Miss;
}
let position = self.pulled_to_the_anchor(&region, area, position);
Found { position, .. }
```

- **ZNCC** (`metric.rs`, `Zncc::score`) = zero-mean normalized cross-correlation:
  patch similarity from -1..+1, ignoring brightness/contrast. Textbook CV metric.
- **anchor vs adaptive** = the *original* seed (anchor) and the recent look
  (adaptive). A spot is as good as the better of its two scores. The anchor then
  pulls the match to the spot next to it that it knows best, so small errors do
  not add up.
- **looking back** = the matched patch is looked for in the picture the bar was
  last seen in. If it is not found where the bar was, it is something else. After
  more than 5 misses in a row that picture is too old to ask: then the match has to
  be strong and look a little like the seed instead. Either way it is something else
  if its place looked the same when the bar was elsewhere.

```mermaid
graph LR
    Box["scan between last<br/>and predicted spot"] --> Z["ZNCC each candidate<br/>(metric.rs)"]
    Z --> Best["best score"]
    Best -->|"< min_score or<br/>out of reach"| M["Miss"]
    Best --> Long{"more than 5<br/>misses in a row?"}
    Long -->|"no"| Back{"was it at the bar<br/>in the last picture?"}
    Long -->|"yes"| Strong{"strong, and a little<br/>like the seed?"}
    Back -->|"no"| M
    Strong -->|"no"| M
    Back -->|"yes"| Before{"did the place look like this<br/>before the bar came?"}
    Strong -->|"yes"| Before
    Before -->|"yes"| M
    Before -->|"no"| Pull["pull to the anchor"]
    Pull --> F["Found(position)"]
```

A video whose frame rate varies is brought to an even one by repeating pictures.
A repeated picture is not a bar that stands still: the session asks
`Tracker::has_seen` first, repeats the last sample and lets the motion run on, for
`coast_limit` pictures at most. Only pictures that are equal to the last bit count
as repeated. Those made while the video is read are; those in a file that was
encoded again after its pictures were repeated are not, and the tracker takes them
for a bar that stands still.

### 5.3 The trust layer — `session.rs`, `TrackingSession::step`

A raw `Found` isn't accepted blindly. Mid-gap guards demote a suspicious match
back to `Miss` (catches confident-but-wrong locks):

```rust
let outcome = match outcome {
    Found { position, .. } if in_gap && distance(last_pos, position) > max_reacquire_distance => Miss,
    Found { score, .. }    if in_gap && score < reacquire_min_score /* Template only */        => Miss,
    other => other,
};
match outcome {
    Found { position, identity_confidence, .. } => {
        self.track = self.track.observed(position, dt);   // feed the motion model
        self.samples.push(Sample { frame_index, position, source: Tracked, confidence });
    }
    Miss => { /* extend gap; if too long → NeedsReseed */ }
}
```

### 5.4 The storage aggregate — `bar_path.rs`

Accepted samples + gaps become the `BarPath`. This is **the seam**: tracking
ends here, all maths begins here.

```rust
pub struct PathPoint {
    pub frame_index: u64,
    pub t_seconds: f64,          // frame_index × fps_den/fps_num  — time lives here
    pub position: Point,         // pixels
    pub source: Source,          // Tracked / Interpolated
    pub confidence: Option<f64>, // anchor identity score when Tracked, None otherwise
}
pub struct BarPath { points: Vec<PathPoint>, gaps: Vec<Gap>, /* + timebase */ }
```

Note: a `PathPoint` holds **position + time, not velocity**. Velocity is derived
later.

### 5.5 Velocity — `velocity.rs` (NOT a sum of vectors)

Common misconception: there is no accumulation of little direction vectors.
Velocity = **derivative of position** = difference neighbouring points ÷ time
between them (central finite difference).

```rust
let smoothed = smooth_positions(points, window)?;   // 1. de-noise first
for i in 0..n {
    let (lo, hi) = if i == 0 {(0,1)} else if i == n-1 {(n-2,n-1)} else {(i-1,i+1)};
    let dt = smoothed[hi].t_seconds - smoothed[lo].t_seconds;
    let dx = smoothed[hi].position.x - smoothed[lo].position.x;
    let dy = smoothed[hi].position.y - smoothed[lo].position.y;
    let vx = scale(dx) / dt;              // scale() = px→metres IF Calibration present
    let vy = scale(dy) / dt;
    let speed = (vx*vx + vy*vy).sqrt();
}
```

1. **Smooth first** — differencing raw jitter amplifies noise into fake spikes.
2. **Central difference** — `(next − prev) / Δt`.
3. **`scale()`** — with a `Calibration` (you clicked both plate edges),
   `px_to_meters` converts to **m/s**; without, stays **px/s**. Same code, unit
   decided by presence of calibration.

### 5.6 Reps and averages — `rep.rs`, `rep_metrics.rs`

"Average bar velocity" is **per rep**, not per video. `segment_reps` splits the
velocity series into eccentric/concentric phases by the sign of `vy` (down vs
up); `rep_metrics` aggregates each concentric phase, which runs from
`concentric_start` (first ascending sample) to `concentric_end`, so a pause at
the bottom is not counted as ascent time:

- **Mean velocity** = concentric displacement ÷ concentric duration (the VBT default)
- **Peak velocity** = max `|vy|` in the phase
- **Velocity loss** = drop from rep 1's mean to the worst rep (fatigue proxy)

A deadlift is concentric-first, so the app calls `segment_reps_for_lift`
(each pull is a rep; it ends at 95% of its lowering travel, i.e. when the
bar is back on the floor, tiny upward blips inside a lowering do not split
it, and a qualifying pull at the end of the clip counts unless it is still on the
way up) and reads phases through the
phase-neutral accessors (`concentric_span()`, `bottom_index()`, ...), never
the raw `Rep` index fields; see architecture.md section 6b.

```mermaid
graph TD
    BP["BarPath.points"] --> SM["smooth (velocity.rs)"]
    SM --> FD["central difference -> VelocitySample"]
    FD --> Seg["segment_reps by sign(vy)<br/>(rep.rs)"]
    Seg --> RM["per-rep mean/peak/loss<br/>(rep_metrics.rs)"]
    RM --> UI["Results panel table + chart"]
```

---

## 6. Confidence vs correctness — the load-bearing lesson

The single most important thing to internalise (milestone 17):

> **The tracker's self-metrics measure confidence, not correctness. A confident
> false lock maxes them all.**

- **Self-metrics** (ZNCC score, tracked %, jitter, gaps/reseeds) are computed
  from the tracker's *own output*. They are legitimate *runtime* signals — the
  tracker needs them live to decide "coast this gap? pause? trust this match?"
- **They cannot certify correctness.** A blob gliding across a wall has
  *beautiful* low jitter while tracking nothing. That's why the `compare`
  benchmark once recommended a failing tracker (PLAN 20.3).
- **The only referee is ground truth.** `groundtruth/*.csv` = human-labelled
  real positions; the `grade` subcommand scores a run against them. Any tracking
  change is validated by re-grading (`scripts/smoke-report.sh` in CI), never by
  watching a self-metric improve.

Two jobs, both kept: self-metrics *steer* the tracker at runtime; ground truth
*judges* it offline.

### 6.1 The five signals in detail — when called, compared, transformed, checked

Two families. **Measured, live** signals run *inside the per-frame loop* and
change what the tracker does next. **Derived** signals are *post-hoc arithmetic*
on the finished output — nobody measures them live.

| Signal | Kind | File | Called from |
|--------|------|------|-------------|
| ZNCC peak | measured, live | `metric.rs` | `TemplateTracker::step`, once per candidate |
| looking back | measured, live | `tracker.rs` | `TemplateTracker::step`, gates acceptance |
| motion reachability | measured, live | `motion.rs` (17.2) | `TemplateTracker::step`, gates acceptance |
| jitter | derived | `bench/strategy.rs` | `compute_metrics`, after the run |
| gaps / reseeds | derived | `bench/strategy.rs` / `session.rs` | `compute_metrics` / live gap logic |

---

#### (1) ZNCC peak — "does this spot look like my template?"

**When:** called once for *every* candidate patch in the search window, every
frame. Window is `(2·search_radius+1)²` positions → hundreds of ZNCC calls per
frame.

**How the data is transformed** (`metric.rs`, `Zncc::score`): each patch is
turned into a zero-mean, contrast-normalized vector, then correlated:

```rust
let mean_a = av.iter().sum::<f64>() / n;      // subtract each patch's brightness
let mean_b = bv.iter().sum::<f64>() / n;      //   → "zero-mean" (shadow-proof)
for i in 0..av.len() {
    let da = av[i] - mean_a;
    let db = bv[i] - mean_b;
    num   += da * db;                          // dot product of the two
    var_a += da * da;                          // each patch's spread
    var_b += db * db;
}
let denom = (var_a * var_b).sqrt();            // normalize by contrast
if denom == 0.0 { return Some(0.0); }          // guard: constant patch, no NaN
Some(num / denom)                              // result in [-1, +1]
```

**How it's checked:** two guards before you ever see a score — mismatched patch
sizes → `None`; a flat (zero-variance) patch → `0.0`, never a divide-by-zero.
The score itself is *compared* two ways downstream: it must beat the current
`best` in the search loop, and the winner must clear `min_score` (default 0.4)
to count as `Found` at all.

**The trap:** a high peak means "looks like the template," not "is the bar." A
chrome rack upright scores high too. That's what the next two signals exist to
catch.

**Go deeper:** [theory.md §2](theory.md#2-template-matching-theory) has the full
ZNCC treatment — SSD vs NCC vs ZNCC, the affine-invariance proof, where it comes
from (Pearson `r` → matched filter → normalized correlation), a line-by-line
walkthrough of this same code, and textbook/article references.

---

#### (2) looking back — "was this patch the bar in the last picture?"

**When:** once per frame, on the *winning* candidate.

**How it works** (`tracker.rs`, `TemplateTracker::comes_from_the_bar`): the
tracker keeps the picture the bar was last seen in and the place it was at. The
patch it just matched is searched there, with the same box and the same ZNCC. It
has to be found where the bar was, give or take half a patch radius:

```rust
let (origin, _) = area.best(|x, y| then.score(&patch, x, y));
distance(origin, *bar) <= f64::from(patch_radius) * ORIGIN_TOLERANCE
```

One picture back is not enough for a bar that goes behind something out of focus:
it fades into it, no picture differs much from the one before, and in the end the
point rests on the beam. So the tracker also keeps a few earlier pictures
(`landmarks`), each with the bar well away from where it was in the one before. If
the place of the match looks the same in the one with the bar farthest from it
(`was_there_before_the_bar`, ZNCC of 0.8 or more), it is background. A beam that
hides a part of the plate from the start on is not noticed this way. This does not
ask what the bar looks like, so a plate that has turned and rests on the floor is
no false alarm: the floor looked different before the plate came.

**Its limit: a second plate just like it.** Where a plate of the same look and size
stood in an earlier picture, exactly where the bar now passes or is set down, the
place looks as it did before the bar came, and the bar in plain sight is a `Miss`. In a
drawn scene where the bar is set down where such a plate lay at the start, it is lost
from there on (release 0.9.0 followed it). Searching on does not find it again: it
takes a click.

**After a loss.** More than `SIGHT_HOLDS` misses in a row, and the last picture says
nothing about the bar any more. How it goes on depends on who says where the bar is:

- A click is a new Seed. The tracker starts afresh with what is there now
  (`Tracker::clicked`), whatever the bar looked like before. It needs a whole patch
  for that: `patch_radius` for the Template Tracker, 5 px for the Color Tracker.
  Closer to the edge of the picture it keeps what it knows, so the window refuses
  such a click and says why. Which tracker `Auto` stands for the worker says first
  (`TrackingMessage::TrackerChosen`).
- Without one (the app by itself, "Search on") the gap stays open, and only a strong match
  ends it, one of `update_threshold` or more, that still looks a little like the
  Seed: `min_score` against the anchor. Anything less is as likely another part of
  the plate or something else, and a path on something else is worse than a gap.

**Why it's checked this way:** a score says "looks like the bar", and in a busy
gym something always does. But a rack upright that looks like the bar now was
already in the last picture, *beside* the bar, and that is where it is found
again. Without this check a lost bar was replaced by the next best spot, with no
gap and no word to the user.

**What the anchor does instead of a veto:** the tracker keeps an `anchor`
(captured once at the seed, never changes) and an `adaptive` (refreshed as the
bar's appearance changes). Every refresh can be off by a pixel, and the errors
add up: a **drift ratchet** (audit F3). The anchor used to have a veto: a spot
it scored below 0.3 was discarded. That held back drift, but a bar that turns in
the hands falls below 0.3 in plain sight. The veto then discarded the *bar*, and
the second best spot won. Now the anchor pulls: the match moves to the spot
within a quarter of the patch radius that looks most like the seed
(`pulled_to_the_anchor`), as long as the anchor knows one at all (`min_score`).
The veto is still there for experiments (`--anchor-floor`, off by default).

---

#### (3) motion reachability — "could the bar physically get there in one frame?"

**When:** checked once, on the *winning* candidate, after the search picks it —
every frame, gap open or not (audit F2).

**How it's transformed & checked** (`motion.rs`): a `Track` carries position +
velocity + an uncertainty radius + the last real observation. Two pieces:

```rust
// the search CENTERS on the prediction, not the last position (audit F1):
pub fn predicted(&self, dt: f64) -> Point {
    Point::new(self.position.x + self.velocity.x * dt,   // constant-velocity guess
               self.position.y + self.velocity.y * dt)
}

// the reachability RADIUS the winner must fall within:
pub(crate) fn gate_radius(track: &Track, max_velocity: f64, dt: f64) -> f64 {
    max_velocity * dt + track.uncertainty     // farthest a bar could move in dt, + coast slack
}
```

The acceptance check in `tracker.rs`:

```rust
Some((position, score, ..))
    if score >= self.config.min_score
        && distance(position, track.position) <= gate_radius(track, self.config.max_velocity, dt)
    => Found { position, .. },
_   => Miss,     // too far to be physically real → rejected regardless of score
```

**How the state evolves:** on a `Found`, `Track::observed` re-derives velocity
from the displacement since the last real observation (over all the time since
it, so coasted frames count and the coasted guess does not) and resets
uncertainty to 0. On a `Miss`, `Track::coasted`
moves along the prediction and *grows* uncertainty (`growth_per_second · dt`) —
so the longer the bar is unseen, the wider the gate opens for reacquisition.
`max_velocity` default is 3000 px/s. Note it's a *velocity* bound, not
acceleration-from-rest — an accel gate off a stationary seed could never
bootstrap the first real motion (the frame-25 false-loss regression, 17.2).

---

#### (4) jitter — derived, post-hoc

**When:** not live at all. Computed once, after the whole run, in
`bench/strategy.rs::compute_metrics` — pure arithmetic on the positions the tracker
already emitted.

```rust
if let Some(prev) = last_tracked {              // only between CONSECUTIVE TRACKED points
    let dx = position.x - prev.x;               //   (misses are skipped, not counted as jumps)
    let dy = position.y - prev.y;
    jitter_sum += (dx*dx + dy*dy).sqrt();        // Euclidean step distance
    jitter_count += 1;
}
last_tracked = Some(position);
// ...
mean_jitter = (jitter_count > 0).then_some(jitter_sum / jitter_count);   // average
```

**What's checked:** it skips over misses (`last_tracked`, not `last_frame`) so a
gap doesn't fake a huge jump; `None` when there were no consecutive tracked
pairs. **Why it can't judge correctness:** low jitter = smooth = a blob gliding
across a wall scores *great* while tracking nothing (PLAN 20.3).

---

#### (5) gaps / reseeds — derived counting

**When:** two contexts. *Live*, `session.rs` opens a gap on a miss-streak and
flips to `NeedsReseed` past the coast limit. *Post-hoc*, `bench/strategy.rs` recounts
them from the outcome sequence:

```rust
FrameOutcome::Miss => {
    misses += 1;
    if consecutive_miss == 0 { gaps += 1; }         // a gap = the START of a miss-streak
    if consecutive_miss == coast_limit {            // streak outlasts the coast budget
        reseeds += 1;                               //   → a click would be asked for, once
    }
    consecutive_miss += 1;
}
FrameOutcome::Found { .. } => { consecutive_miss = 0; }   // streak broken
```

**Checked:** `gaps` counts *streaks*, not raw misses (one 40-frame occlusion =
1 gap, not 40); `reseeds` counts the streaks that were too long to coast over, as the
CLI does, which searches on without a click. One loss is one gap and at most one
reseed. Both are honest *descriptions* of what the tracker
did — never a verdict on whether it was right.

---

## 7. Navigation map — "I want to change X, open Y"

| I want to understand / change… | File | Entry point |
|--------------------------------|------|-------------|
| GUI starts a run / reads progress | `crates/tracker-app/src/app/state/jobs.rs` | `start_tracking`, `poll_tracking` |
| Background jobs as a state (`Job` enum) | `crates/tracker-app/src/app/state/jobs.rs` | `Job` |
| Review/results state, rep clips | `crates/tracker-app/src/app/state/review.rs` | `SessionResults`, `toggle_rep_clip` |
| rep clip playback | `crates/tracker-app/src/clip_playback.rs`, `app/playback.rs` | `Player::poll` |
| Seed / calibration / frame position (accessors `seed()`, `calibration()`, ...) | `crates/tracker-app/src/app/state/session.rs` | `place_seed`, `can_place_seed`, `set_frame` |
| decode + orchestration | `crates/tracker-app/src/tracking/{worker,run_loop}.rs` | `run_tracking_worker`, `run_tracking_loop` |
| tracking run state / messages | `crates/tracker-app/src/tracking/{state,config}.rs` | `TrackingMessage`, `TrackingRunState` |
| strategy shootout (`compare`) | `crates/tracker-app/src/bench/{strategy,runner,report,command}.rs` | `compare` command |
| tuning -> config mapping | `crates/tracker-core/src/tuning.rs` | `session_config`, `tracker_config`, `rep_segmentation_config` |
| find plates in a frame (no seed) | `crates/tracker-core/src/plate_finder.rs` | `find_plates` |
| pick the moving plate from detections | `crates/tracker-core/src/seed_proposal.rs` | `propose_seed` |
| squat / deadlift / unknown | `crates/tracker-core/src/lift.rs` | `classify_lift` |
| lift-aware rep segmentation, phase accessors | `crates/tracker-core/src/rep.rs` | `segment_reps_for_lift`, `PhaseOrder` |
| unseeded pre-pass (stride, cancel) | `crates/tracker-app/src/prepass.rs` | `run_prepass` |
| background pre-pass job | `crates/tracker-app/src/prepass_job.rs` | `spawn_prepass`, `PrepassHandle` |
| proposal state, confirm / reject | `crates/tracker-app/src/app/state/proposal.rs` | `start_prepass`, `poll_prepass` |
| what the card says: texts, buttons, order | `crates/tracker-app/src/app/guidance/{mod,setup,run,review}.rs` | `guidance` |
| what a button on the card does | `crates/tracker-app/src/app/guidance/actions.rs` | `carry_out` |
| how the card and the step strip look | `crates/tracker-app/src/app/guidance/{card,step_strip,symbols}.rs` | `show` |
| which step is done, current or in trouble | `crates/tracker-app/src/app/guidance/steps.rs` | `steps` |
| choosing another folder, and what is in it already | `crates/tracker-app/src/app/chosen_folder.rs` | `prompt_choose_folder`, `look_into` |
| opening a video, the file dialog | `crates/tracker-app/src/app/opening.rs` | `open_video`, `OpenFailure` |
| writing a run's files, again or elsewhere | `crates/tracker-app/src/app/state/saving.rs` | `save_again`, `choose_export_folder` |
| where the bar was lost, marks on the timeline | `crates/tracker-app/src/app/state/lost_moments.rs`, `app/lost_marks.rs` | `lost_moments` |
| `<stem>.run.json` provenance sidecar | `crates/tracker-app/src/run_info.rs` | `write_run_info`, `read_run_info` |
| grade lift type + rep count vs manifest | `crates/tracker-app/src/grade.rs` | `lift_check`, `rep_check` |
| the search ("where did it go") | `crates/tracker-core/src/tracker.rs` | `TemplateTracker::step` |
| the part of a picture it searches | `crates/tracker-core/src/region.rs` | `Area::best`, `Region::cut` |
| ZNCC similarity metric | `crates/tracker-core/src/metric.rs` | `Zncc::score` |
| trust/veto/gaps/state machine | `crates/tracker-core/src/session.rs` | `TrackingSession::step` |
| motion model / reachability gate | `crates/tracker-core/src/motion.rs` | — |
| the trajectory aggregate | `crates/tracker-core/src/bar_path.rs` | `PathPoint`, `BarPath::new` |
| **velocity maths** | `crates/tracker-core/src/velocity.rs` | `velocity_series` |
| rep segmentation | `crates/tracker-core/src/rep.rs` | `segment_reps`, `segment_reps_for_lift` |
| per-rep metrics (mean/peak/loss) | `crates/tracker-core/src/rep_metrics.rs` | — |
| pixel↔metre calibration | `crates/tracker-core/src/calibration.rs` | `px_to_meters` |
| ground-truth grading | `crates/tracker-core/src/accuracy.rs`, `crates/tracker-app/src/grade.rs` | `grade` |
| CSV/JSON export | `crates/tracker-core/src/export.rs` | — |
| overlay video burn-in | `crates/tracker-core/src/overlay.rs`, `crates/tracker-app/src/overlay_export.rs` | — |
| side panel (table/chart/education) | `crates/tracker-app/src/app/side_panel.rs`, `app/results/*` | `show` |
| video panel (path overlay draw) | `crates/tracker-app/src/app/video_panel.rs` | `show` |
| display-frame decode (scrubbing) | `crates/tracker-app/src/decode_worker.rs` | `run_decode_worker` |
| which picture a frame index names, ffmpeg decode arguments | `crates/tracker-app/src/timeline.rs` | `sequential_decode_args`, `seek_args`, `clip_args` |

---

## 8. Suggested reading order for a new contributor

1. `CONTEXT.md` — learn the words.
2. This file §1–§2 — the mental model + the GUI↔core boundary.
3. `bar_path.rs` — the aggregate everything flows through; small, central.
4. `tracking/run_loop.rs` `run_tracking_loop` — the cycle that drives everything.
5. `tracker.rs` `TemplateTracker::step` — the actual CV.
6. `session.rs` `TrackingSession::step` — the trust logic + state machine.
7. `velocity.rs` then `rep.rs` — how numbers come out the other end.
8. `docs/architecture.md` — the rules that keep all this decoupled, once the
   shapes are familiar.

---

## 9. Watching one frame go by — a debugger walkthrough

If you set a breakpoint and single-stepped *one* video frame through the whole
program, here is the story you'd narrate. (ELI5 first, then the real call
chain.)

> **ELI5.** A photo arrives. The program guesses where the barbell sticker
> probably slid to, looks in a small area around that guess, finds the spot
> that looks most like the sticker, double-checks the answer isn't crazy, writes
> down "sticker was here at this time," and asks for the next photo. Do that a
> few thousand times and you've drawn the whole [bar path](../CONTEXT.md#bar-path).

1. **A frame appears.** `run_tracking_loop` (`tracking/run_loop.rs`) calls
   `source.next_frame()` — one owned RGB buffer, display-space dimensions
   (§5.1). Watch: `frame.width`, `frame.height`. If this is wrong you get the
   scrambled-rows rotation bug ([e2e-results.md](e2e-results.md), 3.5).
2. **Hand it to the session.** `session.step(&frame, dt)` where `dt = 1/fps`.
   Watch `dt` — a wrong timebase silently scales every velocity later.
3. **Predict, then search.** Inside `TemplateTracker::step` (`tracker.rs`),
   the search covers the way from the last position to `track.predicted(dt)`
   (audit F1), and `search_radius` around it. Then the window loop
   (`Area::best`). Watch `best` growing: each iteration ZNCC-scores a patch
   against `anchor` and `adaptive`, keeps the max. This is the hot loop — ~3721
   candidates × two templates for a bar at rest (§5.2).
4. **The four vetoes.** The winning candidate becomes `Found` only if
   `score ≥ min_score` (0.4), if it's inside the reachability `gate_radius`
   (`motion.rs`), if it was at the bar in the last picture
   (`comes_from_the_bar`; after more than 5 misses in a row, if it is strong and
   looks a little like the seed instead), **and** if its place looked different
   before the bar came (`was_there_before_the_bar`): a high score that's too far away, or that
   belongs to the background, still returns `Miss`.
5. **Trust layer.** Back in `TrackingSession::step` (`session.rs`): if a gap is
   open, the mid-gap guards can *demote* a suspicious `Found` back to `Miss`
   (too far, or, for the Template tracker, below `reacquire_min_score`), and
   the tracker forgets what it learned from it (`Tracker::refused`). A
   surviving `Found` calls
   `track.observed(position, dt)` (re-derives velocity, resets uncertainty) and
   pushes a `Sample`. A `Miss` extends the gap; past `coast_limit` it flips to
   `NeedsReseed` (§4).
6. **Tell the GUI.** `tx.send(TrackingMessage::Progress{…})`. The UI's
   `poll_tracking` (`state/jobs.rs`) drains it next repaint (§2). Watch: the
   worker never touches egui; the GUI never touches the tracker.
7. **Loop.** Back to step 1 until EOF → `Done(BarPath)` → offline maths
   (velocity, reps, export) fire *once*, on the finished aggregate (§5.4–§5.6).

**Fastest way to see it live:** the headless CLI runs the identical
`TrackingSession` with no GUI in the way —
`tracker-app track <video> --seed-frame N --seed X,Y --out out/dbg` — then read
the CSV. Reproduction recipes: [e2e-results.md](e2e-results.md).

---

## 10. Why this, and not that — the decision ledger

The load-bearing "why we picked A over B" calls, each with where to read more.

| Decision | Why not the obvious alternative | Deeper |
|---|---|---|
| **Template matching**, not frame-differencing / background subtraction | Differencing tells you *something* moved in a region, not *which object* or *where a specific point went*, and it breaks the instant the camera moves. We need one object's trajectory. | [theory §10.1](theory.md#101-do-we-compare-pixel-by-pixel-do-we-subtract-one-frame-from-another) |
| **ZNCC**, not SSD or plain NCC | SSD breaks on any brightness change; NCC survives gain but not offset. ZNCC is algebraically invariant to *both* (positive affine luma) — a plate stays a `1.0` match through a rep as lighting shifts. | [theory §2](theory.md#2-template-matching-theory) |
| **Integer-pixel arg-max**, no sub-pixel refinement | Sub-pixel (DIC's IC-GN) polishes below our several-pixel camera-noise floor; a barbell moves tens of px/frame. Not worth the machinery. | [theory §10.7](theory.md#107-why-we-stop-where-dic-keeps-going) |
| **Dual template** (anchor + adaptive), not single | Anchor-only goes stale and loses the plate; adaptive-only ratchets onto the wrong object (drift). Two templates + `update_threshold` gate + a pull to the anchor get both. | [theory §3](theory.md#3-seed--template-pinpointing), [§6.1 (2)](#2-looking-back--was-this-patch-the-bar-in-the-last-picture) |
| **Motion-model prediction** stretches the search window | A window around the last position lags a fast bar, one around a constant-velocity guess misses a bar that has hit the floor; the window covers both (audit F1). Same idea as DIC's reliability-guided propagation, but across time. | [theory §10.6](theory.md#106-side-by-side--dic-vs-image-tracker), `motion.rs` |
| **Lost is opt-in, default OFF** | Confidence can't reliably separate a dim-but-correct track from a false lock; a wrong terminal fire kills a good run. So the terminal state stays off unless footage has reliable confidence. | [§4](#the-two-lost-the-bar-outcomes--they-are-opposites-dont-conflate-them) |
| **Worker thread** for tracking, never in `update` | A synchronous decode in the egui loop froze the window (the OS "not responding" dialog). The render loop must never block. | [gui-threading.md](gui-threading.md) |
| **Ground truth grades correctness**, self-metrics only steer | ZNCC score / jitter / gap-count are all *maxed* by a confident false lock. They can't referee themselves. | [§6](#6-confidence-vs-correctness--the-load-bearing-lesson) |
| **`tracker-core` dependency-free**, IO only in `tracker-app` | Keeps the domain testable without ffmpeg (357 pure tests run in under a second) and makes the layering compiler-enforced. | [architecture §3](architecture.md#3-layers-and-the-dependency-rule) |
| **No video stabilization (yet)**, tripod guidance instead | Small shake is absorbed by the moving search window; real stabilization warps pixels (its own noise) and must be graded before trusting. A frame-source decorator is the clean place if we build it. | [theory §10.4](theory.md#104-what-if-the-video-shakes-can-we-stabilize-first) |
