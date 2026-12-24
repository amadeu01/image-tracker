//! Deadlift rep segmentation: the rules behind `segment_reps_for_lift` (see
//! `rep.rs` for the shared phase labelling).

use crate::rep::{
    label_lift_runs, run_displacement, Phase, PhaseOrder, Rep, RepSegmentationConfig, Run,
};
use crate::velocity::VelocitySample;
use std::ops::RangeInclusive;

pub(crate) fn segment(velocity: &[VelocitySample], config: RepSegmentationConfig) -> Vec<Rep> {
    if velocity.len() < 2 {
        return Vec::new();
    }
    let runs = label_lift_runs(velocity, config);
    let height = heights(velocity);
    let mut pulls: Vec<Pull> = Vec::new();
    // Travel of the last counted rep's lowering: the descent an unfinished
    // pull is measured against.
    let mut last_lowering = None;
    let mut i = 0;
    while i < runs.len() {
        if runs[i].phase != Phase::Ascending {
            i += 1;
            continue;
        }
        let p = last_run_of_pull(velocity, &height, &runs, i);
        let start = pull_start(velocity, &height, &runs[i..=p]);
        let pull_travel = height[runs[p].end] - height[start];
        // Lowering span: runs after the pull up to the Ascending run that
        // starts the next one: the bar has come down half of the way, and it
        // is not a blip inside the lowering (see `blip_is_bridged`).
        let half_way_down = height[runs[p].end] - NEW_PULL_DROP * pull_travel;
        let mut q = p;
        while let Some(next) = runs.get(q + 1) {
            if next.phase == Phase::Ascending
                && lowest(&height[runs[p].end..=next.start]) <= half_way_down
                && !blip_is_bridged(velocity, &runs, p, q, config)
            {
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
            let (turn, (end, came_back)) = if lowering.iter().any(|r| r.phase == Phase::Descending)
            {
                let turn = if lowering[0].phase == Phase::Idle {
                    // Idle pause between pull and lowering: its midpoint.
                    (lowering[0].start + lowering[0].end) / 2
                } else {
                    runs[p].end
                };
                (
                    turn,
                    rep_end(velocity, &height, start, runs[p].end, lowering),
                )
            } else {
                (runs[p].end, (runs[p].end, false))
            };
            last_lowering = Some(lowering_travel);
            let rep = Rep {
                order: PhaseOrder::ConcentricFirst,
                eccentric_start: start,
                bottom: turn,
                concentric_start: start,
                concentric_stop: runs[p].end,
                concentric_end: end,
            };
            pulls.push(Pull {
                rep,
                rise: pull_travel,
                came_back,
            });
        }
        i = q + 1;
    }
    true_pulls(velocity, pulls, config.plate_size())
}

/// A pull that has passed the movement gate.
struct Pull {
    rep: Rep,
    rise: f64,
    came_back: bool,
}

/// A small hop that starts this soon after a rep is the bar bouncing.
const BOUNCE_SECONDS: f64 = 1.0;

/// With the plate size known, a pull outside these heights, in plate
/// diameters, is not one when another is inside them: a bar cannot be pulled
/// three plates high.
const PULL_PLATES: RangeInclusive<f64> = 0.8..=3.0;

/// A pull under this share of the tallest one is not a rep.
const SHARE_OF_TALLEST: f64 = 0.5;

/// A pull is a rep only when its height is within these shares of the usual
/// one.
const USUAL_HEIGHT: RangeInclusive<f64> = 0.5..=1.5;

/// Drops bounces, then false pulls (setup noise, the phone being moved): those
/// outside the plate's limits while others are inside, those under half of the tallest
/// that came back to the floor, and those far from the median of what is left
/// of the ones that came back. When none came back, only the plate judges.
fn true_pulls(velocity: &[VelocitySample], pulls: Vec<Pull>, plate: Option<f64>) -> Vec<Rep> {
    let mut kept: Vec<Pull> = Vec::new();
    let mut last_end: Option<f64> = None;
    for pull in pulls {
        let start = velocity[pull.rep.start_frame_index()].t_seconds;
        let bounce = last_end.is_some_and(|end| start - end < BOUNCE_SECONDS)
            && kept
                .last()
                .is_some_and(|rep| pull.rise < NEW_PULL_DROP * rep.rise);
        last_end = Some(velocity[pull.rep.end_index()].t_seconds);
        if !bounce {
            kept.push(pull);
        }
    }
    if let Some(plate) = plate {
        // The plate only tells pulls apart: when none is within its limits (a
        // set of high block pulls), they say nothing.
        let fits = |p: &Pull| PULL_PLATES.contains(&(p.rise / plate));
        if kept.iter().any(fits) {
            kept.retain(fits);
        }
    }
    let tallest = kept
        .iter()
        .filter(|p| p.came_back)
        .map(|p| p.rise)
        .fold(0.0, f64::max);
    kept.retain(|p| p.rise >= SHARE_OF_TALLEST * tallest);
    let mut returned: Vec<f64> = kept
        .iter()
        .filter(|p| p.came_back)
        .map(|p| p.rise)
        .collect();
    returned.sort_by(f64::total_cmp);
    let n = returned.len();
    let usual = (n > 0).then(|| 0.5 * (returned[(n - 1) / 2] + returned[n / 2]));
    kept.iter()
        .filter(|p| usual.is_none_or(|u| USUAL_HEIGHT.contains(&(p.rise / u))))
        .map(|p| p.rep)
        .collect()
}

/// The bar counts as on the floor while it is within this share of the pull's
/// height above where the pull started.
const FLOOR_TOLERANCE: f64 = 0.10;

/// A new pull can start only once the bar has come down this share of the way
/// it went up.
const NEW_PULL_DROP: f64 = 0.5;

/// A rise of this share of the pull or less is small (a tilted phone, the
/// slack coming out).
const SMALL_RISE: f64 = 0.25;

/// A rest longer than this after a small rise ends that rise: it belongs to
/// no pull.
const START_REST_SECONDS: f64 = 2.0;

/// How far the bar is above the first sample, at every sample, by trapezoidal
/// integration of `vy` (positive up, in the samples' position units).
fn heights(velocity: &[VelocitySample]) -> Vec<f64> {
    let mut height = vec![0.0];
    for w in velocity.windows(2) {
        let dt = (w[1].t_seconds - w[0].t_seconds).max(0.0);
        let last = height[height.len() - 1];
        height.push(last - 0.5 * (w[0].vy + w[1].vy) * dt);
    }
    height
}

fn seconds(velocity: &[VelocitySample], run: &Run) -> f64 {
    velocity[run.end].t_seconds - velocity[run.start].t_seconds
}

fn lowest(heights: &[f64]) -> f64 {
    heights.iter().copied().fold(f64::INFINITY, f64::min)
}

/// Index of the last Ascending run of the pull that starts with `runs[first]`.
/// A later ascent belongs to it while the bar has not come down half of the
/// way it went up: after nothing but rest (a sticking point or a pause), or
/// when it takes the bar clearly higher (a hitch).
fn last_run_of_pull(
    velocity: &[VelocitySample],
    height: &[f64],
    runs: &[Run],
    first: usize,
) -> usize {
    let mut last = first;
    for next in first + 1..runs.len() {
        if runs[next].phase != Phase::Ascending {
            continue;
        }
        let top = height[runs[last].end];
        let start = pull_start(velocity, height, &runs[first..=last]);
        let rise = top - height[start];
        if top - lowest(&height[runs[last].end..=runs[next].start]) >= NEW_PULL_DROP * rise {
            break;
        }
        let only_rest = runs[last + 1..next].iter().all(|r| r.phase == Phase::Idle);
        if only_rest || height[runs[next].end] - top > FLOOR_TOLERANCE * rise {
            last = next;
        }
    }
    last
}

/// First sample of the pull made of `pull` runs: the start of the first run,
/// or, after a small rise and a rest of over `START_REST_SECONDS`, the start
/// of the motion that follows the rest.
fn pull_start(velocity: &[VelocitySample], height: &[f64], pull: &[Run]) -> usize {
    let top = height[pull[pull.len() - 1].end];
    let mut start = pull[0].start;
    for w in pull.windows(2) {
        let (rest, next) = (&w[0], &w[1]);
        if next.phase == Phase::Ascending
            && rest.phase == Phase::Idle
            && seconds(velocity, rest) > START_REST_SECONDS
            && height[rest.start] - height[start] <= SMALL_RISE * (top - height[start])
        {
            start = next.start;
        }
    }
    start
}

/// A rest this long on the way down ends the search for the rep's end: what
/// comes after it (the phone being picked up) is never part of the rep.
const END_REST_SECONDS: f64 = 1.0;

/// Last sample of the rep whose pull runs from `start` to `top` and whose
/// `lowering` holds a Descending run, and whether the bar came back to the
/// floor. It ends where the bar is first back within `FLOOR_TOLERANCE` of the
/// pull's height; otherwise (blocks, a tilted camera, a bar that settles
/// elsewhere) where the lowering is done. Both stop at the first rest of
/// `END_REST_SECONDS` once the bar is half way down: a wobble and a long
/// lockout before that do not end anything.
fn rep_end(
    velocity: &[VelocitySample],
    height: &[f64],
    start: usize,
    top: usize,
    lowering: &[Run],
) -> (usize, bool) {
    let rise = height[top] - height[start];
    let half_way_down = height[top] - NEW_PULL_DROP * rise;
    let cut = lowering
        .iter()
        .position(|r| {
            r.phase == Phase::Idle
                && seconds(velocity, r) >= END_REST_SECONDS
                && height[r.start] <= half_way_down
        })
        .unwrap_or(lowering.len());
    let lowering = &lowering[..cut];
    let floor = height[start] + FLOOR_TOLERANCE * rise;
    let until = lowering.last().map_or(top, |r| r.end);
    match (top + 1..=until).find(|&k| height[k] <= floor) {
        Some(back) => (back, true),
        None => (lowering_end(velocity, lowering), false),
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bar_path::PathPoint;
    use crate::geometry::Point;
    use crate::session::Source;

    /// A bar path at 30 fps through `knots` of (seconds since the previous
    /// knot, image y there), in straight lines, starting at the first y.
    fn path(start_y: f64, knots: &[(f64, f64)]) -> Vec<VelocitySample> {
        let mut ys = vec![start_y];
        let mut from = start_y;
        for &(seconds, to) in knots {
            let n = (seconds * 30.0).round() as usize;
            ys.extend((1..=n).map(|k| from + (to - from) * k as f64 / n as f64));
            from = to;
        }
        velocity(&ys)
    }

    fn velocity(ys: &[f64]) -> Vec<VelocitySample> {
        let points: Vec<PathPoint> = ys
            .iter()
            .enumerate()
            .map(|(i, &y)| PathPoint {
                frame_index: i as u64,
                t_seconds: i as f64 / 30.0,
                position: Point::new(100.0, y),
                source: Source::Tracked,
                confidence: None,
            })
            .collect();
        crate::velocity::velocity_series(&points, 5, None).unwrap()
    }

    /// (start, end) seconds of each deadlift rep.
    fn reps(velocity: &[VelocitySample]) -> Vec<(f64, f64)> {
        segment(velocity, RepSegmentationConfig::default_config())
            .iter()
            .map(|r| {
                (
                    velocity[r.start_frame_index()].t_seconds,
                    velocity[r.end_index()].t_seconds,
                )
            })
            .collect()
    }

    fn assert_near(got: f64, want: f64) {
        assert!((got - want).abs() <= 0.25, "got {got} s, want {want} s");
    }

    #[test]
    fn a_small_rise_long_before_the_pull_belongs_to_no_pull() {
        let v = path(
            500.0,
            &[
                (1.0, 500.0),
                (0.5, 475.0), // the slack comes out of the bar
                (3.0, 475.0),
                (1.5, 200.0), // the pull
                (0.5, 200.0),
                (1.5, 500.0),
                (1.0, 500.0),
            ],
        );
        let r = reps(&v);
        assert_eq!(r.len(), 1, "{r:?}");
        assert_near(r[0].0, 4.5);
    }

    #[test]
    fn a_long_pause_well_above_the_floor_stays_inside_the_pull() {
        let v = path(
            500.0,
            &[
                (1.0, 500.0),
                (0.6, 380.0),
                (3.0, 380.0), // paused deadlift
                (0.9, 200.0),
                (0.5, 200.0),
                (1.5, 500.0),
                (1.0, 500.0),
            ],
        );
        let r = reps(&v);
        assert_eq!(r.len(), 1, "{r:?}");
        assert_near(r[0].0, 1.0);
    }

    #[test]
    fn a_hitch_is_one_rep() {
        // Up 180 of 300, down 70 (under half), then on to the top.
        let v = path(
            500.0,
            &[
                (1.0, 500.0),
                (1.0, 320.0),
                (0.5, 390.0),
                (1.0, 200.0),
                (0.5, 200.0),
                (1.5, 500.0),
                (1.0, 500.0),
            ],
        );
        let r = reps(&v);
        assert_eq!(r.len(), 1, "{r:?}");
        assert_near(r[0].0, 1.0);
        assert!(r[0].1 > 4.5, "{r:?}");
    }

    #[test]
    fn coming_down_more_than_half_way_starts_a_new_pull() {
        let v = path(
            500.0,
            &[
                (1.0, 500.0),
                (1.0, 200.0),
                (1.0, 430.0), // down three quarters of the way
                (1.0, 200.0),
                (1.5, 500.0),
                (1.0, 500.0),
            ],
        );
        assert_eq!(reps(&v).len(), 2);
    }

    /// Rest, a 1 s pull from 500 to 200, lockout.
    fn pulled(then: &[(f64, f64)]) -> Vec<(f64, f64)> {
        let mut knots = vec![(1.0, 500.0), (1.0, 200.0), (0.5, 200.0)];
        knots.extend_from_slice(then);
        reps(&path(500.0, &knots))
    }

    #[test]
    fn a_rep_ends_when_the_bar_is_back_within_a_tenth_of_the_floor() {
        // Lowered in 1.5 s from 2.5 s: within 30 px of the floor at 3.85 s.
        let r = pulled(&[(1.5, 500.0), (1.0, 500.0)]);
        assert_eq!(r.len(), 1);
        assert_near(r[0].1, 3.85);
    }

    #[test]
    fn a_phone_moved_afterwards_does_not_make_the_rep_longer() {
        let r = pulled(&[(1.5, 500.0), (3.0, 500.0), (1.0, 900.0), (1.0, 900.0)]);
        assert_eq!(r.len(), 1);
        assert_near(r[0].1, 3.85);
    }

    #[test]
    fn a_bar_that_settles_19_percent_of_the_pull_below_the_start_ends_on_the_floor() {
        let r = pulled(&[(1.5, 557.0), (3.0, 557.0)]);
        assert_eq!(r.len(), 1);
        assert_near(r[0].1, 3.63);
    }

    #[test]
    fn blocks_and_a_deficit_count_from_where_the_pull_started() {
        for (floor, top) in [(400.0, 200.0), (600.0, 200.0)] {
            let v = path(
                floor,
                &[
                    (1.0, floor),
                    (1.0, top),
                    (0.5, top),
                    (1.5, floor),
                    (1.0, floor),
                ],
            );
            let r = reps(&v);
            assert_eq!(r.len(), 1, "{r:?}");
            assert_near(r[0].1, 3.85);
        }
    }

    #[test]
    fn a_bar_that_never_comes_back_ends_at_the_first_rest_on_the_way_down() {
        // Settles a fifth of the way up (a tilted camera); the phone is moved
        // 3 s later, past where the pull started.
        let r = pulled(&[(1.5, 440.0), (3.0, 440.0), (1.0, 700.0), (1.0, 700.0)]);
        assert_eq!(r.len(), 1);
        assert!(r[0].1 > 3.5 && r[0].1 <= 4.0, "{r:?}");
    }

    #[test]
    fn a_wobble_and_a_long_rest_at_the_lockout_do_not_end_the_rep() {
        let r = pulled(&[(0.4, 220.0), (1.5, 220.0), (1.5, 500.0), (1.0, 500.0)]);
        assert_eq!(r.len(), 1);
        assert!(r[0].1 > 4.5, "{r:?}");
    }

    #[test]
    fn a_slow_camera_drift_after_the_set_adds_nothing() {
        let r = pulled(&[(1.5, 500.0), (10.0, 560.0), (10.0, 470.0)]);
        assert_eq!(r.len(), 1);
        assert_near(r[0].1, 3.85);
    }

    #[test]
    fn touch_and_go_pulls_are_one_rep_each() {
        let r = pulled(&[(1.0, 490.0), (1.0, 200.0), (1.0, 500.0), (1.0, 500.0)]);
        assert_eq!(r.len(), 2, "{r:?}");
    }

    #[test]
    fn a_dropped_bar_that_bounces_adds_no_rep() {
        // Two bounces after the drop, both over the 40 px gate.
        let r = pulled(&[
            (0.6, 500.0),
            (0.3, 390.0),
            (0.3, 500.0),
            (0.3, 420.0),
            (0.3, 500.0),
            (1.0, 500.0),
        ]);
        assert_eq!(r.len(), 1, "{r:?}");
    }

    #[test]
    fn a_small_movement_of_the_phone_after_the_set_is_not_a_pull() {
        let r = pulled(&[(1.5, 500.0), (3.0, 500.0), (0.5, 380.0), (0.5, 540.0)]);
        assert_eq!(r.len(), 1, "{r:?}");
    }

    #[test]
    fn a_phone_movement_larger_than_the_pull_is_not_a_pull() {
        let r = pulled(&[(1.5, 500.0), (3.0, 500.0), (1.0, -100.0), (1.0, -100.0)]);
        assert_eq!(r.len(), 1, "{r:?}");
    }

    #[test]
    fn nothing_is_thrown_away_when_no_pull_came_back_to_the_floor() {
        // Both pulls are lowered only two thirds of the way, one half as big.
        let v = path(
            500.0,
            &[
                (1.0, 500.0),
                (1.0, 200.0),
                (1.0, 400.0),
                (1.5, 400.0),
                (0.5, 280.0),
                (0.5, 360.0),
                (1.5, 360.0),
            ],
        );
        assert_eq!(reps(&v).len(), 2);
    }

    #[test]
    fn a_tilt_of_the_phone_long_before_the_pull_belongs_to_no_pull() {
        // 45 px, 13% of the pull that follows 11 s later.
        let v = path(
            500.0,
            &[
                (1.0, 500.0),
                (0.5, 455.0),
                (11.0, 455.0),
                (1.5, 155.0),
                (0.5, 155.0),
                (1.5, 500.0),
                (1.0, 500.0),
            ],
        );
        let r = reps(&v);
        assert_eq!(r.len(), 1, "{r:?}");
        assert_near(r[0].0, 12.5);
    }

    /// The height of each rep found when the bar rests at 500 and makes
    /// one pull of each height, up and back.
    fn hops(pulls: &[f64], plate: Option<f64>) -> Vec<f64> {
        let mut knots = vec![(1.5, 500.0)];
        for h in pulls {
            knots.extend([(1.0, 500.0 - h), (1.0, 500.0), (1.5, 500.0)]);
        }
        let v = path(500.0, &knots);
        let mut config = RepSegmentationConfig::default_config();
        if let Some(plate) = plate {
            config = config.with_plate_size(plate);
        }
        segment(&v, config)
            .iter()
            .map(|r| {
                let y = heights(&v);
                y[r.turn_index()] - y[r.start_frame_index()]
            })
            .collect()
    }

    fn assert_heights(got: Vec<f64>, want: &[f64]) {
        assert_eq!(got.len(), want.len(), "{got:?}");
        for (got, want) in got.iter().zip(want) {
            assert!((got - want).abs() < 0.1 * want, "{got} for {want}");
        }
    }

    #[test]
    fn phone_wobbles_after_a_single_do_not_outvote_it() {
        for plate in [None, Some(170.0)] {
            assert_heights(hops(&[300.0, 74.0, 82.0], plate), &[300.0]);
        }
    }

    #[test]
    fn two_tugs_before_a_single_do_not_outvote_it() {
        for plate in [None, Some(170.0)] {
            assert_heights(hops(&[60.0, 60.0, 300.0], plate), &[300.0]);
        }
    }

    #[test]
    fn a_swing_of_over_three_plates_is_no_pull() {
        assert_heights(hops(&[300.0, 650.0], Some(170.0)), &[300.0]);
    }

    #[test]
    fn a_pull_under_half_of_the_tallest_is_no_rep() {
        assert_heights(hops(&[300.0, 140.0], None), &[300.0]);
        assert_heights(hops(&[300.0, 160.0], None), &[300.0, 160.0]);
    }

    #[test]
    fn a_set_of_only_high_block_pulls_keeps_every_rep() {
        // 0.6 plates each: nothing else says they are not pulls.
        assert_heights(
            hops(&[102.0, 102.0, 102.0], Some(170.0)),
            &[102.0, 102.0, 102.0],
        );
    }

    #[test]
    fn a_movement_under_four_fifths_of_a_plate_beside_a_real_pull_is_none() {
        assert_heights(hops(&[221.0, 85.0], Some(170.0)), &[221.0]);
        // Over half of the pull, so only the plate can tell.
        assert_heights(hops(&[221.0, 130.0], Some(170.0)), &[221.0]);
    }

    #[test]
    fn a_pull_of_over_three_plates_alone_is_kept() {
        assert_heights(hops(&[550.0], Some(170.0)), &[550.0]);
    }

    /// (start, lockout, end) seconds of each rep.
    fn phases(start_y: f64, knots: &[(f64, f64)]) -> Vec<[f64; 3]> {
        let v = path(start_y, knots);
        segment(&v, RepSegmentationConfig::default_config())
            .iter()
            .map(|r| [r.start_frame_index(), r.turn_index(), r.end_index()])
            .map(|at| at.map(|i| v[i].t_seconds))
            .collect()
    }

    fn assert_phases(what: &str, got: &[[f64; 3]], want: &[[f64; 3]]) {
        assert_eq!(got.len(), want.len(), "{what}: {got:?}");
        for (got, want) in got.iter().flatten().zip(want.iter().flatten()) {
            assert!((got - want).abs() <= 0.12, "{what}: {got} s, want {want} s");
        }
    }

    /// Movements from a second of rest at 500, each with the one rep it is.
    fn single_reps() -> Vec<(&'static str, Vec<(f64, f64)>, [f64; 3])> {
        let rest = (1.0, 500.0);
        let down = [(0.5, 200.0), (1.5, 500.0), rest];
        vec![
            (
                "the slack comes out long before",
                [&[rest, (0.5, 475.0), (3.0, 475.0), (1.5, 200.0)], &down[..]].concat(),
                [4.5, 6.25, 7.85],
            ),
            (
                "a long pause well above the floor",
                [&[rest, (0.6, 380.0), (3.0, 380.0), (0.9, 200.0)], &down[..]].concat(),
                [1.0, 5.75, 7.35],
            ),
            (
                "a hitch",
                [&[rest, (1.0, 320.0), (0.5, 390.0), (1.0, 200.0)], &down[..]].concat(),
                [1.0, 3.75, 5.35],
            ),
            (
                "stuck just below the lockout",
                [&[rest, (1.0, 220.0), (0.6, 220.0), (0.3, 200.0)], &down[..]].concat(),
                [1.0, 3.15, 4.75],
            ),
            (
                "the bar dips at the lockout",
                [
                    &[rest, (1.0, 200.0), (0.3, 200.0), (0.4, 260.0), (0.4, 196.0)],
                    &down[..],
                ]
                .concat(),
                [1.0, 2.15, 4.95],
            ),
            (
                "a stop shortly above the floor",
                vec![
                    rest,
                    (1.0, 200.0),
                    (0.5, 200.0),
                    (1.0, 420.0),
                    (0.5, 420.0),
                    (0.5, 500.0),
                    rest,
                ],
                [1.0, 2.25, 4.31],
            ),
            (
                "the tracked point jumps up a little on the way down",
                vec![
                    rest,
                    (1.0, 200.0),
                    (0.5, 200.0),
                    (1.0, 400.0),
                    (0.3, 385.0),
                    (0.5, 500.0),
                    rest,
                ],
                [1.0, 2.25, 4.17],
            ),
            (
                "the bar settles higher and the picture creeps on",
                vec![
                    rest,
                    (1.0, 200.0),
                    (0.5, 200.0),
                    (1.0, 430.0),
                    (4.0, 465.0),
                    (1.0, 465.0),
                ],
                [1.0, 2.25, 3.45],
            ),
            (
                "the bar settles higher and the phone is moved fast",
                vec![
                    rest,
                    (1.0, 200.0),
                    (0.5, 200.0),
                    (1.5, 440.0),
                    (3.0, 440.0),
                    (0.5, 700.0),
                    rest,
                ],
                [1.0, 2.25, 3.93],
            ),
            (
                "the bar settles higher and bounces",
                vec![
                    rest,
                    (1.0, 200.0),
                    (0.5, 200.0),
                    (0.6, 440.0),
                    (0.25, 370.0),
                    (0.25, 440.0),
                    rest,
                ],
                [1.0, 2.25, 3.07],
            ),
        ]
    }

    #[test]
    fn one_pull_is_one_rep_with_its_start_its_lockout_and_its_end() {
        for (what, knots, rep) in single_reps() {
            assert_phases(what, &phases(500.0, &knots), &[rep]);
        }
    }

    #[test]
    fn a_bar_put_down_before_the_set_changes_no_rep() {
        for (what, knots, rep) in single_reps() {
            // Carried in 300 px above the floor and put down in a second.
            let knots = [&[(1.0, 500.0)], &knots[..]].concat();
            assert_phases(what, &phases(200.0, &knots), &[rep.map(|t| t + 1.0)]);
        }
    }

    #[test]
    fn a_later_pull_most_of_the_way_up_at_the_last_sample_is_not_counted_yet() {
        let r = pulled(&[(1.5, 500.0), (1.0, 500.0), (0.7, 290.0)]);
        assert_eq!(r.len(), 1, "{r:?}");
    }
}
