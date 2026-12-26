//! Rep segmentation (task 5.3): splits a `VelocitySample` series into
//! `Rep`s (see CONTEXT.md, "Rep") by the sign of `vy`.
//!
//! Per `velocity.rs`'s documented axis convention (image y grows downward),
//! a descending bar (eccentric phase) has `vy > 0` and an ascending bar
//! (concentric phase) has `vy < 0`. A squat/bench rep is one eccentric phase
//! followed by one concentric phase. A deadlift rep is one concentric pull
//! followed by its eccentric lowering to the floor; every pull is its own
//! rep (owner ruling 2026-10-28), so a touch-and-go set counts one rep per
//! pull. Its rules are in `deadlift.rs` (see `segment_reps_for_lift`).
//!
//! ## Robustness
//! Real velocity series are noisy, so a naive "first sign change starts a
//! rep" approach mis-fires constantly. This module instead:
//!
//! 1. **Dead-band / hysteresis** — a sample only counts as `Descending` or
//!    `Ascending` if `|vy|` exceeds `min_velocity` (config). Samples below
//!    that stay `Idle`, which covers both genuine rest between reps and
//!    the near-zero crossing at the bottom of a rep (or top, between
//!    reps).
//! 2. **Minimum phase duration** — a run of consecutive `Descending` (or
//!    `Ascending`) samples shorter than `min_phase_duration_seconds` is
//!    jitter, not a real phase, and gets folded back into `Idle`. When the
//!    lift is known, a slip that short does not end a phase that goes on
//!    afterwards for at least `min_displacement`; without a lift it does, so
//!    that those results stay as they were.
//! 3. **Idle is free-form** — `Idle` runs of any length/position are
//!    allowed between and inside reps (rest between reps, or a pause at
//!    the bottom of a squat); they never need to meet a minimum duration.
//!    In a squat or a bench press this has two more sides. A bar that is held
//!    still creeps by a few pixels, so a run that travels less than
//!    `min_displacement` does not stand between the way down and the way up.
//!    It belongs to the way up when the bar does not come back to the bottom
//!    after it (within a tenth of the way down): a rep that gets stuck early is
//!    measured from its lowest point, the time it was stuck included. And a
//!    pause of over 10 s ends the rep: nobody holds a loaded bar down there for
//!    that long and then lifts it.
//! 4. **Minimum displacement** — each phase of a candidate rep must cover
//!    at least `min_displacement` of vertical travel (integrated from the
//!    velocity series); slow sustained drift (walkout/unrack shuffling)
//!    passes the two gates above but only travels a few pixels, and is
//!    discarded here rather than counted.
//! 5. **Incomplete trailing squat reps are dropped** — an eccentric phase
//!    with no following concentric phase (e.g. the clip ends mid-descent) is
//!    not emitted by `segment_reps`, since depth/velocity metrics (5.4) for
//!    it would be bogus. The same goes for an ascent still under way: when
//!    the ascending run reaches the last sample and the way up is at least
//!    `min_displacement` shorter than the descent, the rep is held back until
//!    more samples show how far it gets. Live counting segments a partial
//!    series, so without this a half-finished rep was counted, and graded as
//!    velocity loss. An ascent that has all but recovered the descent is
//!    emitted, so a clip that stops at lockout keeps its last rep.
//!    A deadlift differs only in that the pull is the lift: a finished pull
//!    at the end of the data is kept without its lowering. A pull still
//!    under way at the last sample follows the rule above, measured against
//!    the previous rep's lowering; the first pull has nothing to be measured
//!    against and is held back until it stops moving up.
//! 6. **More up and down than sideways** — a loaded bar goes up and down. A
//!    lifter who steps back from the rack, or a phone that is picked up, moves
//!    the bar in the picture at least as much sideways. A squat or a bench
//!    press whose sideways range is over its limit (`MOST_SIDEWAYS_SQUAT`,
//!    `MOST_SIDEWAYS_BENCH`) times its range up and down is no rep. Only
//!    movement that was seen counts here, not what lies across a gap or a
//!    missing frame. One moment within the limit is enough from where the rep
//!    first counts (rule 5), so a rep is rarely lost for where the bar goes
//!    afterwards. Newer points still change the last speeds of a growing
//!    series, so a moment is judged without its last `SPEED_REACH` samples.
//!    That is no guarantee for the live count: where the rep first counts can
//!    still move a little, so close to the limit a rep may show for a few
//!    pictures and go away again, and a way up that seemed to have ended and
//!    then goes on is judged again. A deadlift has no such rule: most false
//!    pulls that were recorded go more up than sideways.
//!
//! ## Indices
//! `Rep` fields are indices into the `velocity` slice passed to
//! `segment_reps` (not raw video frame numbers) — callers who need a frame
//! number can look up `velocity[idx].frame_index`.

use crate::lift::LiftType;
use crate::velocity::VelocitySample;
use std::ops::RangeInclusive;

/// Configuration for `segment_reps`, built via `RepSegmentationConfig::builder()`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RepSegmentationConfig {
    min_velocity: f64,
    min_phase_duration_seconds: f64,
    min_displacement: f64,
    plate_size: Option<f64>,
}

impl RepSegmentationConfig {
    /// Starts a builder with sensible defaults; see `default_config`.
    pub fn builder() -> RepSegmentationConfigBuilder {
        RepSegmentationConfigBuilder::default()
    }

    /// Sensible defaults, assuming ~30-60fps footage and a 2-6s squat rep:
    /// - `min_velocity` 5.0: a dead-band on `|vy|` in whatever unit the
    ///   `VelocitySample`s carry (px/s or m/s per `Calibration`). 5.0 is
    ///   tuned for the common uncalibrated px/s case; callers working in
    ///   m/s (bar speeds are typically well under 1-2 m/s) should override
    ///   this to something like `0.02`-`0.05` m/s.
    /// - `min_phase_duration_seconds` 0.15: comfortably shorter than a real
    ///   eccentric/concentric phase (roughly 1-3s each within a 2-6s rep)
    ///   but long enough to reject single/double-frame jitter even at
    ///   60fps (0.15s is ~9 frames at 60fps, ~4-5 at 30fps).
    /// - `min_displacement` 40.0: minimum vertical travel each of a rep's
    ///   eccentric and concentric phases must cover, in whatever unit the
    ///   positions feeding the `VelocitySample`s carry (px uncalibrated, m
    ///   per `Calibration`). Guards against the walkout/unrack phantom-rep
    ///   bug (task 15.1): slow sustained setup drift passes both the
    ///   velocity dead-band and the phase-duration gate but only travels a
    ///   handful of pixels. In our test footage a real squat covers ~180 px
    ///   of ROM while walkout wobble stays well under 50 px, so 40 px sits
    ///   comfortably between them for typical framing; callers working in
    ///   meters should override to something like `0.15` m.
    pub fn default_config() -> Self {
        Self {
            min_velocity: 5.0,
            min_phase_duration_seconds: 0.15,
            min_displacement: 40.0,
            plate_size: None,
        }
    }

    /// The same config knowing the plate's diameter, in the samples' position
    /// units; a deadlift pull is then also judged against it.
    pub fn with_plate_size(mut self, diameter: f64) -> Self {
        self.plate_size = (diameter.is_finite() && diameter > 0.0).then_some(diameter);
        self
    }

    pub fn plate_size(&self) -> Option<f64> {
        self.plate_size
    }

    /// Dead-band threshold on `|vy|` below which a sample is `Idle`.
    pub fn min_velocity(&self) -> f64 {
        self.min_velocity
    }

    /// Minimum duration (seconds) a `Descending`/`Ascending` run must span
    /// to count as a real phase rather than jitter.
    pub fn min_phase_duration_seconds(&self) -> f64 {
        self.min_phase_duration_seconds
    }

    /// Minimum vertical travel (position units: px or m) each phase of a
    /// candidate rep must cover; candidates below it are discarded.
    pub fn min_displacement(&self) -> f64 {
        self.min_displacement
    }
}

impl Default for RepSegmentationConfig {
    fn default() -> Self {
        Self::default_config()
    }
}

/// Builder for `RepSegmentationConfig`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RepSegmentationConfigBuilder {
    inner: RepSegmentationConfig,
}

impl RepSegmentationConfigBuilder {
    pub fn min_velocity(mut self, threshold: f64) -> Self {
        self.inner.min_velocity = threshold;
        self
    }

    pub fn min_phase_duration_seconds(mut self, seconds: f64) -> Self {
        self.inner.min_phase_duration_seconds = seconds;
        self
    }

    pub fn min_displacement(mut self, displacement: f64) -> Self {
        self.inner.min_displacement = displacement;
        self
    }

    pub fn build(self) -> RepSegmentationConfig {
        self.inner
    }
}

/// One repetition of the lift (see CONTEXT.md, "Rep"), as indices into the
/// `velocity` slice passed to `segment_reps`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rep {
    /// Which phase comes first. The three index fields below are stored in
    /// time order (first sample, turnaround, last sample), so their meaning
    /// depends on `order`: for `EccentricFirst` (squat, bench) they are the
    /// start of the descent, the bottom, and the end of the ascent; for
    /// `ConcentricFirst` (deadlift) the phase roles swap: `eccentric_start`
    /// is the start of the pull (the floor), `bottom` is the lockout (the
    /// top, not the lowest point) and `concentric_end` is the end of the
    /// lowering. Do not read the fields by name for phase meaning; use the
    /// accessors `start_frame_index`, `end_index`, `turn_index`,
    /// `bottom_index`, `eccentric_span` and `concentric_span`.
    pub order: PhaseOrder,
    /// First sample of the rep, in time order: the start of the descent
    /// (`EccentricFirst`) or the start of the pull (`ConcentricFirst`). Use
    /// `start_frame_index()`.
    pub eccentric_start: usize,
    /// The turnaround between the two phases, in time order: the bottom of
    /// the descent (`EccentricFirst`; the last descending sample, the midpoint
    /// of an `Idle` pause, or the lowest sample of a pause in which the bar
    /// moves) or the lockout (`ConcentricFirst`; the
    /// last pulling sample, or the midpoint of a lockout pause). Use
    /// `turn_index()`; the lowest bar position is `bottom_index()`. This is
    /// where the rep turned around, not where the bar stopped or began
    /// moving: after a still pause it sits mid-pause.
    pub bottom: usize,
    /// First sample of the concentric (ascent) motion. Any pause before it
    /// (at the bottom of a squat, on the floor) is excluded, so concentric
    /// velocity is measured from here. The time a squat or a bench press is
    /// stuck above the bottom is part of the motion (module docs, rule 3).
    pub concentric_start: usize,
    /// Last sample of the concentric (ascent) motion. Differs from
    /// `concentric_end` only for `ConcentricFirst`, where it is the end of
    /// the pull: neither a lockout pause nor the lowering is ascent time.
    pub concentric_stop: usize,
    /// Last sample of the rep, in time order: the end of the ascent
    /// (`EccentricFirst`) or the end of the lowering (`ConcentricFirst`: see
    /// `segment_reps_for_lift`; for a pull at the end of the data with no
    /// lowering, the end of the pull). Use `end_index()`.
    pub concentric_end: usize,
}

/// Which phase of a rep comes first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhaseOrder {
    /// Descent then ascent (squat, bench): the default.
    EccentricFirst,
    /// Ascent then descent (deadlift: pull from the floor, then lower).
    ConcentricFirst,
}

impl Rep {
    /// First sample of the rep, whichever phase comes first.
    pub fn start_frame_index(&self) -> usize {
        self.eccentric_start
    }

    /// Last sample of the rep, whichever phase comes last.
    pub fn end_index(&self) -> usize {
        self.concentric_end
    }

    /// Index of the turnaround between the two phases (squat: bottom of the
    /// descent; deadlift: lockout).
    pub fn turn_index(&self) -> usize {
        self.bottom
    }

    /// Index of the lowest bar position: squat/bench = the turnaround,
    /// deadlift = the start of the pull (the floor).
    pub fn bottom_index(&self) -> usize {
        match self.order {
            PhaseOrder::EccentricFirst => self.bottom,
            PhaseOrder::ConcentricFirst => self.eccentric_start,
        }
    }

    /// Inclusive sample range of the eccentric (downward) phase.
    pub fn eccentric_span(&self) -> RangeInclusive<usize> {
        match self.order {
            PhaseOrder::EccentricFirst => self.eccentric_start..=self.bottom,
            PhaseOrder::ConcentricFirst => self.bottom..=self.concentric_end,
        }
    }

    /// Inclusive sample range in which the bar is actually going up, without
    /// the pause that `concentric_span()` can include at the turnaround.
    /// Concentric velocity is measured over this.
    pub fn concentric_motion(&self) -> RangeInclusive<usize> {
        self.concentric_start..=self.concentric_stop
    }

    /// Inclusive sample range of the concentric (upward) phase.
    pub fn concentric_span(&self) -> RangeInclusive<usize> {
        match self.order {
            PhaseOrder::EccentricFirst => self.bottom..=self.concentric_end,
            PhaseOrder::ConcentricFirst => self.eccentric_start..=self.bottom,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    Idle,
    Descending,
    Ascending,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Run {
    pub(crate) phase: Phase,
    pub(crate) start: usize,
    pub(crate) end: usize, // inclusive
}

/// Segments `velocity` into `Rep`s by the sign of `vy` (see module docs for
/// the noise-robustness rules). Returns reps in chronological order;
/// trailing incomplete reps (descent with no following ascent, or with an
/// ascent still under way) are dropped.
pub fn segment_reps(velocity: &[VelocitySample], config: RepSegmentationConfig) -> Vec<Rep> {
    if velocity.len() < 2 {
        return Vec::new();
    }
    down_first_reps(velocity, &label_runs(velocity, config), config)
}

fn down_first_reps(
    velocity: &[VelocitySample],
    runs: &[Run],
    config: RepSegmentationConfig,
) -> Vec<Rep> {
    let mut reps = Vec::new();
    let mut i = 0;
    while i < runs.len() {
        if runs[i].phase != Phase::Descending {
            i += 1;
            continue;
        }

        let eccentric_start = runs[i].start;
        let mut bottom = runs[i].end;
        let mut j = i + 1;

        if j < runs.len() && runs[j].phase == Phase::Idle {
            bottom = (runs[j].start + runs[j].end) / 2;
            j += 1;
        }

        if j < runs.len() && runs[j].phase == Phase::Ascending {
            // Displacement gate (task 15.1): each phase of a real rep must
            // cover a minimum vertical travel. Per-phase (rather than total
            // ROM) so that an asymmetric candidate — e.g. a long slow drift
            // down with only a tiny bounce back up — is rejected too; for a
            // genuine rep the two phases cover roughly the same distance,
            // and any idle pause at the bottom contributes ~nothing, so
            // per-phase and total-ROM agree on real reps. Undersized
            // candidates are discarded outright (both phases consumed),
            // never merged into a neighbor.
            let eccentric_travel = run_displacement(velocity, &runs[i]);
            let concentric_travel = run_displacement(velocity, &runs[j]);
            // Rule 5: still ascending at the last sample, well short of
            // where the descent started.
            let unfinished = runs[j].end == velocity.len() - 1
                && eccentric_travel - concentric_travel >= config.min_displacement;
            if eccentric_travel >= config.min_displacement
                && concentric_travel >= config.min_displacement
                && !unfinished
            {
                reps.push(Rep {
                    order: PhaseOrder::EccentricFirst,
                    eccentric_start,
                    bottom,
                    concentric_start: runs[j].start,
                    concentric_stop: runs[j].end,
                    concentric_end: runs[j].end,
                });
            }
        }
        // Without a following ascent it is an incomplete trailing rep, which
        // is not emitted.
        i = j;
    }

    reps
}

fn phase_of(sample: &VelocitySample, config: RepSegmentationConfig) -> Phase {
    if sample.vy > config.min_velocity {
        Phase::Descending
    } else if sample.vy < -config.min_velocity {
        Phase::Ascending
    } else {
        Phase::Idle
    }
}

/// Labels each sample Idle/Descending/Ascending (dead-band), folds
/// too-short runs into Idle, and returns the regrouped runs.
fn label_runs(velocity: &[VelocitySample], config: RepSegmentationConfig) -> Vec<Run> {
    let mut labels: Vec<Phase> = velocity.iter().map(|s| phase_of(s, config)).collect();

    // Fold Descending/Ascending runs shorter than min_phase_duration back
    // into Idle (jitter, not a real phase).
    for run in group_runs(&labels) {
        let duration = velocity[run.end].t_seconds - velocity[run.start].t_seconds;
        if duration < config.min_phase_duration_seconds {
            labels[run.start..=run.end].fill(Phase::Idle);
        }
    }

    // Regroup now that short runs have been folded into Idle, so adjacent
    // Idle runs merge into one.
    group_runs(&labels)
}

/// `label_runs` for a known lift: a slip the other way, too short for a phase,
/// does not end a phase that then goes on for a real distance. Bobbing at the
/// top after the way up does end it.
pub(crate) fn label_lift_runs(
    velocity: &[VelocitySample],
    config: RepSegmentationConfig,
) -> Vec<Run> {
    let runs = label_runs(velocity, config);
    let mut labels = vec![Phase::Idle; velocity.len()];
    for run in &runs {
        labels[run.start..=run.end].fill(run.phase);
    }
    for w in runs.windows(3) {
        let (phase, pause) = (w[0].phase, &w[1]);
        let slipped = velocity[pause.start..=pause.end]
            .iter()
            .map(|sample| phase_of(sample, config))
            .any(|label| label != Phase::Idle && label != phase);
        let duration = velocity[pause.end].t_seconds - velocity[pause.start].t_seconds;
        if pause.phase == Phase::Idle
            && w[2].phase == phase
            && slipped
            && duration < config.min_phase_duration_seconds
            && run_displacement(velocity, &w[2]) >= config.min_displacement
        {
            labels[pause.start..=pause.end].fill(phase);
        }
    }
    group_runs(&labels)
}

/// The longest pause at the bottom of a squat or a bench press, from the end of
/// the way down to the start of the way up. Nobody holds a loaded bar down there
/// for longer and then lifts it: the longest pause recorded took about 4 s. A
/// bar that stays down for longer lies on the pins or in the rack.
const LONGEST_PAUSE_SECONDS: f64 = 10.0;

/// The bar is at the bottom while it is within this share of the way down from
/// its lowest point. A bar that is held there creeps by less (up to 4% in the
/// recorded sets); a way up that gets stuck does so higher up.
const BOTTOM_SHARE: f64 = 0.10;

/// The largest sideways range of a squat, as a share of its way down or up.
/// Recorded squats stay under 0.3 and still pass with the phone turned by 28
/// degrees. Where the tracked point slipped they reach 0.5, which leaves 18
/// degrees (docs/theory.md, section 6).
const MOST_SIDEWAYS_SQUAT: f64 = 1.0;

/// The same for a bench press, where the bar moves in a curve between the
/// shoulders and the chest: recorded ones reach 0.5, and 0.95 is the most to
/// expect (docs/theory.md, section 6). The rest is for a phone that is not
/// level, by up to 12 degrees.
const MOST_SIDEWAYS_BENCH: f64 = 1.5;

/// The reps of a squat or a bench press: a way down, a pause that is not too
/// long, and a way up. Smaller movements between the two are part of the pause
/// or of the way up (module docs, rule 3). With `most_sideways` times as far
/// sideways as up and down, it is no rep (rule 6).
fn squat_or_bench_reps(
    velocity: &[VelocitySample],
    config: RepSegmentationConfig,
    most_sideways: f64,
) -> Vec<Rep> {
    let runs = label_lift_runs(velocity, config);
    let height = heights(velocity);
    let seen = without_gaps(velocity);
    let across = travel(&seen, |sample| sample.vx);
    let along = travel(&seen, |sample| sample.vy);
    let phases: Vec<usize> = (0..runs.len())
        .filter(|&i| {
            runs[i].phase != Phase::Idle
                && run_displacement(velocity, &runs[i]) >= config.min_displacement
        })
        .collect();
    phases
        .windows(2)
        .map(|pair| (pair[0], pair[1]))
        .filter(|&(down, up)| {
            runs[down].phase == Phase::Descending && runs[up].phase == Phase::Ascending
        })
        .filter_map(|(down, up)| {
            let (bottom, concentric_start) = turn_and_rise(&height, &runs[down..=up]);
            let (down, up) = (&runs[down], &runs[up]);
            let went_down = height[down.start] - height[down.end];
            // Rule 5: still ascending at the last sample, well short of the
            // way down.
            let short_at = |now: usize| {
                went_down - (height[now] - height[concentric_start]) >= config.min_displacement
            };
            let unfinished = up.end == velocity.len() - 1 && short_at(up.end);
            let pause = velocity[concentric_start].t_seconds - velocity[down.end].t_seconds;
            // Rule 6, from where the rep counts while the bar still goes up. The
            // newest samples may still change, so they are not judged.
            let counts_at = |now: usize| {
                height[now] - height[up.start] >= config.min_displacement && !short_at(now)
            };
            let vertical = (up.start..=up.end)
                .filter(|&now| counts_at(now) || now == up.end)
                .any(|now| {
                    let known = now.saturating_sub(SPEED_REACH).max(down.start);
                    let rep = down.start..=known;
                    range(&across[rep.clone()]) <= most_sideways * range(&along[rep])
                });
            (pause <= LONGEST_PAUSE_SECONDS && !unfinished && vertical).then_some(Rep {
                order: PhaseOrder::EccentricFirst,
                eccentric_start: down.start,
                bottom,
                concentric_start,
                concentric_stop: up.end,
                concentric_end: up.end,
            })
        })
        .collect()
}

/// A speed is worked out from this many pictures before and after its own: two
/// for the smoothing and one for the difference (`velocity_series` with the
/// window of 5 that every caller here uses).
const SPEED_REACH: usize = 3;

/// `velocity` without the movement that nobody saw: the step across a gap or a
/// missing picture, and the samples beside a gap, into which the smoothing mixes
/// its made-up positions. It stops at a missing picture, so there the samples
/// beside it are as good as any.
fn without_gaps(velocity: &[VelocitySample]) -> Vec<VelocitySample> {
    let picture_missing = |i: usize| {
        let mut steps = velocity[i.saturating_sub(1)..velocity.len().min(i + 2)].windows(2);
        steps.any(|step| step[1].frame_index > step[0].frame_index + 1)
    };
    let made_up: Vec<bool> = (0..velocity.len())
        .map(|i| velocity[i].from_interpolated && !picture_missing(i))
        .collect();
    let mut seen = velocity.to_vec();
    for (i, sample) in seen.iter_mut().enumerate() {
        // The flag already covers one of the pictures that a speed reaches.
        let beside = i.saturating_sub(SPEED_REACH - 1)..made_up.len().min(i + SPEED_REACH);
        if sample.from_interpolated || made_up[beside].contains(&true) {
            (sample.vx, sample.vy) = (0.0, 0.0);
        }
    }
    seen
}

fn range(values: &[f64]) -> f64 {
    let least = values.iter().copied().fold(f64::INFINITY, f64::min);
    values.iter().copied().fold(f64::NEG_INFINITY, f64::max) - least
}

/// Where the bar turns and where its way up starts, in `runs` from a way down
/// to a way up. A bar at rest between them turns in the middle of the rest.
/// When it moves there, it turns at its lowest point, and the way up starts
/// with the first rise after which the bar is not at the bottom again.
fn turn_and_rise(height: &[f64], runs: &[Run]) -> (usize, usize) {
    let (down, up) = (&runs[0], &runs[runs.len() - 1]);
    match &runs[1..runs.len() - 1] {
        [] => (down.end, up.start),
        [rest] => ((rest.start + rest.end) / 2, up.start),
        pause => {
            let turn = (down.end..=up.start)
                .min_by(|&a, &b| height[a].total_cmp(&height[b]))
                .unwrap_or(down.end);
            let at_bottom = height[turn] + BOTTOM_SHARE * (height[down.start] - height[turn]);
            let last = (turn..=up.start)
                .rfind(|&i| height[i] <= at_bottom)
                .unwrap_or(turn);
            let rise = pause
                .iter()
                .find(|run| run.phase == Phase::Ascending && run.end > last);
            (turn, rise.map_or(up.start, |run| run.start))
        }
    }
}

/// Like `segment_reps`, but honours the lift's phase order. `Deadlift` is
/// concentric-then-eccentric and every pull is its own rep (owner ruling
/// 2026-10-28): a rep ends when the bar returns to the floor, whether or not
/// it rests there, so a touch-and-go set counts one rep per pull and each
/// rep's `concentric_span()` is that pull alone. Squat and bench press are
/// segmented like `segment_reps` (EccentricFirst), but a short slip of the
/// tracked point does not end a phase, a bar that creeps at the bottom does not
/// lose the rep, the pause there has a limit, and a movement that goes too far
/// sideways is no rep (module docs, rules 2, 3 and 6). `Unknown` is exactly
/// `segment_reps`.
///
/// Definitions for the deadlift (heights are measured from where the pull
/// started, by integrating `vy`):
/// - **Pull**: a run of `Ascending` samples, joined with a later one while the
///   bar has not come down half of the way it went up, when only `Idle` lies
///   between (a sticking point or a pause) or when the later one takes the bar
///   higher by more than a tenth of the pull (a hitch). It starts at the last
///   rest of over 2 s that follows a rise of a quarter of the pull or less.
///   The `turn` is the end of the pull, or the midpoint of the lockout pause
///   (`Idle`) between the pull and its lowering.
/// - **Lowering**: everything after the pull up to the next one, which can
///   start only once the bar is half way down. A sub-gate `Ascending` run
///   there is a blip when the descent resumes after it.
/// - **End**: the first sample back within a tenth of the pull's height of
///   where it started; when there is none (blocks, a tilted camera, a bar
///   that settles elsewhere), the first sample where 95% of the lowering's
///   travel is done. Both look no further than the first rest of 1 s once the
///   bar is half way down.
/// - **Gate**: the pull AND the whole lowering must each travel at least
///   `min_displacement`, otherwise the candidate is jitter.
/// - **False pulls**: a small hop within 1 s of a rep is the bar bouncing.
///   With the plate size known (`with_plate_size`), a pull under 0.8 or over
///   3 plates is none, when another pull is within them. A pull under half of the tallest that came back to the
///   floor is not a rep, nor is one outside 0.5 to 1.5 times the median of
///   what is then left of those; with none back, only the plate judges.
/// - **End of data**: a pull that reaches `min_displacement` but whose
///   lowering is truncated by the end of the data (or absent) is KEPT: the
///   lift happened. The lowering gate is not applied there; with no
///   lowering at all, `turn` and the rep end are the last sample of the
///   pull. (Squat descents with no ascent are still dropped.)
/// - **Unfinished**: a pull still ascending at the last sample is held back
///   unless it has all but matched the previous rep's lowering (module docs,
///   rule 5).
pub fn segment_reps_for_lift(
    lift: LiftType,
    velocity: &[VelocitySample],
    config: RepSegmentationConfig,
) -> Vec<Rep> {
    match lift {
        LiftType::Unknown => segment_reps(velocity, config),
        LiftType::Squat => squat_or_bench_reps(velocity, config, MOST_SIDEWAYS_SQUAT),
        LiftType::Bench => squat_or_bench_reps(velocity, config, MOST_SIDEWAYS_BENCH),
        LiftType::Deadlift => crate::deadlift::segment(velocity, config),
    }
}

/// Absolute vertical travel over a run, by trapezoidal integration of `vy`
/// over the run's sample times. Units follow the samples (px or m).
///
/// Assumes strictly increasing `t_seconds` — `velocity_series` already
/// rejects non-monotonic input (`VelocityError::NonMonotonicTime`), so
/// every caller in this crate feeds monotone times; `dt` is still clamped
/// to ≥0 so a hostile direct caller degrades to underestimating travel
/// (rep discarded) rather than producing negative/NaN displacement.
/// Slight underestimate vs true ROM is inherent: only samples inside the
/// run are integrated, excluding sub-dead-band ramp tails — fine given the
/// 40 px gate vs ~190 px real-rep margin.
pub(crate) fn run_displacement(velocity: &[VelocitySample], run: &Run) -> f64 {
    let way = |w: &[VelocitySample]| {
        0.5 * (w[0].vy + w[1].vy) * (w[1].t_seconds - w[0].t_seconds).max(0.0)
    };
    let ways = velocity[run.start..=run.end].windows(2).map(way);
    ways.sum::<f64>().abs()
}

/// How far the bar is above the first sample, at every sample (positive up, in
/// the samples' position units).
pub(crate) fn heights(velocity: &[VelocitySample]) -> Vec<f64> {
    travel(velocity, |sample| -sample.vy)
}

/// How far the bar is from the first sample, at every sample, by trapezoidal
/// integration of `speed`.
fn travel(velocity: &[VelocitySample], speed: fn(&VelocitySample) -> f64) -> Vec<f64> {
    let mut at = vec![0.0];
    for w in velocity.windows(2) {
        let dt = (w[1].t_seconds - w[0].t_seconds).max(0.0);
        let last = at[at.len() - 1];
        at.push(last + 0.5 * (speed(&w[0]) + speed(&w[1])) * dt);
    }
    at
}

/// Groups a label sequence into contiguous runs.
fn group_runs(labels: &[Phase]) -> Vec<Run> {
    let mut runs = Vec::new();
    let mut idx = 0;
    while idx < labels.len() {
        let phase = labels[idx];
        let start = idx;
        while idx < labels.len() && labels[idx] == phase {
            idx += 1;
        }
        runs.push(Run {
            phase,
            start,
            end: idx - 1,
        });
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::velocity::VelocityUnit;

    /// Builds a `VelocitySample` series from a list of `vy` values, one
    /// sample per 1/30s frame (30fps), with `vx`/`speed` unused (0.0).
    fn series(vys: &[f64]) -> Vec<VelocitySample> {
        vys.iter()
            .enumerate()
            .map(|(i, &vy)| VelocitySample {
                frame_index: i as u64,
                t_seconds: i as f64 / 30.0,
                vx: 0.0,
                vy,
                speed: vy.abs(),
                unit: VelocityUnit::PixelsPerSecond,
                from_interpolated: false,
            })
            .collect()
    }

    fn default_config() -> RepSegmentationConfig {
        RepSegmentationConfig::builder()
            .min_velocity(5.0)
            .min_phase_duration_seconds(0.15)
            .build()
    }

    /// A single clean rep: ~1s idle, ~1s descent ramping vy up to 400,
    /// ~1s ascent ramping vy down to -400, ~1s idle. At 30fps that's 120
    /// samples total, comfortably above the min phase duration, and each
    /// phase integrates to ~190 px of travel — realistic (a real squat in
    /// our test footage covers ~180 px of ROM) and comfortably above the
    /// 40 px `min_displacement` gate. (Pre-15.1 this ramped to only 50,
    /// i.e. ~25 px of travel, which no real rep has.)
    fn clean_rep(idle_before: usize, idle_after: usize) -> Vec<f64> {
        let mut vys = vec![0.0; idle_before];
        for i in 0..30 {
            vys.push(400.0 * (i as f64 / 29.0)); // descent: ramp 0 -> 400
        }
        for i in 0..30 {
            vys.push(-400.0 * (i as f64 / 29.0)); // ascent: ramp 0 -> -400
        }
        vys.extend(vec![0.0; idle_after]);
        vys
    }

    /// Heights at 30 samples a second, as velocities.
    fn at_heights(ys: &[f64]) -> Vec<VelocitySample> {
        let points: Vec<crate::bar_path::PathPoint> = ys
            .iter()
            .enumerate()
            .map(|(i, &y)| crate::bar_path::PathPoint {
                frame_index: i as u64,
                t_seconds: i as f64 / 30.0,
                position: crate::geometry::Point::new(0.0, y),
                source: crate::session::Source::Tracked,
                confidence: None,
            })
            .collect();
        crate::velocity::velocity_series(&points, 5, None).unwrap()
    }

    /// Down 240, 25 up, the tracked point slips back 20 and goes on up.
    fn rep_with_a_slip() -> Vec<f64> {
        let mut ys: Vec<f64> = (0..=40).map(|i| 100.0 + 6.0 * f64::from(i)).collect();
        ys.extend((1..=10).map(|i| 340.0 - 2.5 * f64::from(i)));
        ys.extend((0..=43).map(|i| 335.0 - 5.5 * f64::from(i)));
        ys.extend([98.0; 30]);
        ys
    }

    #[test]
    fn a_slip_of_a_few_samples_does_not_end_the_way_up_of_a_lift() {
        let ys = rep_with_a_slip();
        for lift in [LiftType::Squat, LiftType::Bench] {
            let config = RepSegmentationConfig::default_config();
            let reps = segment_reps_for_lift(lift, &at_heights(&ys), config);
            assert_eq!(reps.len(), 1, "{reps:?}");
            let top = reps[0].end_index();
            assert!(ys[top] < 110.0, "ends at the top, not at {}", ys[top]);
        }
    }

    #[test]
    fn a_plate_size_that_is_no_size_is_ignored() {
        // It comes from a calibration, a click or the plate finder.
        let mut vys = vec![0.0; 30];
        vys.extend([-200.0; 30]);
        vys.extend([200.0; 30]);
        vys.extend([0.0; 30]);
        let config = default_config();
        let pulls = |config| segment_reps_for_lift(LiftType::Deadlift, &series(&vys), config);
        assert_eq!(pulls(config).len(), 1);
        for size in [f64::NAN, f64::INFINITY, 0.0, -200.0] {
            let sized = config.with_plate_size(size);
            assert_eq!(sized.plate_size(), None, "{size}");
            assert_eq!(pulls(sized), pulls(config), "{size}");
        }
    }

    #[test]
    fn a_path_of_less_than_two_samples_has_no_reps() {
        use LiftType::*;
        for vys in [&[][..], &[200.0], &[-200.0]] {
            assert_eq!(segment_reps(&series(vys), default_config()), []);
            for lift in [Squat, Bench, Deadlift, Unknown] {
                let reps = segment_reps_for_lift(lift, &series(vys), default_config());
                assert_eq!(reps, [], "{lift:?}");
            }
        }
    }

    #[test]
    fn a_slip_from_one_picture_to_the_next_does_not_end_the_way_up_either() {
        // Never slow enough in between to pass for a rest.
        let mut vys = vec![200.0; 30];
        vys.extend([-100.0; 10]);
        vys.extend([60.0; 3]);
        vys.extend([-200.0; 28]);
        vys.extend([0.0; 30]);
        let config = RepSegmentationConfig::default_config();
        let reps = segment_reps_for_lift(LiftType::Squat, &series(&vys), config);
        assert_eq!(reps.len(), 1, "{reps:?}");
        assert_eq!(reps[0].end_index(), 70, "{reps:?}");
    }

    #[test]
    fn a_slip_half_way_up_does_not_cut_the_way_up_short() {
        // Each half is long enough for a way up of its own.
        let mut vys = vec![200.0; 30];
        vys.extend([-200.0; 15]);
        vys.extend([60.0; 3]);
        vys.extend([-200.0; 15]);
        vys.extend([0.0; 30]);
        let config = RepSegmentationConfig::default_config();
        let reps = segment_reps_for_lift(LiftType::Squat, &series(&vys), config);
        assert_eq!(reps.len(), 1, "{reps:?}");
        assert_eq!(reps[0].concentric_motion(), 30..=62);
    }

    #[test]
    fn lifting_the_bar_into_the_rack_after_a_short_stop_is_not_part_of_the_rep() {
        let mut vys = vec![200.0; 30];
        vys.extend([-200.0; 30]);
        vys.extend([0.0; 3]);
        vys.extend([-60.0; 30]);
        vys.extend([0.0; 30]);
        let config = RepSegmentationConfig::default_config();
        let reps = segment_reps_for_lift(LiftType::Squat, &series(&vys), config);
        assert_eq!(reps.len(), 1, "{reps:?}");
        assert_eq!(reps[0].end_index(), 59, "{reps:?}");
    }

    /// Three reps, 300 down and up in 1.5 s each, with a pause at the bottom in
    /// which the bar moves to the given heights in the given seconds.
    fn paused_set(pause: &[(f64, f64)]) -> Vec<f64> {
        let rep = [&[(1.5, 500.0)], pause, &[(1.5, 200.0), (1.0, 200.0)]].concat();
        from_height_to_height(&rep.repeat(3))
    }

    /// A second of rest at a height of 200, then on to each height in the
    /// given seconds.
    fn from_height_to_height(moves: &[(f64, f64)]) -> Vec<f64> {
        let mut ys = vec![200.0; 30];
        for &(seconds, to) in moves {
            let from = ys[ys.len() - 1];
            let n = (seconds * 30.0) as usize;
            ys.extend((1..=n).map(|k| from + (to - from) * k as f64 / n as f64));
        }
        ys
    }

    const CREEPS_DOWN: [(f64, f64); 3] = [(0.3, 500.0), (0.4, 510.0), (0.3, 510.0)];

    #[test]
    fn a_bar_that_creeps_during_the_pause_at_the_bottom_does_not_lose_the_rep() {
        let creeps_up = [(0.3, 500.0), (0.4, 490.0), (0.3, 490.0)];
        let both_ways = [(0.2, 500.0), (0.3, 508.0), (0.3, 498.0), (0.2, 498.0)];
        let never_still = [(0.5, 510.0), (0.5, 500.0)];
        for pause in [&CREEPS_DOWN[..], &creeps_up, &both_ways, &never_still] {
            let ys = paused_set(pause);
            for lift in [LiftType::Squat, LiftType::Bench] {
                let config = RepSegmentationConfig::default_config();
                let reps = segment_reps_for_lift(lift, &at_heights(&ys), config);
                assert_eq!(reps.len(), 3, "{lift:?}, {pause:?}: {reps:?}");
                for rep in &reps {
                    assert!(ys[rep.start_frame_index()] < 215.0, "{rep:?}");
                    assert!(ys[rep.turn_index()] > 485.0, "{rep:?}");
                    assert!(ys[rep.end_index()] < 215.0, "{rep:?}");
                }
            }
        }
    }

    #[test]
    fn a_creep_during_the_pause_is_no_part_of_the_way_up() {
        let ys = paused_set(&[(0.3, 500.0), (0.4, 490.0), (0.3, 490.0)]);
        let config = RepSegmentationConfig::default_config();
        let reps = segment_reps_for_lift(LiftType::Squat, &at_heights(&ys), config);
        assert_eq!(reps.len(), 3, "{reps:?}");
        for rep in reps {
            // 45 steps of the way up and what the smoothing adds at its ends.
            let up = rep.concentric_motion();
            assert_eq!(ys[*up.start()], 490.0, "{rep:?}");
            assert!(up.count() <= 52, "{rep:?}");
        }
    }

    /// The one squat in `ys`, with its mean speed up in pixels a second.
    fn the_squat(ys: &[f64]) -> (Rep, f64) {
        let reps = squats(ys);
        assert_eq!(reps.len(), 1, "{reps:?}");
        let up = reps[0].concentric_motion();
        let travel = ys[*up.start()] - ys[*up.end()];
        (reps[0], 30.0 * travel / (up.count() - 1) as f64)
    }

    fn squats(ys: &[f64]) -> Vec<Rep> {
        let config = RepSegmentationConfig::default_config();
        segment_reps_for_lift(LiftType::Squat, &at_heights(ys), config)
    }

    /// The mean speed of the same way up after a still pause.
    fn after_a_still_pause() -> f64 {
        let moves = [(1.5, 500.0), (1.0, 500.0), (1.5, 200.0), (1.0, 200.0)];
        the_squat(&from_height_to_height(&moves)).1
    }

    /// The hard rep that velocity loss has to show: it must not read fast.
    #[test]
    fn a_way_up_that_stalls_early_is_measured_from_the_bottom() {
        let ys = from_height_to_height(&[
            (1.5, 500.0),
            (0.5, 500.0),
            (0.6, 465.0),
            (1.0, 465.0),
            (1.5, 200.0),
            (1.0, 200.0),
        ]);
        let (rep, speed) = the_squat(&ys);
        assert_eq!(ys[rep.turn_index()], 500.0, "{rep:?}");
        assert_eq!(ys[rep.concentric_start], 500.0, "{rep:?}");
        // 300 in 3.1 s, and two pictures of smoothing at each end.
        assert!((90.0..97.0).contains(&speed), "{speed}, {rep:?}");
        // Live, it counts once it is up and not while it is stuck.
        let lengths = 2..=ys.len();
        let counted: Vec<usize> = lengths.map(|n| squats(&ys[..n]).len()).collect();
        assert!(counted.is_sorted(), "{counted:?}");
        let height = ys[1 + counted.partition_point(|&n| n == 0)];
        assert!(height < 250.0, "counted at a height of {height}");
    }

    #[test]
    fn a_first_try_that_comes_back_down_is_no_part_of_the_way_up() {
        let ys = from_height_to_height(&[
            (1.5, 500.0),
            (0.6, 465.0),
            (0.6, 500.0),
            (0.5, 500.0),
            (1.5, 200.0),
            (1.0, 200.0),
        ]);
        let (rep, speed) = the_squat(&ys);
        assert_eq!(ys[rep.turn_index()], 500.0, "{rep:?}");
        assert!(
            (speed - after_a_still_pause()).abs() < 3.0,
            "{speed}, {rep:?}"
        );
    }

    #[test]
    fn a_way_down_that_stops_shortly_above_the_bottom_turns_at_the_bottom() {
        let ys = from_height_to_height(&[
            (1.5, 465.0),
            (1.0, 465.0),
            (0.6, 500.0),
            (1.5, 200.0),
            (1.0, 200.0),
        ]);
        let (rep, speed) = the_squat(&ys);
        assert!(ys[rep.turn_index()] > 495.0, "{rep:?}");
        assert!(
            (speed - after_a_still_pause()).abs() < 3.0,
            "{speed}, {rep:?}"
        );
    }

    /// The bar on the pins, or a clip that goes on after a failed rep.
    #[test]
    fn a_pause_of_just_under_ten_seconds_is_a_rep_and_one_of_just_over_is_not() {
        let paused_for = |seconds| {
            let moves = [(1.5, 500.0), (seconds, 500.0), (1.5, 200.0), (1.0, 200.0)];
            squats(&from_height_to_height(&moves)).len()
        };
        assert_eq!(paused_for(9.8), 1);
        assert_eq!(paused_for(10.4), 0);
    }

    /// The limit is for the pause, not for a way up that is stuck.
    #[test]
    fn the_time_a_way_up_is_stuck_does_not_count_as_pause() {
        let ys = from_height_to_height(&[
            (1.5, 500.0),
            (5.0, 500.0),
            (0.6, 465.0),
            (6.0, 465.0),
            (1.5, 200.0),
            (1.0, 200.0),
        ]);
        let (rep, _) = the_squat(&ys);
        assert_eq!(ys[rep.concentric_start], 500.0, "{rep:?}");
    }

    /// A clip that stops at the top keeps its last rep, also when the bar sank
    /// too slowly for a way down of its own during the pause.
    #[test]
    fn a_way_up_as_long_as_the_way_down_is_finished_wherever_it_ends() {
        let ys = from_height_to_height(&[(1.5, 500.0), (9.5, 542.0), (1.7, 242.0)]);
        assert_eq!(squats(&ys).len(), 1);
    }

    #[test]
    fn a_bar_that_stays_down_for_long_and_then_goes_up_is_no_rep() {
        let down_for_long = |down_at: f64, wobble: f64, times: usize| {
            let wobbles = [(1.0, down_at), (0.4, down_at + wobble), (0.4, down_at)];
            // A minute of rest first: the limit is for the pause alone.
            let moves = [
                &[(60.0, 200.0), (0.7, down_at)],
                &wobbles.repeat(times)[..],
                &[(0.7, 200.0), (1.0, 200.0)],
            ];
            from_height_to_height(&moves.concat())
        };
        assert_eq!(squats(&down_for_long(260.0, 15.0, 40)), []);
        assert_eq!(squats(&down_for_long(500.0, 10.0, 100)), []);
        assert_eq!(squats(&down_for_long(500.0, 0.0, 100)), []);
        // 9 s, twice the longest pause recorded.
        assert_eq!(squats(&down_for_long(500.0, 10.0, 5)).len(), 1);
    }

    #[test]
    fn a_bar_at_rest_at_the_bottom_turns_in_the_middle_of_the_rest() {
        for (rest, turn) in [(0, 40), (1, 41), (21, 51)] {
            let phases = [(0.0, 10), (300.0, 31), (0.0, rest), (-300.0, 31), (0.0, 10)];
            let vys = phases.map(|(vy, n)| vec![vy; n]).concat();
            let config = RepSegmentationConfig::default_config();
            let reps = segment_reps_for_lift(LiftType::Squat, &series(&vys), config);
            assert_eq!(reps.len(), 1, "{reps:?}");
            assert_eq!(reps[0].turn_index(), turn, "{reps:?}");
            assert_eq!(reps[0].concentric_start, 41 + rest, "{reps:?}");
        }
    }

    /// Down 305, so the bar is at the bottom up to 30.5 above its lowest point.
    #[test]
    fn a_rise_is_part_of_the_way_up_when_it_takes_the_bar_off_the_bottom() {
        // It ends 30.0 and 32.0 above, and slows down for one more.
        for (samples, starts_with_it) in [(15, false), (16, true)] {
            let phases = [
                (0.0, 10),
                (300.0, 31),
                (0.0, 10),
                (-62.0, samples),
                (0.0, 10),
                (-300.0, 31),
                (0.0, 10),
            ];
            let vys = phases.map(|(vy, n)| vec![vy; n]).concat();
            let config = RepSegmentationConfig::default_config();
            let reps = segment_reps_for_lift(LiftType::Squat, &series(&vys), config);
            assert_eq!(reps.len(), 1, "{reps:?}");
            let start = if starts_with_it { 51 } else { 61 + samples };
            assert_eq!(reps[0].concentric_start, start, "{reps:?}");
        }
    }

    /// Live counting sees the set while it grows.
    #[test]
    fn a_paused_rep_is_counted_once_it_is_up_and_stays_counted() {
        let ys = paused_set(&CREEPS_DOWN);
        let velocity = at_heights(&ys);
        let config = RepSegmentationConfig::default_config();
        let mut counted = 0;
        for n in 1..=ys.len() {
            let now = segment_reps_for_lift(LiftType::Squat, &velocity[..n], config).len();
            assert!(now >= counted, "{counted} reps, then {now} at sample {n}");
            if now > counted {
                assert!(ys[n - 1] < 250.0, "counted at a height of {}", ys[n - 1]);
            }
            counted = now;
        }
        assert_eq!(counted, 3);
    }

    type Place = (f64, f64);

    /// From place to place (x, y) in the given seconds, 30 pictures a second,
    /// starting from a second at rest.
    fn places(start: Place, moves: &[(f64, Place)]) -> Vec<crate::bar_path::PathPoint> {
        let mut at = vec![start; 30];
        for &(seconds, to) in moves {
            let from = at[at.len() - 1];
            let n = (seconds * 30.0) as usize;
            at.extend((1..=n).map(|k| {
                let part = k as f64 / n as f64;
                let between = |a: f64, b: f64| a + (b - a) * part;
                (between(from.0, to.0), between(from.1, to.1))
            }));
        }
        at.iter()
            .enumerate()
            .map(|(i, &(x, y))| crate::bar_path::PathPoint {
                frame_index: i as u64,
                t_seconds: i as f64 / 30.0,
                position: crate::geometry::Point::new(x, y),
                source: crate::session::Source::Tracked,
                confidence: None,
            })
            .collect()
    }

    /// Down to `bottom`, up to `top` and a second of rest.
    fn one_rep(bottom: Place, top: Place) -> [(f64, Place); 3] {
        [(1.5, bottom), (1.5, top), (1.0, top)]
    }

    fn count(lift: LiftType, points: &[crate::bar_path::PathPoint]) -> usize {
        let velocity = crate::velocity::velocity_series(points, 5, None).unwrap();
        segment_reps_for_lift(lift, &velocity, RepSegmentationConfig::default_config()).len()
    }

    /// Filmed with the phone turned by `degrees`.
    fn turned(
        degrees: f64,
        path: &[crate::bar_path::PathPoint],
    ) -> Vec<crate::bar_path::PathPoint> {
        let (sin, cos) = degrees.to_radians().sin_cos();
        let mut path = path.to_vec();
        for point in &mut path {
            let (x, y) = (point.position.x, point.position.y);
            point.position = crate::geometry::Point::new(cos * x - sin * y, sin * x + cos * y);
        }
        path
    }

    #[test]
    fn a_movement_that_goes_more_sideways_than_up_and_down_is_no_rep() {
        let squat = one_rep((130.0, 500.0), (100.0, 200.0));
        let settling = [
            (0.7, (170.0, 250.0)),
            (0.7, (100.0, 200.0)),
            (1.0, (100.0, 200.0)),
        ];
        let phone = [
            (0.5, (-300.0, 400.0)),
            (0.5, (-100.0, 230.0)),
            (1.0, (-100.0, 230.0)),
        ];
        let set = [&settling[..], &squat, &squat, &phone].concat();
        assert_eq!(count(LiftType::Squat, &places((100.0, 200.0), &set)), 2);
        assert_eq!(count(LiftType::Bench, &places((100.0, 200.0), &phone)), 0);
        // Which rule it would be is not known without a lift.
        assert_eq!(count(LiftType::Unknown, &places((100.0, 200.0), &set)), 4);
    }

    #[test]
    fn a_squat_filmed_with_a_tilted_phone_is_counted() {
        let squat = one_rep((145.0, 500.0), (100.0, 200.0));
        let set = places((100.0, 200.0), &[squat, squat].concat());
        for degrees in [-30.0, -15.0, 0.0, 15.0, 30.0] {
            assert_eq!(
                count(LiftType::Squat, &turned(degrees, &set)),
                2,
                "{degrees}"
            );
        }
    }

    /// The bar goes from over the shoulders to low on the chest. As far
    /// sideways as 0.95 of the way down is the most to expect, see
    /// `MOST_SIDEWAYS_BENCH`.
    #[test]
    fn a_bench_press_with_a_strongly_curved_path_is_counted() {
        let press = one_rep((242.0, 350.0), (100.0, 200.0));
        let set = places((100.0, 200.0), &[press, press].concat());
        for degrees in [-10.0, 0.0, 10.0] {
            assert_eq!(
                count(LiftType::Bench, &turned(degrees, &set)),
                2,
                "{degrees}"
            );
        }
    }

    #[test]
    fn a_jump_of_the_tracked_point_does_not_lose_the_rep() {
        use crate::session::Source;
        let path = places((100.0, 200.0), &one_rep((150.0, 330.0), (100.0, 200.0)));
        let shifted = |frames: std::ops::Range<usize>, by: f64| {
            let mut path = path.clone();
            for point in &mut path[frames] {
                point.position.x += by;
            }
            path
        };
        for lift in [LiftType::Squat, LiftType::Bench] {
            // One picture on something else, and a jump of the search radius
            // to another spot on the plate, where the point then stays.
            assert_eq!(count(lift, &shifted(50..51, 150.0)), 1);
            assert_eq!(count(lift, &shifted(50..150, 30.0)), 1);
            // Lost, and found again far away: no pictures in between, or
            // positions that were filled in.
            let mut hole = shifted(60..150, 400.0);
            hole.drain(52..60);
            assert_eq!(count(lift, &hole), 1);
            let mut filled = shifted(60..150, 400.0);
            for (k, point) in filled[52..60].iter_mut().enumerate() {
                point.position.x += 400.0 * (k + 1) as f64 / 9.0;
                point.source = Source::Interpolated;
            }
            assert_eq!(count(lift, &filled), 1);
        }
    }

    /// Straight down, and far sideways on the way up: only half way up is it
    /// still within the limit, and there it does not count yet.
    #[test]
    fn a_movement_is_judged_once_it_is_up_and_not_on_its_way() {
        for (depth, sideways) in [(300.0, 420.0), (50.0, 80.0)] {
            let away = (100.0 + sideways, 200.0);
            let moves = [(1.0, (100.0, 200.0 + depth)), (1.0, away), (1.0, away)];
            let path = places((100.0, 200.0), &moves);
            assert_eq!(count(LiftType::Squat, &path), 0, "{depth}");
        }
    }

    /// As far down as sideways where it was seen, and further down in between.
    #[test]
    fn a_way_down_that_nobody_saw_does_not_make_it_a_rep() {
        let moves = [
            (0.6, (210.0, 290.0)),
            (0.2, (210.0, 400.0)),
            (0.6, (100.0, 310.0)),
            (0.2, (100.0, 200.0)),
            (1.0, (100.0, 200.0)),
        ];
        let mut path = places((100.0, 200.0), &moves);
        assert_eq!(count(LiftType::Squat, &path), 1);
        path.drain(72..77);
        path.drain(48..53);
        assert_eq!(count(LiftType::Squat, &path), 0);
    }

    /// Up again but for a little, the bar counts; what then moves sideways,
    /// into the rack, does not take the rep away.
    #[test]
    fn a_rep_that_was_counted_stays_counted_whatever_follows() {
        let moves = [
            (1.5, (100.0, 500.0)),
            (1.5, (100.0, 230.0)),
            (0.5, (600.0, 200.0)),
            (1.0, (600.0, 200.0)),
        ];
        let path = places((100.0, 200.0), &moves);
        assert_eq!(live_count(LiftType::Squat, &path), 1);
    }

    /// The count at the end of `path`, which never goes down while it grows.
    fn live_count(lift: LiftType, path: &[crate::bar_path::PathPoint]) -> usize {
        let counts: Vec<usize> = (2..=path.len()).map(|n| count(lift, &path[..n])).collect();
        assert!(counts.is_sorted(), "{counts:?}");
        counts[counts.len() - 1]
    }

    /// As far sideways as down when it comes up, and then into the rack: the
    /// speeds at the end of a growing path still change a little, and in the
    /// second path the way up seems to end one picture too early.
    #[test]
    fn a_rep_near_the_limit_is_not_taken_back_by_what_follows() {
        let slow = [
            (1.76405, (135.0577, 270.6032)),
            (1.458545, (163.6140, 228.5189)),
            (0.106507, (324.6740, 222.3979)),
            (1.0, (163.6140, 228.5189)),
        ];
        let fast = [
            (0.956764, (114.8760, 325.5698)),
            (0.406813, (229.6973, 232.7226)),
            (0.086256, (-61.5114, 241.0182)),
            (1.0, (229.6973, 232.7226)),
        ];
        for moves in [slow, fast] {
            live_count(LiftType::Squat, &places((100.0, 200.0), &moves));
        }
    }

    /// The bar goes on up and a little sideways after the rep first counts.
    #[test]
    fn a_rep_that_counts_does_not_come_and_go_when_the_bar_drifts_sideways() {
        let moves = [
            (0.692643, (119.4941, 284.6826)),
            (0.842920, (146.3770, 225.6109)),
        ];
        let mut path = places((100.0, 200.0), &moves);
        path.truncate(69);
        for _ in 0..8 {
            let mut next = path[path.len() - 1];
            next.frame_index += 1;
            next.t_seconds += 1.0 / 30.0;
            next.position.x += 2.0;
            next.position.y -= 5.06368;
            path.push(next);
        }
        assert_eq!(live_count(LiftType::Squat, &path), 1);
    }

    /// A fast rep at the end of the clip: it counts in the last picture, which
    /// no later one confirms. The bar goes up as far sideways as a phone that is
    /// not level makes of a squat, and as the most to expect of a bench press.
    #[test]
    fn a_clip_that_stops_at_lockout_keeps_its_last_rep() {
        for (lift, sideways) in [
            (LiftType::Squat, 20.0),
            (LiftType::Squat, 180.0),
            (LiftType::Bench, 285.0),
        ] {
            let top = (100.0 + sideways, 200.0);
            let moves = [(1.0, (100.0, 500.0)), (0.334, top)];
            let path = places((100.0, 200.0), &moves);
            assert_eq!(count(lift, &path), 1, "{lift:?}, {sideways} px");
        }
    }

    /// The bar goes far sideways in pictures that were all there, and only then
    /// some are missing: that movement was seen.
    #[test]
    fn a_movement_beside_a_missing_picture_was_seen() {
        let mut path = places((100.0, 200.0), &one_rep((100.0, 330.0), (100.0, 200.0)));
        for (i, point) in path.iter_mut().enumerate().skip(50) {
            point.position.x += 100.0 * (i - 49).min(4) as f64;
        }
        path.drain(56..61);
        assert_eq!(count(LiftType::Squat, &path), 0);
    }

    /// Exactly the speeds that a made-up position has a part in are left out,
    /// and at a missing picture only the step across it.
    #[test]
    fn only_what_nobody_saw_is_left_out() {
        let path = places((0.0, 0.0), &[(1.0, (90.0, 60.0))]);
        let speeds = |path: &[crate::bar_path::PathPoint]| {
            crate::velocity::velocity_series(path, 5, None).unwrap()
        };
        let left_out = |path: &[crate::bar_path::PathPoint]| -> Vec<u64> {
            without_gaps(&speeds(path))
                .iter()
                .zip(speeds(path))
                .filter(|(seen, all)| (seen.vx, seen.vy) != (all.vx, all.vy))
                .map(|(seen, _)| seen.frame_index)
                .collect()
        };
        let mut gap = path.clone();
        gap[45].source = crate::session::Source::Interpolated;
        let mut moved = gap.clone();
        moved[45].position.x += 50.0;
        let touched: Vec<u64> = speeds(&gap)
            .iter()
            .zip(speeds(&moved))
            .filter(|(before, after)| before.vx != after.vx)
            .map(|(before, _)| before.frame_index)
            .collect();
        assert_eq!(touched.first().zip(touched.last()), Some((&42, &48)));
        assert_eq!(left_out(&gap), (42..=48).collect::<Vec<u64>>());

        let mut hole = path;
        hole.remove(45);
        assert_eq!(left_out(&hole), [44, 46]);

        // The picture that is missing later has no part in the gap.
        gap.remove(54);
        let both: Vec<u64> = (42..=48).chain([53, 55]).collect();
        assert_eq!(left_out(&gap), both);
    }

    /// While the bar is lost, the app goes on at its last place.
    #[test]
    fn a_bar_lost_for_a_moment_and_found_far_away_does_not_lose_the_rep() {
        let path = places((100.0, 200.0), &one_rep((100.0, 320.0), (100.0, 200.0)));
        for lost in [40, 60, 72, 90] {
            let mut path = path.clone();
            let last = path[lost - 1].position;
            for point in &mut path[lost..lost + 8] {
                point.position = last;
                point.source = crate::session::Source::Interpolated;
            }
            for point in &mut path[lost + 8..] {
                point.position.x += 400.0;
            }
            assert_eq!(count(LiftType::Squat, &path), 1, "lost at {lost}");
        }
    }

    /// 30.0 down and up, each in 1 s, and sideways on the way down.
    #[test]
    fn as_far_sideways_as_up_and_down_is_the_limit_of_a_squat() {
        let kept = |lift, sideways: f64| {
            let mut velocity = series(
                &[
                    vec![0.0; 10],
                    vec![30.0; 31],
                    vec![-30.0; 31],
                    vec![0.0; 10],
                ]
                .concat(),
            );
            for sample in &mut velocity[10..=40] {
                sample.vx = sideways;
            }
            let config = RepSegmentationConfig::builder()
                .min_displacement(25.0)
                .build();
            segment_reps_for_lift(lift, &velocity, config).len() == 1
        };
        for direction in [1.0, -1.0] {
            // The step from the way down to the way up adds half a sample.
            assert!(kept(LiftType::Squat, direction * 29.0));
            assert!(!kept(LiftType::Squat, direction * 30.0));
            assert!(kept(LiftType::Bench, direction * 43.0));
            assert!(!kept(LiftType::Bench, direction * 45.0));
        }
    }

    /// While no lift is chosen or named the results stay as they were before
    /// there were lifts, lost reps included.
    #[test]
    fn a_slip_still_loses_the_rep_while_no_lift_is_known() {
        let velocity = at_heights(&rep_with_a_slip());
        let config = RepSegmentationConfig::default_config();
        assert_eq!(segment_reps(&velocity, config), []);
        let unknown = segment_reps_for_lift(LiftType::Unknown, &velocity, config);
        assert_eq!(unknown, []);
    }

    /// The same for a creep during the pause at the bottom.
    #[test]
    fn a_creep_still_loses_the_rep_while_no_lift_is_known() {
        let velocity = at_heights(&paused_set(&CREEPS_DOWN));
        let config = RepSegmentationConfig::default_config();
        assert_eq!(segment_reps(&velocity, config), []);
        let unknown = segment_reps_for_lift(LiftType::Unknown, &velocity, config);
        assert_eq!(unknown, []);
    }

    #[test]
    fn bobbing_at_the_top_is_not_part_of_the_way_up() {
        // Down 240 and up again, 6 back down, then 12 up while standing.
        let mut ys: Vec<f64> = (0..=40).map(|i| 100.0 + 6.0 * f64::from(i)).collect();
        ys.extend((1..=40).map(|i| 340.0 - 6.0 * f64::from(i)));
        let top = ys.len() - 1;
        ys.extend([103.0, 106.0]);
        ys.extend((1..=12).map(|i| 106.0 - f64::from(i)));
        ys.extend([94.0; 30]);
        let velocity = at_heights(&ys);
        let config = RepSegmentationConfig::default_config();
        let reps = segment_reps_for_lift(LiftType::Squat, &velocity, config);
        assert_eq!(reps.len(), 1, "{reps:?}");
        assert!(reps[0].end_index() <= top + 2, "{reps:?}, top at {top}");
    }

    #[test]
    fn single_clean_rep_is_detected() {
        let vys = clean_rep(30, 30);
        let velocity = series(&vys);
        let reps = segment_reps(&velocity, default_config());
        assert_eq!(reps.len(), 1);
        let rep = reps[0];
        // Descent starts once the ramp crosses the 5.0 dead-band, a few
        // samples after the leading idle block ends at idx 30.
        assert!(rep.eccentric_start >= 30 && rep.eccentric_start <= 35);
        // Ascent ends a few samples before the ramp re-enters the
        // dead-band, just before the trailing idle block starts at idx 90.
        assert!(rep.concentric_end >= 85 && rep.concentric_end < 90);
        // Bottom sits at the descent/ascent boundary (idx ~59/60).
        assert!(rep.bottom >= 55 && rep.bottom <= 64);
    }

    #[test]
    fn three_reps_are_all_detected() {
        let mut vys = vec![0.0; 20];
        for _ in 0..3 {
            vys.extend(clean_rep(0, 20));
        }
        let velocity = series(&vys);
        let reps = segment_reps(&velocity, default_config());
        assert_eq!(reps.len(), 3);
        // Reps are in chronological order and non-overlapping.
        for pair in reps.windows(2) {
            assert!(pair[0].concentric_end < pair[1].eccentric_start);
        }
    }

    #[test]
    fn noise_only_jitter_yields_zero_reps() {
        // Tiny jitter around zero, well under the 5.0 min_velocity.
        let vys: Vec<f64> = (0..100)
            .map(|i| if i % 2 == 0 { 0.5 } else { -0.5 })
            .collect();
        let velocity = series(&vys);
        let reps = segment_reps(&velocity, default_config());
        assert_eq!(reps.len(), 0);
    }

    #[test]
    fn descent_only_with_no_ascent_yields_zero_reps() {
        let mut vys = vec![0.0; 20];
        for i in 0..60 {
            vys.push(50.0 * (i as f64 / 59.0));
        }
        let velocity = series(&vys);
        let reps = segment_reps(&velocity, default_config());
        assert_eq!(reps.len(), 0);
    }

    #[test]
    fn pause_at_bottom_still_yields_one_rep() {
        // Realistic amplitude (~190 px travel per phase; was 50-peak ≈
        // 25 px pre-15.1, below the new min_displacement gate).
        let mut vys = vec![0.0; 20];
        for i in 0..30 {
            vys.push(400.0 * (i as f64 / 29.0));
        }
        // Plateau (pause at the bottom of the squat) for 20 samples.
        vys.extend(vec![0.0; 20]);
        for i in 0..30 {
            vys.push(-400.0 * (i as f64 / 29.0));
        }
        vys.extend(vec![0.0; 20]);
        let velocity = series(&vys);
        let reps = segment_reps(&velocity, default_config());
        assert_eq!(reps.len(), 1);
        let rep = reps[0];
        // Descent starts once the ramp crosses the dead-band, a few
        // samples after the leading idle block ends at idx 20.
        assert!(rep.eccentric_start >= 20 && rep.eccentric_start <= 25);
        // Ascent ends a few samples before the ramp re-enters the
        // dead-band, before the trailing idle block starts at idx 100.
        assert!(rep.concentric_end >= 95 && rep.concentric_end < 100);
        // Bottom falls somewhere within the plateau.
        assert!(rep.bottom >= 45 && rep.bottom < 75);
    }

    #[test]
    fn short_jitter_spike_does_not_start_a_phase() {
        // A single-frame spike above threshold, surrounded by idle: too
        // short to meet min_phase_duration, should be folded into Idle.
        let mut vys = vec![0.0; 20];
        vys.push(50.0);
        vys.extend(vec![0.0; 20]);
        let velocity = series(&vys);
        let reps = segment_reps(&velocity, default_config());
        assert_eq!(reps.len(), 0);
    }

    #[test]
    fn too_few_samples_yields_zero_reps() {
        let velocity = series(&[0.0]);
        assert_eq!(segment_reps(&velocity, default_config()), Vec::new());
        let velocity = series(&[]);
        assert_eq!(segment_reps(&velocity, default_config()), Vec::new());
    }

    #[test]
    fn default_config_has_documented_values() {
        let cfg = RepSegmentationConfig::default_config();
        assert_eq!(cfg.min_velocity(), 5.0);
        assert_eq!(cfg.min_phase_duration_seconds(), 0.15);
        assert_eq!(cfg.min_displacement(), 40.0);
        assert_eq!(cfg, RepSegmentationConfig::default());
    }

    /// Regression for the phantom-rep bug (task 15.1): during a walkout /
    /// unrack the bar drifts slowly up and down by a few dozen pixels for
    /// several seconds. Each oscillation clears both the velocity dead-band
    /// (10 px/s > 5) and the minimum phase duration (0.5s > 0.15s), but the
    /// travel per phase is only 10 px/s x 0.5s = 5 px — nowhere near a real
    /// squat's ~180 px range of motion. Without a displacement gate this
    /// counted as 3 "reps" before the lifter even started.
    #[test]
    fn walkout_like_small_slow_oscillation_yields_zero_reps() {
        let mut vys = vec![0.0; 15];
        for _ in 0..3 {
            vys.extend(vec![10.0; 15]); // 0.5s slow drift down: 5 px travel
            vys.extend(vec![-10.0; 15]); // 0.5s slow drift up: 5 px travel
        }
        vys.extend(vec![0.0; 15]);
        let velocity = series(&vys);
        let reps = segment_reps(&velocity, default_config());
        assert_eq!(reps.len(), 0);
    }

    /// A real-amplitude rep (~190 px of travel per phase, matching the
    /// ~180 px squat ROM in our test footage) must be unaffected by the
    /// displacement gate.
    #[test]
    fn real_amplitude_rep_survives_displacement_gate() {
        let vys = clean_rep(30, 30);
        let velocity = series(&vys);
        let reps = segment_reps(&velocity, default_config());
        assert_eq!(reps.len(), 1);
    }

    #[test]
    fn an_ascent_still_under_way_at_the_last_sample_is_not_a_rep() {
        // 1 s down and 1 s up at 180 px/s, rest, then down again and only
        // half way back up when the series ends.
        let mut vys = vec![0.0; 15];
        vys.extend(vec![180.0; 30]);
        vys.extend(vec![-180.0; 30]);
        vys.extend(vec![0.0; 15]);
        vys.extend(vec![180.0; 30]);
        vys.extend(vec![-180.0; 15]);
        assert_eq!(segment_reps(&series(&vys), default_config()).len(), 1);

        // Finishing the ascent completes the rep, still on the last sample.
        vys.extend(vec![-180.0; 15]);
        assert_eq!(segment_reps(&series(&vys), default_config()).len(), 2);
    }

    /// Boundary behavior: a phase whose displacement is exactly
    /// `min_displacement` is kept; strictly below is discarded. Constant
    /// vy = 30 px/s across a run spanning exactly 1s integrates to exactly
    /// 30.0 px per phase (trapezoid over a constant is exact).
    #[test]
    fn phase_displacement_exactly_at_threshold_is_kept() {
        let mut vys = vec![0.0; 10];
        vys.extend(vec![30.0; 31]); // spans 30 frame gaps = 1.0s -> 30.0 px
        vys.extend(vec![-30.0; 31]);
        vys.extend(vec![0.0; 10]);
        let velocity = series(&vys);

        let at = RepSegmentationConfig::builder()
            .min_velocity(5.0)
            .min_phase_duration_seconds(0.15)
            .min_displacement(30.0)
            .build();
        assert_eq!(segment_reps(&velocity, at).len(), 1);

        let above = RepSegmentationConfig::builder()
            .min_velocity(5.0)
            .min_phase_duration_seconds(0.15)
            .min_displacement(30.0 + 1e-9)
            .build();
        assert_eq!(segment_reps(&velocity, above).len(), 0);
    }

    /// The same boundary for a named lift, where a shorter phase is rest.
    #[test]
    fn a_squat_phase_exactly_at_the_smallest_displacement_is_no_creep() {
        let mut vys = vec![0.0; 10];
        vys.extend(vec![30.0; 31]); // 30.0 px, as above
        vys.extend(vec![-30.0; 31]);
        vys.extend(vec![0.0; 10]);
        let reps = |min_displacement| {
            let config = RepSegmentationConfig::builder()
                .min_displacement(min_displacement)
                .build();
            segment_reps_for_lift(LiftType::Squat, &series(&vys), config).len()
        };
        assert_eq!(reps(30.0), 1);
        assert_eq!(reps(30.0 + 1e-9), 0);
    }

    /// Calibrated (meter-unit) variant: a 0.5 m rep passes a 0.15 m
    /// displacement gate; a 0.05 m walkout-scale drift does not.
    #[test]
    fn calibrated_meter_units_gate_works() {
        let config = RepSegmentationConfig::builder()
            .min_velocity(0.02)
            .min_phase_duration_seconds(0.15)
            .min_displacement(0.15)
            .build();

        // 0.5 m/s for 1s each way -> 0.5 m per phase: a real rep.
        let mut real = vec![0.0; 10];
        real.extend(vec![0.5; 31]);
        real.extend(vec![-0.5; 31]);
        real.extend(vec![0.0; 10]);
        assert_eq!(segment_reps(&series(&real), config).len(), 1);

        // 0.05 m/s for 1s each way -> 0.05 m per phase: setup drift.
        let mut drift = vec![0.0; 10];
        drift.extend(vec![0.05; 31]);
        drift.extend(vec![-0.05; 31]);
        drift.extend(vec![0.0; 10]);
        assert_eq!(segment_reps(&series(&drift), config).len(), 0);
    }

    /// A discarded undersized candidate must not merge with neighbors: a
    /// tiny oscillation between two real reps still yields exactly 2 reps,
    /// each with its own boundaries.
    #[test]
    fn undersized_candidate_between_real_reps_is_discarded_not_merged() {
        let mut vys = clean_rep(15, 15);
        vys.extend(vec![10.0; 15]);
        vys.extend(vec![-10.0; 15]);
        vys.extend(clean_rep(15, 15));
        let velocity = series(&vys);
        let reps = segment_reps(&velocity, default_config());
        assert_eq!(reps.len(), 2);
        assert!(reps[0].concentric_end < reps[1].eccentric_start);
    }

    #[test]
    fn a_jolt_shorter_than_a_phase_is_not_a_rep() {
        // Three samples down and three up, fast enough to pass the
        // displacement gate, but each only 0.07 s long.
        let mut vys = vec![0.0; 30];
        vys.extend([3000.0; 3]);
        vys.extend([-3000.0; 3]);
        vys.extend([0.0; 30]);
        assert!(segment_reps(&series(&vys), default_config()).is_empty());
    }

    #[test]
    fn a_slow_drift_that_covers_too_little_distance_is_not_a_rep() {
        // 1.5 s down and 1.5 s up at 20 px/s: 30 px each way, under the
        // 40 px gate.
        let mut vys = vec![0.0; 15];
        vys.extend([20.0; 45]);
        vys.extend([-20.0; 45]);
        vys.extend([0.0; 15]);
        assert!(segment_reps(&series(&vys), default_config()).is_empty());
    }

    // ---- lift-aware segmentation (deadlift = concentric first) ----

    /// Pull (ascent, vy<0) then lowering (descent, vy>0), ~1s each at 30fps.
    fn pull_and_lower() -> Vec<f64> {
        let mut v = vec![-200.0; 30];
        v.extend(vec![200.0; 30]);
        v
    }

    #[test]
    fn deadlift_rep_is_concentric_then_eccentric_with_floor_rest() {
        let mut vys = vec![0.0; 10];
        vys.extend(pull_and_lower());
        vys.extend(vec![0.0; 10]);
        let reps = segment_reps_for_lift(LiftType::Deadlift, &series(&vys), default_config());
        assert_eq!(reps.len(), 1);
        assert_eq!(reps[0].order, PhaseOrder::ConcentricFirst);
        assert_eq!(reps[0].eccentric_start, 10);
        assert_eq!(reps[0].bottom, 39);
        assert_eq!(reps[0].concentric_end, 67);
        assert_eq!(reps[0].concentric_span(), 10..=39);
        assert_eq!(reps[0].bottom_index(), 10);
        assert_eq!(reps[0].turn_index(), 39);
        assert_eq!(reps[0].eccentric_span(), 39..=67);
    }

    /// Owner ruling 2026-10-28: each pull is a rep, even when the bar only
    /// touches the floor between pulls (touch-and-go).
    #[test]
    fn touch_and_go_deadlift_counts_one_rep_per_pull() {
        let mut vys = vec![0.0; 10];
        vys.extend(pull_and_lower());
        vys.extend(pull_and_lower());
        vys.extend(pull_and_lower());
        vys.extend(vec![0.0; 10]);
        let reps = segment_reps_for_lift(LiftType::Deadlift, &series(&vys), default_config());
        assert_eq!(reps.len(), 3);
        for (k, rep) in reps.iter().enumerate() {
            let s = 10 + 60 * k;
            assert_eq!(rep.order, PhaseOrder::ConcentricFirst);
            assert_eq!(rep.concentric_span(), s..=s + 29);
            assert_eq!(rep.eccentric_span(), s + 29..=s + 57);
            assert_eq!(rep.bottom_index(), s);
            assert_eq!(rep.end_index(), s + 57);
        }
    }

    #[test]
    fn deadlift_with_rest_between_pulls_is_still_one_rep_per_pull() {
        let mut vys = vec![0.0; 10];
        vys.extend(pull_and_lower());
        vys.extend(vec![0.0; 3]);
        vys.extend(pull_and_lower());
        vys.extend(vec![0.0; 10]);
        let reps = segment_reps_for_lift(LiftType::Deadlift, &series(&vys), default_config());
        assert_eq!(reps.len(), 2);
        assert_eq!(reps[0].concentric_span(), 10..=39);
        assert_eq!(reps[1].concentric_span(), 73..=102);
    }

    #[test]
    fn squat_order_is_unchanged_from_segment_reps() {
        let v = series(&clean_rep(30, 30));
        let a = segment_reps(&v, default_config());
        let b = segment_reps_for_lift(LiftType::Squat, &v, default_config());
        assert_eq!(a, b);
        assert_eq!(b[0].order, PhaseOrder::EccentricFirst);
    }

    /// A made-up bench press, chosen by hand: counted down, then up.
    #[test]
    fn a_bench_press_counts_down_then_up() {
        let mut vys = vec![0.0; 10];
        for _ in 0..3 {
            vys.extend(leg(120.0, 30));
            vys.extend(leg(-120.0, 30));
            vys.extend(leg(0.0, 15));
        }
        let reps = segment_reps_for_lift(LiftType::Bench, &series(&vys), default_config());
        assert_eq!(reps.len(), 3);
        assert!(reps.iter().all(|r| r.order == PhaseOrder::EccentricFirst));
    }

    #[test]
    fn unknown_lift_falls_back_to_eccentric_first() {
        let v = series(&clean_rep(30, 30));
        let b = segment_reps_for_lift(LiftType::Unknown, &v, default_config());
        assert_eq!(b, segment_reps(&v, default_config()));
    }

    fn leg(vy: f64, n: usize) -> Vec<f64> {
        vec![vy; n]
    }

    #[test]
    fn lockout_pause_inside_one_pull_is_still_one_rep() {
        let mut vys = vec![0.0; 10];
        vys.extend(leg(-200.0, 30));
        vys.extend(leg(0.0, 4));
        vys.extend(leg(200.0, 30));
        vys.extend(vec![0.0; 10]);
        let reps = segment_reps_for_lift(LiftType::Deadlift, &series(&vys), default_config());
        assert_eq!(reps.len(), 1);
        assert_eq!(reps[0].concentric_span(), 10..=41);
        assert_eq!(reps[0].turn_index(), 41);
        assert_eq!(reps[0].eccentric_span(), 41..=71);
    }

    #[test]
    fn touch_and_go_with_lockout_pause_in_second_pull_is_two_reps() {
        let mut vys = vec![0.0; 10];
        vys.extend(pull_and_lower());
        vys.extend(leg(-200.0, 30));
        vys.extend(leg(0.0, 4));
        vys.extend(leg(200.0, 30));
        vys.extend(vec![0.0; 10]);
        let reps = segment_reps_for_lift(LiftType::Deadlift, &series(&vys), default_config());
        assert_eq!(reps.len(), 2);
        assert_eq!(reps[1].concentric_span(), 70..=101);
        assert_eq!(reps[1].end_index(), 131);
    }

    #[test]
    fn small_first_pull_is_dropped_and_full_second_pull_is_its_own_rep() {
        // First pull/lower ~33 px each (below the 40 px gate): not a rep.
        let mut vys = vec![0.0; 10];
        vys.extend(leg(-100.0, 10));
        vys.extend(leg(100.0, 10));
        vys.extend(pull_and_lower());
        vys.extend(vec![0.0; 10]);
        let reps = segment_reps_for_lift(LiftType::Deadlift, &series(&vys), default_config());
        assert_eq!(reps.len(), 1);
        assert_eq!(reps[0].start_frame_index(), 30);
    }

    #[test]
    fn jitter_pull_between_real_pulls_is_not_a_rep_and_does_not_merge_neighbours() {
        let mut vys = vec![0.0; 10];
        vys.extend(pull_and_lower());
        vys.extend(leg(-15.0, 12));
        vys.extend(leg(15.0, 12));
        vys.extend(pull_and_lower());
        vys.extend(vec![0.0; 10]);
        let reps = segment_reps_for_lift(LiftType::Deadlift, &series(&vys), default_config());
        assert_eq!(reps.len(), 2);
        assert_eq!(reps[0].end_index(), 67);
        assert_eq!(reps[1].start_frame_index(), 94);
        assert_eq!(reps[1].end_index(), 151);
    }

    #[test]
    fn jitter_pull_does_not_swallow_a_following_real_rep() {
        let mut vys = vec![0.0; 10];
        vys.extend(leg(-15.0, 12));
        vys.extend(leg(15.0, 12));
        vys.extend(pull_and_lower());
        vys.extend(vec![0.0; 10]);
        let reps = segment_reps_for_lift(LiftType::Deadlift, &series(&vys), default_config());
        assert_eq!(reps.len(), 1);
        assert_eq!(reps[0].start_frame_index(), 34);
    }

    /// Owner ruling 2026-10-28: a qualifying pull at the end of the data is
    /// a rep even with no lowering (the lift happened); turn and end are the
    /// last sample of the pull.
    #[test]
    fn pull_at_the_end_with_no_lowering_is_kept_as_a_rep() {
        let mut vys = vec![0.0; 10];
        vys.extend(pull_and_lower());
        vys.extend(leg(-200.0, 30));
        let reps = segment_reps_for_lift(LiftType::Deadlift, &series(&vys), default_config());
        assert_eq!(reps.len(), 2);
        assert_eq!(reps[0].end_index(), 67);
        assert_eq!(reps[1].start_frame_index(), 70);
        assert_eq!(reps[1].turn_index(), 99);
        assert_eq!(reps[1].end_index(), 99);
        assert_eq!(reps[1].concentric_span(), 70..=99);
    }

    /// The lowering is the whole Descending/Idle span, not just its first
    /// Descending run: a stalled lowering must not drop a full-ROM pull nor
    /// truncate the rep end at the first piece (~35 px < the 40 px gate).
    #[test]
    fn stalled_lowering_does_not_drop_a_full_pull() {
        let mut vys = vec![0.0; 10];
        vys.extend(leg(-200.0, 30));
        vys.extend(leg(150.0, 8));
        vys.extend(leg(0.0, 3));
        vys.extend(leg(200.0, 18));
        vys.extend(vec![0.0; 10]);
        let reps = segment_reps_for_lift(LiftType::Deadlift, &series(&vys), default_config());
        assert_eq!(reps.len(), 1);
        assert_eq!(reps[0].start_frame_index(), 10);
        assert_eq!(reps[0].turn_index(), 39);
        assert_eq!(reps[0].end_index(), 67);
    }

    /// A clip that ends mid-lowering with under 40 px of lowering still
    /// keeps the complete pull before it.
    #[test]
    fn lowering_cut_off_by_the_end_of_data_keeps_the_pull() {
        let mut vys = vec![0.0; 10];
        vys.extend(pull_and_lower());
        vys.extend(leg(-200.0, 30));
        vys.extend(leg(100.0, 8)); // ~23 px of lowering, then the data ends
        let reps = segment_reps_for_lift(LiftType::Deadlift, &series(&vys), default_config());
        assert_eq!(reps.len(), 2);
        assert_eq!(reps[1].start_frame_index(), 70);
        assert_eq!(reps[1].turn_index(), 99);
        assert_eq!(reps[1].end_index(), 107);
    }

    /// `Ascending, Idle, Ascending` with no Descending between is one pull.
    #[test]
    fn sticking_point_idle_inside_a_pull_is_one_pull() {
        let mut vys = vec![0.0; 10];
        vys.extend(leg(-200.0, 15));
        vys.extend(leg(0.0, 4));
        vys.extend(leg(-200.0, 15));
        vys.extend(leg(200.0, 30));
        vys.extend(vec![0.0; 10]);
        let reps = segment_reps_for_lift(LiftType::Deadlift, &series(&vys), default_config());
        assert_eq!(reps.len(), 1);
        assert_eq!(reps[0].start_frame_index(), 10);
        assert_eq!(reps[0].concentric_span(), 10..=43);
        assert_eq!(reps[0].end_index(), 71);
    }

    /// `n` samples ramping linearly from `a` to `b`, both inclusive.
    fn ramp(n: usize, a: f64, b: f64) -> Vec<f64> {
        (0..n)
            .map(|i| a + (b - a) * i as f64 / (n - 1) as f64)
            .collect()
    }

    /// Realistic shape: velocity ramps in and out around lockout and floor,
    /// with sub-dead-band flicker at both turning points. Each set of 70
    /// samples is one pull and one lowering.
    #[test]
    fn ramped_velocity_around_the_turn_still_yields_one_rep_per_pull() {
        let mut vys = vec![0.0; 10];
        for _ in 0..3 {
            vys.extend(ramp(11, 0.0, -300.0));
            vys.extend(leg(-300.0, 10));
            vys.extend(ramp(11, -300.0, 0.0));
            vys.extend([2.0, -3.0, 2.0]); // lockout flicker
            vys.extend(ramp(11, 0.0, 250.0));
            vys.extend(leg(250.0, 10));
            vys.extend(ramp(11, 250.0, 0.0));
            vys.extend([-3.0, 2.0, -2.0]); // floor flicker
        }
        vys.extend(vec![0.0; 10]);
        let reps = segment_reps_for_lift(LiftType::Deadlift, &series(&vys), default_config());
        assert_eq!(reps.len(), 3);
        for (k, rep) in reps.iter().enumerate() {
            let base = 10 + 70 * k;
            assert_eq!(rep.start_frame_index(), base + 1);
            assert_eq!(rep.turn_index(), base + 33);
            assert_eq!(rep.end_index(), base + 62);
        }
    }

    /// Short supra-dead-band blips (jitter) at lockout and at the floor are
    /// folded into Idle and neither add reps nor split a rep.
    #[test]
    fn idle_flicker_at_the_floor_between_touch_and_go_pulls_still_yields_one_rep_per_pull() {
        let mut vys = vec![0.0; 10];
        vys.extend(pull_and_lower().into_iter().take(30));
        vys.extend([20.0, 20.0, 0.0, -20.0, -20.0]); // lockout blips
        vys.extend(leg(200.0, 30));
        vys.extend([-20.0, -20.0, 0.0, 20.0, 20.0, 0.0]); // floor blips
        vys.extend(leg(-200.0, 30));
        vys.extend([20.0, 20.0, 0.0, -20.0, -20.0]);
        vys.extend(leg(200.0, 30));
        vys.extend(vec![0.0; 10]);
        let reps = segment_reps_for_lift(LiftType::Deadlift, &series(&vys), default_config());
        assert_eq!(reps.len(), 2);
        assert_eq!(reps[0].start_frame_index(), 10);
        assert_eq!(reps[0].turn_index(), 42);
        assert_eq!(reps[0].end_index(), 72);
        assert_eq!(reps[1].start_frame_index(), 81);
        assert_eq!(reps[1].turn_index(), 113);
        assert_eq!(reps[1].end_index(), 143);
    }

    /// Slow sustained drift after the set (the lifter walking away) is below
    /// `min_displacement`: not a rep, even at the end of the data.
    #[test]
    fn walk_away_noise_at_the_end_below_min_displacement_is_not_a_rep() {
        let mut vys = vec![0.0; 10];
        vys.extend(pull_and_lower());
        vys.extend(leg(-10.0, 30));
        vys.extend(leg(10.0, 30));
        vys.extend(vec![0.0; 10]);
        let reps = segment_reps_for_lift(LiftType::Deadlift, &series(&vys), default_config());
        assert_eq!(reps.len(), 1);
        assert_eq!(reps[0].end_index(), 67);
    }

    #[test]
    fn squat_segmentation_is_unchanged_by_deadlift_rules() {
        // Descent-ascent pairs back to back are separate squat reps and
        // equal the lift-agnostic segmentation.
        let mut vys = clean_rep(10, 0);
        vys.extend(clean_rep(0, 10));
        let v = series(&vys);
        let reps = segment_reps_for_lift(LiftType::Squat, &v, default_config());
        assert_eq!(reps, segment_reps(&v, default_config()));
        assert!(reps.iter().all(|r| r.order == PhaseOrder::EccentricFirst));
    }

    #[test]
    fn bottom_index_is_floor_for_deadlift_and_turn_for_squat() {
        let dl = Rep {
            order: PhaseOrder::ConcentricFirst,
            eccentric_start: 5,
            bottom: 20,
            concentric_start: 5,
            concentric_stop: 20,
            concentric_end: 40,
        };
        assert_eq!(dl.bottom_index(), 5);
        assert_eq!(dl.start_frame_index(), 5);
        assert_eq!(dl.end_index(), 40);
        let sq = Rep {
            order: PhaseOrder::EccentricFirst,
            ..dl
        };
        assert_eq!(sq.bottom_index(), 20);
        assert_eq!(sq.concentric_span(), 20..=40);
        assert_eq!(sq.eccentric_span(), 5..=20);
    }

    // ---- task 13c: the lowering's end, blips inside a lowering ----

    /// Trailing noise above the dead-band after a clean lowering must not
    /// stretch the rep. Lowering = samples 40..=69 at 200 px/s (6.67 px per
    /// step); the bar is back within a tenth of the pull's 196.7 px at
    /// sample 67.
    #[test]
    fn tail_noise_after_the_lowering_does_not_stretch_the_rep() {
        let mut vys = vec![0.0; 10];
        vys.extend(pull_and_lower());
        vys.extend(leg(8.0, 40));
        let reps = segment_reps_for_lift(LiftType::Deadlift, &series(&vys), default_config());
        assert_eq!(reps.len(), 1);
        assert_eq!(reps[0].start_frame_index(), 10);
        assert_eq!(reps[0].turn_index(), 39);
        assert_eq!(reps[0].end_index(), 67);
    }

    /// Mirror of v5: lowering, a ~5 px Ascending blip, lowering continues.
    /// Descents 40..=54 and 61..=75 (93.3 px each, total 186.7); 95% = 177.3;
    /// cum(k) = 93.3 + 6.667 * (k - 61) >= 177.3 first at k = 74.
    #[test]
    fn sub_gate_ascending_blip_inside_a_lowering_does_not_end_it() {
        let mut vys = vec![0.0; 10];
        vys.extend(leg(-200.0, 30));
        vys.extend(leg(200.0, 15));
        vys.extend(leg(-30.0, 6));
        vys.extend(leg(200.0, 15));
        vys.extend(vec![0.0; 10]);
        let reps = segment_reps_for_lift(LiftType::Deadlift, &series(&vys), default_config());
        assert_eq!(reps.len(), 1);
        assert_eq!(reps[0].start_frame_index(), 10);
        assert_eq!(reps[0].turn_index(), 39);
        assert_eq!(reps[0].end_index(), 74);
    }

    /// A blip with the bar at rest on both sides is not inside a lowering:
    /// it is ignored and merges neither neighbour.
    #[test]
    fn blip_between_two_real_pulls_with_the_bar_at_rest_is_still_ignored() {
        let mut vys = vec![0.0; 10];
        vys.extend(pull_and_lower()); // 10..=69
        vys.extend(leg(0.0, 10)); // 70..=79
        vys.extend(leg(-30.0, 6)); // 80..=85 blip
        vys.extend(leg(0.0, 10)); // 86..=95
        vys.extend(pull_and_lower()); // 96..=155
        vys.extend(vec![0.0; 10]);
        let reps = segment_reps_for_lift(LiftType::Deadlift, &series(&vys), default_config());
        assert_eq!(reps.len(), 2);
        assert_eq!(reps[0].concentric_span(), 10..=39);
        assert_eq!(reps[0].end_index(), 67);
        // Ascending, Idle, Ascending is one pull whatever the gap (unchanged
        // sticking-point rule), so the blip is absorbed into the next pull's
        // start; it is never a rep of its own and the neighbours stay apart.
        assert_eq!(reps[1].concentric_span(), 80..=125);
        assert_eq!(reps[1].end_index(), 154);
    }

    /// A blip directly followed by a QUALIFYING pull is not bridged: the next
    /// rep starts at the blip (Ascending, Idle, Ascending is one pull).
    #[test]
    fn a_qualifying_second_pull_after_a_blip_still_starts_a_new_rep() {
        let mut vys = vec![0.0; 10];
        vys.extend(pull_and_lower()); // 10..=69
        vys.extend(leg(-30.0, 6)); // 70..=75 blip
        vys.extend(leg(0.0, 3)); // 76..=78
        vys.extend(pull_and_lower()); // 79..=138
        vys.extend(vec![0.0; 10]);
        let reps = segment_reps_for_lift(LiftType::Deadlift, &series(&vys), default_config());
        assert_eq!(reps.len(), 2);
        assert_eq!(reps[0].end_index(), 67);
        assert_eq!(reps[1].start_frame_index(), 70);
        assert_eq!(reps[1].turn_index(), 108);
        assert_eq!(reps[1].end_index(), 137);
    }

    #[test]
    fn rep_end_is_never_before_the_turn_and_never_exceeds_the_data() {
        let mut cases: Vec<Vec<f64>> = Vec::new();
        let mut a = vec![0.0; 10];
        a.extend(pull_and_lower());
        a.extend(leg(-200.0, 30));
        a.extend(leg(100.0, 8));
        cases.push(a);
        let mut b = vec![0.0; 10];
        b.extend(leg(-200.0, 30));
        b.extend(leg(0.0, 5));
        b.extend(leg(200.0, 15));
        b.extend(leg(-30.0, 6));
        b.extend(leg(200.0, 15));
        b.extend(leg(8.0, 40));
        cases.push(b);
        let mut c = vec![0.0; 10];
        c.extend(leg(-200.0, 30));
        cases.push(c);
        for vys in cases {
            let v = series(&vys);
            for rep in segment_reps_for_lift(LiftType::Deadlift, &v, default_config()) {
                assert!(rep.start_frame_index() <= rep.turn_index());
                assert!(rep.turn_index() <= rep.end_index());
                assert!(rep.end_index() < v.len());
            }
        }
    }

    /// Per-step travel is 10 px (300 px/s at 30 fps). 22 samples = 21 steps
    /// (210 px): 95% = 199.5 px is reached at step 20, so end = start + 20.
    /// 20 samples = 19 steps (190 px): 95% = 180.5, step 19 = the last sample.
    /// (Lengths chosen so the boundary is never an exact float tie.)
    #[test]
    fn lowering_end_fraction_boundary() {
        for (n, offset) in [(22usize, 20usize), (20, 19)] {
            let mut vys = vec![0.0; 10];
            vys.extend(leg(-300.0, 30)); // pull 10..=39
            vys.extend(leg(300.0, n)); // lowering from 40
            vys.extend(vec![0.0; 10]);
            let reps = segment_reps_for_lift(LiftType::Deadlift, &series(&vys), default_config());
            assert_eq!(reps.len(), 1);
            assert_eq!(reps[0].end_index(), 40 + offset);
        }
    }

    #[test]
    fn a_first_pull_still_under_way_at_the_last_sample_is_not_a_rep() {
        let mut vys = vec![0.0; 10];
        vys.extend(leg(-200.0, 30));
        let lift = LiftType::Deadlift;
        assert!(segment_reps_for_lift(lift, &series(&vys), default_config()).is_empty());

        // Locked out: the pull is finished, so it counts.
        vys.extend(vec![0.0; 3]);
        assert_eq!(
            segment_reps_for_lift(lift, &series(&vys), default_config()).len(),
            1
        );
    }

    #[test]
    fn a_later_pull_half_way_up_at_the_last_sample_is_not_a_rep() {
        let mut vys = vec![0.0; 10];
        vys.extend(pull_and_lower());
        vys.extend(leg(-200.0, 15));
        let lift = LiftType::Deadlift;
        assert_eq!(
            segment_reps_for_lift(lift, &series(&vys), default_config()).len(),
            1
        );
    }
}
