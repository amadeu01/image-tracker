//! Results-review concern (task 20.1 split out of the former flat
//! `state.rs`): `SessionResults`/`ResultsQuality` (derived once from a
//! finished run), the rep-selection/clip-playback/whole-path-toggle
//! `AppState` methods (`select_rep`/`toggle_rep_clip`/`advance_rep_clip`/
//! `show_path`), the Live/Results toolbar pill (`DisplayMode`), and per-rep
//! clip export.

use super::{AppState, EventLevel, Job};
use crate::export_job;
use crate::tracking;

/// Which of the design's two side-panel layouts the toolbar's Live/Results
/// pill (task 13.1) currently selects. Distinct from `Mode` (which governs
/// frame click-handling); this only decides which section of the side
/// panel is emphasized. Task 13.1 is shell-only — it wires the toggle and
/// this field, but doesn't build the dedicated Live panel described in the
/// design notes (task 13.6); `Live` reuses whatever partial live UI already
/// exists (the live rep counter in the Status section) rather than a new
/// dedicated layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayMode {
    Live,
    Results,
}

/// Gap/interpolation/reseed summary shown in the Results section's quality
/// line (10.3). `gap_count` is every Gap in the `BarPath`, including the ones
/// coasted over; `reseed_count` is how often the run paused and was reseeded.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ResultsQuality {
    pub gap_count: u64,
    pub reseed_count: u64,
    pub interpolated_points: usize,
    pub total_points: usize,
}

impl ResultsQuality {
    /// Percentage of the path's points that were interpolated (coasted
    /// over a gap) rather than directly tracked. `0.0` for an empty path.
    pub fn interpolated_percent(&self) -> f64 {
        if self.total_points == 0 {
            0.0
        } else {
            self.interpolated_points as f64 / self.total_points as f64 * 100.0
        }
    }
}

/// Everything the Review step's Results section (10.3) shows, derived once
/// from a completed run's `BarPath` and the calibration in effect when it
/// finished. Pure struct — no egui dependency — so its construction is
/// unit-testable directly (see `tests` below).
///
/// `velocity` is a `Result` rather than an already-unwrapped `Vec` on
/// purpose (10.9's GUI seam, noted in PLAN.md): a `VelocityError` (e.g. too
/// few points, non-monotonic timestamps) must be surfaced to the user —
/// here, as a Results-section message and a `Warn` event — not silently
/// swallowed into an empty reps/metrics list the way the CLI's original
/// `.ok()` mistake did before 10.9 fixed it there.
#[derive(Debug, Clone)]
pub struct SessionResults {
    pub bar_path: tracker_core::BarPath,
    pub velocity: Result<Vec<tracker_core::VelocitySample>, tracker_core::VelocityError>,
    pub reps: Vec<tracker_core::Rep>,
    pub metrics: Vec<tracker_core::RepMetrics>,
    pub unit: Option<tracker_core::VelocityUnit>,
    pub quality: ResultsQuality,
    /// Velocity loss (%) of each rep vs rep 1's mean concentric velocity
    /// (task 13.5, `tracker_core::velocity_loss_percent`), parallel to
    /// `metrics`/`reps` — index `i` here is rep `i`'s loss. Rep 1 (index 0)
    /// is always `None` ("—" in the table/chart per the design). The
    /// 13.3/13.4 rep table and velocity chart consume this directly rather
    /// than recomputing it, so both agree on the same numbers.
    pub loss_percent: Vec<Option<f64>>,
    /// The lift the reps were segmented for, kept so that rebuilding them
    /// (after a Calibration change) gives the same phase order.
    pub lift: tracker_core::LiftType,
}

impl SessionResults {
    /// Builds results from a finished run's `bar_path`, the calibration (if
    /// any) in effect, and how many times the run was reseeded
    /// (`TrackingRunState::reseed_count`). Smoothing window (5) and the
    /// calibrated/uncalibrated rep dead-band match the CLI's `run_track`
    /// (`cli.rs`) exactly (`tracking::rep_segmentation_config`), so GUI and
    /// CLI runs of the same video/seed never disagree on rep count.
    pub fn build(
        bar_path: tracker_core::BarPath,
        calibration: Option<tracker_core::Calibration>,
        reseed_count: u64,
    ) -> Self {
        Self::build_for_lift(
            bar_path,
            calibration,
            reseed_count,
            tracker_core::LiftType::Unknown,
        )
    }

    /// Like [`build`](Self::build) but segments reps for `lift` (a
    /// deadlift is concentric-first). `Unknown` behaves exactly like
    /// `build`.
    pub fn build_for_lift(
        bar_path: tracker_core::BarPath,
        calibration: Option<tracker_core::Calibration>,
        reseed_count: u64,
        lift: tracker_core::LiftType,
    ) -> Self {
        let velocity = tracker_core::velocity_series(bar_path.points(), 5, calibration.as_ref());
        let reps = match &velocity {
            Ok(v) => tracker_core::segment_reps_for_lift(
                lift,
                v,
                tracking::rep_segmentation_config(calibration.is_some()),
            ),
            Err(_) => Vec::new(),
        };
        let metrics = match &velocity {
            Ok(v) => {
                tracker_core::all_rep_metrics(&reps, v, bar_path.points(), calibration.as_ref())
            }
            Err(_) => Vec::new(),
        };
        let loss_percent = tracker_core::velocity_loss_percent(&metrics);
        let unit = metrics.first().map(|m| m.unit).or_else(|| {
            velocity
                .as_ref()
                .ok()
                .and_then(|v| v.first())
                .map(|s| s.unit)
        });
        let total_points = bar_path.points().len();
        let interpolated_points = bar_path
            .points()
            .iter()
            .filter(|p| p.source == tracker_core::Source::Interpolated)
            .count();
        let quality = ResultsQuality {
            gap_count: bar_path.gaps().len() as u64,
            reseed_count,
            interpolated_points,
            total_points,
        };
        Self {
            bar_path,
            velocity,
            reps,
            metrics,
            unit,
            quality,
            loss_percent,
            lift,
        }
    }

    /// Wall-clock duration (seconds) of the set (the "SET TIME" headline
    /// card, task 13.5): `None` when there are no reps yet.
    pub fn set_duration_seconds(&self) -> Option<f64> {
        tracker_core::set_duration_seconds(&self.metrics)
    }

    /// The first rep whose loss crossed `threshold_pct`, if any (the "stop
    /// set recommended" banner's trigger, task 13.5).
    pub fn stop_set_evaluation(&self, threshold_pct: f64) -> Option<tracker_core::StopSet> {
        tracker_core::stop_set_evaluation(&self.loss_percent, threshold_pct)
    }

    /// Video-absolute `(start_frame, end_frame)` of rep `index` (task 13.2's
    /// scrub-bar segments). `Rep`'s fields are *indices into the velocity
    /// slice*, not frame numbers — this resolves them through the velocity
    /// samples' `frame_index` (which already carries the session's
    /// `start_frame` offset). `None` when the index is out of range or the
    /// velocity series errored (no reps exist then anyway).
    pub fn rep_frame_bounds(&self, index: usize) -> Option<(u64, u64)> {
        let velocity = self.velocity.as_ref().ok()?;
        let rep = self.reps.get(index)?;
        let start = velocity.get(rep.start_frame_index())?.frame_index;
        let end = velocity.get(rep.end_index())?.frame_index;
        Some((start, end))
    }

    /// The bar-path points to draw over the video (task 19.1): by default,
    /// only `selected_rep`'s frame segment (per `rep_frame_bounds`), so
    /// selecting a rep in the table/graph shows just that rep's line
    /// instead of the whole-set polyline overlapping every rep into an
    /// unreadable scribble (the user finding that motivated this task).
    /// `show_path` (15.2's transport-row toggle) is repurposed as the
    /// opt-in "whole set" view: when true, the full polyline is returned
    /// regardless of selection. With no rep selected and `show_path` off,
    /// the full path is still returned — a "no reps yet"/"nothing picked"
    /// state must show *something* rather than a blank overlay, and that
    /// matches the pre-19.1 behavior in the no-selection case.
    /// `bar_path.points()` is sorted by ascending `frame_index` (one entry
    /// per tracked/interpolated video frame), so the segment is a
    /// contiguous sub-slice found via `partition_point` — no allocation.
    pub fn path_points_to_draw(
        &self,
        selected_rep: Option<usize>,
        show_path: bool,
    ) -> &[tracker_core::PathPoint] {
        let points = self.bar_path.points();
        if show_path {
            return points;
        }
        let Some(index) = selected_rep else {
            return points;
        };
        let Some((start, end)) = self.rep_frame_bounds(index) else {
            return points;
        };
        let lo = points.partition_point(|p| p.frame_index < start);
        let hi = points.partition_point(|p| p.frame_index <= end);
        &points[lo..hi]
    }
}

/// Next playhead frame while a rep clip is looping (task 13.3): step forward
/// one frame; from the clip's end (or anywhere outside its bounds — e.g. the
/// user scrubbed away mid-loop) wrap back to `start`. Pure, so the loop's
/// wraparound is unit-testable without egui.
pub fn clip_loop_next_frame(current: u64, start: u64, end: u64) -> u64 {
    if current < start || current >= end {
        start
    } else {
        current + 1
    }
}

/// `M:SS.s` timestamp of `frame` under the `fps_num/fps_den` timebase (the
/// rep table's TIME column, task 13.3 — the mock's `fmtTime`: minutes,
/// zero-padded seconds with one decimal). Degenerate timebases render as
/// `0:00.0` rather than dividing by zero.
pub fn format_clip_time(frame: u64, fps_num: u64, fps_den: u64) -> String {
    let seconds = if fps_num == 0 || fps_den == 0 {
        0.0
    } else {
        frame as f64 * fps_den as f64 / fps_num as f64
    };
    // Round to tenths *before* splitting, so 9.97s carries into "0:10.0"
    // instead of printing "0:010.0" (or "0:60.0" at the minute).
    let tenths = (seconds * 10.0).round() as u64;
    format!("{}:{:02}.{}", tenths / 600, tenths % 600 / 10, tenths % 10)
}

impl AppState {
    /// Derived velocity/reps/metrics, once a run is done.
    pub fn results(&self) -> Option<&SessionResults> {
        self.results.as_ref()
    }

    /// The selected rep (0-based), if any.
    pub fn selected_rep(&self) -> Option<usize> {
        self.selected_rep
    }

    /// Stores `results` along with what is derived from them. The selected rep
    /// and armed clip survive only if every rep keeps its frame bounds.
    pub(super) fn set_results(&mut self, results: SessionResults) {
        let bounds = |r: &SessionResults| -> Vec<_> {
            (0..r.reps.len()).map(|i| r.rep_frame_bounds(i)).collect()
        };
        if self
            .results
            .as_ref()
            .is_some_and(|old| bounds(old) != bounds(&results))
        {
            self.selected_rep = None;
            self.rep_clip = None;
        }
        self.live_reps = Some(results.reps.len());
        if let Ok(timebase) =
            tracker_core::Timebase::new(self.metadata.fps_num, self.metadata.fps_den)
        {
            self.live_summary =
                self.tracking_run
                    .live_summary(timebase, self.calibration, results.lift);
        }
        self.results = Some(results);
    }

    /// Recomputes the results under the current Calibration. No-op without
    /// results.
    pub(super) fn rebuild_results(&mut self) {
        let (Some(bar_path), Some(old)) = (&self.bar_path, &self.results) else {
            return;
        };
        let reseed_count = old.quality.reseed_count;
        let results = SessionResults::build_for_lift(
            bar_path.clone(),
            self.calibration,
            reseed_count,
            self.chosen_lift.unwrap_or(old.lift),
        );
        self.set_results(results);
    }

    /// Whether the files listed were written under a different Calibration
    /// from the one the results now use.
    pub fn exports_predate_calibration(&self) -> bool {
        let exported = self.exporting_kind() == Some(super::ExportKind::Auto)
            || !self.exported_files.is_empty();
        self.results.is_some() && exported && self.calibration != self.exported_calibration
    }

    pub fn display_mode(&self) -> DisplayMode {
        self.display_mode
    }

    /// The rep whose clip is armed, if any.
    pub fn rep_clip(&self) -> Option<usize> {
        self.rep_clip
    }

    /// Whether the overlay draws the whole-set path.
    pub fn show_path(&self) -> bool {
        self.show_path
    }

    pub fn set_show_path(&mut self, show: bool) {
        self.show_path = show;
    }

    /// Selects rep `index` and jumps the playhead to its start frame (the
    /// design's segment/row `onSelect`: select + jump + clear any active
    /// clip). No-op when `index` doesn't resolve to a rep in the current
    /// `results` — a stale click racing a reset must not select garbage.
    pub fn select_rep(&mut self, index: usize) {
        let Some(bounds) = self
            .results
            .as_ref()
            .and_then(|r| r.rep_frame_bounds(index))
        else {
            return;
        };
        self.selected_rep = Some(index);
        self.rep_clip = None;
        self.set_frame(bounds.0 as i64);
    }

    /// Arms/disarms rep `index`'s clip loop (the rep table's ▶ button, task
    /// 13.3 — the design's `onPlay`): arming also selects the rep and jumps
    /// the playhead to its start (mirroring the mock's `setState`); clicking
    /// ▶ on the already-armed rep toggles the loop off, leaving the
    /// selection and playhead where they are. No-op when `index` doesn't
    /// resolve to a rep in the current `results` (same stale-click guard as
    /// `select_rep`).
    pub fn toggle_rep_clip(&mut self, index: usize) {
        if self.rep_clip == Some(index) {
            self.rep_clip = None;
            return;
        }
        let Some(bounds) = self
            .results
            .as_ref()
            .and_then(|r| r.rep_frame_bounds(index))
        else {
            return;
        };
        self.selected_rep = Some(index);
        self.rep_clip = Some(index);
        self.set_frame(bounds.0 as i64);
    }

    /// Advances the playhead one frame within the armed rep clip's bounds,
    /// wrapping `end → start` (task 13.3's in-app loop: playhead cycling via
    /// the existing seek decoder, a deliberate v1 deviation from true
    /// decoded playback per the design notes). Returns `true` when a clip
    /// is armed and the frame moved — the caller (`TrackerApp::update`)
    /// schedules the next repaint one video-frame-duration later, so the
    /// loop runs at roughly video fps. `false` (no-op) when no clip is
    /// armed, its bounds can't be resolved, or the wanted frame hasn't
    /// rendered yet.
    ///
    /// `displayed_frame` is the frame index the UI's texture currently
    /// shows (`TrackerApp::texture_frame`) — this is the task 19.2 fix.
    /// Before it, this method stepped `current_frame` unconditionally, once
    /// per UI frame; each step re-armed `request_current_frame`'s
    /// `decode.want(current_frame)` (async since 18.1: a real ffmpeg
    /// seek+decode on a worker thread), but a clip loop can request a new
    /// frame every ~16ms while a decode round-trip takes far longer, so by
    /// the time a reply landed in `poll_decode` the playhead had already
    /// moved on and `frame_index == state.current_frame` (`mod.rs`) no
    /// longer matched — every reply was silently dropped and the texture
    /// never updated, even though the playhead (and the path overlay drawn
    /// from it) visibly advanced. Requiring `displayed_frame ==
    /// self.current_frame` before stepping again means the playhead only
    /// moves once the async decode has actually caught up and rendered,
    /// so it free-runs no faster than the worker can supply frames —
    /// slower playback on a slow decode, but every step is on-screen,
    /// which is what "I hit play" needs to mean.
    pub fn advance_rep_clip(&mut self, displayed_frame: Option<u64>) -> bool {
        if self.rep_clip.is_none() {
            return false;
        }
        if displayed_frame != Some(self.current_frame) {
            return false; // decode hasn't caught up to the current playhead yet
        }
        let Some(bounds) = self
            .rep_clip
            .and_then(|i| self.results.as_ref()?.rep_frame_bounds(i))
        else {
            return false;
        };
        let next = clip_loop_next_frame(self.current_frame, bounds.0, bounds.1);
        self.set_frame(next as i64);
        true
    }

    /// Whether "Export all rep clips" (task 13.3) is currently available:
    /// results with at least one rep, and no job still running — they all
    /// share `self.job`, so one at a time.
    pub fn can_export_rep_clips(&self) -> bool {
        self.is_idle()
            && self
                .results
                .as_ref()
                .is_some_and(|r| !r.reps.is_empty() && r.velocity.is_ok())
    }

    /// Spawns the background per-rep clip export (`<stem>.repNN.mp4` via
    /// ffmpeg stream copy, task 13.3). Reuses the auto-export message
    /// channel/polling (`poll_export`), so per-file done/failed surface as
    /// the same events and `exported_files` rows the other exports get —
    /// without clearing the files the auto-export already wrote. No-op if
    /// `can_export_rep_clips` is false.
    pub fn start_rep_clip_export(&mut self) {
        if !self.can_export_rep_clips() {
            return;
        }
        let Some(results) = &self.results else {
            return;
        };
        let bounds: Vec<(u64, u64)> = (0..results.reps.len())
            .filter_map(|i| results.rep_frame_bounds(i))
            .collect();
        if bounds.is_empty() {
            return;
        }
        let clip_count = bounds.len();
        let burn_overlay = self.settings.burn_overlay_in_rep_clips;
        // Task 19.3: when the user has the checkbox on, each clip carries
        // its own per-rep bar-path segment burned in — the same
        // `bar_path`/`reps` the Results section is already built from, so
        // the burned overlay can never disagree with what the table shows.
        // Cloned up front (rather than after `push_event`, below) since
        // `push_event` needs `&mut self` and `results` still borrows
        // `self.results` immutably.
        let overlay = burn_overlay.then(|| export_job::RepClipOverlayInput {
            width: self.metadata.display_width(),
            height: self.metadata.display_height(),
            bar_path: results.bar_path.clone(),
            reps: results.reps.clone(),
        });
        self.export_errors.clear();
        tracing::info!(clips = clip_count, burn_overlay, "rep clip export started");
        self.push_event(
            EventLevel::Info,
            if burn_overlay {
                format!("rep clip export started ({clip_count} clips, bar-path overlay)")
            } else {
                format!("rep clip export started ({clip_count} clips)")
            },
        );
        self.job = Job::Exporting {
            handle: export_job::spawn_rep_clip_export(export_job::RepClipJob {
                video_path: self.video_path.clone(),
                fps_num: self.metadata.fps_num,
                fps_den: self.metadata.fps_den,
                bounds,
                overlay,
            }),
            kind: super::ExportKind::RepClips,
        };
    }

    /// Sets the Live/Results pill selection (task 13.1's toolbar toggle).
    pub fn set_display_mode(&mut self, mode: DisplayMode) {
        self.display_mode = mode;
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::super::test_support::{
        meta, one_rep_bar_path, rendered_text, sample, state_in_review, two_rep_bar_path,
    };
    use super::*;
    use crate::app::state::AppState;

    #[test]
    fn show_path_defaults_to_false_ie_per_rep_view_by_default() {
        // 19.1: the whole-set polyline is opt-in; default is the per-rep
        // segment view.
        let state = AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta(Some(10)),
        );
        assert!(
            !state.show_path,
            "whole-set path overlay must be opt-in, not on by default"
        );
    }

    #[test]
    fn show_path_toggles_off_and_back_on() {
        let mut state = AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta(Some(10)),
        );
        state.show_path = !state.show_path;
        assert!(state.show_path);
        state.show_path = !state.show_path;
        assert!(!state.show_path);
    }

    #[test]
    fn session_results_build_detects_reps_and_reports_units() {
        let results = SessionResults::build(one_rep_bar_path(), None, 0);
        assert!(results.velocity.is_ok());
        assert_eq!(results.reps.len(), 1);
        assert_eq!(results.metrics.len(), 1);
        assert_eq!(
            results.unit,
            Some(tracker_core::VelocityUnit::PixelsPerSecond)
        );
        assert_eq!(results.quality.total_points, 21);
        assert_eq!(results.quality.interpolated_points, 0);
        assert_eq!(results.quality.gap_count, 0);
    }

    #[test]
    fn session_results_build_scales_to_meters_per_second_when_calibrated() {
        let cal = tracker_core::Calibration::new(
            tracker_core::Point::new(0.0, 0.0),
            tracker_core::Point::new(100.0, 0.0),
            1.0,
        )
        .unwrap();
        let results = SessionResults::build(one_rep_bar_path(), Some(cal), 0);
        assert_eq!(
            results.unit,
            Some(tracker_core::VelocityUnit::MetersPerSecond)
        );
        assert_eq!(results.reps.len(), 1);
    }

    #[test]
    fn session_results_build_surfaces_velocity_error_instead_of_silently_empty_reps() {
        // A single-point path: too few points for `velocity_series`
        // (10.9's GUI seam -- must be an `Err`, not a silent empty Vec).
        let tb = tracker_core::Timebase::new(30, 1).unwrap();
        let samples = vec![tracker_core::Sample {
            frame_index: 0,
            position: tracker_core::Point::new(0.0, 0.0),
            source: tracker_core::Source::Tracked,
            confidence: None,
        }];
        let bar_path = tracker_core::BarPath::new(&samples, &[], tb, 0);
        let results = SessionResults::build(bar_path, None, 0);
        assert_eq!(
            results.velocity,
            Err(tracker_core::VelocityError::TooFewPoints)
        );
        assert!(results.reps.is_empty());
        assert!(results.metrics.is_empty());
    }

    #[test]
    fn rep_frame_bounds_resolves_velocity_indices_to_video_frames() {
        let results = SessionResults::build(one_rep_bar_path(), None, 0);
        let (start, end) = results.rep_frame_bounds(0).expect("one rep exists");
        // The synthetic rep spans (nearly) the whole 0..=20 path; whatever
        // exact indices segment_reps picks, the bounds must be ordered,
        // within the path's frame range, and genuinely apart.
        assert!(start < end);
        assert!(end <= 20);
        assert_eq!(results.rep_frame_bounds(1), None, "only one rep");
    }

    #[test]
    fn rep_frame_bounds_is_none_when_velocity_errored() {
        let tb = tracker_core::Timebase::new(30, 1).unwrap();
        let samples = vec![tracker_core::Sample {
            frame_index: 0,
            position: tracker_core::Point::new(0.0, 0.0),
            source: tracker_core::Source::Tracked,
            confidence: None,
        }];
        let results =
            SessionResults::build(tracker_core::BarPath::new(&samples, &[], tb, 0), None, 0);
        assert_eq!(results.rep_frame_bounds(0), None);
    }

    #[test]
    fn path_points_to_draw_show_path_returns_the_whole_polyline() {
        let results = SessionResults::build(two_rep_bar_path(), None, 0);
        assert_eq!(results.reps.len(), 2, "fixture must yield two reps");
        let all = results.bar_path.points();
        assert_eq!(results.path_points_to_draw(Some(0), true), all);
        assert_eq!(results.path_points_to_draw(None, true), all);
    }

    #[test]
    fn path_points_to_draw_filters_to_the_selected_reps_frames() {
        let results = SessionResults::build(two_rep_bar_path(), None, 0);
        assert_eq!(results.reps.len(), 2, "fixture must yield two reps");
        let (start, end) = results.rep_frame_bounds(1).expect("rep 1 exists");

        let segment = results.path_points_to_draw(Some(1), false);
        assert!(!segment.is_empty());
        assert!(segment
            .iter()
            .all(|p| p.frame_index >= start && p.frame_index <= end));
        assert_eq!(segment.first().unwrap().frame_index, start);
        assert_eq!(segment.last().unwrap().frame_index, end);

        // Rep 0's segment is disjoint from rep 1's.
        let rep0 = results.path_points_to_draw(Some(0), false);
        assert!(rep0.iter().all(|p| p.frame_index < start));
    }

    #[test]
    fn path_points_to_draw_with_no_selection_falls_back_to_the_whole_path() {
        let results = SessionResults::build(two_rep_bar_path(), None, 0);
        let all = results.bar_path.points();
        assert_eq!(results.path_points_to_draw(None, false), all);
    }

    #[test]
    fn select_rep_sets_selection_jumps_playhead_to_rep_start_and_clears_clip() {
        let mut state = state_in_review();
        state.rep_clip = Some(0);
        state.set_frame(20);
        state.select_rep(0);
        assert_eq!(state.selected_rep, Some(0));
        assert_eq!(state.rep_clip, None);
        let (start, _) = state.results.as_ref().unwrap().rep_frame_bounds(0).unwrap();
        assert_eq!(state.current_frame, start);
    }

    #[test]
    fn select_rep_ignores_out_of_range_index_and_missing_results() {
        let mut state = state_in_review();
        state.select_rep(5); // only one rep exists
        assert_eq!(state.selected_rep, None);

        let mut fresh = AppState::new(PathBuf::from("v.mp4"), meta(Some(100)));
        fresh.select_rep(0); // no results at all
        assert_eq!(fresh.selected_rep, None);
    }

    #[test]
    fn rep_selection_is_cleared_on_new_session_retrack_and_discard() {
        let mut state = state_in_review();
        state.select_rep(0);
        assert_eq!(state.selected_rep, Some(0));
        state.start_new_session();
        assert_eq!(state.selected_rep, None);
        assert_eq!(state.rep_clip, None);

        let mut state = state_in_review();
        state.select_rep(0);
        state.rep_clip = Some(0);
        state.retrack();
        assert_eq!(state.selected_rep, None);
        assert_eq!(state.rep_clip, None);
    }

    #[test]
    fn toggle_rep_clip_arms_selects_and_jumps_then_disarms_on_second_click() {
        let mut state = state_in_review();
        state.set_frame(20);
        state.toggle_rep_clip(0);
        assert_eq!(state.rep_clip, Some(0));
        assert_eq!(state.selected_rep, Some(0));
        let (start, _) = state.results.as_ref().unwrap().rep_frame_bounds(0).unwrap();
        assert_eq!(state.current_frame, start);

        state.set_frame(start as i64 + 2);
        state.toggle_rep_clip(0);
        assert_eq!(state.rep_clip, None, "second ▶ click stops the loop");
        assert_eq!(state.selected_rep, Some(0), "selection stays");
        assert_eq!(state.current_frame, start + 2, "playhead stays put");
    }

    #[test]
    fn toggle_rep_clip_ignores_out_of_range_index_and_missing_results() {
        let mut state = state_in_review();
        state.toggle_rep_clip(5); // only one rep exists
        assert_eq!(state.rep_clip, None);

        let mut fresh = AppState::new(PathBuf::from("v.mp4"), meta(Some(100)));
        fresh.toggle_rep_clip(0);
        assert_eq!(fresh.rep_clip, None);
    }

    #[test]
    fn clip_loop_next_frame_steps_and_wraps_at_the_end() {
        assert_eq!(clip_loop_next_frame(5, 5, 10), 6);
        assert_eq!(clip_loop_next_frame(9, 5, 10), 10);
        assert_eq!(clip_loop_next_frame(10, 5, 10), 5, "end wraps to start");
        assert_eq!(clip_loop_next_frame(2, 5, 10), 5, "before start snaps in");
        assert_eq!(clip_loop_next_frame(50, 5, 10), 5, "past end snaps in");
    }

    #[test]
    fn advance_rep_clip_cycles_the_playhead_only_while_a_clip_is_armed() {
        let mut state = state_in_review();
        assert!(!state.advance_rep_clip(Some(0)), "no clip armed");

        state.toggle_rep_clip(0);
        let (start, end) = state.results.as_ref().unwrap().rep_frame_bounds(0).unwrap();
        assert_eq!(state.current_frame, start);
        assert!(state.advance_rep_clip(Some(start)));
        assert_eq!(state.current_frame, start + 1);
        state.set_frame(end as i64);
        assert!(state.advance_rep_clip(Some(end)));
        assert_eq!(state.current_frame, start, "wraps end -> start");
    }

    /// Task 19.2's fix: advancing the clip playhead must not outrun the
    /// async decode worker. `advance_rep_clip` is a no-op — the playhead
    /// stays put — whenever the displayed texture (`TrackerApp::
    /// texture_frame`, passed in as `displayed_frame`) doesn't yet match
    /// the current playhead, i.e. the frame the loop is about to leave
    /// hasn't actually rendered. This is what makes advancing the clip
    /// playhead produce (and wait for) a decode reply for the frame it is
    /// currently on, rather than racing ahead of the worker.
    #[test]
    fn advance_rep_clip_waits_for_the_displayed_texture_to_match_the_playhead() {
        let mut state = state_in_review();
        state.toggle_rep_clip(0);
        let (start, _end) = state.results.as_ref().unwrap().rep_frame_bounds(0).unwrap();
        assert_eq!(state.current_frame, start);

        // No texture uploaded yet at all (decode still in flight for the
        // very first clip frame): must not advance.
        assert!(!state.advance_rep_clip(None));
        assert_eq!(
            state.current_frame, start,
            "playhead does not move ahead of decode"
        );

        // Texture showing some other, stale frame: must not advance.
        assert!(!state.advance_rep_clip(Some(start + 5)));
        assert_eq!(state.current_frame, start);

        // Texture caught up to the current playhead: now it may advance.
        assert!(state.advance_rep_clip(Some(start)));
        assert_eq!(state.current_frame, start + 1);

        // And immediately stalls again until the *new* frame renders.
        assert!(!state.advance_rep_clip(Some(start)));
        assert_eq!(
            state.current_frame,
            start + 1,
            "waits for the new frame's decode"
        );
    }

    #[test]
    fn format_clip_time_matches_the_mock_m_ss_s_format() {
        assert_eq!(format_clip_time(0, 30, 1), "0:00.0");
        assert_eq!(format_clip_time(190, 30, 1), "0:06.3");
        assert_eq!(format_clip_time(1854, 30, 1), "1:01.8");
        assert_eq!(format_clip_time(600, 600, 19), "0:19.0");
        assert_eq!(format_clip_time(100, 0, 1), "0:00.0", "degenerate fps");
    }

    #[test]
    fn format_clip_time_carries_a_rounded_up_second_into_the_next_digit() {
        assert_eq!(format_clip_time(299, 30, 1), "0:10.0");
        assert_eq!(format_clip_time(1799, 30, 1), "1:00.0");
    }

    #[test]
    fn rep_clip_export_gate_requires_reps_and_no_active_export() {
        let mut state = state_in_review();
        assert!(state.can_export_rep_clips());
        state.start_rep_clip_export();
        assert!(state.is_exporting(), "clip export job spawned");
        assert!(
            !state.can_export_rep_clips(),
            "one export at a time (shared handle)"
        );

        let fresh = AppState::new(PathBuf::from("v.mp4"), meta(Some(100)));
        assert!(!fresh.can_export_rep_clips(), "no results yet");
    }

    #[test]
    fn results_count_gaps_from_the_path_and_reseeds_from_the_run() {
        // Two gaps that both closed by themselves: no reseed.
        let tb = tracker_core::Timebase::new(30, 1).unwrap();
        let samples: Vec<_> = (0..30)
            .map(|i| {
                let source = if (5..8).contains(&i) || (15..18).contains(&i) {
                    tracker_core::Source::Interpolated
                } else {
                    tracker_core::Source::Tracked
                };
                sample(i, 0.0, i as f64, source)
            })
            .collect();
        let gaps = [
            tracker_core::Gap { start: 5, end: 7 },
            tracker_core::Gap { start: 15, end: 17 },
        ];
        let bar_path = tracker_core::BarPath::new(&samples, &gaps, tb, 0);

        let results = SessionResults::build(bar_path, None, 0);

        assert_eq!(results.quality.gap_count, 2);
        assert_eq!(results.quality.reseed_count, 0);
    }

    #[test]
    fn results_quality_interpolated_percent_is_computed_from_point_counts() {
        let q = ResultsQuality {
            gap_count: 2,
            reseed_count: 2,
            interpolated_points: 5,
            total_points: 20,
        };
        assert!((q.interpolated_percent() - 25.0).abs() < 1e-9);
    }

    #[test]
    fn results_quality_interpolated_percent_is_zero_for_empty_path() {
        let q = ResultsQuality::default();
        assert_eq!(q.interpolated_percent(), 0.0);
    }

    /// A finished, uncalibrated two-rep run that was reseeded once.
    fn uncalibrated_two_rep_review() -> AppState {
        let mut state = state_in_review();
        state.calibration = None;
        let bar_path = two_rep_bar_path();
        for point in bar_path.points() {
            state
                .tracking_run
                .apply(tracking::TrackingMessage::Progress {
                    video_frame_index: point.frame_index,
                    position: point.position,
                    source: point.source,
                    state: tracker_core::SessionState::Tracking,
                });
        }
        state.bar_path = Some(bar_path.clone());
        state.results = Some(SessionResults::build(bar_path, None, 1));
        state.metadata.frame_count = Some(100);
        state
    }

    fn calibrate_100_px(state: &mut AppState) {
        state.toggle_calibrating();
        state.place_calibration_point(tracker_core::Point::new(0.0, 0.0));
        state.place_calibration_point(tracker_core::Point::new(100.0, 0.0));
    }

    #[test]
    fn calibrating_in_review_rebuilds_results() {
        let mut state = uncalibrated_two_rep_review();
        state.select_rep(1);
        state.toggle_rep_clip(1);

        calibrate_100_px(&mut state);
        let results = state.results.as_ref().unwrap();
        assert_eq!(
            results.unit,
            Some(tracker_core::VelocityUnit::MetersPerSecond)
        );
        assert_eq!(results.quality.reseed_count, 1);
        assert_eq!(state.live_reps(), Some(2));
        assert!(state.live_summary().is_some_and(|s| s.calibrated));
        // Same rep bounds, so the selection and the clip stay.
        assert_eq!((state.selected_rep, state.rep_clip()), (Some(1), Some(1)));

        // 100 px is now 5 cm: too small a movement to count as a rep.
        state.set_calibration_length(0.05);
        assert!(state.results.as_ref().unwrap().reps.is_empty());
        assert_eq!(state.live_reps(), Some(0));
        assert_eq!((state.selected_rep, state.rep_clip()), (None, None));
    }

    #[test]
    fn calibrating_in_review_shows_the_calibration_banner() {
        let mut state = uncalibrated_two_rep_review();
        state.toggle_calibrating();
        let texts = rendered_text(&mut state);
        assert!(
            texts.iter().any(|t| t.contains("0 of 2 points placed")),
            "{texts:?}"
        );
        // Seed placement keeps the finished-run banner.
        state.toggle_placing_seed();
        assert!(state.banner_text().starts_with("Done"));
    }

    #[test]
    fn files_say_when_they_predate_the_calibration() {
        const NOTE: &str = "The calibration changed after these files were written. \
                            Re-track to update them.";
        let mut state = uncalibrated_two_rep_review();
        // What the auto-export of this px/s run leaves behind.
        state.exported_files = vec![PathBuf::from("/nonexistent-tracker-test/x.csv")];
        assert!(!rendered_text(&mut state).iter().any(|t| t == NOTE));

        calibrate_100_px(&mut state);
        let texts = rendered_text(&mut state);
        assert!(texts.iter().any(|t| t == NOTE), "{texts:?}");
    }

    /// A finished 30 fps run of two 100 px reps whose lifts take `lifts`
    /// frames each, shown in `mode`.
    fn two_reps_shown_in(lifts: [u64; 2], mode: DisplayMode) -> AppState {
        let mut state = state_in_review();
        let mut ys: Vec<f64> = Vec::new();
        for lift in lifts {
            ys.extend((0..=10).map(|i| i as f64 * 10.0));
            ys.extend((1..=lift).map(|i| 100.0 - i as f64 * 100.0 / lift as f64));
            ys.extend([0.0; 10]);
        }
        for (frame, &y) in ys.iter().enumerate() {
            state
                .tracking_run
                .apply(tracking::TrackingMessage::Progress {
                    video_frame_index: frame as u64,
                    position: tracker_core::Point::new(0.0, y),
                    source: tracker_core::Source::Tracked,
                    state: tracker_core::SessionState::Tracking,
                });
        }
        let samples: Vec<_> = (0..ys.len())
            .map(|i| sample(i as u64, 0.0, ys[i], tracker_core::Source::Tracked))
            .collect();
        let timebase = tracker_core::Timebase::new(30, 1).unwrap();
        let bar_path = tracker_core::BarPath::new(&samples, &[], timebase, 0);
        state.bar_path = Some(bar_path.clone());
        state.calibration = None;
        state.set_results(SessionResults::build(bar_path, None, 0));
        assert_eq!(state.results.as_ref().unwrap().reps.len(), 2);
        state.set_display_mode(mode);
        state
    }

    #[test]
    fn a_faster_rep_reads_as_a_gain_in_results_and_live() {
        for mode in [DisplayMode::Results, DisplayMode::Live] {
            let mut state = two_reps_shown_in([20, 10], mode);
            let texts = rendered_text(&mut state);
            let gains: Vec<_> = texts
                .iter()
                .filter(|t| t.starts_with('+') && t.ends_with('%'))
                .collect();
            // Results: headline card and rep table. Live: bar and rep list.
            assert_eq!(gains.len(), 2, "{mode:?}: {texts:?}");
            assert!(
                !texts
                    .iter()
                    .any(|t| t.starts_with("--") || t == "-0.0%" || t == "−0.0%"),
                "{mode:?}: {texts:?}"
            );
        }
    }

    #[test]
    fn a_fractional_stop_threshold_is_shown_in_full() {
        for (mode, expected) in [
            (DisplayMode::Results, "over your 12.5% threshold"),
            (DisplayMode::Live, "stop at 12.5%"),
        ] {
            let mut state = two_reps_shown_in([10, 20], mode);
            state.settings_mut().stop_threshold_pct = 12.5;
            let texts = rendered_text(&mut state);
            assert!(
                texts.iter().any(|t| t.contains(expected)),
                "{mode:?}: {texts:?}"
            );
        }
    }

    #[test]
    fn rebuilding_after_a_calibration_keeps_the_lift_the_reps_were_segmented_for() {
        let mut state = super::super::test_support::state_in_review();
        let bar_path = super::super::test_support::deadlift_bar_path();
        let results = SessionResults::build_for_lift(
            bar_path.clone(),
            None,
            0,
            tracker_core::LiftType::Deadlift,
        );
        state.bar_path = Some(bar_path);
        state.set_results(results);

        state.rebuild_results();

        let rebuilt = state.results().expect("results");
        assert_eq!(
            rebuilt.reps[0].order,
            tracker_core::PhaseOrder::ConcentricFirst
        );
    }
}
