//! The lift read from the whole path of the tracked bar.
//!
//! `classify_lift` judges the circles seen before tracking by where they start
//! and end. The tracked path shows every rep, and also what is no rep: the way
//! out of the rack and back, the phone being picked up. So here the reps are
//! judged, by the usual one of them, and not the ends of the path.

use crate::bar_path::PathPoint;
use crate::lift::{
    cut_off_squat, goes_up_first, rests_at_start, squat_or_bench, LiftClassification, LiftType,
    TrackPoint, DEADLIFT_MIN_RISE_PLATES, SQUAT_MIN_DEPTH_PLATES, STILL_PLATES,
};
use crate::rep::{segment_reps_for_lift, RepSegmentationConfig};
use crate::velocity::velocity_series;

/// Smoothing window of the velocities, in samples, as for the counted reps.
const VELOCITY_WINDOW: usize = 5;

/// What the whole `path` says about the lift, or `None` when it says nothing:
/// no plate size, no rep, or a bar that first goes up and may be a deadlift or
/// a squat first seen at the bottom: from a rest until the top edge hides its
/// plate, or without a rest.
pub fn lift_from_path(path: &[PathPoint], plate_diameter_px: f64) -> Option<LiftClassification> {
    if !(plate_diameter_px.is_finite() && plate_diameter_px > 0.0) {
        return None;
    }
    let track: Vec<TrackPoint> = path
        .iter()
        .map(|p| TrackPoint {
            frame_index: p.frame_index,
            t_seconds: p.t_seconds,
            position: p.position,
            plate_diameter_px,
        })
        .collect();
    let still = STILL_PLATES * plate_diameter_px;
    let up_first = goes_up_first(&track, plate_diameter_px, DEADLIFT_MIN_RISE_PLATES);
    if up_first && rests_at_start(&track, plate_diameter_px) {
        return (first_pull_top(&track, still) >= plate_diameter_px / 2.0).then(|| {
            LiftClassification {
                lift: LiftType::Deadlift,
                hint: None,
                reason: "rests on the floor and is pulled up".to_string(),
            }
        });
    }

    let cut_off = cut_off_squat(&track, plate_diameter_px);
    if up_first {
        return cut_off;
    }
    let Some(travel) = usual_rep_travel(path, still) else {
        return cut_off;
    };
    let travel = travel / plate_diameter_px;
    if travel < SQUAT_MIN_DEPTH_PLATES {
        return Some(squat_or_bench(travel));
    }
    // The same answer, with the more telling reason when there is one.
    cut_off
        .filter(|answer| answer.lift == LiftType::Squat)
        .or_else(|| {
            Some(LiftClassification {
                lift: LiftType::Squat,
                hint: None,
                reason: format!("goes down and up {travel:.2} plate diameters in the usual rep"),
            })
        })
}

/// Smallest y of the first way up: until the bar has come back down by more
/// than `slack` from its highest point, after having left its start.
fn first_pull_top(track: &[TrackPoint], slack: f64) -> f64 {
    let start_y = track[0].position.y;
    let mut top = f64::INFINITY;
    for y in track.iter().map(|p| p.position.y) {
        top = top.min(y);
        if top < start_y - slack && y > top + slack {
            break;
        }
    }
    top
}

/// Median way up of the reps that travel at least `min_travel`, in pixels, as
/// they are counted if the answer is a bench press: it may still be one, and a
/// squat may move less to the side. The way up is whole even when the
/// bar is first seen on its way down.
fn usual_rep_travel(path: &[PathPoint], min_travel: f64) -> Option<f64> {
    let velocity = velocity_series(path, VELOCITY_WINDOW, None).ok()?;
    let reps = segment_reps_for_lift(
        LiftType::Bench,
        &velocity,
        RepSegmentationConfig::builder()
            .min_displacement(min_travel)
            .build(),
    );
    let mut travels: Vec<f64> = reps
        .iter()
        .map(|rep| {
            let up = rep.concentric_motion();
            path[*up.start()].position.y - path[*up.end()].position.y
        })
        .collect();
    travels.sort_by(f64::total_cmp);
    travels.get(travels.len() / 2).copied()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Point;
    use crate::lift::LiftHint;
    use crate::session::Source;

    const PLATE: f64 = 100.0;

    /// From height to height in the given seconds, 30 points a second.
    fn path(start: f64, moves: &[(f64, f64)]) -> Vec<PathPoint> {
        let mut ys = vec![start];
        for &(seconds, to) in moves {
            let from = ys[ys.len() - 1];
            let n = (seconds * 30.0) as usize;
            ys.extend((1..=n).map(|k| from + (to - from) * k as f64 / n as f64));
        }
        ys.iter()
            .enumerate()
            .map(|(i, &y)| PathPoint {
                frame_index: i as u64,
                t_seconds: i as f64 / 30.0,
                position: Point::new(0.0, y),
                source: Source::Tracked,
                confidence: None,
            })
            .collect()
    }

    fn answer(path: &[PathPoint]) -> Option<LiftClassification> {
        lift_from_path(path, PLATE)
    }

    #[test]
    fn a_bar_that_wobbles_for_over_a_minute_before_it_goes_up_names_no_lift() {
        let wobbles = [(1.0, 260.0), (0.4, 275.0), (0.4, 260.0)];
        let moves = [&[(0.7, 260.0)], &wobbles.repeat(40)[..], &[(0.7, 200.0)]];
        assert_eq!(answer(&path(200.0, &moves.concat())), None);
    }

    /// The bar goes 1.2 times as far to the side as down, more than a squat may.
    #[test]
    fn a_strongly_curved_press_is_still_one_of_the_two() {
        let press = [(1.0, 275.0), (1.0, 200.0), (1.0, 200.0)].repeat(3);
        let mut path = path(200.0, &press);
        for point in &mut path {
            point.position.x = 1.2 * (point.position.y - 200.0);
        }
        assert_eq!(
            answer(&path).and_then(|l| l.hint),
            Some(LiftHint::SquatOrBench)
        );
    }

    fn lift(path: &[PathPoint]) -> Option<LiftType> {
        answer(path).map(|l| l.lift)
    }

    fn reps(depth: f64, n: usize) -> Vec<(f64, f64)> {
        (0..n)
            .flat_map(|_| [(1.5, 200.0 + depth), (1.5, 200.0), (1.0, 200.0)])
            .collect()
    }

    #[test]
    fn whole_reps_inside_the_picture_are_a_squat_wherever_the_path_ends() {
        let mut moves = vec![(2.0, 200.0)];
        moves.extend(reps(190.0, 5));
        assert_eq!(lift(&path(200.0, &moves)), Some(LiftType::Squat));
        // Back into the rack, and the phone is picked up.
        moves.extend([(1.0, 240.0), (0.5, 700.0)]);
        assert_eq!(lift(&path(200.0, &moves)), Some(LiftType::Squat));
    }

    #[test]
    fn the_reason_tells_that_the_top_edge_cuts_the_plate_off() {
        let mut moves = vec![(2.0, 30.0)];
        moves.extend([(1.5, 230.0), (1.5, 30.0), (1.0, 30.0)].repeat(3));
        let named = answer(&path(30.0, &moves)).expect("a lift");
        assert_eq!(named.lift, LiftType::Squat);
        assert!(named.reason.contains("top edge"), "{}", named.reason);
    }

    #[test]
    fn a_squat_first_seen_early_on_its_way_down_is_a_squat() {
        let mut moves = vec![(1.0, 390.0), (1.5, 200.0), (1.0, 200.0)];
        moves.extend(reps(190.0, 2));
        assert_eq!(lift(&path(250.0, &moves)), Some(LiftType::Squat));
    }

    #[test]
    fn one_deep_movement_does_not_decide_over_the_usual_rep() {
        let mut moves = vec![(1.0, 200.0)];
        moves.extend(reps(60.0, 4));
        moves.extend([(0.5, 600.0), (0.5, 200.0)]);
        let asked = answer(&path(200.0, &moves)).expect("a question");
        assert_eq!(asked.lift, LiftType::Unknown);
        assert_eq!(asked.hint, Some(LiftHint::SquatOrBench));
    }

    #[test]
    fn a_bar_pulled_from_a_rest_is_a_deadlift_whatever_follows() {
        let one = [(3.0, 700.0), (1.0, 500.0), (1.0, 500.0), (1.0, 700.0)];
        assert_eq!(lift(&path(700.0, &one)), Some(LiftType::Deadlift));
        // The phone is picked up: the picture moves past the top edge.
        let more = [&one[..], &one[..], &[(0.5, 20.0), (0.5, 900.0)]].concat();
        assert_eq!(lift(&path(700.0, &more)), Some(LiftType::Deadlift));
        // The lockout is near the top edge, but the whole plate shows.
        let high = [(3.0, 500.0), (1.0, 70.0), (1.0, 70.0), (1.0, 500.0)];
        assert_eq!(lift(&path(500.0, &high)), Some(LiftType::Deadlift));
    }

    /// Without a rest at the start it cannot be told from a squat first seen
    /// at the bottom, so the answer given before tracking has to stay.
    #[test]
    fn a_bar_first_pulled_up_without_a_rest_is_not_named_from_its_reps() {
        let pull = [(1.0, 550.0), (0.5, 550.0), (1.0, 700.0), (0.5, 700.0)];
        let set = [&[(0.5, 700.0)], &pull[..], &pull[..], &pull[..]].concat();
        assert_eq!(answer(&path(700.0, &set)), None);
        // The same set, first seen while the bar is being put down.
        assert_eq!(answer(&path(660.0, &set)), None);
        let squat = [&[(1.5, 200.0), (1.0, 200.0)], &reps(190.0, 2)[..]].concat();
        assert_eq!(answer(&path(390.0, &squat)), None);
    }

    #[test]
    fn a_rise_until_the_top_edge_hides_the_plate_says_nothing() {
        let from_the_bottom = [(1.5, 300.0), (1.5, 20.0), (1.0, 20.0)];
        assert_eq!(lift(&path(300.0, &from_the_bottom)), None);
        // The tracked point trembles on the way up.
        let tremble = [(1.5, 300.0), (0.7, 160.0), (0.2, 170.0), (0.8, 20.0)];
        assert_eq!(lift(&path(300.0, &tremble)), None);
        // Seen on a recorded squat: a little further down before the way up.
        let deeper = [(1.5, 300.0), (0.5, 340.0), (1.5, 20.0), (1.0, 20.0)];
        assert_eq!(lift(&path(300.0, &deeper)), None);
    }

    #[test]
    fn no_plate_size_or_no_rep_is_no_answer() {
        let squat = path(200.0, &reps(190.0, 3));
        for plate in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(lift_from_path(&squat, plate), None);
        }
        assert_eq!(lift(&path(200.0, &[(5.0, 200.0)])), None);
        assert_eq!(lift(&[]), None);
    }
}
