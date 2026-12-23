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
use crate::compare::{BenchmarkHandle, BenchmarkMessage};
use crate::export_job::{self, ExportHandle, ExportMessage};
use crate::tracking::{self, TrackingHandle, TrackingRunState};

/// Distinguishes automatic full-run exports (CSV/JSON/overlay) from manual
/// per-rep clip exports so UI progress copy matches the active job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportKind {
    Auto,
    RepClips,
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
    /// User-editable tracking configuration.
    pub fn settings(&self) -> &super::TrackingSettings {
        &self.settings
    }

    /// Mutable access for the settings widgets, which bind egui controls
    /// directly to individual fields.
    pub fn settings_mut(&mut self) -> &mut super::TrackingSettings {
        &mut self.settings
    }

    /// Rows of the finished benchmark, if one has completed.
    pub fn benchmark_rows(&self) -> Option<&Vec<crate::compare::BenchmarkRow>> {
        self.benchmark_rows.as_ref()
    }

    /// Files the auto-export job has written this session.
    pub fn exported_files(&self) -> &[std::path::PathBuf] {
        &self.exported_files
    }

    /// Errors reported by the current run's export job, if any.
    pub fn export_errors(&self) -> &[String] {
        &self.export_errors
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

    /// Whether seed placement mode/clicks are allowed (allowed outside active
    /// tracking, or while paused awaiting a manual reseed).
    pub fn can_edit_seed(&self) -> bool {
        !self.is_tracking() || self.is_awaiting_reseed()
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

    /// How many of the 6 strategies the active benchmark has started
    /// (`0..=6`), for the side panel's progress display. `None` outside an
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
                        self.tracking_run.live_summary(timebase, self.calibration)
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
            // Mirror `cli::run_track`'s recovery loop so brief blurs/occlusions
            // don't stall a full-video GUI run forever awaiting manual clicks.
            self.auto_resume_from_last_tracked("auto-resumed");
        }
        if finished {
            self.bar_path = self.tracking_run.bar_path.clone();
            self.job = Job::Idle;
            self.restore_run_seed();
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
                    let results = SessionResults::build(
                        bar_path,
                        self.calibration,
                        self.tracking_run.reseed_count,
                    );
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

    /// Whether the "Test strategies" button (task 11.4) should currently be
    /// available: a Seed must be placed, and no job already running.
    pub fn can_test_strategies(&self) -> bool {
        self.seed.is_some() && self.is_idle()
    }

    /// Spawns the background strategy benchmark (task 11.4): the fixed
    /// 6-strategy matrix over a `compare::DEFAULT_COMPARE_FRAMES`-frame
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
        let strategy_count = crate::compare::strategy_matrix().len();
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
        // the CLI `compare` path (compare.rs).
        let dt = tracker_core::Timebase::new(self.metadata.fps_num, self.metadata.fps_den)
            .map(|tb| 1.0 / tb.fps())
            .unwrap_or(1.0 / 30.0);
        let handle = crate::compare::spawn_benchmark(
            self.video_path.clone(),
            self.metadata.display_width(),
            self.metadata.display_height(),
            seed.frame_index,
            seed.position,
            crate::compare::DEFAULT_COMPARE_FRAMES,
            self.metadata.fps_num,
            self.metadata.fps_den,
            dt,
            coast_limit,
            tuning,
        );
        self.job = Job::Benchmarking {
            handle,
            progress: Some((0, 6)),
        };
        self.benchmark_rows = None;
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
                    let winner_label = crate::compare::recommend(
                        &rows.iter().map(|r| r.metrics).collect::<Vec<_>>(),
                    )
                    .map(|i| rows[i].strategy.label());
                    let message = match &winner_label {
                        Some(label) => format!(
                            "strategy benchmark complete ({} strategies, winner: {label})",
                            rows.len()
                        ),
                        None => format!("strategy benchmark complete ({} strategies)", rows.len()),
                    };
                    tracing::info!(
                        strategy_count = rows.len(),
                        winner = winner_label.as_deref(),
                        "strategy benchmark done"
                    );
                    self.push_event(EventLevel::Info, message);
                    self.benchmark_rows = Some(rows);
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

    /// Applies the benchmarked winner's filter chain + tracker kind to
    /// `self.settings` ("Apply winner" button, task 11.4). No-op if there
    /// are no benchmark results yet. Mirrors `TrackingSettings::default`'s
    /// gaussian-then-median fixed order: a strategy is always exactly one
    /// filter (or none), so at most one of `gaussian_enabled`/
    /// `median_enabled` is ever set true here.
    pub fn apply_benchmark_winner(&mut self) {
        let Some(rows) = &self.benchmark_rows else {
            return;
        };
        let metrics: Vec<crate::compare::StrategyMetrics> =
            rows.iter().map(|r| r.metrics).collect();
        let Some(winner_index) = crate::compare::recommend(&metrics) else {
            return;
        };
        let winner = rows[winner_index].strategy;
        self.settings.tracker_selection = winner.tracker;
        self.settings.gaussian_enabled = false;
        self.settings.median_enabled = false;
        match winner.filter {
            crate::compare::FilterKind::None => {}
            crate::compare::FilterKind::Gaussian1_5 => {
                self.settings.gaussian_enabled = true;
                self.settings.gaussian_sigma = 1.5;
            }
            crate::compare::FilterKind::Median3 => {
                self.settings.median_enabled = true;
                self.settings.median_k = 3;
            }
        }
        self.push_event(
            EventLevel::Info,
            format!("applied benchmark winner: {}", winner.label()),
        );
    }

    /// Kicks off the background auto-export job for a just-finished run
    /// (task 10.3): overlay MP4 + CSV/JSON/reps exports, written next to
    /// the source video. Fire-and-forget from the caller's perspective —
    /// progress/errors surface as events via `poll_export`.
    fn start_export(&mut self, results: &SessionResults) {
        let job = export_job::ExportJob {
            video_path: self.video_path.clone(),
            width: self.metadata.display_width(),
            height: self.metadata.display_height(),
            fps_num: self.metadata.fps_num,
            fps_den: self.metadata.fps_den,
            bar_path: results.bar_path.clone(),
            calibration: self.calibration,
            velocity: results.velocity.as_ref().ok().cloned(),
            metrics: results.metrics.clone(),
            reps: results.reps.clone(),
        };
        self.exported_files.clear();
        self.export_errors.clear();
        self.exported_calibration = self.calibration;
        self.push_event(EventLevel::Info, "auto-export started".to_string());
        self.job = Job::Exporting {
            handle: export_job::spawn_export(job),
            kind: ExportKind::Auto,
        };
    }

    /// Drains any pending messages from the active export job, applying
    /// each as an event. Returns `true` if at least one message was
    /// processed (the caller should request a repaint). Mirrors
    /// `poll_tracking`'s drain-then-react shape.
    pub fn poll_export(&mut self) -> bool {
        let Job::Exporting { handle, .. } = &self.job else {
            return false;
        };
        let mut any = false;
        let mut done = false;
        let (messages, worker_gone) = handle.drain();
        for msg in messages {
            any = true;
            match msg {
                ExportMessage::Written(path) => {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| path.display().to_string());
                    self.push_event(EventLevel::Info, format!("exported: {name}"));
                    self.exported_files.push(path);
                }
                ExportMessage::Error(e) => {
                    self.export_errors.push(e.clone());
                    self.push_event(EventLevel::Error, format!("export failed: {e}"));
                }
                ExportMessage::Done => done = true,
            }
        }
        if worker_gone && !done {
            let e = "the export stopped unexpectedly".to_string();
            self.push_event(EventLevel::Error, format!("export failed: {e}"));
            self.export_errors.push(e);
            (any, done) = (true, true);
        }
        if done {
            self.job = Job::Idle;
            if self.export_errors.is_empty() {
                self.push_event(EventLevel::Info, "exports written".to_string());
            } else {
                self.push_event(
                    EventLevel::Warn,
                    format!("export finished with {} error(s)", self.export_errors.len()),
                );
            }
        }
        any
    }

    /// Sends a reseed command to a paused tracking worker, using the
    /// current Seed (which must already be placed on the frame the run
    /// paused at — the UI only enables the Resume action once that's
    /// true). No-op if there's no active worker awaiting reseed or no Seed.
    pub fn resume_tracking(&mut self) {
        if !self.is_awaiting_reseed() {
            return;
        }
        let Some(seed) = self.seed else {
            return;
        };
        if let Job::Tracking { handle, paused } = &mut self.job {
            handle.resume(seed.frame_index, seed.position);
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

    /// Whether a `NeedsReseed`-paused run can continue directly from the last
    /// known tracked position without manually clicking a new seed.
    pub fn can_continue_from_last_position(&self) -> bool {
        self.is_awaiting_reseed()
            && self.tracking_run.last_frame_index.is_some()
            && self.tracking_run.last_tracked_position.is_some()
    }

    /// Resumes a `NeedsReseed`-paused run using the last tracked position on
    /// the paused frame (the same recovery `cli::run_track` performs).
    pub fn continue_tracking_from_last_position(&mut self) {
        if !self.can_continue_from_last_position() {
            return;
        }
        self.auto_resume_from_last_tracked("continued");
    }

    fn auto_resume_from_last_tracked(&mut self, verb: &str) {
        let (Some(idx), Some(pos)) = (
            self.tracking_run.last_frame_index,
            self.tracking_run.last_tracked_position,
        ) else {
            return;
        };
        let Job::Tracking { handle, paused } = &mut self.job else {
            return;
        };
        tracing::warn!(
            video_frame_index = idx,
            x = pos.x,
            y = pos.y,
            "{verb} tracking from last tracked position"
        );
        handle.resume(idx, pos);
        if *paused {
            handle.unpause();
            *paused = false;
        }
        self.tracking_run.session_state = Some(tracker_core::SessionState::Tracking);
        self.mode = Mode::ViewOnly;
        self.push_event(
            EventLevel::Warn,
            format!("{verb} @ frame {idx} from last tracked position"),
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
    /// drain. Returns the app to seed placement with the Seed intact — the
    /// user re-tracks from the same seed rather than re-placing it. No-op if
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
        self.mode = Mode::PlacingSeed;
        self.display_mode = super::DisplayMode::Results;
        tracing::info!("tracking discarded (user)");
        self.push_event(EventLevel::Warn, "tracking discarded".to_string());
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::super::test_support::{
        dummy_tracking_handle, meta, one_rep_bar_path, state_in_review, state_with_active_run,
    };
    use super::*;
    use crate::app::state::WorkflowStep;
    use crate::tracking::TrackingMessage;

    #[test]
    fn poll_tracking_done_populates_results_and_starts_export() {
        let mut state = AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta(Some(30)),
        );
        state.tracking_run = TrackingRunState::started();
        state.tracking_run.reseed_count = 1;
        let bar_path = one_rep_bar_path();
        state.tracking_run.bar_path = Some(bar_path);
        let finished = state.tracking_run.apply(tracking::TrackingMessage::Done(
            state.tracking_run.bar_path.clone().unwrap(),
        ));
        assert!(finished);
        // Mirror what `poll_tracking` does on a `Done` message without a
        // real worker thread/channel (unit-testable slice of the same
        // logic that method runs).
        state.bar_path = state.tracking_run.bar_path.clone();
        if let Some(bp) = state.bar_path.clone() {
            let results =
                SessionResults::build(bp, state.calibration, state.tracking_run.reseed_count);
            assert_eq!(results.reps.len(), 1);
            assert_eq!(results.quality.reseed_count, 1);
            assert_eq!(results.quality.gap_count, 0, "the path has no gap");
            state.results = Some(results);
        }
        assert!(state.results.is_some());
        assert_eq!(state.current_step(), WorkflowStep::Review);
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
        state.resume_tracking();
        assert_eq!(state.seed.unwrap().frame_index, 6, "marker on the click");
        state
    }

    fn reseed_at(state: &mut AppState, frame: i64) {
        state.set_frame(frame);
        state.set_mode(Mode::PlacingSeed);
        state.place_seed(tracker_core::Point::new(2.0, 2.0));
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
    fn discard_tracking_tears_down_the_run_but_keeps_the_seed_and_returns_to_placing_seed() {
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
        assert_eq!(state.mode, Mode::PlacingSeed);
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
        assert_eq!(state.mode(), Mode::PlacingSeed);
        state.start_tracking();
        assert_eq!(state.mode(), Mode::ViewOnly);
    }

    #[test]
    fn auto_resume_on_loss_defaults_to_true_and_continue_is_gated_on_needs_reseed() {
        let mut state = state_with_active_run();
        assert!(state.settings().auto_resume_on_loss);
        assert!(
            !state.can_continue_from_last_position(),
            "not paused for reseed yet"
        );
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
        assert!(state.can_continue_from_last_position());
        state.set_mode(Mode::PlacingSeed);
        state.continue_tracking_from_last_position();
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
            .contains("continued @ frame 10"));
    }

    #[test]
    fn start_tracking_from_review_clears_previous_results_and_export_errors() {
        let mut state = state_in_review();
        state.export_errors.push("previous error".to_string());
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
    fn banner_text_reports_exporting_and_export_errors_honestly() {
        let mut state = state_in_review();
        assert!(state.banner_text().contains("Exports written"));

        // While a rep-clip export job is still running, the banner must say
        // "Exporting rep clips", not prematurely claim "Exports written".
        state.start_rep_clip_export();
        assert!(state.is_exporting());
        assert_eq!(state.exporting_kind(), Some(ExportKind::RepClips));
        assert!(
            state.banner_text().contains("Exporting rep clips"),
            "got: {}",
            state.banner_text()
        );

        // Once idle with an export error, surface the error directly.
        state.job = Job::Idle;
        state.export_errors.push("disk full".to_string());
        assert!(state.banner_text().contains("disk full"));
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
            if let Some(count) = state.tracking_run.live_rep_count(tb, state.calibration) {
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
            .live_rep_count(tb, state.calibration)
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
        let mut state = AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta(Some(30)),
        );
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
        assert!(!state.exports_predate_calibration());

        state.toggle_calibrating();
        state.place_calibration_point(tracker_core::Point::new(0.0, 0.0));
        state.place_calibration_point(tracker_core::Point::new(100.0, 0.0));
        state.set_calibration_length(0.5);
        assert!(state.exports_predate_calibration());
        // Back to the exported calibration: nothing is out of date.
        state.set_calibration_length(1.0);
        assert!(!state.exports_predate_calibration());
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

    /// One frame of whatever `draw` shows: each painted string and where its
    /// middle is.
    fn paint(
        ctx: &egui::Context,
        draw: &mut impl FnMut(&egui::Context),
        events: Vec<egui::Event>,
    ) -> Vec<(String, egui::Pos2)> {
        fn walk(shape: &egui::Shape, out: &mut Vec<(String, egui::Pos2)>) {
            match shape {
                egui::Shape::Text(t) => out.push((
                    t.galley.text().to_string(),
                    shape.visual_bounding_rect().center(),
                )),
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1600.0, 900.0),
            )),
            events,
            ..Default::default()
        };
        let out = ctx.run(input, |ctx| draw(ctx));
        let mut painted = Vec::new();
        out.shapes.iter().for_each(|s| walk(&s.shape, &mut painted));
        painted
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
        assert_eq!(state.export_errors(), ["the export stopped unexpectedly"]);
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
    fn the_banner_does_not_offer_track_while_a_strategy_test_runs() {
        let mut state = AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta(Some(10)),
        );
        state.toggle_placing_seed();
        state.place_seed(tracker_core::Point::new(1.0, 1.0));
        state.set_mode(Mode::ViewOnly);
        state.start_strategy_benchmark();
        assert_eq!(
            state.banner_text(),
            "Seed placed. Track is available when the strategy test finishes."
        );

        poll_until_idle(&mut state);
        assert!(state.banner_text().starts_with("Ready to track."));
    }
}
