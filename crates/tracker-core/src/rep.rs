//! Rep segmentation (task 5.3): splits a `VelocitySample` series into
//! `Rep`s (see CONTEXT.md, "Rep") by the sign of `vy`.
//!
//! Per `velocity.rs`'s documented axis convention (image y grows downward),
//! a descending bar (eccentric phase) has `vy > 0` and an ascending bar
//! (concentric phase) has `vy < 0`. A squat/bench rep is one eccentric phase
//! followed by one concentric phase. A deadlift rep is one concentric pull
//! followed by its eccentric lowering to the floor; every pull is its own
//! rep (owner ruling 2026-10-28), so a touch-and-go set counts one rep per
//! pull. The lowering is the whole `Descending`/`Idle` span after the pull
//! up to the next pull; a qualifying pull at the end of the data is kept
//! even if its lowering is truncated or absent (see `segment_reps_for_lift`).
//! The rep ends at the first sample where 95% of the lowering's total travel
//! is done (`LOWERING_END_FRACTION`), not at the last above-dead-band sample,
//! and a sub-gate `Ascending` blip between `Descending` runs does not end the
//! lowering.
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
//!    jitter, not a real phase, and gets folded back into `Idle`.
//! 3. **Idle is free-form** — `Idle` runs of any length/position are
//!    allowed between and inside reps (rest between reps, or a pause at
//!    the bottom of a squat); they never need to meet a minimum duration.
//! 4. **Minimum displacement** — each phase of a candidate rep must cover
//!    at least `min_displacement` of vertical travel (integrated from the
//!    velocity series); slow sustained drift (walkout/unrack shuffling)
//!    passes the two gates above but only travels a few pixels, and is
//!    discarded here rather than counted.
//! 5. **Incomplete trailing squat reps are dropped** — an eccentric phase
//!    with no following concentric phase (e.g. the clip ends mid-descent) is
//!    not emitted by `segment_reps`, since depth/velocity metrics (5.4) for
//!    it would be bogus. The same goes for an ascent still under way: when
//!    the ascending run reaches the last sample and has travelled at least
//!    `min_displacement` less than the descent, the rep is held back until
//!    more samples show how far it gets. Live counting segments a partial
//!    series, so without this a half-finished rep was counted, and graded as
//!    velocity loss. An ascent that has all but recovered the descent is
//!    emitted, so a clip that stops at lockout keeps its last rep.
//!    A deadlift differs only in that the pull is the lift: a finished pull
//!    at the end of the data is kept without its lowering. A pull still
//!    under way at the last sample follows the rule above, measured against
//!    the previous rep's lowering; the first pull has nothing to be measured
//!    against and is held back until it stops moving up.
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
        }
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
    /// the descent (`EccentricFirst`; the last descending sample, or the
    /// midpoint of an `Idle` pause) or the lockout (`ConcentricFirst`; the
    /// last pulling sample, or the midpoint of a lockout pause). Use
    /// `turn_index()`; the lowest bar position is `bottom_index()`. This is
    /// where the rep turned around, not where the bar stopped or began
    /// moving: after a pause it sits mid-pause.
    pub bottom: usize,
    /// First sample of the concentric (ascent) motion. Any pause before it
    /// (at the bottom of a squat, on the floor) is excluded, so concentric
    /// velocity is measured from here.
    pub concentric_start: usize,
    /// Last sample of the concentric (ascent) motion. Differs from
    /// `concentric_end` only for `ConcentricFirst`, where it is the end of
    /// the pull: neither a lockout pause nor the lowering is ascent time.
    pub concentric_stop: usize,
    /// Last sample of the rep, in time order: the end of the ascent
    /// (`EccentricFirst`) or the end of the lowering (`ConcentricFirst`: the
    /// first sample where 95% of the lowering's total travel is done, so tail
    /// noise never extends it and a tiny `Ascending` blip inside the lowering
    /// does not end it; for a pull at the end of the data with no lowering,
    /// the end of the pull). Use `end_index()`.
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
enum Phase {
    Idle,
    Descending,
    Ascending,
}

#[derive(Debug, Clone, Copy)]
struct Run {
    phase: Phase,
    start: usize,
    end: usize, // inclusive
}

/// Segments `velocity` into `Rep`s by the sign of `vy` (see module docs for
/// the noise-robustness rules). Returns reps in chronological order;
/// trailing incomplete reps (descent with no following ascent, or with an
/// ascent still under way) are dropped.
pub fn segment_reps(velocity: &[VelocitySample], config: RepSegmentationConfig) -> Vec<Rep> {
    if velocity.len() < 2 {
        return Vec::new();
    }

    let runs = label_runs(velocity, config);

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
            i = j + 1;
        } else {
            // Descent with no following ascent: incomplete trailing rep,
            // not emitted. Skip past whatever we scanned.
            i = j;
        }
    }

    reps
}

/// Labels each sample Idle/Descending/Ascending (dead-band), folds
/// too-short runs into Idle, and returns the regrouped runs.
fn label_runs(velocity: &[VelocitySample], config: RepSegmentationConfig) -> Vec<Run> {
    let raw_labels: Vec<Phase> = velocity
        .iter()
        .map(|s| {
            if s.vy > config.min_velocity {
                Phase::Descending
            } else if s.vy < -config.min_velocity {
                Phase::Ascending
            } else {
                Phase::Idle
            }
        })
        .collect();

    let runs = group_runs(&raw_labels);

    // Fold Descending/Ascending runs shorter than min_phase_duration back
    // into Idle (jitter, not a real phase).
    let mut filtered_labels = raw_labels;
    for run in &runs {
        if run.phase == Phase::Idle {
            continue;
        }
        let duration = velocity[run.end].t_seconds - velocity[run.start].t_seconds;
        if duration < config.min_phase_duration_seconds {
            for label in filtered_labels.iter_mut().take(run.end + 1).skip(run.start) {
                *label = Phase::Idle;
            }
        }
    }

    // Regroup now that short runs have been folded into Idle, so adjacent
    // Idle runs merge into one.
    group_runs(&filtered_labels)
}

/// Like `segment_reps`, but honours the lift's phase order. `Deadlift` is
/// concentric-then-eccentric and every pull is its own rep (owner ruling
/// 2026-10-28): a rep ends when the bar returns to the floor, whether or not
/// it rests there, so a touch-and-go set counts one rep per pull and each
/// rep's `concentric_span()` is that pull alone. Every other lift segments
/// exactly like `segment_reps` (EccentricFirst).
///
/// Definitions for the deadlift:
/// - **Pull**: a run of `Ascending` samples. `Ascending, Idle..., Ascending`
///   with no `Descending` between is ONE pull (a sticking point or a pause
///   mid-pull), whatever the length of the `Idle` gap: no `Descending`
///   sample means the bar never came down, so there is nothing to split on.
///   The `turn` is the end of the pull, or the midpoint of the lockout pause
///   (`Idle`) between the pull and its lowering.
/// - **Lowering**: the contiguous `Descending`/`Idle` samples after the
///   pull up to (not including) the next qualifying `Ascending` run, or to the
///   end of the data. A stalled lowering (`Descending, Idle, Descending`) is
///   one lowering. A sub-gate `Ascending` run (travel below `min_displacement`)
///   is a blip inside the lowering, not its end, when the lowering already
///   holds a `Descending` run and the next non-`Idle`, non-blip run is
///   `Descending` again. The rep ends at the first sample where cumulative
///   lowering travel reaches `LOWERING_END_FRACTION` (95%) of the span total
///   (samples under `LOWERING_NOISE_FRACTION` of the peak speed add no
///   travel); trailing noise and floor rest are not part of the rep. The next
///   pull's first sample follows the span; samples between belong to no rep.
/// - **Gate**: the pull AND the whole lowering (total travel over the span)
///   must each reach `min_displacement`, otherwise the candidate is jitter
///   and is skipped without affecting its neighbours (it never merges them).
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
    if lift != LiftType::Deadlift {
        return segment_reps(velocity, config);
    }
    if velocity.len() < 2 {
        return Vec::new();
    }
    let runs = label_runs(velocity, config);
    let mut reps = Vec::new();
    // Travel of the last counted rep's lowering: the descent an unfinished
    // pull is measured against.
    let mut last_lowering = None;
    let mut i = 0;
    while i < runs.len() {
        if runs[i].phase != Phase::Ascending {
            i += 1;
            continue;
        }
        // Pull: Ascending runs joined across Idle-only gaps.
        let mut p = i;
        while runs.get(p + 1).is_some_and(|r| r.phase == Phase::Idle)
            && runs.get(p + 2).is_some_and(|r| r.phase == Phase::Ascending)
        {
            p += 2;
        }
        let pull_travel: f64 = runs[i..=p]
            .iter()
            .filter(|r| r.phase == Phase::Ascending)
            .map(|r| run_displacement(velocity, r))
            .sum();
        // Lowering span: runs after the pull up to the next Ascending run
        // that is not a blip inside the lowering (see `blip_is_bridged`).
        let mut q = p;
        while let Some(next) = runs.get(q + 1) {
            if next.phase == Phase::Ascending && !blip_is_bridged(velocity, &runs, p, q, config) {
                break;
            }
            q += 1;
        }
        let lowering = &runs[p + 1..=q];
        let at_data_end = q + 1 == runs.len();
        let lowering_travel: f64 = lowering
            .iter()
            .filter(|r| r.phase != Phase::Ascending)
            .map(|r| run_displacement(velocity, r))
            .sum();
        // Rule 5: still pulling at the last sample, and not known to be at
        // the top yet.
        let unfinished = runs[p].end == velocity.len() - 1
            && last_lowering.is_none_or(|lowered| lowered - pull_travel >= config.min_displacement);
        let qualifies = !unfinished
            && pull_travel >= config.min_displacement
            && (at_data_end || lowering_travel >= config.min_displacement);
        if qualifies {
            let (turn, end) = if lowering.iter().any(|r| r.phase == Phase::Descending) {
                let turn = if lowering[0].phase == Phase::Idle {
                    // Idle pause between pull and lowering: its midpoint.
                    (lowering[0].start + lowering[0].end) / 2
                } else {
                    runs[p].end
                };
                (turn, lowering_end(velocity, lowering))
            } else {
                (runs[p].end, runs[p].end)
            };
            last_lowering = Some(lowering_travel);
            reps.push(Rep {
                order: PhaseOrder::ConcentricFirst,
                eccentric_start: runs[i].start,
                bottom: turn,
                concentric_start: runs[i].start,
                concentric_stop: runs[p].end,
                concentric_end: end,
            });
        }
        i = q + 1;
    }
    reps
}

/// Fraction of a deadlift lowering's total travel after which the rep is
/// over: the rep ends at the first sample where the cumulative lowering
/// displacement (from the start of the lowering span) has reached this share
/// of the span's total. The bar is then essentially on the floor; slow tail
/// samples just above the dead-band (noise, settling) never extend the rep.
const LOWERING_END_FRACTION: f64 = 0.95;

/// Descending samples slower than this fraction of the lowering's peak speed
/// are treated as noise when measuring lowering travel for
/// `LOWERING_END_FRACTION` (they contribute no displacement), so a long tail
/// of 6-13 px/s samples cannot shift the 95% point into the noise.
const LOWERING_NOISE_FRACTION: f64 = 0.10;

/// True when the `Ascending` run `runs[q + 1]` is a blip inside the lowering
/// that follows the pull ending at `runs[p]`, i.e. NOT the start of the next
/// pull. All of: (1) its own travel is below `min_displacement` (it could not
/// qualify as a pull); (2) the lowering so far (`runs[p+1..=q]`) already
/// contains a `Descending` run; (3) looking ahead past `Idle` and further
/// sub-gate `Ascending` runs, the next run is `Descending` (the same descent
/// resumes). A blip at the start (no lowering yet), or one followed by rest
/// and then a qualifying pull / the end of the data, is not bridged.
fn blip_is_bridged(
    velocity: &[VelocitySample],
    runs: &[Run],
    p: usize,
    q: usize,
    config: RepSegmentationConfig,
) -> bool {
    let sub_gate = |r: &Run| {
        r.phase == Phase::Ascending && run_displacement(velocity, r) < config.min_displacement
    };
    if !sub_gate(&runs[q + 1]) {
        return false;
    }
    if !runs[p + 1..=q].iter().any(|r| r.phase == Phase::Descending) {
        return false;
    }
    runs[q + 2..]
        .iter()
        .find(|r| r.phase != Phase::Idle && !sub_gate(r))
        .is_some_and(|r| r.phase == Phase::Descending)
}

/// End sample of a lowering span (`runs` after the pull, containing at least
/// one `Descending` run): the first `Descending` sample at which the
/// cumulative travel reaches `LOWERING_END_FRACTION` of the total travel.
/// Only steps between two consecutive `Descending` samples of one run that are
/// both at least `LOWERING_NOISE_FRACTION` of the peak speed count; `Ascending`
/// blips and `Idle` runs add nothing.
fn lowering_end(velocity: &[VelocitySample], lowering: &[Run]) -> usize {
    let peak = lowering
        .iter()
        .filter(|r| r.phase == Phase::Descending)
        .flat_map(|r| velocity[r.start..=r.end].iter().map(|s| s.vy))
        .fold(0.0_f64, f64::max);
    let floor = peak * LOWERING_NOISE_FRACTION;
    let step = |k: usize| -> f64 {
        let (a, b) = (velocity[k].vy, velocity[k + 1].vy);
        if a < floor || b < floor {
            return 0.0;
        }
        let dt = (velocity[k + 1].t_seconds - velocity[k].t_seconds).max(0.0);
        0.5 * (a + b) * dt
    };
    let total: f64 = lowering
        .iter()
        .filter(|r| r.phase == Phase::Descending)
        .map(|r| (r.start..r.end).map(step).sum::<f64>())
        .sum();
    let last_descending = lowering
        .iter()
        .rfind(|r| r.phase == Phase::Descending)
        .map_or(0, |r| r.end);
    if total <= 0.0 {
        return last_descending;
    }
    let mut cumulative = 0.0;
    for run in lowering.iter().filter(|r| r.phase == Phase::Descending) {
        for k in run.start..=run.end {
            if k > run.start {
                cumulative += step(k - 1);
            }
            if cumulative >= LOWERING_END_FRACTION * total {
                return k;
            }
        }
    }
    last_descending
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
fn run_displacement(velocity: &[VelocitySample], run: &Run) -> f64 {
    let mut displacement = 0.0;
    for k in run.start..run.end {
        let dt = (velocity[k + 1].t_seconds - velocity[k].t_seconds).max(0.0);
        displacement += 0.5 * (velocity[k].vy + velocity[k + 1].vy) * dt;
    }
    displacement.abs()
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
        assert_eq!(reps[0].concentric_end, 68);
        assert_eq!(reps[0].concentric_span(), 10..=39);
        assert_eq!(reps[0].bottom_index(), 10);
        assert_eq!(reps[0].turn_index(), 39);
        assert_eq!(reps[0].eccentric_span(), 39..=68);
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
            assert_eq!(rep.eccentric_span(), s + 29..=s + 58);
            assert_eq!(rep.bottom_index(), s);
            assert_eq!(rep.end_index(), s + 58);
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
        assert_eq!(reps[0].eccentric_span(), 41..=72);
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
        assert_eq!(reps[1].end_index(), 132);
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
        assert_eq!(reps[0].end_index(), 68);
        assert_eq!(reps[1].start_frame_index(), 94);
        assert_eq!(reps[1].end_index(), 152);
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
        assert_eq!(reps[0].end_index(), 68);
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
        assert_eq!(reps[0].end_index(), 72);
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
        assert_eq!(reps[0].end_index(), 73);
        assert_eq!(reps[1].start_frame_index(), 81);
        assert_eq!(reps[1].turn_index(), 113);
        assert_eq!(reps[1].end_index(), 144);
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
        assert_eq!(reps[0].end_index(), 68);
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

    // ---- task 13c: 95% lowering end, blips inside a lowering ----

    /// Trailing noise above the dead-band after a clean lowering must not
    /// stretch the rep. Lowering = samples 40..=69 at 200 px/s (6.67 px per
    /// step, 193.3 px total); 95% = 183.7 px is first reached at 40 + 28 = 68.
    #[test]
    fn tail_noise_after_the_lowering_does_not_stretch_the_rep() {
        let mut vys = vec![0.0; 10];
        vys.extend(pull_and_lower());
        vys.extend(leg(8.0, 40));
        let reps = segment_reps_for_lift(LiftType::Deadlift, &series(&vys), default_config());
        assert_eq!(reps.len(), 1);
        assert_eq!(reps[0].start_frame_index(), 10);
        assert_eq!(reps[0].turn_index(), 39);
        assert_eq!(reps[0].end_index(), 68);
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
        assert_eq!(reps[0].end_index(), 68);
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
        assert_eq!(reps[0].end_index(), 68);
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
