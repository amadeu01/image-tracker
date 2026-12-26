//! Tracker selection and the `AnyTracker` dispatch enum. The pure tuning ->
//! config mapping lives in `tracker_core::tuning` and is re-exported here so
//! `crate::tracking::*` paths stay stable.

use tracker_core::tuning::rep_segmentation_config;
use tracker_core::{
    Calibration, CircleTracker, ColorTracker, Frame, RepSegmentationConfig, StepOutcome,
    TemplateTracker, Track, Tracker,
};

pub use tracker_core::tuning::{
    color_tracker_config, default_circle_tracker_config, default_color_tracker_config,
    default_session_config, default_tracker_config, session_config, tracker_config, TrackerTuning,
    DEFAULT_ANCHOR_FLOOR, DEFAULT_COAST_LIMIT, DEFAULT_MIN_SCORE, DEFAULT_PATCH_RADIUS,
    DEFAULT_REACQUIRE_MIN_SCORE, DEFAULT_SEARCH_RADIUS, DEFAULT_UPDATE_THRESHOLD,
};

/// The rep rules for every count of one run (live, results, files and a
/// recount), so that they cannot disagree. The plate's diameter, when the
/// plate search found one, is in pixels and is converted to meters with a
/// Calibration, as the positions are.
pub fn rep_config(
    calibration: Option<&Calibration>,
    plate_px: Option<f64>,
) -> RepSegmentationConfig {
    let config = rep_segmentation_config(calibration.is_some());
    match plate_px {
        Some(px) => config.with_plate_size(calibration.map_or(px, |c| c.px_to_meters(px))),
        None => config,
    }
}

/// Which tracker `run_tracking_worker` should use once it has decoded the
/// seed frame (task 4.3): `Auto` runs `tracker_core::suggest_tracker` on the
/// seed patch and logs the chosen kind; `Template`/`Color` force a specific
/// tracker regardless of the seed's appearance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TrackerSelection {
    #[default]
    Auto,
    Template,
    Color,
    /// The plate-circle tracker (17.5, audit F6): geometric circle fit
    /// rather than appearance matching. Not reachable via `Auto` yet
    /// (`suggest_tracker`'s heuristic doesn't know how to recognize "a
    /// circular edge is present" — deferred, see PLAN 17.5) — must be
    /// selected explicitly with `--tracker circle`.
    Circle,
}

impl std::str::FromStr for TrackerSelection {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "auto" => Ok(TrackerSelection::Auto),
            "template" => Ok(TrackerSelection::Template),
            "color" => Ok(TrackerSelection::Color),
            "circle" => Ok(TrackerSelection::Circle),
            other => Err(format!(
                "bad --tracker (expected auto|template|color|circle): {other}"
            )),
        }
    }
}

/// Either tracker (4.2/4.3/17.5), so a `TrackingSession` can drive whichever
/// one was resolved for a run without the session itself needing to know
/// which.
#[derive(Debug, Clone, PartialEq)]
pub enum AnyTracker {
    Template(TemplateTracker),
    Color(ColorTracker),
    Circle(CircleTracker),
}

impl Tracker for AnyTracker {
    fn step(&mut self, frame: &Frame, track: &Track, dt: f64) -> StepOutcome {
        match self {
            AnyTracker::Template(t) => t.step(frame, track, dt),
            AnyTracker::Color(t) => t.step(frame, track, dt),
            AnyTracker::Circle(t) => t.step(frame, track, dt),
        }
    }

    fn has_seen(&self, frame: &Frame) -> bool {
        match self {
            AnyTracker::Template(t) => t.has_seen(frame),
            AnyTracker::Color(t) => t.has_seen(frame),
            AnyTracker::Circle(t) => t.has_seen(frame),
        }
    }
}

#[cfg(test)]
mod rep_config_tests {
    use super::*;
    use tracker_core::Point;

    #[test]
    fn the_plate_size_is_in_the_units_of_the_positions() {
        let cal = Calibration::new(Point::new(0.0, 0.0), Point::new(200.0, 0.0), 0.45).unwrap();
        assert_eq!(rep_config(None, Some(100.0)).plate_size(), Some(100.0));
        assert_eq!(
            rep_config(Some(&cal), Some(100.0)).plate_size(),
            Some(0.225)
        );
        assert_eq!(rep_config(Some(&cal), None).plate_size(), None);
    }
}

#[cfg(test)]
mod any_tracker_tests {
    use super::*;
    use tracker_core::{Point, TemplateTrackerConfig};

    /// The session asks `AnyTracker`, not the tracker in it, whether a picture
    /// is a repeated one.
    #[test]
    fn a_picture_the_tracker_has_seen_is_known() {
        let picture = |light: u8| Frame::new(20, 20, vec![light; 20 * 20 * 3]).unwrap();
        let config = TemplateTrackerConfig::builder().build();
        let tracker = TemplateTracker::new(&picture(9), Point::new(10.0, 10.0), config).unwrap();
        let tracker = AnyTracker::Template(tracker);
        assert!(tracker.has_seen(&picture(9)));
        assert!(!tracker.has_seen(&picture(8)));
    }
}
