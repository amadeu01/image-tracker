//! Mode/Seed/Calibration/frame-position concern (task 20.1 split out of the
//! former flat `state.rs`): what clicking the frame view currently does
//! (`Mode`), how far the work has come (`WorkflowStep`),
//! a placed Seed, and the `AppState` methods that mutate any of those —
//! `toggle_placing_seed`/`toggle_calibrating`/`place_seed`/
//! `place_calibration_point`/`set_calibration_length`/`set_frame`/
//! `next_frame`/`prev_frame`. `Phase` (the live-run progress ladder) stays in
//! `mod.rs` since it's derived from `jobs.rs`'s tracking state, not owned by
//! this concern.

use tracker_core::LiftType;

use super::{AppState, EventLevel, Job};
use crate::frame_cache::clamp_frame_index;

/// What clicking on the frame view currently does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mode {
    /// Just look around: scrub the slider, no click handling yet.
    ViewOnly,
    /// Clicking the frame places the Seed (task 2.4), which ends the mode.
    PlacingSeed,
    /// The same for the bar the app found, on an earlier picture: what the app
    /// knows of it, its lift and its plate, goes with it.
    PlacingSeedEarlier,
    /// Clicking the frame places calibration points (task 2.5). Holds the
    /// first click (if any) and the known real-world length in meters used
    /// to derive px/m once both points are placed, which ends the mode.
    Calibrating {
        first_point: Option<tracker_core::Point>,
        known_length_meters: f64,
    },
}

impl Mode {
    /// Whether a click on the picture is meant to set the bar.
    pub fn places_the_bar(self) -> bool {
        matches!(self, Self::PlacingSeed | Self::PlacingSeedEarlier)
    }
}

/// Default known length for the calibration reference object: a standard
/// 450mm bumper plate diameter.
pub const DEFAULT_CALIBRATION_LENGTH_METERS: f64 = 0.450;

/// Two clicks nearer to each other than this many pixels are a slip of the
/// hand: no plate that can be tracked is so small.
const MIN_SCALE_PX: f64 = 10.0;

/// A user-placed Seed: image-pixel position plus the frame it was placed on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Seed {
    pub position: tracker_core::Point,
    pub frame_index: u64,
}

/// How far the work has come, derived purely from `AppState` (task 7.2). The
/// step strip has its own, finer states (`guidance/steps.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkflowStep {
    PlaceSeed,
    Calibrate,
    Track,
    Review,
}

impl AppState {
    /// Path of the video this session is for.
    pub fn video_path(&self) -> &std::path::Path {
        &self.video_path
    }

    pub fn metadata(&self) -> &crate::ffprobe::VideoMetadata {
        &self.metadata
    }

    /// The frame currently shown / scrubbed to.
    pub fn current_frame(&self) -> u64 {
        self.current_frame
    }

    /// The Seed, once placed.
    pub fn seed(&self) -> Option<Seed> {
        self.seed
    }

    pub fn calibration(&self) -> Option<&tracker_core::Calibration> {
        self.calibration.as_ref()
    }

    /// The current click mode.
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// Arms `mode` as the click handler (no other state change).
    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
    }

    /// The two points of the most recently completed calibration pair.
    pub fn last_calibration_segment(&self) -> Option<(tracker_core::Point, tracker_core::Point)> {
        self.last_calibration_segment
    }

    /// The probe's frame count is an estimate, and a decoder can yield a
    /// frame past it: the known length grows to include that frame.
    pub(in crate::app) fn note_frame_exists(&mut self, index: u64) {
        if self.metadata.frame_count.is_some_and(|n| n <= index) {
            self.metadata.frame_count = Some(index + 1);
        }
    }

    #[cfg(test)]
    pub(crate) fn metadata_mut(&mut self) -> &mut crate::ffprobe::VideoMetadata {
        &mut self.metadata
    }

    /// Whether a manual seed click may take effect right now. A running or
    /// user-paused tracking run owns its seed (overwriting it would also be
    /// meaningless); but a run the tracker itself paused with `NeedsReseed`
    /// is waiting for exactly this click. Every other job allows it (idle,
    /// bar search, export, and the strategy test, whose result then no longer
    /// describes the Seed and is dropped: see `benchmark_is_stale`).
    pub fn can_place_seed(&self) -> bool {
        match self.job {
            Job::Tracking { .. } => {
                self.tracking_run.session_state == Some(tracker_core::SessionState::NeedsReseed)
            }
            Job::Idle
            | Job::FindingBar { .. }
            | Job::Exporting { .. }
            | Job::Benchmarking { .. } => true,
        }
    }

    /// Whether a click on the picture sets the bar: in the mode for it, and
    /// whenever the card asks for one.
    pub fn click_places_the_bar(&self) -> bool {
        let asked = self.is_awaiting_reseed() || (self.seed.is_none() && self.proposal.is_none());
        let armed = match self.mode {
            Mode::PlacingSeed | Mode::PlacingSeedEarlier => true,
            Mode::ViewOnly => asked,
            Mode::Calibrating { .. } => false,
        };
        armed && self.can_place_seed()
    }

    /// Asks for the bar on the picture where the run on screen started.
    /// Results stay until the next run starts.
    pub fn start_again(&mut self) {
        if !self.can_place_seed() {
            return;
        }
        if let Some(from) = self.run_start.as_ref().map(|s| s.seed.frame_index) {
            self.scrub_frame(from as i64);
        }
        self.mode = Mode::PlacingSeed;
    }

    /// Asks for the bar once more; it stays where it is until the click.
    pub fn move_bar(&mut self) {
        if !self.mode.places_the_bar() {
            self.toggle_placing_seed();
        }
    }

    /// Asks for the bar on the first picture. It is still the bar the app
    /// found, so its lift and its plate stay.
    pub fn start_earlier(&mut self) {
        if !self.can_place_seed() {
            return;
        }
        if let Some(p) = self.proposal.take() {
            self.confirmed_lift = p.lift.lift;
            self.app_answer = Some(super::lift::AppAnswer::of(&p));
        }
        self.scrub_frame(0);
        self.mode = Mode::PlacingSeedEarlier;
    }

    /// Toggle between `ViewOnly` and `PlacingSeed`. Never arms
    /// `PlacingSeed` while a seed click would be refused.
    pub fn toggle_placing_seed(&mut self) {
        self.acted_since_search = true;
        self.mode = match self.mode {
            Mode::PlacingSeed | Mode::PlacingSeedEarlier => Mode::ViewOnly,
            _ if self.can_place_seed() => Mode::PlacingSeed,
            other => other,
        };
        tracing::info!(mode = ?self.mode, "mode changed");
    }

    /// Toggle between `ViewOnly` and `Calibrating`. Entering `Calibrating`
    /// starts a fresh pair (no first point yet) of the length measured last,
    /// at first `DEFAULT_CALIBRATION_LENGTH_METERS` (450mm plate).
    pub fn toggle_calibrating(&mut self) {
        self.acted_since_search = true;
        self.scale_error = None;
        self.mode = match self.mode {
            Mode::Calibrating { .. } => Mode::ViewOnly,
            _ => Mode::Calibrating {
                first_point: None,
                known_length_meters: self
                    .scale()
                    .map_or(DEFAULT_CALIBRATION_LENGTH_METERS, |(meters, _)| meters),
            },
        };
        tracing::info!(mode = ?self.mode, "mode changed");
    }

    /// Forgets the first click on the plate, to click it again.
    pub fn undo_first_click(&mut self) {
        if let Mode::Calibrating { first_point, .. } = &mut self.mode {
            *first_point = None;
        }
    }

    /// Goes on without clicking the plate: speeds stay in pixels, or in the
    /// scale there is.
    pub fn skip_scale(&mut self) {
        self.scale_skipped = self.calibration.is_none();
        if matches!(self.mode, Mode::Calibrating { .. }) {
            self.mode = Mode::ViewOnly;
        }
    }

    pub fn scale_skipped(&self) -> bool {
        self.scale_skipped
    }

    /// Why the last two clicks gave no Calibration.
    pub fn scale_error(&self) -> Option<&str> {
        self.scale_error.as_deref()
    }

    /// The Calibration as it was clicked: a length in meters and the pixels
    /// it covers.
    pub fn scale(&self) -> Option<(f64, f64)> {
        let (a, b) = self.last_calibration_segment?;
        let px = (a.x - b.x).hypot(a.y - b.y);
        Some((self.calibration?.px_to_meters(px), px))
    }

    /// Update the known real-world length (in meters). While two points are
    /// being clicked it is theirs, and an earlier Calibration stays as it is;
    /// afterwards the finished pair is rescaled to it.
    pub fn set_calibration_length(&mut self, meters: f64) {
        if let Mode::Calibrating {
            known_length_meters,
            ..
        } = &mut self.mode
        {
            *known_length_meters = meters;
            return;
        }
        let Some((a, b)) = self.last_calibration_segment else {
            return;
        };
        // No event: this runs on every step of the length field.
        if let Ok(cal) = tracker_core::Calibration::new(a, b, meters) {
            self.set_calibration(cal);
        }
    }

    fn set_calibration(&mut self, calibration: tracker_core::Calibration) {
        self.calibration = Some(calibration);
        self.rebuild_results();
    }

    /// Record a Seed at the given image-pixel position on the current frame.
    /// Only takes effect in the modes for it. Returns whether a seed was
    /// stored, so callers can skip follow-up work (tracker suggestion) for a
    /// refused click rather than act on the stale previous seed.
    pub fn place_seed(&mut self, position: tracker_core::Point) -> bool {
        let mode = self.mode;
        if !mode.places_the_bar() {
            return false;
        }
        // One click is all that was asked for: the next one, of a double click
        // too, must not move the bar.
        self.mode = Mode::ViewOnly;
        // Overwriting the seed while a tracking run is using it is
        // nonsensical and would also reset the confirmed lift the run's
        // results depend on, so refuse.
        if !self.can_place_seed() {
            self.push_event(
                EventLevel::Warn,
                "cannot place a new seed while a run is in progress".to_string(),
            );
            return false;
        }
        // A reseed after the tracker lost the bar (`NeedsReseed`) only
        // replaces the seed: it never changes which lift this is, so the
        // confirmed lift (and any proposal) must survive.
        if matches!(self.job, Job::Tracking { .. }) {
            return self.reseed(position);
        }
        // A manual seed always wins: stop any automatic search and forget any
        // proposal. A click is a correction of the proposal (so its lift
        // survives: it was inferred from the whole track, not the click
        // pixel) only when it lands within one plate diameter of it on the
        // proposal's frame; any other click carries no lift type.
        let kept_answer = if mode == Mode::PlacingSeedEarlier {
            self.app_answer.take()
        } else {
            self.answer_kept_by_correction(position)
        };
        let kept_lift = kept_answer.as_ref().map_or(LiftType::Unknown, |a| a.lift);
        self.clear_seed_proposal_state();
        self.confirmed_lift = kept_lift;
        self.app_answer = kept_answer;
        self.set_seed_at_current_frame(position);
        if kept_lift != LiftType::Unknown {
            self.push_event(
                EventLevel::Info,
                format!(
                    "seed corrected; keeping proposed lift: {}",
                    crate::lift_choice::lift_label(kept_lift)
                ),
            );
        }
        true
    }

    /// The click that a lost run waits for. The run goes on after the picture
    /// it stopped at, so a click on another picture only shows that one. The
    /// tracker cannot learn from one that is too close to the edge.
    fn reseed(&mut self, position: tracker_core::Point) -> bool {
        let lost_at = self.tracking_run.last_frame_index;
        if let Some(lost_at) = lost_at.filter(|&f| f != self.current_frame) {
            self.set_frame(lost_at as i64);
            return false;
        }
        if self.is_too_close_to_the_edge(position) {
            self.tracking_run.click_too_close_to_the_edge = true;
            return false;
        }
        self.set_seed_at_current_frame(position);
        self.resume_tracking();
        true
    }

    /// Whether the patch around `position` that the running tracker would learn
    /// from sticks out of the picture. The Circle Tracker needs none.
    fn is_too_close_to_the_edge(&self, position: tracker_core::Point) -> bool {
        use crate::tracking::TrackerSelection as T;
        let running = self.tracking_run.tracker;
        let radius = match running.unwrap_or(self.settings.tracker_selection) {
            T::Auto | T::Template => super::effective_patch_radius(&self.settings),
            T::Color => tracker_core::ColorTracker::seed_patch_radius(),
            T::Circle => return false,
        };
        let radius = f64::from(radius);
        let inside =
            |at: f64, size: u32| (radius..=f64::from(size) - 1.0 - radius).contains(&at.round());
        !(inside(position.x, self.metadata.display_width())
            && inside(position.y, self.metadata.display_height()))
    }

    fn set_seed_at_current_frame(&mut self, position: tracker_core::Point) {
        self.seed = Some(Seed {
            position,
            frame_index: self.current_frame,
        });
        tracing::info!(
            frame = self.current_frame,
            x = position.x,
            y = position.y,
            "seed placed"
        );
        self.push_event(
            EventLevel::Info,
            format!(
                "seed placed at ({:.1}, {:.1}) @ frame {}",
                position.x, position.y, self.current_frame
            ),
        );
    }

    /// Puts back the Seed (and suggested tracker) the run started from, so
    /// Re-track and Discard do not begin at a reseed frame. A no-op when no
    /// run is waiting to be undone, so a Seed placed later is left alone.
    pub(super) fn restore_run_seed(&mut self) {
        if let Some((seed, suggestion)) = self.run_seed.take() {
            self.seed = Some(seed);
            self.suggested_tracker = suggestion;
        }
    }

    /// Record a calibration click at the given image-pixel position. Only
    /// takes effect in `Mode::Calibrating`.
    ///
    /// The first click of a pair is just remembered. The second click
    /// attempts to build a `Calibration` from the two points and the
    /// currently configured known length. That ends the mode; a pair that
    /// gives none is clicked again, and an earlier Calibration stays.
    pub fn place_calibration_point(&mut self, position: tracker_core::Point) {
        let Mode::Calibrating {
            first_point,
            known_length_meters,
        } = self.mode
        else {
            return;
        };

        self.scale_error = None;
        match first_point {
            None => {
                self.mode = Mode::Calibrating {
                    first_point: Some(position),
                    known_length_meters,
                };
            }
            Some(first) => match scale_between(first, position, known_length_meters) {
                Ok(cal) => {
                    tracing::info!(px_per_meter = cal.px_per_meter(), "calibration set");
                    self.push_event(
                        EventLevel::Info,
                        format!("calibration set: {:.1} px/m", cal.px_per_meter()),
                    );
                    self.last_calibration_segment = Some((first, position));
                    self.mode = Mode::ViewOnly;
                    self.set_calibration(cal);
                }
                Err(e) => {
                    tracing::warn!(error = %e, "calibration failed");
                    self.push_event(EventLevel::Error, format!("calibration failed: {e}"));
                    self.scale_error = Some(e);
                    self.mode = Mode::Calibrating {
                        first_point: None,
                        known_length_meters,
                    };
                }
            },
        }
    }

    fn frame_count(&self) -> u64 {
        self.metadata.frame_count.unwrap_or(1)
    }

    /// Set the current frame, clamped to the valid range for this video.
    pub fn set_frame(&mut self, requested: i64) {
        self.current_frame = clamp_frame_index(requested, self.frame_count());
    }

    /// Manual user seek (scrub slider, arrow keys, thumbnail click): clamps to
    /// valid range and disarms any active rep-clip loop so the playhead doesn't
    /// immediately snap back on the next frame.
    pub fn scrub_frame(&mut self, requested: i64) {
        self.acted_since_search = true;
        self.rep_clip = None;
        self.set_frame(requested);
    }

    pub fn next_frame(&mut self) {
        self.scrub_frame(self.current_frame as i64 + 1);
    }

    pub fn prev_frame(&mut self) {
        self.scrub_frame(self.current_frame as i64 - 1);
    }
}

/// The Calibration of two clicks `meters` apart, or why there is none.
fn scale_between(
    a: tracker_core::Point,
    b: tracker_core::Point,
    meters: f64,
) -> Result<tracker_core::Calibration, String> {
    let px = (a.x - b.x).hypot(a.y - b.y);
    if px < MIN_SCALE_PX {
        return Err(format!("the two clicks are {px:.1} px apart"));
    }
    tracker_core::Calibration::new(a, b, meters).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::super::test_support::meta;
    use super::*;
    use crate::app::state::EventLevel;

    #[test]
    fn starts_at_frame_zero() {
        let state = AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta(Some(10)),
        );
        assert_eq!(state.current_frame, 0);
    }

    #[test]
    fn next_frame_advances_by_one() {
        let mut state = AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta(Some(10)),
        );
        state.next_frame();
        assert_eq!(state.current_frame, 1);
    }

    #[test]
    fn prev_frame_at_zero_stays_at_zero() {
        let mut state = AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta(Some(10)),
        );
        state.prev_frame();
        assert_eq!(state.current_frame, 0);
    }

    #[test]
    fn next_frame_at_last_index_stays_put() {
        let mut state = AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta(Some(10)),
        );
        state.set_frame(9);
        state.next_frame();
        assert_eq!(state.current_frame, 9);
    }

    #[test]
    fn set_frame_clamps_out_of_range_requests() {
        let mut state = AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta(Some(10)),
        );
        state.set_frame(1000);
        assert_eq!(state.current_frame, 9);
        state.set_frame(-5);
        assert_eq!(state.current_frame, 0);
    }

    #[test]
    fn missing_frame_count_treated_as_single_frame_video() {
        let mut state = AppState::new(PathBuf::from("/nonexistent-tracker-test/x.mp4"), meta(None));
        state.next_frame();
        assert_eq!(state.current_frame, 0);
    }

    #[test]
    fn toggle_placing_seed_switches_modes() {
        let mut state = AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta(Some(10)),
        );
        assert_eq!(state.mode, Mode::ViewOnly);
        state.toggle_placing_seed();
        assert_eq!(state.mode, Mode::PlacingSeed);
        state.toggle_placing_seed();
        assert_eq!(state.mode, Mode::ViewOnly);
    }

    #[test]
    fn place_seed_is_ignored_outside_placing_mode() {
        let mut state = AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta(Some(10)),
        );
        state.place_seed(tracker_core::Point::new(1.0, 2.0));
        assert!(state.seed.is_none());
    }

    #[test]
    fn place_seed_reports_whether_a_seed_was_stored() {
        let mut state = AppState::new(PathBuf::from("x.mp4"), meta(Some(10)));
        let p = tracker_core::Point::new(1.0, 2.0);
        assert!(!state.place_seed(p), "refused outside placing mode");
        assert!(state.seed.is_none());
        state.toggle_placing_seed();
        assert!(state.place_seed(p), "accepted in placing mode");
        assert!(state.seed.is_some());
    }

    #[test]
    fn a_click_that_sets_the_bar_ends_the_mode() {
        let mut state = AppState::new(PathBuf::from("x.mp4"), meta(Some(10)));
        state.toggle_placing_seed();
        let first = tracker_core::Point::new(1.0, 2.0);
        assert!(state.place_seed(first));
        assert_eq!(state.mode, Mode::ViewOnly);
        assert!(!state.click_places_the_bar());
        assert!(!state.place_seed(tracker_core::Point::new(5.0, 6.0)));
        assert_eq!(state.seed.map(|s| s.position), Some(first));
    }

    #[test]
    fn place_seed_records_position_and_current_frame() {
        let mut state = AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta(Some(10)),
        );
        state.toggle_placing_seed();
        state.set_frame(3);
        state.place_seed(tracker_core::Point::new(12.5, 7.0));
        let seed = state.seed.expect("seed should be set");
        assert_eq!(seed.frame_index, 3);
        assert_eq!(seed.position, tracker_core::Point::new(12.5, 7.0));
    }

    #[test]
    fn toggle_calibrating_switches_modes_and_seeds_default_length() {
        let mut state = AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta(Some(10)),
        );
        state.toggle_calibrating();
        match state.mode {
            Mode::Calibrating {
                first_point,
                known_length_meters,
                ..
            } => {
                assert_eq!(first_point, None);
                assert_eq!(known_length_meters, DEFAULT_CALIBRATION_LENGTH_METERS);
            }
            _ => panic!("expected Calibrating mode"),
        }
        state.toggle_calibrating();
        assert_eq!(state.mode, Mode::ViewOnly);
    }

    #[test]
    fn two_clicks_resolve_calibration_with_default_length() {
        let mut state = AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta(Some(10)),
        );
        state.toggle_calibrating();
        state.place_calibration_point(tracker_core::Point::new(0.0, 0.0));
        assert!(state.calibration.is_none());
        state.place_calibration_point(tracker_core::Point::new(200.0, 0.0));
        let cal = state.calibration.expect("calibration should resolve");
        assert!((cal.px_per_meter() - (200.0 / DEFAULT_CALIBRATION_LENGTH_METERS)).abs() < 1e-6);
    }

    #[test]
    fn the_second_click_ends_the_mode_and_a_third_changes_nothing() {
        let mut state = AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta(Some(10)),
        );
        state.toggle_calibrating();
        state.place_calibration_point(tracker_core::Point::new(0.0, 0.0));
        state.place_calibration_point(tracker_core::Point::new(200.0, 0.0));
        assert_eq!(state.mode, Mode::ViewOnly);
        let set = state.calibration;
        assert!(set.is_some());
        // As the second half of a double click does.
        state.place_calibration_point(tracker_core::Point::new(50.0, 50.0));
        assert_eq!(state.mode, Mode::ViewOnly);
        assert_eq!(state.calibration, set);
    }

    #[test]
    fn a_new_pair_starts_with_the_length_measured_last() {
        let mut state = AppState::new(PathBuf::from("x.mp4"), meta(Some(10)));
        state.toggle_calibrating();
        state.place_calibration_point(tracker_core::Point::new(0.0, 0.0));
        state.place_calibration_point(tracker_core::Point::new(100.0, 0.0));
        state.set_calibration_length(0.35);
        state.toggle_calibrating();
        let Mode::Calibrating {
            first_point,
            known_length_meters,
        } = state.mode
        else {
            panic!("expected Calibrating mode")
        };
        assert_eq!(first_point, None);
        assert!((known_length_meters - 0.35).abs() < 1e-9);
    }

    #[test]
    fn two_clicks_almost_on_one_spot_leave_an_earlier_calibration_as_it_was() {
        let mut state = AppState::new(PathBuf::from("x.mp4"), meta(Some(10)));
        state.toggle_calibrating();
        state.place_calibration_point(tracker_core::Point::new(0.0, 0.0));
        state.place_calibration_point(tracker_core::Point::new(100.0, 0.0));
        let (set, line) = (state.calibration, state.last_calibration_segment);

        state.toggle_calibrating();
        state.place_calibration_point(tracker_core::Point::new(40.0, 40.0));
        state.place_calibration_point(tracker_core::Point::new(40.0, 49.0));
        assert!(state.scale_error().is_some());
        assert!(matches!(state.mode, Mode::Calibrating { .. }));
        assert_eq!(state.calibration, set);
        assert_eq!(state.last_calibration_segment, line);

        state.place_calibration_point(tracker_core::Point::new(40.0, 40.0));
        state.place_calibration_point(tracker_core::Point::new(40.0, 50.0));
        assert!(state.scale_error().is_none());
        assert_ne!(state.calibration, set);
    }

    #[test]
    fn coincident_calibration_points_surface_error_and_restart_pair() {
        let mut state = AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta(Some(10)),
        );
        state.toggle_calibrating();
        state.place_calibration_point(tracker_core::Point::new(10.0, 10.0));
        state.place_calibration_point(tracker_core::Point::new(10.0, 10.0));
        assert!(state.calibration.is_none());
        assert!(state.scale_error().is_some());
        match state.mode {
            Mode::Calibrating { first_point, .. } => assert_eq!(first_point, None),
            _ => panic!("expected Calibrating mode"),
        }
    }

    #[test]
    fn calibration_clicks_are_ignored_outside_calibrating_mode() {
        let mut state = AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta(Some(10)),
        );
        state.place_calibration_point(tracker_core::Point::new(0.0, 0.0));
        assert_eq!(state.mode, Mode::ViewOnly);
        assert!(state.calibration.is_none());
    }

    #[test]
    fn set_calibration_length_updates_pending_pair() {
        let mut state = AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta(Some(10)),
        );
        state.toggle_calibrating();
        state.set_calibration_length(1.0);
        state.place_calibration_point(tracker_core::Point::new(0.0, 0.0));
        state.place_calibration_point(tracker_core::Point::new(100.0, 0.0));
        let cal = state.calibration.expect("calibration should resolve");
        assert!((cal.px_per_meter() - 100.0).abs() < 1e-6);
    }

    #[test]
    fn calibration_length_typed_after_both_clicks_rescales() {
        let mut state = AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta(Some(10)),
        );
        state.toggle_calibrating();
        state.place_calibration_point(tracker_core::Point::new(0.0, 0.0));
        state.place_calibration_point(tracker_core::Point::new(100.0, 0.0));
        let events = state.events.len();
        state.set_calibration_length(0.35);
        let cal = state.calibration.expect("calibration should resolve");
        assert!(
            (cal.px_per_meter() - 100.0 / 0.35).abs() < 1e-6,
            "expected 285.71 px/m, got {}",
            cal.px_per_meter()
        );
        assert_eq!(state.events.len(), events, "no event per change");
    }

    #[test]
    fn typing_a_length_leaves_an_older_calibration_pair_alone() {
        let mut state = AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta(Some(10)),
        );
        state.toggle_calibrating();
        state.place_calibration_point(tracker_core::Point::new(0.0, 0.0));
        state.place_calibration_point(tracker_core::Point::new(100.0, 0.0));
        let before = state.calibration;
        // Calibrate reopened: nothing placed yet.
        state.toggle_calibrating();
        state.set_calibration_length(0.2);
        assert_eq!(state.calibration, before);
        // A new pair with only its first point placed.
        state.place_calibration_point(tracker_core::Point::new(0.0, 0.0));
        state.set_calibration_length(0.3);
        assert_eq!(state.calibration, before);
    }

    #[test]
    fn starting_a_new_pair_stops_the_length_rescaling_the_last_one() {
        let mut state = AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta(Some(10)),
        );
        state.toggle_calibrating();
        state.place_calibration_point(tracker_core::Point::new(0.0, 0.0));
        state.place_calibration_point(tracker_core::Point::new(100.0, 0.0));
        let before = state.calibration;
        state.toggle_calibrating();
        state.place_calibration_point(tracker_core::Point::new(0.0, 0.0));
        state.set_calibration_length(0.3);
        assert_eq!(state.calibration, before);
    }

    #[test]
    fn place_seed_pushes_an_info_event() {
        let mut state = AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta(Some(10)),
        );
        state.toggle_placing_seed();
        state.place_seed(tracker_core::Point::new(1.0, 2.0));
        assert_eq!(state.events.len(), 1);
        let event = state.events.back().unwrap();
        assert_eq!(event.level, EventLevel::Info);
        assert!(event.message.contains("seed placed"));
    }

    #[test]
    fn calibration_failure_pushes_an_error_event() {
        let mut state = AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta(Some(10)),
        );
        state.toggle_calibrating();
        state.place_calibration_point(tracker_core::Point::new(5.0, 5.0));
        state.place_calibration_point(tracker_core::Point::new(5.0, 5.0));
        let event = state.events.back().unwrap();
        assert_eq!(event.level, EventLevel::Error);
        assert!(event.message.contains("calibration failed"));
    }

    #[test]
    fn scrub_frame_disarms_active_rep_clip() {
        let mut state = super::super::test_support::state_in_review();
        state.toggle_rep_clip(0);
        assert_eq!(state.rep_clip(), Some(0));
        state.scrub_frame(5);
        assert_eq!(state.current_frame, 5);
        assert_eq!(state.rep_clip(), None);
    }
}
