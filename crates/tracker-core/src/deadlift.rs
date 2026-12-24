//! Deadlift rep segmentation: the rules behind `segment_reps_for_lift` (see
//! `rep.rs` for the shared phase labelling).

use crate::rep::{
    label_runs, run_displacement, Phase, PhaseOrder, Rep, RepSegmentationConfig, Run,
};
use crate::velocity::VelocitySample;

pub(crate) fn segment(velocity: &[VelocitySample], config: RepSegmentationConfig) -> Vec<Rep> {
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
            && last_lowering
                .is_none_or(|lowered| lowered - pull_travel >= config.min_displacement());
        let qualifies = !unfinished
            && pull_travel >= config.min_displacement()
            && (at_data_end || lowering_travel >= config.min_displacement());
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
        r.phase == Phase::Ascending && run_displacement(velocity, r) < config.min_displacement()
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
