//! Lift type classification from a bar track.
//!
//! All distances are measured in plate-diameter units taken from the track
//! itself (`TrackPoint::plate_diameter_px`), so no pixel scale is baked in.
//! Positions use the image convention (y grows downward), so a rising bar
//! has decreasing y.
//!
//! The plate finder reports no cut-off plates, so a plate that the top edge
//! cuts off is judged from the path the tracker follows: after tracking, ask
//! `lift_from_path` about that path.
//!
//! `Bench` is never returned from a bar track alone: a bench press bar path
//! is indistinguishable from a short squat path, so such tracks are
//! `Unknown` until bench clips exist to tune a rule on.

use crate::geometry::Point;

/// The lift being performed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiftType {
    Squat,
    Deadlift,
    Bench,
    Unknown,
}

/// One tracked bar position with the plate size observed at that frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrackPoint {
    pub frame_index: u64,
    /// When the frame shows, in seconds from the start of the clip.
    pub t_seconds: f64,
    pub position: Point,
    /// The size of a circle that was found: always more than 0.
    pub plate_diameter_px: f64,
}

/// What an `Unknown` lift can still be narrowed down to, so that the person
/// can be asked a short question instead of an open one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiftHint {
    /// The bar went down and came back, over a distance both lifts can have.
    SquatOrBench,
}

/// Result of `classify_lift`; `reason` is always non-empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiftClassification {
    pub lift: LiftType,
    /// Only ever set for `LiftType::Unknown`.
    pub hint: Option<LiftHint>,
    pub reason: String,
}

// The distances of the lift rules, in plate diameters. Initial values, to be
// tuned against labelled clips.

/// Smallest rise from the start for a deadlift.
pub(crate) const DEADLIFT_MIN_RISE_PLATES: f64 = 1.0;

/// How far a bar may move and still be at rest, and how far a deadlift may dip
/// below its start.
pub(crate) const STILL_PLATES: f64 = 0.25;

/// Smallest way down, and back up, for a squat; a shorter one could be a bench
/// press.
pub(crate) const SQUAT_MIN_DEPTH_PLATES: f64 = 1.0;

/// How close to its start height a squat must end.
const SQUAT_RETURN_TOLERANCE_PLATES: f64 = 0.35;

/// Smallest way down and back up, with the plate cut off by the top edge, that
/// is asked about.
const CUT_OFF_MIN_DEPTH_PLATES: f64 = 0.75;

fn unknown(reason: &str) -> LiftClassification {
    LiftClassification {
        lift: LiftType::Unknown,
        hint: None,
        reason: reason.to_string(),
    }
}

/// Median of the plate diameters along the track.
fn plate_diameter(track: &[TrackPoint]) -> Option<f64> {
    let mut diameters: Vec<f64> = track.iter().map(|p| p.plate_diameter_px).collect();
    diameters.sort_by(|a, b| a.total_cmp(b));
    diameters.get(diameters.len() / 2).copied()
}

/// The `Unknown` answer that asks which of the two it is.
pub(crate) fn squat_or_bench(depth: f64) -> LiftClassification {
    LiftClassification {
        hint: Some(LiftHint::SquatOrBench),
        ..unknown(&format!(
            "Squat or bench press: please choose (down and up {depth:.2} plate diameters)"
        ))
    }
}

/// Stillness that shows the bar was resting when first seen.
pub(crate) const REST_SECONDS: f64 = 1.0;

/// Whether the first movement of at least `plates` plate diameters goes up.
pub(crate) fn goes_up_first(track: &[TrackPoint], plate: f64, plates: f64) -> bool {
    track
        .iter()
        .map(|p| (track[0].position.y - p.position.y) / plate)
        .find(|rise| rise.abs() >= plates)
        .is_some_and(f64::is_sign_positive)
}

/// Whether the bar is still for the first `REST_SECONDS`.
pub(crate) fn rests_at_start(track: &[TrackPoint], plate: f64) -> bool {
    let Some(first) = track.first() else {
        return false;
    };
    track
        .iter()
        .take_while(|p| (p.position.y - first.position.y).abs() <= STILL_PLATES * plate)
        .any(|p| p.t_seconds - first.t_seconds >= REST_SECONDS)
}

/// What a path says whose plate the top edge cuts off, or `None`: a squat, or
/// for a distance a bench press can have too, the question. The path may go on
/// after the set (the phone being picked up).
///
/// A bar that rests when first seen and then goes up is pulled from the floor,
/// whatever follows: a lockout cut off, or the phone being lifted.
pub(crate) fn cut_off_squat(track: &[TrackPoint], plate: f64) -> Option<LiftClassification> {
    if rests_at_start(track, plate) && goes_up_first(track, plate, CUT_OFF_MIN_DEPTH_PLATES) {
        return None;
    }
    let depth = cut_off_depth(track, plate) / plate;
    if depth >= SQUAT_MIN_DEPTH_PLATES {
        return Some(LiftClassification {
            lift: LiftType::Squat,
            hint: None,
            reason: "goes down and comes back with the plate cut off by the top edge".to_string(),
        });
    }
    (depth >= CUT_OFF_MIN_DEPTH_PLATES).then(|| squat_or_bench(depth))
}

/// Classifies the lift from a bar track (see module docs).
pub fn classify_lift(track: &[TrackPoint]) -> LiftClassification {
    let Some(plate) = plate_diameter(track) else {
        return unknown("no bar was seen");
    };
    // Before the deadlift rule: a squat first seen at the bottom looks like
    // a deadlift.
    if let Some(squat) = cut_off_squat(track, plate) {
        return squat;
    }

    let start_y = track[0].position.y;
    let end_y = track[track.len() - 1].position.y;
    let (min_y, max_y) = track
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| {
            (lo.min(p.position.y), hi.max(p.position.y))
        });
    let rise = (start_y - min_y) / plate;
    let dip = (max_y - start_y) / plate;
    let comes_back = (end_y - start_y).abs() / plate <= SQUAT_RETURN_TOLERANCE_PLATES;

    if dip <= STILL_PLATES && rise >= DEADLIFT_MIN_RISE_PLATES && rests_at_start(track, plate) {
        return LiftClassification {
            lift: LiftType::Deadlift,
            hint: None,
            reason: format!("starts at its lowest point and rises {rise:.2} plate diameters"),
        };
    }
    if dip >= SQUAT_MIN_DEPTH_PLATES && comes_back {
        return LiftClassification {
            lift: LiftType::Squat,
            hint: None,
            reason: format!("descends {dip:.2} plate diameters and returns near its start height"),
        };
    }
    if dip > STILL_PLATES && comes_back {
        return squat_or_bench(dip);
    }
    unknown("track matches no known lift pattern")
}

/// The furthest the path goes down and back up, in pixels, with one of the two
/// high ends so near the top edge (y = 0) that a plate of this size would
/// reach above the picture.
fn cut_off_depth(track: &[TrackPoint], plate: f64) -> f64 {
    // Smallest y from each point to the end of the track.
    let mut highest_after = vec![f64::INFINITY; track.len()];
    let mut highest = f64::INFINITY;
    for (i, p) in track.iter().enumerate().rev() {
        highest = highest.min(p.position.y);
        highest_after[i] = highest;
    }
    let mut highest_before = f64::INFINITY;
    track
        .iter()
        .zip(highest_after)
        .filter_map(|(p, after)| {
            let y = p.position.y;
            highest_before = highest_before.min(y);
            (highest_before.min(after) < plate / 2.0).then(|| (y - highest_before).min(y - after))
        })
        .fold(0.0, f64::max)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(ys: &[f64]) -> Vec<TrackPoint> {
        ys.iter()
            .enumerate()
            .map(|(i, &y)| TrackPoint {
                frame_index: i as u64,
                t_seconds: i as f64 / 30.0,
                position: Point::new(100.0, y),
                plate_diameter_px: 100.0,
            })
            .collect()
    }

    #[test]
    fn deadlift_track_starting_low_and_rising_over_one_plate_diameter_is_deadlift() {
        let c = classify_lift(&moves(40, &[500.0, 450.0, 400.0, 350.0, 340.0]));
        assert_eq!(c.lift, LiftType::Deadlift);
        assert!(!c.reason.is_empty());
    }

    #[test]
    fn squat_track_dipping_and_returning_to_start_height_is_squat() {
        let c = classify_lift(&track(&[300.0, 350.0, 420.0, 350.0, 305.0]));
        assert_eq!(c.lift, LiftType::Squat);
    }

    #[test]
    fn static_track_is_unknown() {
        let c = classify_lift(&track(&[300.0, 300.0, 300.0]));
        assert_eq!(c.lift, LiftType::Unknown);
        assert!(!c.reason.is_empty());
    }

    #[test]
    fn empty_track_is_unknown() {
        let c = classify_lift(&[]);
        assert_eq!(c.lift, LiftType::Unknown);
        assert!(!c.reason.is_empty());
    }

    #[test]
    fn short_dip_and_return_below_bench_range_is_unknown_not_bench() {
        let c = classify_lift(&track(&[300.0, 320.0, 340.0, 320.0, 300.0]));
        assert_eq!(c.lift, LiftType::Unknown);
        assert!(c.reason.contains("bench"));
    }

    #[test]
    fn a_squat_first_seen_at_the_bottom_with_the_plate_cut_off_on_top_is_a_squat() {
        // Plate 100 px: at y = 20 it reaches 30 px above the picture.
        let c = classify_lift(&track(&[400.0, 200.0, 20.0, 220.0, 400.0, 210.0, 20.0]));
        assert_eq!(c.lift, LiftType::Squat, "{}", c.reason);
    }

    #[test]
    fn one_pull_that_reaches_the_top_edge_stays_a_deadlift() {
        let c = classify_lift(&moves(40, &[400.0, 200.0, 20.0, 20.0, 200.0, 400.0]));
        assert_eq!(c.lift, LiftType::Deadlift);
    }

    #[test]
    fn two_pulls_with_the_whole_plate_in_the_picture_stay_a_deadlift() {
        let c = classify_lift(&moves(40, &[500.0, 300.0, 60.0, 500.0, 60.0, 500.0]));
        assert_eq!(c.lift, LiftType::Deadlift);
    }

    #[test]
    fn a_down_and_up_path_under_one_plate_asks_squat_or_bench() {
        // A made-up bench press: 0.8 plate diameters down and up, twice.
        let bench = [300.0, 340.0, 380.0, 340.0, 300.0, 380.0, 302.0];
        for ys in [&bench[..], &[300.0, 395.0, 300.0]] {
            let c = classify_lift(&track(ys));
            assert_eq!(c.lift, LiftType::Unknown, "{}", c.reason);
            assert_eq!(c.hint, Some(LiftHint::SquatOrBench));
            assert!(c.reason.contains("bench"), "{}", c.reason);
        }
    }

    #[test]
    fn a_path_that_hardly_moves_or_does_not_come_back_has_no_hint() {
        for ys in [&[300.0, 305.0, 300.0][..], &[300.0, 380.0, 380.0]] {
            assert_eq!(classify_lift(&track(ys)).hint, None);
        }
    }

    /// `knots` joined by straight moves of 10 frames, after `rest` frames
    /// still at the first one.
    fn moves(rest: usize, knots: &[f64]) -> Vec<TrackPoint> {
        let mut ys = vec![knots[0]; rest + 1];
        for w in knots.windows(2) {
            ys.extend((1..=10).map(|k| w[0] + (w[1] - w[0]) * f64::from(k) / 10.0));
        }
        track(&ys)
    }

    #[test]
    fn a_deadlift_stays_one_when_the_phone_then_lifts_the_bar_to_the_top_edge() {
        let c = classify_lift(&moves(40, &[700.0, 400.0, 700.0, 20.0]));
        assert_eq!(c.lift, LiftType::Deadlift, "{}", c.reason);
    }

    #[test]
    fn two_pulls_cut_off_at_the_lockout_are_a_deadlift() {
        let path = moves(40, &[500.0, 20.0, 500.0, 20.0, 500.0]);
        assert_eq!(classify_lift(&path).lift, LiftType::Deadlift);
        assert_eq!(cut_off_squat(&path, 100.0), None);
    }

    #[test]
    fn a_short_down_and_up_path_near_the_top_edge_asks_squat_or_bench() {
        // A made-up bench press of 0.8 plates, plate cut off at the top.
        let c = classify_lift(&moves(40, &[20.0, 100.0, 20.0, 100.0, 20.0]));
        assert_eq!(c.lift, LiftType::Unknown, "{}", c.reason);
        assert_eq!(c.hint, Some(LiftHint::SquatOrBench));
    }

    #[test]
    fn a_squat_of_over_one_plate_is_named() {
        // Measured on a real squat: 1.13 to 1.17 plates a rep.
        let c = classify_lift(&moves(40, &[300.0, 413.0, 300.0, 417.0, 302.0]));
        assert_eq!(c.lift, LiftType::Squat, "{}", c.reason);
    }

    #[test]
    fn a_squat_first_seen_at_the_bottom_is_not_a_deadlift() {
        let c = classify_lift(&moves(0, &[600.0, 400.0, 600.0, 400.0]));
        assert_ne!(c.lift, LiftType::Deadlift, "{}", c.reason);
    }

    /// The path through `knots` of (seconds since the knot before, y), seen
    /// at `fps` frames per second, keeping every `every`th frame.
    fn filmed(fps: f64, every: usize, start_y: f64, knots: &[(f64, f64)]) -> Vec<TrackPoint> {
        let at = |t: f64| {
            let (mut from, mut y) = (0.0, start_y);
            for &(seconds, to) in knots {
                if t <= from + seconds {
                    return y + (to - y) * (t - from) / seconds;
                }
                (from, y) = (from + seconds, to);
            }
            y
        };
        let seconds: f64 = knots.iter().map(|k| k.0).sum();
        (0..=(seconds * fps) as usize)
            .step_by(every)
            .map(|i| TrackPoint {
                frame_index: i as u64,
                t_seconds: i as f64 / fps,
                position: Point::new(100.0, at(i as f64 / fps)),
                plate_diameter_px: 100.0,
            })
            .collect()
    }

    #[test]
    fn the_answer_does_not_depend_on_the_frame_rate_or_on_thinning() {
        // (what happens, start y, knots, the lift). A pause of 0.7 s is not a
        // rest; one of 1.3 s is.
        let pull = [(1.0, 200.0), (1.0, 500.0)];
        let after = |rest: f64| [&[(rest, 500.0)], &pull[..]].concat();
        let cut_off = [(1.0, 20.0), (1.0, 400.0), (1.0, 20.0)];
        let cases = [
            (
                "a pull after a 1.3 s rest",
                500.0,
                after(1.3),
                LiftType::Deadlift,
            ),
            ("a pull after 0.7 s", 500.0, after(0.7), LiftType::Unknown),
            ("a cut-off squat", 400.0, cut_off.to_vec(), LiftType::Squat),
        ];
        for (what, start_y, knots, lift) in &cases {
            for fps in [24.0, 30.0, 60.0] {
                for every in [1, 4, 8] {
                    let c = classify_lift(&filmed(fps, every, *start_y, knots));
                    assert_eq!(
                        c.lift, *lift,
                        "{what} at {fps} fps, every {every}: {}",
                        c.reason
                    );
                }
            }
        }
    }

    #[test]
    fn two_deadlifts_cut_off_at_the_lockout_stay_one_when_the_tracked_point_trembles() {
        let mut path = moves(40, &[500.0, 505.0, 20.0, 500.0, 20.0, 500.0]);
        for p in path.iter_mut().step_by(2) {
            p.position.y += 3.0;
        }
        assert_eq!(classify_lift(&path).lift, LiftType::Deadlift);
    }

    #[test]
    fn a_bar_raised_from_a_rest_by_less_than_a_plate_is_not_named() {
        // The last one is cut off by the top edge, and is no squat or bench
        // press either.
        for (start, height) in [(500.0, 60.0), (500.0, 90.0), (120.0, 85.0)] {
            let path = moves(40, &[start, start - height, start, start - height, start]);
            let c = classify_lift(&path);
            assert_eq!((c.lift, c.hint), (LiftType::Unknown, None), "{}", c.reason);
        }
    }

    /// Only a plate cut off by the top edge says that such a path is a squat.
    #[test]
    fn pulls_first_seen_without_a_rest_are_no_squat_while_the_whole_plate_shows() {
        let path = moves(0, &[500.0, 100.0, 500.0, 100.0, 500.0]);
        assert_eq!(classify_lift(&path).lift, LiftType::Unknown);
    }

    #[test]
    fn one_way_up_to_the_top_edge_or_down_from_it_is_no_squat() {
        for way in [[400.0, 20.0], [20.0, 400.0]] {
            let c = classify_lift(&moves(0, &way));
            assert_eq!(c.lift, LiftType::Unknown, "{way:?}: {}", c.reason);
        }
    }

    /// The path starts at the seed, which can be anywhere in the clip.
    #[test]
    fn the_rest_is_measured_from_the_first_sight_of_the_bar() {
        for (rest, lift) in [(20, LiftType::Unknown), (40, LiftType::Deadlift)] {
            let mut path = moves(rest, &[500.0, 200.0, 500.0]);
            for p in &mut path {
                p.t_seconds += 38.0;
            }
            assert_eq!(classify_lift(&path).lift, lift, "after {rest} frames");
        }
    }

    #[test]
    fn a_few_circles_of_a_wrong_size_do_not_name_the_lift() {
        // 0.8 plates down and up; measured by the small circles it is 1.6.
        let mut path = moves(40, &[300.0, 380.0, 300.0]);
        for p in path.iter_mut().step_by(5) {
            p.plate_diameter_px = 50.0;
        }
        let c = classify_lift(&path);
        assert_eq!(c.hint, Some(LiftHint::SquatOrBench), "{}", c.reason);
    }
}
