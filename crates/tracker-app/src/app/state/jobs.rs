//! Background-job concern (split from `state.rs` in 20.1; unified into one
//! [`Job`] enum in 20.5): tracking, auto/rep-clip export, and the strategy
//! benchmark, plus the `can_*` predicates and lifecycle controls
//! (Pause/Resume/Finish/Discard).
//!
//! `Job` holds the handle of at most one background worker (tracking,
//! exporting, or benchmarking). That does not end a replaced worker's thread,
//! so everything that starts a job first requires `AppState::is_idle`.
//! Persistent run outputs
//! (`tracking_run`, `bar_path`, `results`, `benchmark_rows`, `exported_files`,
//! `export_errors`) stay on `AppState` because the UI reads them after `job`
//! returns to `Job::Idle`.

use super::review::SessionResults;
use super::{AppState, EventLevel, Mode};
use crate::bench::{BenchmarkHandle, BenchmarkMessage};
use crate::export_job::ExportHandle;
use crate::prepass_job::PrepassHandle;
use crate::save_error::SaveError;
use crate::tracking::{self, TrackingHandle, TrackingRunState};

/// Distinguishes automatic full-run exports (CSV/JSON/overlay) from manual
/// per-rep clip exports so UI progress copy matches the active job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportKind {
    Auto,
    RepClips,
    /// CSV/JSON/reps again, after the Calibration changed.
    DataRewrite,
}

/// The one background job `AppState` may be driving at a time (task 20.5).
/// See the module doc comment for why this replaced three independent
/// `Option<Handle>` fields, and why `TrackingRunState` is *not* one of this
/// enum's fields.
pub enum Job {
    /// No background job is running.
    Idle,
    /// A tracking run is active or paused (by the user, or by the tracker's
    /// own `NeedsReseed`, which `tracking_run.session_state` — not this
    /// variant — distinguishes).
    Tracking {
        handle: TrackingHandle,
        paused: bool,
    },
    /// The unseeded pre-pass is searching the clip for the bar (see
    /// `proposal.rs`). `progress` is `(samples_done, samples_total)`, `None`
    /// until the first progress message. Cancelable; dropping the handle
    /// cancels it.
    FindingBar {
        handle: PrepassHandle,
        progress: Option<(u64, u64)>,
    },
    /// The auto-export (or per-rep-clip export) job is writing files.
    Exporting {
        handle: ExportHandle,
        kind: ExportKind,
    },
    /// The strategy benchmark (task 11.4) is running; `progress` is
    /// `(strategies_started, total)`, `None` until the first progress
    /// message arrives.
    Benchmarking {
        handle: BenchmarkHandle,
        progress: Option<(usize, usize)>,
    },
}

impl AppState {
    /// Reducer state of the (possibly finished) tracking run.
    pub fn tracking_run(&self) -> &TrackingRunState {
        &self.tracking_run
    }

    /// The completed bar path, once a run reached clean end-of-video.
    pub fn bar_path(&self) -> Option<&tracker_core::BarPath> {
        self.bar_path.as_ref()
    }

    /// User-editable tracking configuration.
    pub fn settings(&self) -> &super::TrackingSettings {
        &self.settings
    }

    /// Mutable access for the settings widgets, which bind egui controls
    /// directly to individual fields.
    pub fn settings_mut(&mut self) -> &mut super::TrackingSettings {
        &mut self.settings
    }

    /// Files the auto-export job has written this session.
    pub fn exported_files(&self) -> &[std::path::PathBuf] {
        &self.exported_files
    }

    /// Why data files or the overlay video of the current run were not saved.
    pub fn export_errors(&self) -> &[SaveError] {
        &self.export_errors
    }

    /// Why rep clips of the current run were not saved.
    pub fn clip_errors(&self) -> &[SaveError] {
        &self.clip_errors
    }

    /// Live rep count while a run is active.
    pub fn live_reps(&self) -> Option<usize> {
        self.live_reps
    }

    /// Live VBT HUD snapshot while a run is active (PLAN 13.6 / UI U2.2).
    pub fn live_summary(&self) -> Option<&crate::tracking::LiveSummary> {
        self.live_summary.as_ref()
    }

    /// Whether a tracking run is currently active or paused.
    pub fn is_tracking(&self) -> bool {
        matches!(self.job, Job::Tracking { .. })
    }

    /// Whether an export job (auto-export or rep-clip export) is currently
    /// writing files.
    pub fn is_exporting(&self) -> bool {
        matches!(self.job, Job::Exporting { .. })
    }

    /// Which kind of export job is currently running, if any.
    pub fn exporting_kind(&self) -> Option<ExportKind> {
        match self.job {
            Job::Exporting { kind, .. } => Some(kind),
            _ => None,
        }
    }

    /// Whether an active tracking run is currently paused waiting for a manual
    /// reseed. Gated on `is_tracking()` so a completed/stopped run never reads
    /// as awaiting reseed in Review.
    pub fn is_awaiting_reseed(&self) -> bool {
        self.is_tracking()
            && self.tracking_run.session_state == Some(tracker_core::SessionState::NeedsReseed)
    }

    /// Whether tracking is actively streaming frames (running and neither
    /// user-paused nor awaiting reseed).
    pub fn is_actively_tracking(&self) -> bool {
        self.is_tracking() && !self.is_paused() && !self.is_awaiting_reseed()
    }

    /// Whether manual timeline scrubbing / rep-clip transport controls are
    /// allowed (disabled while tracking is actively advancing frames).
    pub fn can_scrub(&self) -> bool {
        !self.is_actively_tracking()
    }

    /// Whether calibration mode/clicks are allowed (only when no tracking run
    /// is active).
    pub fn can_edit_calibration(&self) -> bool {
        !self.is_tracking()
    }

    /// Whether the strategy benchmark is currently running.
    pub fn is_benchmarking(&self) -> bool {
        matches!(self.job, Job::Benchmarking { .. })
    }

    /// Whether the user has paused the active tracking run (task 10.4) —
    /// distinct from `tracking_run.session_state == NeedsReseed`, which is
    /// the tracker itself pausing because it lost the object. `false`
    /// outside an active tracking run.
    pub fn is_paused(&self) -> bool {
        matches!(self.job, Job::Tracking { paused: true, .. })
    }

    /// How many of the matrix's strategies the active benchmark has started,
    /// and how many there are, for the side panel's progress display. `None` outside an
    /// active benchmark (including before its first progress message).
    pub fn benchmark_progress(&self) -> Option<(usize, usize)> {
        match &self.job {
            Job::Benchmarking { progress, .. } => *progress,
            _ => None,
        }
    }

    /// Whether the "Track" action should currently be available: a Seed
    /// must be placed, and no job already running.
    pub fn can_start_tracking(&self) -> bool {
        self.seed.is_some() && self.is_idle()
    }

    /// Spawns a background tracking run from the current Seed, using this
    /// module's default `TemplateTracker`/`TrackingSession` tuning. No-op if
    /// `can_start_tracking` is false.
    pub fn start_tracking(&mut self) {
        if !self.can_start_tracking() {
            return;
        }
        let Some(seed) = self.seed else { return };
        let tuning = self.settings.tuning();
        tracing::info!(
            video = %self.video_path.display(),
            seed_frame = seed.frame_index,
            x = seed.position.x,
            y = seed.position.y,
            strategy = %self.settings.describe(),
            "track started"
        );
        self.push_event(
            EventLevel::Info,
            format!(
                "tracking started: {} @ frame {}",
                self.settings.describe(),
                seed.frame_index
            ),
        );
        let handle = tracking::spawn_tracking(tracking::TrackingJob {
            video_path: self.video_path.clone(),
            width: self.metadata.display_width(),
            height: self.metadata.display_height(),
            fps_num: self.metadata.fps_num,
            fps_den: self.metadata.fps_den,
            seed_frame_index: seed.frame_index,
            seed_position: seed.position,
            tracker_config: tracking::tracker_config(tuning.clone()),
            session_config: tracking::session_config(tuning.clone()),
            tracker_selection: self.settings.tracker_selection,
            color_tracker_config: tracking::color_tracker_config(tuning),
        });
        self.job = Job::Tracking {
            handle,
            paused: false,
        };
        self.clear_run_outputs();
        self.tracking_run = TrackingRunState::started();
        self.note_run_start(seed);
        self.run_seed = Some((seed, self.suggested_tracker));
        // Disarm PlacingSeed / Calibrating so clicking or scrolling the video
        // during live tracking doesn't overwrite the seed or mutate tuning.
        self.mode = Mode::ViewOnly;
        // A fresh run has no results to show yet — flip the pill to Live
        // (task 13.1) so the toolbar reflects what's actually happening.
        self.display_mode = super::DisplayMode::Live;
    }

    /// Drains any pending messages from the active tracking worker,
    /// applying each to `tracking_run` and advancing the display frame to
    /// follow the latest tracked/interpolated position. Returns `true` if
    /// at least one message was processed (the caller should request a
    /// repaint). Once the run finishes (or errors), stores the completed
    /// `BarPath` (if any) and drops the worker handle.
    pub fn poll_tracking(&mut self) -> bool {
        let Job::Tracking { handle, .. } = &self.job else {
            return false;
        };
        let mut any = false;
        let mut finished = false;
        let mut entered_reseed = false;
        let messages = handle.drain();
        for msg in messages {
            any = true;
            if let Some(frame_index) = msg.video_frame_index() {
                // `metadata.frame_count` is the number of frame indices the
                // probe works out from the video's duration and frame rate
                // (`timeline::frame_count`), so it is an estimate: the
                // decoder can yield more. If tracking reports a frame past it
                // (PLAN 10.1), grow the known length to match, rather than
                // clamping the display frame to the too-small estimate, which
                // would freeze the video panel while the status text kept
                // climbing past it — the "runs past video end" symptom.
                let seen = frame_index + 1;
                if self.metadata.frame_count.unwrap_or(0) < seen {
                    self.metadata.frame_count = Some(seen);
                }
                self.set_frame(frame_index as i64);
            }
            let was_paused =
                self.tracking_run.session_state == Some(tracker_core::SessionState::NeedsReseed);
            if self.tracking_run.apply(msg) {
                finished = true;
            }
            let now_paused =
                self.tracking_run.session_state == Some(tracker_core::SessionState::NeedsReseed);
            if now_paused && !was_paused {
                entered_reseed = true;
                if !self.settings.auto_resume_on_loss {
                    // One-shot nudge into seed-placement mode so the user can
                    // click the barbell immediately (without toolbar forcing it
                    // on every render frame).
                    self.mode = Mode::PlacingSeed;
                    self.push_event(
                        EventLevel::Warn,
                        format!(
                            "tracking paused @ frame {}: object lost",
                            self.tracking_run.last_frame_index.unwrap_or_default()
                        ),
                    );
                }
            }
            // Task 10.8: live rep counter, thrown every
            // `LIVE_REP_RECOMPUTE_INTERVAL` processed frames. Cheap pure
            // math over the partial path, but still guarded: a failed
            // recompute (e.g. too few samples yet) just skips the update
            // rather than touching `tracking_run`/`tracking` — it must
            // never disturb the run itself.
            if self.tracking_run.should_recompute_live_hud() {
                if let Ok(timebase) =
                    tracker_core::Timebase::new(self.metadata.fps_num, self.metadata.fps_den)
                {
                    if let Some(summary) =
                        self.tracking_run
                            .live_summary(timebase, self.calibration, self.lift())
                    {
                        self.live_reps = Some(summary.completed_reps);
                        self.live_summary = Some(summary);
                    }
                }
            }
        }
        if !finished
            && entered_reseed
            && self.settings.auto_resume_on_loss
            && self.tracking_run.session_state == Some(tracker_core::SessionState::NeedsReseed)
        {
            // As `cli::run_track` does, so that a loss doesn't stall a full-video
            // GUI run forever awaiting manual clicks.
            self.search_on();
        }
        if finished {
            self.bar_path = self.tracking_run.bar_path.clone();
            self.job = Job::Idle;
            self.restore_run_seed();
            // The click a lost run waited for is no longer asked for.
            if self.mode.places_the_bar() {
                self.mode = Mode::ViewOnly;
            }
            if let Some(e) = &self.tracking_run.error {
                self.push_event(EventLevel::Error, format!("tracking error: {e}"));
            } else {
                self.push_event(
                    EventLevel::Info,
                    format!(
                        "tracking complete ({} frames)",
                        self.tracking_run.frames_processed
                    ),
                );
                if let Some(bar_path) = self.bar_path.clone() {
                    self.name_lift_from_path(bar_path.points());
                    let results = self.build_results(bar_path);
                    match &results.velocity {
                        Ok(v) => {
                            self.push_event(
                                EventLevel::Info,
                                format!(
                                    "reps detected: {} ({} velocity samples)",
                                    results.reps.len(),
                                    v.len()
                                ),
                            );
                        }
                        Err(e) => {
                            self.push_event(EventLevel::Warn, format!("velocity unavailable: {e}"));
                        }
                    }
                    self.start_export(&results);
                    self.set_results(results);
                    // Results just became available — flip the pill back
                    // (task 13.1) so the toolbar reflects the state a
                    // finished run naturally lands in.
                    self.display_mode = super::DisplayMode::Results;
                }
            }
        }
        any
    }

    /// Derives the Review-step results for a finished run, segmenting reps
    /// for the lift the user confirmed (`Unknown` -> eccentric-first, the
    /// pre-existing behaviour).
    pub(super) fn build_results(&self, bar_path: tracker_core::BarPath) -> SessionResults {
        SessionResults::build_for_lift(
            bar_path,
            self.calibration,
            self.tracking_run.reseed_count,
            self.run_lift(),
            self.tracking_run.plate_px,
        )
    }

    /// Whether the "Test strategies" button (task 11.4) should currently be
    /// available: a Seed must be placed, and no job already running.
    pub fn can_test_strategies(&self) -> bool {
        self.seed.is_some() && self.is_idle()
    }

    /// Spawns the background strategy benchmark (task 11.4): the fixed
    /// `bench::strategy_matrix` over a `bench::DEFAULT_COMPARE_FRAMES`-frame
    /// segment starting at the current Seed. No-op if
    /// `can_test_strategies` is false. Reuses the current settings' tuning
    /// as the shared baseline (patch/search radius etc); only the filter
    /// chain and tracker kind vary per strategy, same as the CLI `compare`
    /// subcommand.
    pub fn start_strategy_benchmark(&mut self) {
        if !self.can_test_strategies() {
            return;
        }
        let Some(seed) = self.seed else { return };
        let tuning = self.settings.tuning();
        let coast_limit = self.settings.coast_limit;
        let strategy_count = crate::bench::strategy_matrix().len();
        tracing::info!(
            video = %self.video_path.display(),
            seed_frame = seed.frame_index,
            strategy_count,
            "strategy benchmark started"
        );
        self.push_event(
            EventLevel::Info,
            format!(
                "strategy benchmark started @ frame {} ({strategy_count} strategies)",
                seed.frame_index
            ),
        );
        // dt (17.2) for the tracker's motion model; falls back to a
        // plausible 30fps if the reported fps is degenerate, same policy as
        // the CLI `compare` path (bench module).
        let dt = tracker_core::Timebase::new(self.metadata.fps_num, self.metadata.fps_den)
            .map(|tb| 1.0 / tb.fps())
            .unwrap_or(1.0 / 30.0);
        let handle = crate::bench::spawn_benchmark(
            self.video_path.clone(),
            self.metadata.display_width(),
            self.metadata.display_height(),
            seed.frame_index,
            seed.position,
            crate::bench::DEFAULT_COMPARE_FRAMES,
            self.metadata.fps_num,
            self.metadata.fps_den,
            dt,
            coast_limit,
            tuning,
        );
        self.job = Job::Benchmarking {
            handle,
            progress: Some((0, strategy_count)),
        };
        self.benchmark_rows = None;
        self.benchmark_tested = Some(self.tested_now());
    }

    /// Drains any pending messages from the active benchmark worker.
    /// Returns `true` if at least one message was processed (the caller
    /// should request a repaint), mirroring `poll_tracking`/`poll_export`'s
    /// shape.
    pub fn poll_benchmark(&mut self) -> bool {
        let Job::Benchmarking { handle, .. } = &self.job else {
            return false;
        };
        let mut any = false;
        let (messages, worker_gone) = handle.drain();
        for msg in messages {
            any = true;
            match msg {
                BenchmarkMessage::Progress {
                    strategy_index,
                    total,
                } => {
                    if let Job::Benchmarking { progress, .. } = &mut self.job {
                        *progress = Some((strategy_index, total));
                    }
                }
                BenchmarkMessage::Done(rows) => {
                    let winner_label =
                        crate::bench::recommend_viable(&rows).map(|i| rows[i].strategy.label());
                    let message = match &winner_label {
                        Some(label) => format!(
                            "strategy benchmark complete ({} strategies, winner: {label})",
                            rows.len()
                        ),
                        None => format!(
                            "strategy benchmark complete ({} strategies), none to recommend. {}",
                            rows.len(),
                            crate::bench::no_winner_reason(&rows)
                        ),
                    };
                    tracing::info!(
                        strategy_count = rows.len(),
                        winner = winner_label.as_deref(),
                        "strategy benchmark done"
                    );
                    self.benchmark_rows = Some(rows);
                    let message = if self.benchmark_is_stale() {
                        "strategy benchmark discarded: the seed or settings changed while \
                         it ran"
                            .to_string()
                    } else {
                        message
                    };
                    self.push_event(EventLevel::Info, message);
                    self.job = Job::Idle;
                }
                BenchmarkMessage::Error(e) => {
                    self.push_event(EventLevel::Error, format!("strategy benchmark error: {e}"));
                    self.job = Job::Idle;
                }
            }
        }
        // `Done` and `Error` have set the job idle by now.
        if worker_gone && self.is_benchmarking() {
            self.push_event(
                EventLevel::Error,
                "strategy benchmark error: the strategy test stopped unexpectedly",
            );
            self.job = Job::Idle;
            any = true;
        }
        any
    }

    /// Sends a reseed command to a paused tracking worker, using the
    /// current Seed, which `place_seed` has put on the frame the run paused
    /// at. No-op if there's no active worker awaiting reseed or no Seed.
    pub(super) fn resume_tracking(&mut self) {
        if !self.is_awaiting_reseed() {
            return;
        }
        let Some(seed) = self.seed else {
            return;
        };
        if let Job::Tracking { handle, paused } = &mut self.job {
            handle.reseed(seed.frame_index, seed.position);
            if *paused {
                handle.unpause();
                *paused = false;
            }
        }
        // Optimistically clear NeedsReseed immediately so a rapid second click
        // cannot queue a duplicate ReseedCommand and the next loss is detected
        // cleanly as a fresh transition.
        self.tracking_run.session_state = Some(tracker_core::SessionState::Tracking);
        self.mode = Mode::ViewOnly;
        self.push_event(
            EventLevel::Info,
            format!("resumed tracking @ frame {}", seed.frame_index),
        );
    }

    /// Lets a run that waits for a click on the lost bar go on without one: it
    /// looks around the last place the bar was seen at until it finds it or the
    /// video ends, and does not ask again before that. No-op if no run waits.
    pub fn search_on(&mut self) {
        if !self.is_awaiting_reseed() {
            return;
        }
        let Job::Tracking { handle, paused } = &mut self.job else {
            return;
        };
        handle.search_on();
        if *paused {
            handle.unpause();
            *paused = false;
        }
        self.tracking_run.session_state = Some(tracker_core::SessionState::Tracking);
        self.mode = Mode::ViewOnly;
        let frame = self.tracking_run.last_frame_index.unwrap_or_default();
        tracing::warn!(video_frame_index = frame, "bar lost: searching on");
        self.push_event(
            EventLevel::Warn,
            format!("bar lost, searching on @ frame {frame}"),
        );
    }

    // -- Task 10.4: session lifecycle controls -----------------------------
    //
    // User pain this fixes: "had to kill the app to run tracking twice".
    // Four run-time controls (Pause/Resume, Stop, Discard) plus two
    // Review-step controls (New session, Re-track) — the latter two stay in
    // `mod.rs` since they touch every concern at once. All go through the
    // worker's `ControlCommand` channel (`tracking.rs`) rather than being a
    // GUI-side illusion on top of a worker that keeps decoding underneath —
    // Pause genuinely blocks the worker's frame consumption, and Stop/
    // Discard tell it to stop at the next checkpoint (promptly: checked
    // before every frame read) rather than waiting for it to run to
    // completion. Every action is gated by a `can_*` predicate the toolbar
    // uses to enable/disable its buttons, and emits both a `tracing`
    // breadcrumb and an `AppEvent`.

    /// Whether Pause is currently available: an active run that isn't
    /// already paused (either by the user or by the tracker's own
    /// object-lost `NeedsReseed` state, which already halts consumption on
    /// its own and has its own Resume button in the toolbar).
    pub fn can_pause_tracking(&self) -> bool {
        self.is_tracking()
            && !self.is_paused()
            && self.tracking_run.session_state != Some(tracker_core::SessionState::NeedsReseed)
    }

    /// Pauses the active run: the worker stops consuming frames until
    /// `unpause_tracking` is called. No-op if `can_pause_tracking` is false.
    pub fn pause_tracking(&mut self) {
        if !self.can_pause_tracking() {
            return;
        }
        if let Job::Tracking { handle, paused } = &mut self.job {
            handle.pause();
            *paused = true;
        }
        tracing::info!("tracking paused (user)");
        self.push_event(EventLevel::Info, "tracking paused".to_string());
    }

    /// Whether Resume (from a user Pause, not a reseed) is currently
    /// available.
    pub fn can_unpause_tracking(&self) -> bool {
        self.is_tracking() && self.is_paused()
    }

    /// Resumes a user-paused run. No-op if `can_unpause_tracking` is false.
    pub fn unpause_tracking(&mut self) {
        if !self.can_unpause_tracking() {
            return;
        }
        if let Job::Tracking { handle, paused } = &mut self.job {
            handle.unpause();
            *paused = false;
        }
        tracing::info!("tracking resumed (user)");
        self.push_event(EventLevel::Info, "tracking resumed".to_string());
    }

    /// Whether Finish (task 15.4 rename of Stop) is currently available:
    /// any active (running, user-paused, or reseed-paused) run.
    pub fn can_stop_tracking(&self) -> bool {
        self.is_tracking()
    }

    /// Tells the worker to finish now, keeping whatever samples it has
    /// collected so far: the worker still sends a normal `Done`, so
    /// `poll_tracking` builds `SessionResults`/kicks off auto-export exactly
    /// as it would for a run that reached clean end-of-video — the run just
    /// lands in Review early, with partial results. No-op if
    /// `can_stop_tracking` is false.
    pub fn stop_tracking(&mut self) {
        if !self.can_stop_tracking() {
            return;
        }
        if let Job::Tracking { handle, paused } = &mut self.job {
            handle.stop();
            *paused = false;
        }
        tracing::info!("tracking finish requested (user)");
        self.push_event(
            EventLevel::Info,
            "finish requested: ending the run with results so far".to_string(),
        );
    }

    /// Whether Discard is currently available: same gate as Finish (any
    /// active run).
    pub fn can_discard_tracking(&self) -> bool {
        self.is_tracking()
    }

    /// Aborts the active run and throws away anything it collected: unlike
    /// `stop_tracking`, this never lands in Review — the worker is told to
    /// stop (same `ControlCommand::Stop`, so it still terminates promptly
    /// and its `FfmpegFrameSource` still gets dropped/killed) but its
    /// eventual `Done`/`Error` message is simply never read, since `self.job`
    /// is reset to `Job::Idle` here rather than left for `poll_tracking` to
    /// drain. The app is back before the run with the Seed intact — the user
    /// re-tracks from the same seed rather than re-placing it. No-op if
    /// `can_discard_tracking` is false.
    pub fn discard_tracking(&mut self) {
        if !self.can_discard_tracking() {
            return;
        }
        if let Job::Tracking { handle, .. } = &self.job {
            handle.stop();
        }
        self.job = Job::Idle;
        self.clear_run_outputs();
        self.restore_run_seed();
        self.mode = Mode::ViewOnly;
        self.display_mode = super::DisplayMode::Results;
        tracing::info!("tracking discarded (user)");
        self.push_event(EventLevel::Warn, "tracking discarded".to_string());
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::super::test_support::{
        card, dummy_tracking_handle, meta, one_rep_bar_path, paint, rendered_text, start_run,
        state_in_review, state_with_active_run, TempVideo,
    };
    use super::*;
    use crate::app::guidance::GuidanceAction;
    use crate::app::state::WorkflowStep;
    use crate::export_job::ExportMessage;
    use crate::tracking::{ReseedCommand, TrackingMessage};

    #[test]
    fn poll_tracking_done_populates_results_and_starts_export() {
        let video = super::super::test_support::TempVideo::new("populates");
        let mut state = AppState::new(video.path.clone(), meta(Some(30)));
        let (handle, tx) = tracking::TrackingHandle::for_test();
        state.job = Job::Tracking {
            handle,
            paused: false,
        };
        state.tracking_run = TrackingRunState::started();
        state.tracking_run.reseed_count = 1;
        tx.send(tracking::TrackingMessage::Done(one_rep_bar_path()))
            .unwrap();
        assert!(state.poll_tracking());
        assert!(!state.is_tracking());
        let results = state.results.as_ref().expect("results built by poll");
        assert_eq!(results.reps.len(), 1);
        assert_eq!(results.quality.reseed_count, 1);
        assert_eq!(results.quality.gap_count, 0, "the path has no gap");
        assert_eq!(state.current_step(), WorkflowStep::Review);
    }

    #[test]
    fn poll_tracking_done_segments_reps_for_the_confirmed_lift() {
        let video = super::super::test_support::TempVideo::new("segments");
        let mut state = AppState::new(video.path.clone(), meta(Some(30)));
        state.confirmed_lift = tracker_core::LiftType::Deadlift;
        let (handle, tx) = tracking::TrackingHandle::for_test();
        state.job = Job::Tracking {
            handle,
            paused: false,
        };
        state.tracking_run = TrackingRunState::started();
        tx.send(tracking::TrackingMessage::Done(
            super::super::test_support::deadlift_bar_path(),
        ))
        .unwrap();
        assert!(state.poll_tracking());
        let results = state.results.as_ref().expect("results built by poll");
        assert_eq!(results.reps.len(), 1, "{:?}", results.reps);
        assert_eq!(
            results.reps[0].order,
            tracker_core::PhaseOrder::ConcentricFirst
        );
    }

    // -- Task 10.4: session lifecycle controls ------------------------------

    /// A run started from a Seed on frame 3, paused and manually reseeded on
    /// frame 6. The worker never gets a video, so it only ever errors.
    fn reseeded_run() -> AppState {
        let mut state = AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta(Some(10)),
        );
        state.settings.auto_resume_on_loss = false;
        state.toggle_placing_seed();
        state.set_frame(3);
        state.place_seed(tracker_core::Point::new(5.0, 5.0));
        state.note_seed_suggestion(tracker_core::TrackerKind::Color);
        state.start_tracking();
        state.tracking_run.session_state = Some(tracker_core::SessionState::NeedsReseed);
        reseed_at(&mut state, 6);
        state.note_seed_suggestion(tracker_core::TrackerKind::Template);
        assert_eq!(state.seed.unwrap().frame_index, 6, "marker on the click");
        state
    }

    fn reseed_at(state: &mut AppState, frame: i64) {
        state.set_frame(frame);
        state.set_mode(Mode::PlacingSeed);
        state.place_seed(tracker_core::Point::new(20.0, 20.0));
    }

    fn poll_until_the_run_ends(state: &mut AppState) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while state.is_tracking() {
            assert!(std::time::Instant::now() < deadline, "worker never ended");
            state.poll_tracking();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    fn assert_run_seed_restored(state: &AppState) {
        let seed = state.seed.unwrap();
        assert_eq!(seed.frame_index, 3);
        assert_eq!(seed.position, tracker_core::Point::new(5.0, 5.0));
        assert_eq!(
            state.suggested_tracker(),
            Some(tracker_core::TrackerKind::Color)
        );
    }

    /// The tracker learns what was clicked. To search on is not a click, and says
    /// nothing about where the bar is.
    #[test]
    fn only_a_click_is_sent_as_one() {
        let mut state = state_with_active_run();
        let (_messages, from_worker) = std::sync::mpsc::channel();
        let (to_worker, commands) = std::sync::mpsc::channel();
        state.job = Job::Tracking {
            handle: TrackingHandle::from_channels(from_worker, to_worker),
            paused: false,
        };
        let lost_at = |state: &mut AppState, frame: u64| {
            state.tracking_run.session_state = Some(tracker_core::SessionState::NeedsReseed);
            state.tracking_run.last_frame_index = Some(frame);
        };
        state.search_on();
        lost_at(&mut state, 5);
        state.search_on();
        state.search_on();
        lost_at(&mut state, 6);
        reseed_at(&mut state, 6);

        let sent: Vec<_> = commands.try_iter().collect();
        let click = ReseedCommand::Click {
            video_frame_index: 6,
            position: tracker_core::Point::new(20.0, 20.0),
        };
        assert_eq!(sent, [ReseedCommand::SearchOn, click]);
    }

    #[test]
    fn a_click_on_the_lost_bar_goes_on_at_once_on_its_own_picture_only() {
        let mut state = state_with_active_run();
        state.tracking_run.session_state = Some(tracker_core::SessionState::NeedsReseed);
        state.tracking_run.last_frame_index = Some(6);
        let start = state.seed;

        // The worker goes on after the picture it stopped at, so the bar's
        // place on another one is of no use to it.
        reseed_at(&mut state, 4);
        assert!(state.is_awaiting_reseed());
        assert_eq!(state.current_frame, 6, "shown, to click there");
        assert_eq!(state.seed, start);

        reseed_at(&mut state, 6);
        assert!(!state.is_awaiting_reseed());
        assert!(state.is_actively_tracking());
        assert_eq!(state.mode, Mode::ViewOnly);
        assert_eq!(state.seed.unwrap().frame_index, 6);
    }

    #[test]
    fn discard_after_a_reseed_restores_the_seed_the_run_started_from() {
        let mut state = reseeded_run();
        state.discard_tracking();
        assert_run_seed_restored(&state);
    }

    #[test]
    fn end_of_run_restores_the_starting_seed_and_a_later_seed_wins() {
        let mut state = reseeded_run();
        poll_until_the_run_ends(&mut state);
        assert_run_seed_restored(&state);

        reseed_at(&mut state, 8);
        state.start_tracking();
        poll_until_the_run_ends(&mut state);
        assert_eq!(state.seed.unwrap().frame_index, 8);
    }

    #[test]
    fn pause_tracking_sets_paused_flag_and_is_gated_on_an_active_unpaused_run() {
        let mut state = AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta(Some(10)),
        );
        assert!(!state.can_pause_tracking());
        state.pause_tracking();
        assert!(!state.is_paused(), "no active run: pause must be a no-op");

        let mut state = state_with_active_run();
        assert!(state.can_pause_tracking());
        state.pause_tracking();
        assert!(state.is_paused());
        assert!(!state.can_pause_tracking(), "already paused");
        assert!(state.can_unpause_tracking());
    }

    #[test]
    fn pause_is_unavailable_while_the_tracker_itself_is_paused_for_reseed() {
        let mut state = state_with_active_run();
        state.tracking_run.session_state = Some(tracker_core::SessionState::NeedsReseed);
        assert!(
            !state.can_pause_tracking(),
            "NeedsReseed already halts consumption; the reseed flow owns Resume, not Pause"
        );
    }

    #[test]
    fn unpause_tracking_clears_paused_flag() {
        let mut state = state_with_active_run();
        state.pause_tracking();
        assert!(state.is_paused());
        state.unpause_tracking();
        assert!(!state.is_paused());
        assert!(!state.can_unpause_tracking());
    }

    #[test]
    fn stop_tracking_is_gated_on_an_active_run_and_pushes_an_event() {
        let mut state = AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta(Some(10)),
        );
        assert!(!state.can_stop_tracking());
        state.stop_tracking();
        assert!(
            state.events.is_empty(),
            "no active run: stop must be a no-op"
        );

        let mut state = state_with_active_run();
        assert!(state.can_stop_tracking());
        state.stop_tracking();
        let event = state.events.back().unwrap();
        assert!(event.message.contains("finish requested"));
        // Finish is a request to the worker, not an immediate teardown: the
        // handle/tracking_run stay in place until the worker's `Done`
        // arrives via `poll_tracking`, same as a clean-EOF finish.
        assert!(state.is_tracking());
    }

    #[test]
    fn discard_tracking_tears_down_the_run_but_keeps_the_seed_and_arms_no_click() {
        let mut state = state_with_active_run();
        state.calibration = tracker_core::Calibration::new(
            tracker_core::Point::new(0.0, 0.0),
            tracker_core::Point::new(100.0, 0.0),
            1.0,
        )
        .ok();
        let seed_before = state.seed;

        assert!(state.can_discard_tracking());
        state.discard_tracking();

        assert!(!state.is_tracking());
        assert!(!state.tracking_run.running);
        assert!(state.bar_path.is_none());
        assert!(state.results.is_none());
        assert!(!state.is_paused());
        assert_eq!(state.mode, Mode::ViewOnly);
        // The whole point: seed survives so the user re-tracks without
        // re-placing it.
        assert_eq!(state.seed, seed_before);
        assert!(state.seed.is_some());
        // Calibration is untouched by Discard too.
        assert!(state.calibration.is_some());
        assert!(
            state.live_summary().is_none(),
            "discard must clear stale live HUD metrics"
        );
        assert_eq!(
            state.display_mode(),
            crate::app::DisplayMode::Results,
            "discard must return side panel from Live back to setup view"
        );
        let event = state.events.back().unwrap();
        assert_eq!(event.level, EventLevel::Warn);
        assert!(event.message.contains("discarded"));
    }

    #[test]
    fn start_tracking_disarms_seed_and_calibration_modes() {
        let mut state = AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta(Some(10)),
        );
        state.toggle_placing_seed();
        state.place_seed(tracker_core::Point::new(1.0, 1.0));
        state.toggle_placing_seed();
        assert_eq!(state.mode(), Mode::PlacingSeed);
        state.start_tracking();
        assert_eq!(state.mode(), Mode::ViewOnly);
    }

    #[test]
    fn auto_resume_on_loss_defaults_to_true_and_continue_is_gated_on_needs_reseed() {
        let mut state = state_with_active_run();
        assert!(state.settings().auto_resume_on_loss);
        let events = state.events.len();
        state.search_on();
        assert_eq!(state.events.len(), events, "not paused for reseed yet");
        state
            .tracking_run
            .apply(tracking::TrackingMessage::Progress {
                video_frame_index: 5,
                position: tracker_core::Point::new(12.0, 34.0),
                source: tracker_core::Source::Tracked,
                state: tracker_core::SessionState::Tracking,
            });
        state
            .tracking_run
            .apply(tracking::TrackingMessage::Progress {
                video_frame_index: 10,
                position: tracker_core::Point::new(15.0, 40.0),
                source: tracker_core::Source::Interpolated,
                state: tracker_core::SessionState::NeedsReseed,
            });
        assert!(state.is_awaiting_reseed());
        state.set_mode(Mode::PlacingSeed);
        state.search_on();
        assert_eq!(state.mode(), Mode::ViewOnly);
        assert!(
            !state.is_awaiting_reseed(),
            "continuing must immediately clear NeedsReseed to prevent duplicate reseeds"
        );
        assert!(state
            .events
            .back()
            .unwrap()
            .message
            .contains("searching on @ frame 10"));
    }

    /// A bar that stays lost is lost once, however long the run looks for it.
    #[test]
    fn a_long_loss_is_one_entry_everywhere() {
        let mut state = state_with_active_run();
        assert!(state.settings().auto_resume_on_loss, "the default");
        let tx = start_run(&mut state);
        let told = |frame, source, session| TrackingMessage::Progress {
            video_frame_index: frame,
            position: tracker_core::Point::new(1.0, 1.0),
            source,
            state: session,
        };
        use tracker_core::{SessionState as S, Source::Interpolated, Source::Tracked};
        tx.send(told(4, Tracked, S::Tracking)).unwrap();
        for frame in 5..=60 {
            let waits = if frame == 10 {
                S::NeedsReseed
            } else {
                S::Tracking
            };
            tx.send(told(frame, Interpolated, waits)).unwrap();
            state.poll_tracking();
            assert!(!state.is_awaiting_reseed(), "goes on by itself");
        }
        let run = &state.tracking_run;
        assert_eq!((run.gap_count, run.reseed_count), (1, 1));
        assert_eq!(state.lost_moments(), [5]);
        let warnings = state.events.iter();
        let warnings: Vec<_> = warnings.filter(|e| e.level == EventLevel::Warn).collect();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].message.contains("searching on @ frame 10"));
    }

    #[test]
    fn start_tracking_from_review_clears_previous_results_and_export_errors() {
        let mut state = state_in_review();
        state.export_errors.push(SaveError::other("previous error"));
        assert!(state.results.is_some());
        state.start_tracking();
        assert!(state.results.is_none());
        assert!(state.export_errors().is_empty());
        assert!(state.is_tracking());
    }

    #[test]
    fn finish_while_needs_reseed_does_not_leave_review_stuck_awaiting_reseed() {
        let mut state = state_with_active_run();
        state.tracking_run.session_state = Some(tracker_core::SessionState::NeedsReseed);
        assert!(state.is_awaiting_reseed());
        // Simulate worker finishing (job returns to Idle).
        state.job = Job::Idle;
        assert!(!state.is_awaiting_reseed());
    }

    #[test]
    fn a_run_finished_while_the_bar_is_lost_leaves_no_click_armed() {
        let video = TempVideo::new("finished-while-lost");
        let mut state = AppState::new(video.path.clone(), meta(Some(30)));
        state.toggle_placing_seed();
        state.place_seed(tracker_core::Point::new(1.0, 1.0));
        state.settings.auto_resume_on_loss = false;
        let tx = start_run(&mut state);
        let lost = TrackingMessage::Progress {
            video_frame_index: 21,
            position: tracker_core::Point::new(1.0, 1.0),
            source: tracker_core::Source::Interpolated,
            state: tracker_core::SessionState::NeedsReseed,
        };
        tx.send(lost).unwrap();
        state.poll_tracking();
        assert!(state.click_places_the_bar(), "the click it waits for");
        state.stop_tracking();
        tx.send(TrackingMessage::Done(one_rep_bar_path())).unwrap();
        state.poll_tracking();
        assert!(state.results.is_some());
        assert!(!state.click_places_the_bar());
        assert_ne!(card(&mut state).title, "Click the end of your bar");
    }

    #[test]
    fn the_card_reports_exporting_and_export_errors_honestly() {
        let mut state = state_in_review();
        state.choose_lift(tracker_core::LiftType::Squat);
        assert_eq!(card(&mut state).title, "1 rep in 0.7 s");

        // While a rep-clip export job is still running, the panel must say
        // "Exporting rep clips", not prematurely claim that it is done.
        state.start_rep_clip_export();
        assert!(state.is_exporting());
        assert_eq!(state.exporting_kind(), Some(ExportKind::RepClips));
        assert_eq!(card(&mut state).title, "Saving your files");
        let texts = rendered_text(&mut state);
        assert!(
            texts.iter().any(|t| t.contains("Exporting rep clips")),
            "{texts:?}"
        );

        // Once idle with an export error, surface the error directly.
        state.job = Job::Idle;
        state.export_errors.push(SaveError::other("disk full"));
        let told = card(&mut state);
        assert_eq!(told.title, "The files were not saved");
        assert_eq!(told.technical.as_deref(), Some("disk full"));
    }

    #[test]
    fn discard_tracking_is_a_noop_without_an_active_run() {
        let mut state = AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta(Some(10)),
        );
        assert!(!state.can_discard_tracking());
        state.discard_tracking();
        assert!(state.events.is_empty());
    }

    // -- Task 10.8: live rep counter -----------------------------------------

    #[test]
    fn poll_tracking_updates_live_reps_every_30_processed_frames() {
        let mut state = AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta(Some(200)),
        );
        state.job = Job::Tracking {
            handle: dummy_tracking_handle(),
            paused: false,
        };
        state.tracking_run = TrackingRunState::started();
        assert!(state.live_reps.is_none());

        // Feed a one-rep descent/ascent shape directly through the reducer
        // the way `poll_tracking` would (mirrors `state_with_active_run`'s
        // approach of driving `tracking_run` without a real worker thread).
        for i in 0..=10u64 {
            state
                .tracking_run
                .apply(tracking::TrackingMessage::Progress {
                    video_frame_index: i,
                    position: tracker_core::Point::new(0.0, i as f64 * 10.0),
                    source: tracker_core::Source::Tracked,
                    state: tracker_core::SessionState::Tracking,
                });
        }
        for i in 11..=20u64 {
            state
                .tracking_run
                .apply(tracking::TrackingMessage::Progress {
                    video_frame_index: i,
                    position: tracker_core::Point::new(0.0, (20 - i) as f64 * 10.0),
                    source: tracker_core::Source::Tracked,
                    state: tracker_core::SessionState::Tracking,
                });
        }
        // Not yet a multiple of 30: no recompute triggered by the reducer
        // alone (this test drives the reducer directly rather than through
        // `poll_tracking`'s channel drain, so replicate its throttle call
        // here too).
        if state.tracking_run.should_recompute_live_reps() {
            let tb = tracker_core::Timebase::new(30, 1).unwrap();
            if let Some(count) = state.tracking_run.live_rep_count(
                tb,
                state.calibration,
                tracker_core::LiftType::Unknown,
            ) {
                state.live_reps = Some(count);
            }
        }
        assert!(
            state.live_reps.is_none(),
            "20 frames processed: not yet a multiple of 30"
        );

        for i in 21..=29u64 {
            state
                .tracking_run
                .apply(tracking::TrackingMessage::Progress {
                    video_frame_index: i,
                    position: tracker_core::Point::new(0.0, 0.0),
                    source: tracker_core::Source::Tracked,
                    state: tracker_core::SessionState::Tracking,
                });
        }
        assert!(state.tracking_run.should_recompute_live_reps());
        let tb = tracker_core::Timebase::new(30, 1).unwrap();
        let count = state
            .tracking_run
            .live_rep_count(tb, state.calibration, tracker_core::LiftType::Unknown)
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn live_reps_resets_when_a_new_run_starts() {
        let mut state = AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta(Some(10)),
        );
        state.live_reps = Some(3);
        state.toggle_placing_seed();
        state.place_seed(tracker_core::Point::new(1.0, 1.0));
        state.start_tracking();
        assert!(state.live_reps.is_none());
    }

    // -- Task 20.5: `Job` mutual exclusion -----------------------------------

    #[test]
    fn starting_tracking_while_tracking_is_already_active_is_a_noop() {
        let mut state = state_with_active_run();
        assert!(state.is_tracking());
        // `can_start_tracking` is false while a run is active, so a second
        // `start_tracking` call must not spawn a second worker / clobber the
        // existing `Job::Tracking`.
        state.start_tracking();
        assert!(state.is_tracking());
    }

    #[test]
    fn starting_a_benchmark_while_tracking_is_active_is_rejected() {
        let mut state = state_with_active_run();
        assert!(!state.can_test_strategies());
        state.start_strategy_benchmark();
        // The `Job` enum makes this structurally impossible to observe as a
        // "both running" state even if the guard were bypassed: `self.job`
        // can only ever hold one variant at a time.
        assert!(state.is_tracking());
        assert!(!state.is_benchmarking());
    }

    #[test]
    fn job_is_idle_by_default_and_exactly_one_variant_active_at_a_time() {
        let state = AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta(Some(10)),
        );
        assert!(matches!(state.job, Job::Idle));
        assert!(!state.is_tracking());
        assert!(!state.is_exporting());
        assert!(!state.is_benchmarking());
    }

    #[test]
    fn discard_tracking_returns_the_job_to_idle_not_a_dangling_handle() {
        let mut state = state_with_active_run();
        state.discard_tracking();
        assert!(matches!(state.job, Job::Idle));
    }

    #[test]
    fn poll_tracking_done_leaves_the_job_exporting_not_still_tracking() {
        // `poll_tracking`'s finished branch resets `job` to `Idle` before
        // `start_export` sets it to `Exporting` — if that ordering were
        // reversed (or skipped), the job would still read as `Tracking`, or
        // `start_export` would silently clobber a live tracking handle. Both
        // are exactly the illegal-overlap states `Job` exists to rule out.
        let video = super::super::test_support::TempVideo::new("exporting");
        let mut state = AppState::new(video.path.clone(), meta(Some(30)));
        state.tracking_run = TrackingRunState::started();
        state.tracking_run.gap_count = 0;
        let bar_path = one_rep_bar_path();
        state.tracking_run.bar_path = Some(bar_path.clone());
        let finished = state
            .tracking_run
            .apply(tracking::TrackingMessage::Done(bar_path));
        assert!(finished);
        // Mirror `poll_tracking`'s finished branch exactly (same order this
        // module's `poll_tracking` uses): job -> Idle, then, once results
        // build successfully, `start_export` flips it to `Exporting`.
        state.bar_path = state.tracking_run.bar_path.clone();
        state.job = Job::Idle;
        assert!(!state.is_tracking(), "job must be Idle, not still Tracking");
        let results = SessionResults::build(state.bar_path.clone().unwrap(), state.calibration, 0);
        state.start_export(&results);
        assert!(state.is_exporting());
        assert!(
            !state.is_tracking(),
            "tracking and exporting are mutually exclusive"
        );
    }

    #[test]
    fn auto_export_remembers_the_calibration_it_wrote() {
        let mut state = state_in_review();
        let results = state.results.clone().unwrap();
        state.start_export(&results);
        assert!(!state.exports_are_stale());

        state.toggle_calibrating();
        state.place_calibration_point(tracker_core::Point::new(0.0, 0.0));
        state.place_calibration_point(tracker_core::Point::new(100.0, 0.0));
        state.set_calibration_length(0.5);
        assert!(state.exports_are_stale());
        // Back to the exported calibration: nothing is out of date.
        state.set_calibration_length(1.0);
        assert!(!state.exports_are_stale());
    }

    // -- One job at a time -------------------------------------------------

    /// Asks for every job-starting action, and for New session, while another
    /// job runs: none may be offered, and none may replace the running one.
    fn assert_nothing_else_can_start(state: &mut AppState) {
        let running = std::mem::discriminant(&state.job);
        let kind = state.exporting_kind();
        assert!(!state.can_start_tracking(), "Track");
        assert!(!state.can_test_strategies(), "Test strategies");
        assert!(!state.can_start_new_session(), "New session");
        assert!(!state.can_retrack(), "Re-track");
        assert!(!state.can_export_rep_clips(), "Export all rep clips");

        state.start_tracking();
        state.start_strategy_benchmark();
        state.retrack();
        state.start_rep_clip_export();
        state.start_new_session();

        assert_eq!(std::mem::discriminant(&state.job), running);
        assert_eq!(state.exporting_kind(), kind);
        assert!(state.seed.is_some() && state.results.is_some());
    }

    fn poll_until_idle(state: &mut AppState) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !matches!(state.job, Job::Idle) {
            assert!(std::time::Instant::now() < deadline, "job never ended");
            state.poll_export();
            state.poll_benchmark();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    fn assert_everything_can_start(state: &AppState) {
        assert!(state.can_start_tracking());
        assert!(state.can_test_strategies());
        assert!(state.can_start_new_session());
        assert!(state.can_retrack());
        assert!(state.can_export_rep_clips());
    }

    #[test]
    fn an_auto_export_blocks_every_other_job_until_it_finishes() {
        let mut state = state_in_review();
        let results = state.results.clone().unwrap();
        state.start_export(&results);
        assert_nothing_else_can_start(&mut state);
        poll_until_idle(&mut state);
        assert_everything_can_start(&state);
    }

    #[test]
    fn a_rep_clip_export_blocks_every_other_job_until_it_finishes() {
        let mut state = state_in_review();
        state.start_rep_clip_export();
        assert_nothing_else_can_start(&mut state);
        poll_until_idle(&mut state);
        assert_everything_can_start(&state);
    }

    #[test]
    fn a_strategy_benchmark_blocks_every_other_job_until_it_finishes() {
        let mut state = state_in_review();
        state.start_strategy_benchmark();
        assert_nothing_else_can_start(&mut state);
        poll_until_idle(&mut state);
        assert_everything_can_start(&state);
    }

    /// Hovers `button` and expects to read that it waits for the export.
    fn assert_hover_says_it_waits(button: &str, mut draw: impl FnMut(&egui::Context)) {
        const WHY: &str = "available when the export finishes";
        let ctx = egui::Context::default();
        ctx.style_mut(|s| {
            s.interaction.tooltip_delay = 0.0;
            s.interaction.show_tooltips_only_when_still = false;
        });
        paint(&ctx, &mut draw, vec![]);
        let painted = paint(&ctx, &mut draw, vec![]);
        let (_, at) = painted
            .iter()
            .find(|(text, _)| text == button)
            .unwrap_or_else(|| panic!("no {button:?} in {painted:?}"));
        paint(&ctx, &mut draw, vec![egui::Event::PointerMoved(*at)]);
        paint(&ctx, &mut draw, vec![]);
        let painted = paint(&ctx, &mut draw, vec![]);
        assert!(
            painted.iter().any(|(text, _)| text == WHY),
            "{button}: {painted:?}"
        );
    }

    fn state_exporting_clips() -> AppState {
        let mut state = state_in_review();
        state.start_rep_clip_export();
        state
    }

    #[test]
    fn the_toolbar_keeps_its_review_buttons_during_an_export_and_says_why_they_wait() {
        for button in ["Track", "Re-track", "New session"] {
            let mut app = crate::app::TrackerApp::empty();
            app.state = Some(state_exporting_clips());
            assert_hover_says_it_waits(button, |ctx| crate::app::toolbar::show(ctx, &mut app));
        }
    }

    #[test]
    fn test_strategies_says_why_it_waits() {
        let mut state = state_exporting_clips();
        assert_hover_says_it_waits("Test strategies", |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                crate::app::settings_section::strategy_benchmark_section(ui, &mut state);
            });
        });
    }

    #[test]
    fn export_all_rep_clips_says_why_it_waits() {
        let mut state = state_exporting_clips();
        assert_hover_says_it_waits("Export all rep clips", |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                crate::app::results::rep_table(ui, &mut state);
            });
        });
    }

    // -- A worker that dies without saying so --------------------------------

    /// The receiving end of a channel whose worker thread sent `messages` and
    /// then ended.
    fn from_ended_worker<T: Send + 'static>(messages: Vec<T>) -> std::sync::mpsc::Receiver<T> {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for message in messages {
                tx.send(message).expect("the receiver is alive");
            }
        })
        .join()
        .expect("the worker");
        rx
    }

    fn state_exporting(messages: Vec<ExportMessage>) -> AppState {
        let mut state = state_in_review();
        state.job = Job::Exporting {
            handle: ExportHandle::from_receiver(from_ended_worker(messages)),
            kind: ExportKind::Auto,
        };
        state
    }

    fn state_benchmarking(messages: Vec<BenchmarkMessage>) -> AppState {
        let mut state = state_in_review();
        state.job = Job::Benchmarking {
            handle: BenchmarkHandle::from_receiver(from_ended_worker(messages)),
            progress: Some((0, 6)),
        };
        state
    }

    fn errors(state: &AppState) -> Vec<&str> {
        state
            .events
            .iter()
            .filter(|e| e.level == EventLevel::Error)
            .map(|e| e.message.as_str())
            .collect()
    }

    #[test]
    fn an_export_worker_that_dies_is_reported_and_unlocks_the_session() {
        let written = PathBuf::from("x.csv");
        let mut state = state_exporting(vec![ExportMessage::Written(written.clone())]);
        assert!(state.poll_export(), "the UI must repaint");
        assert_eq!(state.exported_files(), [written], "queued messages first");
        assert_eq!(
            state.export_errors(),
            [SaveError::other("the export stopped unexpectedly")]
        );
        assert_eq!(
            errors(&state),
            ["export failed: the export stopped unexpectedly"]
        );
        assert_everything_can_start(&state);
    }

    #[test]
    fn an_export_that_finishes_before_its_worker_ends_is_not_an_error() {
        let mut state = state_exporting(vec![ExportMessage::Done]);
        state.poll_export();
        assert!(state.export_errors().is_empty());
        assert!(errors(&state).is_empty());
        assert_everything_can_start(&state);
    }

    #[test]
    fn a_benchmark_worker_that_dies_is_reported_and_unlocks_the_session() {
        let mut state = state_benchmarking(vec![BenchmarkMessage::Progress {
            strategy_index: 2,
            total: 6,
        }]);
        assert!(state.poll_benchmark(), "the UI must repaint");
        assert_eq!(
            errors(&state),
            ["strategy benchmark error: the strategy test stopped unexpectedly"]
        );
        assert_everything_can_start(&state);
    }

    #[test]
    fn a_benchmark_that_finishes_before_its_worker_ends_is_not_an_error() {
        let mut state = state_benchmarking(vec![BenchmarkMessage::Done(Vec::new())]);
        state.poll_benchmark();
        assert!(errors(&state).is_empty());
        assert!(state.benchmark_rows().is_some());
        assert_everything_can_start(&state);
    }

    /// A run from the Seed `(5, 5)` on frame 3 whose worker sent `messages`
    /// and then ended.
    fn state_tracking(messages: Vec<TrackingMessage>) -> AppState {
        let mut state = state_with_active_run();
        state.job = Job::Tracking {
            handle: TrackingHandle::from_receiver(from_ended_worker(messages)),
            paused: false,
        };
        state
    }

    #[test]
    fn a_tracking_worker_that_dies_is_reported_and_unlocks_the_session() {
        let mut state = state_tracking(vec![TrackingMessage::Progress {
            video_frame_index: 4,
            position: tracker_core::Point::new(6.0, 6.0),
            source: tracker_core::Source::Tracked,
            state: tracker_core::SessionState::Tracking,
        }]);

        assert!(state.poll_tracking(), "the UI must repaint");

        assert_eq!(
            state.tracking_run.frames_processed, 1,
            "queued messages first"
        );
        assert_eq!(
            errors(&state),
            ["tracking error: the tracking run stopped unexpectedly"]
        );
        assert_eq!(
            state.tracking_run.status_line(),
            "tracking error: the tracking run stopped unexpectedly"
        );
        assert!(state.bar_path.is_none(), "as after any tracking error");
        assert_eq!(state.seed.unwrap().frame_index, 3);
        assert!(state.is_idle() && state.can_start_tracking() && state.can_test_strategies());
    }

    #[test]
    fn a_tracking_run_that_finishes_before_its_worker_ends_is_not_an_error() {
        let mut state = state_tracking(vec![TrackingMessage::Done(one_rep_bar_path())]);
        state.poll_tracking();
        assert!(errors(&state).is_empty());
        assert!(state.tracking_run.error.is_none());
        assert!(state.bar_path.is_some());
    }

    #[test]
    fn the_card_does_not_offer_track_while_a_strategy_test_runs() {
        let mut state = AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta(Some(10)),
        );
        state.toggle_placing_seed();
        state.place_seed(tracker_core::Point::new(1.0, 1.0));
        state.set_mode(Mode::ViewOnly);
        state.choose_lift(tracker_core::LiftType::Squat);
        state.start_strategy_benchmark();
        let offers_track = |state: &mut AppState| {
            let mut buttons = card(state).buttons.into_iter();
            buttons.any(|(_, action)| action == GuidanceAction::Track)
        };
        assert!(!offers_track(&mut state));
        assert_eq!(
            card(&mut state).text,
            "You can track the set when the test ends."
        );

        poll_until_idle(&mut state);
        assert!(offers_track(&mut state));
    }
}
