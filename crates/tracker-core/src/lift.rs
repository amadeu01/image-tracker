//! Lift type classification from a bar track.
//!
//! All distances are measured in plate-diameter units taken from the track
//! itself (`TrackPoint::plate_diameter_px`), so no pixel scale is baked in.
//! Positions use the image convention (y grows downward), so a rising bar
//! has decreasing y.
//!
//! The plate finder reports no cut-off plates, so a plate that the top edge
//! cuts off is judged from the path the tracker follows: after tracking, ask
//! `cut_off_squat` about that path.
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
    pub position: Point,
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

/// Thresholds for `classify_lift`, all in plate-diameter units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LiftClassifierConfig {
    deadlift_min_rise_plates: f64,
    deadlift_start_low_tolerance_plates: f64,
    squat_min_depth_plates: f64,
    squat_return_tolerance_plates: f64,
    cut_off_min_depth_plates: f64,
}

impl LiftClassifierConfig {
    pub fn builder() -> LiftClassifierConfigBuilder {
        LiftClassifierConfigBuilder::default()
    }

    /// Initial values, to be tuned against labelled clips.
    pub fn default_config() -> Self {
        Self {
            deadlift_min_rise_plates: 1.0,
            deadlift_start_low_tolerance_plates: 0.25,
            squat_min_depth_plates: 1.2,
            squat_return_tolerance_plates: 0.35,
            cut_off_min_depth_plates: 0.75,
        }
    }

    /// Minimum rise from the start for a deadlift.
    pub fn deadlift_min_rise_plates(&self) -> f64 {
        self.deadlift_min_rise_plates
    }
    /// How far below the start the track may dip and still count as
    /// "starting at its lowest point".
    pub fn deadlift_start_low_tolerance_plates(&self) -> f64 {
        self.deadlift_start_low_tolerance_plates
    }
    /// Minimum descent below the start for a squat; a shorter one could be a
    /// bench press.
    pub fn squat_min_depth_plates(&self) -> f64 {
        self.squat_min_depth_plates
    }
    /// How close to the start height the track must end for a squat.
    pub fn squat_return_tolerance_plates(&self) -> f64 {
        self.squat_return_tolerance_plates
    }
    /// Minimum way down and back up for a squat whose plate is cut off by
    /// the top edge.
    pub fn cut_off_min_depth_plates(&self) -> f64 {
        self.cut_off_min_depth_plates
    }
}

impl Default for LiftClassifierConfig {
    fn default() -> Self {
        Self::default_config()
    }
}

/// Builder for `LiftClassifierConfig`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct LiftClassifierConfigBuilder {
    inner: LiftClassifierConfig,
}

impl LiftClassifierConfigBuilder {
    pub fn deadlift_min_rise_plates(mut self, v: f64) -> Self {
        self.inner.deadlift_min_rise_plates = v;
        self
    }
    pub fn deadlift_start_low_tolerance_plates(mut self, v: f64) -> Self {
        self.inner.deadlift_start_low_tolerance_plates = v;
        self
    }
    pub fn squat_min_depth_plates(mut self, v: f64) -> Self {
        self.inner.squat_min_depth_plates = v;
        self
    }
    pub fn squat_return_tolerance_plates(mut self, v: f64) -> Self {
        self.inner.squat_return_tolerance_plates = v;
        self
    }
    pub fn cut_off_min_depth_plates(mut self, v: f64) -> Self {
        self.inner.cut_off_min_depth_plates = v;
        self
    }
    pub fn build(self) -> LiftClassifierConfig {
        self.inner
    }
}

fn unknown(reason: &str) -> LiftClassification {
    LiftClassification {
        lift: LiftType::Unknown,
        hint: None,
        reason: reason.to_string(),
    }
}

/// Median of the valid plate diameters along the track.
fn plate_diameter(track: &[TrackPoint]) -> Option<f64> {
    let mut diameters: Vec<f64> = track
        .iter()
        .map(|p| p.plate_diameter_px)
        .filter(|d| d.is_finite() && *d > 0.0)
        .collect();
    diameters.sort_by(|a, b| a.total_cmp(b));
    diameters.get(diameters.len() / 2).copied()
}

/// The squat whose plate the top edge cuts off, or `None`. This is the one
/// rule that also holds on a tracked bar path, which may go on after the set
/// (the phone being picked up), so it is offered on its own.
pub fn cut_off_squat(
    track: &[TrackPoint],
    config: &LiftClassifierConfig,
) -> Option<LiftClassification> {
    let plate = plate_diameter(track)?;
    cut_off_down_and_back(track, plate, config.cut_off_min_depth_plates * plate).then(|| {
        LiftClassification {
            lift: LiftType::Squat,
            hint: None,
            reason: "goes down and comes back with the plate cut off by the top edge".to_string(),
        }
    })
}

/// Classifies the lift from a bar track (see module docs).
pub fn classify_lift(track: &[TrackPoint], config: &LiftClassifierConfig) -> LiftClassification {
    if track.len() < 2 {
        return unknown("track too short to classify");
    }
    let Some(plate) = plate_diameter(track) else {
        return unknown("no valid plate diameter in track");
    };

    // Before the deadlift rule: a squat first seen at the bottom looks like
    // a deadlift.
    if let Some(squat) = cut_off_squat(track, config) {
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
    let end_offset = (end_y - start_y).abs() / plate;

    if dip <= config.deadlift_start_low_tolerance_plates && rise >= config.deadlift_min_rise_plates
    {
        return LiftClassification {
            lift: LiftType::Deadlift,
            hint: None,
            reason: format!("starts at its lowest point and rises {rise:.2} plate diameters"),
        };
    }
    if dip >= config.squat_min_depth_plates && end_offset <= config.squat_return_tolerance_plates {
        return LiftClassification {
            lift: LiftType::Squat,
            hint: None,
            reason: format!("descends {dip:.2} plate diameters and returns near its start height"),
        };
    }
    if dip > config.deadlift_start_low_tolerance_plates
        && end_offset <= config.squat_return_tolerance_plates
    {
        return LiftClassification {
            hint: Some(LiftHint::SquatOrBench),
            ..unknown(&format!(
                "Squat or bench press: please choose (down and up {dip:.2} plate diameters)"
            ))
        };
    }
    unknown("track matches no known lift pattern")
}

/// Whether the path goes at least `depth` down and back up with one of the
/// two high ends so near the top edge (y = 0) that a plate of this size would
/// reach above the picture.
fn cut_off_down_and_back(track: &[TrackPoint], plate: f64, depth: f64) -> bool {
    // Smallest y from each point to the end of the track.
    let mut highest_after = vec![f64::INFINITY; track.len()];
    let mut highest = f64::INFINITY;
    for (i, p) in track.iter().enumerate().rev() {
        highest = highest.min(p.position.y);
        highest_after[i] = highest;
    }
    let mut highest_before = f64::INFINITY;
    track.iter().zip(highest_after).any(|(p, after)| {
        let y = p.position.y;
        highest_before = highest_before.min(y);
        y - highest_before >= depth && y - after >= depth && highest_before.min(after) < plate / 2.0
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(ys: &[f64]) -> Vec<TrackPoint> {
        ys.iter()
            .enumerate()
            .map(|(i, &y)| TrackPoint {
                frame_index: i as u64,
                position: Point::new(100.0, y),
                plate_diameter_px: 100.0,
            })
            .collect()
    }

    fn cfg() -> LiftClassifierConfig {
        LiftClassifierConfig::default_config()
    }

    #[test]
    fn deadlift_track_starting_low_and_rising_over_one_plate_diameter_is_deadlift() {
        let c = classify_lift(&track(&[500.0, 450.0, 400.0, 350.0, 340.0]), &cfg());
        assert_eq!(c.lift, LiftType::Deadlift);
        assert!(!c.reason.is_empty());
    }

    #[test]
    fn squat_track_dipping_and_returning_to_start_height_is_squat() {
        let c = classify_lift(&track(&[300.0, 350.0, 420.0, 350.0, 305.0]), &cfg());
        assert_eq!(c.lift, LiftType::Squat);
    }

    #[test]
    fn static_track_is_unknown() {
        let c = classify_lift(&track(&[300.0, 300.0, 300.0]), &cfg());
        assert_eq!(c.lift, LiftType::Unknown);
        assert!(!c.reason.is_empty());
    }

    #[test]
    fn empty_track_is_unknown() {
        let c = classify_lift(&[], &cfg());
        assert_eq!(c.lift, LiftType::Unknown);
        assert!(!c.reason.is_empty());
    }

    #[test]
    fn short_dip_and_return_below_bench_range_is_unknown_not_bench() {
        let c = classify_lift(&track(&[300.0, 320.0, 340.0, 320.0, 300.0]), &cfg());
        assert_eq!(c.lift, LiftType::Unknown);
        assert!(c.reason.contains("bench"));
    }

    #[test]
    fn config_builder_overrides_defaults() {
        let c = LiftClassifierConfig::builder()
            .squat_min_depth_plates(0.1)
            .build();
        let r = classify_lift(&track(&[300.0, 320.0, 340.0, 320.0, 300.0]), &c);
        assert_eq!(r.lift, LiftType::Squat);
    }

    #[test]
    fn a_squat_first_seen_at_the_bottom_with_the_plate_cut_off_on_top_is_a_squat() {
        // Plate 100 px: at y = 20 it reaches 30 px above the picture.
        let c = classify_lift(
            &track(&[400.0, 200.0, 20.0, 220.0, 400.0, 210.0, 20.0]),
            &cfg(),
        );
        assert_eq!(c.lift, LiftType::Squat, "{}", c.reason);
    }

    #[test]
    fn one_pull_that_reaches_the_top_edge_stays_a_deadlift() {
        let c = classify_lift(&track(&[400.0, 200.0, 20.0, 20.0, 200.0, 400.0]), &cfg());
        assert_eq!(c.lift, LiftType::Deadlift);
    }

    #[test]
    fn two_pulls_with_the_whole_plate_in_the_picture_stay_a_deadlift() {
        let c = classify_lift(&track(&[500.0, 300.0, 60.0, 500.0, 60.0, 500.0]), &cfg());
        assert_eq!(c.lift, LiftType::Deadlift);
    }

    #[test]
    fn a_down_and_up_path_under_1_2_plates_asks_squat_or_bench() {
        // A made-up bench press: 0.8 plate diameters down and up, twice.
        let bench = [300.0, 340.0, 380.0, 340.0, 300.0, 380.0, 302.0];
        for ys in [&bench[..], &[300.0, 418.0, 300.0]] {
            let c = classify_lift(&track(ys), &cfg());
            assert_eq!(c.lift, LiftType::Unknown, "{}", c.reason);
            assert_eq!(c.hint, Some(LiftHint::SquatOrBench));
            assert!(c.reason.contains("bench"), "{}", c.reason);
        }
    }

    #[test]
    fn a_path_that_hardly_moves_or_does_not_come_back_has_no_hint() {
        for ys in [&[300.0, 305.0, 300.0][..], &[300.0, 380.0, 380.0]] {
            assert_eq!(classify_lift(&track(ys), &cfg()).hint, None);
        }
    }
}
