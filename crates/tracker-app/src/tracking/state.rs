//! Shared run state and messages: what flows between the UI thread and the
//! tracking worker (`TrackingMessage`, commands, `TrackingRunState`,
//! `TrackingHandle`, `TrackingJob`). No threads are spawned here.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};

use crate::background::Worker;
use tracker_core::{
    BarPath, Calibration, ColorTrackerConfig, Point, SessionState, Source as SampleSource,
    TemplateTrackerConfig, Timebase, TrackingSessionConfig,
};

use super::config::{rep_config, TrackerSelection};

/// How often (in processed frames) the side panel recomputes a live rep
/// count from the partial path (task 10.8). `velocity_series`+`segment_reps`
/// over a few thousand points is cheap pure math, but there's no reason to
/// re-run it every single frame when the number only meaningfully changes
/// every several dozen — 30 keeps the "reps so far" counter visibly live
/// without doing real work on every `poll_tracking` drain.
pub const LIVE_REP_RECOMPUTE_INTERVAL: u64 = 30;

/// How often (in processed frames) the live VBT HUD recomputes velocity,
/// phase, and completed reps during tracking (PLAN 13.6 / UI U2.2).
pub const LIVE_HUD_RECOMPUTE_INTERVAL: u64 = 10;

/// Instantaneous movement phase derived from the latest vertical velocity
/// during an active tracking run (PLAN 13.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LivePhase {
    Idle,
    Eccentric,
    Bottom,
    Concentric,
}

/// Snapshot of live VBT metrics derived from `TrackingRunState::samples` while
/// a run is in progress (PLAN 13.6 / UI U2.2).
#[derive(Debug, Clone, PartialEq)]
pub struct LiveSummary {
    pub completed_reps: usize,
    /// Mean concentric velocity per completed rep (m/s if calibrated, else px/s).
    pub rep_means: Vec<f64>,
    /// Velocity loss (%) per completed rep vs rep 1 (`None` for rep 1).
    pub rep_losses: Vec<Option<f64>>,
    /// Magnitude of current vertical velocity (m/s or px/s).
    pub current_velocity: Option<f64>,
    pub current_phase: LivePhase,
    pub calibrated: bool,
}

/// A message sent from the tracking worker thread to the UI thread.
#[derive(Debug, Clone)]
pub enum TrackingMessage {
    /// The tracker that follows the bar in this run, never `Auto`: only the
    /// worker, with the seed frame at hand, knows what that stands for. Sent once,
    /// before the first `Progress`.
    TrackerChosen(TrackerSelection),
    /// A frame was processed: tracked, interpolated, or the (re)seed frame
    /// itself. `video_frame_index` is absolute in the source video.
    Progress {
        video_frame_index: u64,
        position: Point,
        source: SampleSource,
        state: SessionState,
    },
    /// Tracking reached clean end-of-video: the final `BarPath`.
    Done(BarPath),
    /// Something went wrong (ffmpeg spawn/decode failure, seed frame out of
    /// bounds, etc). Tracking has stopped; nothing else follows.
    Error(String),
}

impl TrackingMessage {
    /// The video-absolute frame index this message concerns, if any
    /// (`Progress` only). Used by the UI to advance the display frame
    /// before handing the message to `TrackingRunState::apply`.
    pub fn video_frame_index(&self) -> Option<u64> {
        match self {
            TrackingMessage::Progress {
                video_frame_index, ..
            } => Some(*video_frame_index),
            _ => None,
        }
    }
}

/// What a worker that lost the bar and waits is told to do.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ReseedCommand {
    /// A person clicked on the bar at `position` on `video_frame_index` (the
    /// frame the session paused on). It is the bar, whatever it looks like by now.
    Click {
        video_frame_index: u64,
        position: Point,
    },
    /// Nobody has: look for it until it is found or the video ends.
    SearchOn,
}

/// A lifecycle command sent from the UI to a running/paused worker thread
/// (task 10.4). Checked in `run_tracking_loop` before every frame read, so
/// the worker never blocks on a decode/`Tracker::step` call it's about to be
/// told to abandon.
///
/// `Pause` blocks the loop on this same channel (via `recv`, not
/// `try_recv`) until `Resume` or `Stop` arrives — the pause is real frame
/// consumption stopping, not a GUI-side overlay on top of a worker that
/// keeps decoding underneath. `Stop` ends the run at the *next* checkpoint
/// with whatever samples the session has accumulated so far — the same
/// `Done`-with-partial-results path clean decode EOF already takes, so
/// there's no separate "stopped" message variant to add.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlCommand {
    Pause,
    Resume,
    Stop,
}

/// Pure UI-facing state accumulated from a run's `TrackingMessage`s. Kept
/// separate from the thread/channel plumbing (`TrackingHandle` below) so
/// it's unit-testable without spawning anything.
#[derive(Debug, Clone, Default)]
pub struct TrackingRunState {
    /// The plate's diameter in pixels when the plate search found it.
    pub plate_px: Option<f64>,
    pub running: bool,
    /// The tracker that follows the bar, once the worker has said so.
    pub tracker: Option<TrackerSelection>,
    pub last_frame_index: Option<u64>,
    pub last_position: Option<Point>,
    pub last_source: Option<SampleSource>,
    /// The position of the most recent *tracked* (not coasted/interpolated)
    /// sample (10.2). While the session is coasting through a gap,
    /// `last_position` still moves (interpolated per frame) but the UI
    /// crosshair should freeze here instead — otherwise it visibly wanders
    /// toward wherever the linear interpolation happens to land while the
    /// object is actually lost, which is exactly the "crosshair jumped to
    /// the rack and kept tracking garbage" symptom that motivated this.
    pub last_tracked_position: Option<Point>,
    pub session_state: Option<SessionState>,
    pub frames_processed: u64,
    /// Gaps opened so far, whether they closed by themselves or paused the
    /// run; the side panel's tracking status and the live footer show this.
    /// Replaced by the `BarPath`'s own count at `Done`.
    pub gap_count: u64,
    /// Pauses (`SessionState::NeedsReseed`) the run went on from, with a click
    /// or searching on: the gaps that were too long to coast over.
    pub reseed_count: u64,
    /// The worker paused and has not yet answered that it goes on. Kept apart
    /// from `session_state`, which the UI clears optimistically as soon as it
    /// sends a command.
    awaiting_reseed: bool,
    /// The last click on the lost bar was no use to the tracker, and the run
    /// still waits for one.
    pub click_too_close_to_the_edge: bool,
    pub error: Option<String>,
    pub bar_path: Option<BarPath>,
    /// Every sample reported so far this run (task 10.8), mirroring what the
    /// worker's `TrackingSession` will eventually hand `BarPath::new` at
    /// `Done` — kept here too so the side panel can build a *partial*
    /// `BarPath`/rep count mid-run without waiting for completion. Cheap:
    /// one `Sample` (two `f64`s + an enum tag) per processed frame, and a
    /// run is at most a few thousand frames.
    pub samples: Vec<tracker_core::Sample>,
}

impl TrackingRunState {
    /// Fresh state for a run that has just been kicked off.
    pub fn started() -> Self {
        Self {
            running: true,
            ..Default::default()
        }
    }

    /// Applies one message, updating live-tracking fields. Returns `true`
    /// once the run has finished (`Done` or `Error`), so the caller knows
    /// to stop polling and re-enable the Track button.
    pub fn apply(&mut self, msg: TrackingMessage) -> bool {
        match msg {
            TrackingMessage::TrackerChosen(tracker) => {
                self.tracker = Some(tracker);
                false
            }
            TrackingMessage::Progress {
                video_frame_index,
                position,
                source,
                state,
            } => {
                if source == SampleSource::Interpolated
                    && self.last_source != Some(SampleSource::Interpolated)
                {
                    self.gap_count += 1;
                }
                if state == SessionState::NeedsReseed {
                    self.awaiting_reseed = true;
                } else if std::mem::take(&mut self.awaiting_reseed) {
                    self.reseed_count += 1;
                }
                self.click_too_close_to_the_edge = false;
                self.last_frame_index = Some(video_frame_index);
                self.last_position = Some(position);
                self.last_source = Some(source);
                if source == SampleSource::Tracked {
                    self.last_tracked_position = Some(position);
                }
                self.session_state = Some(state);
                self.frames_processed += 1;
                let new_sample = tracker_core::Sample {
                    frame_index: video_frame_index,
                    position,
                    source,
                    // Interim/preview reconstruction from Progress messages;
                    // the exported path is the session's own BarPath (Done),
                    // which carries the real per-frame confidence.
                    confidence: None,
                };
                // Reseed emits a Progress at the same paused `video_frame_index`
                // as the NeedsReseed message before it; overwrite instead of
                // pushing a duplicate so `velocity_series` stays strictly
                // monotonic and the Live HUD never breaks after recovery.
                if let Some(last) = self.samples.last_mut() {
                    if video_frame_index <= last.frame_index {
                        *last = new_sample;
                    } else {
                        self.samples.push(new_sample);
                    }
                } else {
                    self.samples.push(new_sample);
                }
                false
            }
            TrackingMessage::Done(bar_path) => {
                // The path does not record a gap that was still coasting when
                // the run ended; agree with Results and the exports.
                self.gap_count = bar_path.gaps().len() as u64;
                self.bar_path = Some(bar_path);
                self.running = false;
                true
            }
            TrackingMessage::Error(e) => {
                self.error = Some(e);
                self.running = false;
                true
            }
        }
    }

    /// Whether the run ended because the tracker no longer trusted what it saw
    /// (`SessionState::Lost`). It does not look for the bar any more then.
    pub fn gave_up(&self) -> bool {
        self.session_state == Some(SessionState::Lost)
    }

    /// True while the session is coasting over an open gap (last sample was
    /// `Interpolated`) or paused awaiting a reseed (10.2): the honest state
    /// is "object lost, searching" rather than confidently tracking, so the
    /// crosshair/status/panel should say so instead of implying a live
    /// lock.
    pub fn is_searching(&self) -> bool {
        self.last_source == Some(SampleSource::Interpolated)
            || self.session_state == Some(SessionState::NeedsReseed)
    }

    /// Human-readable status-bar text reflecting the run's current phase.
    pub fn status_line(&self) -> String {
        if let Some(e) = &self.error {
            return format!("tracking error: {e}");
        }
        if !self.running && self.bar_path.is_some() {
            return format!(
                "tracking complete ({} frames processed)",
                self.frames_processed
            );
        }
        match (self.last_frame_index, self.session_state) {
            (Some(idx), Some(SessionState::NeedsReseed)) => {
                format!("tracking paused at frame {idx}: object lost")
            }
            (Some(idx), _) if self.last_source == Some(SampleSource::Interpolated) => {
                format!(
                    "tracking… frame {idx}: object lost — searching… ({} processed)",
                    self.frames_processed
                )
            }
            (Some(idx), _) => {
                format!(
                    "tracking… frame {idx} ({} processed)",
                    self.frames_processed
                )
            }
            _ => "tracking starting…".to_string(),
        }
    }

    /// Whether this frame's `Progress` should trigger a live rep
    /// recompute (task 10.8): every `LIVE_REP_RECOMPUTE_INTERVAL`th
    /// processed frame, and not before the run has processed at least one
    /// (so an idle/fresh state never fires). Pure/throttle-only — the
    /// actual recompute is `live_rep_count`, kept separate so this cheap
    /// check can gate it without doing any math itself.
    pub fn should_recompute_live_reps(&self) -> bool {
        self.frames_processed > 0
            && self
                .frames_processed
                .is_multiple_of(LIVE_REP_RECOMPUTE_INTERVAL)
    }

    /// Whether this frame's `Progress` should trigger a live VBT HUD recompute
    /// (every `LIVE_HUD_RECOMPUTE_INTERVAL` processed frames).
    pub fn should_recompute_live_hud(&self) -> bool {
        self.frames_processed > 0
            && self
                .frames_processed
                .is_multiple_of(LIVE_HUD_RECOMPUTE_INTERVAL)
    }

    /// Derives the live VBT HUD snapshot (completed reps, per-rep mean
    /// velocity & velocity loss %, instantaneous velocity, and movement phase)
    /// from the partial samples collected so far (PLAN 13.6). Pure — never
    /// panics, returns `None` until enough samples exist to differentiate.
    pub fn live_summary(
        &self,
        timebase: Timebase,
        calibration: Option<Calibration>,
        lift: tracker_core::LiftType,
    ) -> Option<LiveSummary> {
        if self.samples.len() < 2 {
            return None;
        }
        let bar_path = BarPath::new(&self.samples, &[], timebase, 0);
        let velocity =
            tracker_core::velocity_series(bar_path.points(), 5, calibration.as_ref()).ok()?;
        let cfg = rep_config(calibration.as_ref(), self.plate_px);
        let reps = tracker_core::segment_reps_for_lift(lift, &velocity, cfg);
        let metrics = tracker_core::all_rep_metrics(
            &reps,
            &velocity,
            bar_path.points(),
            calibration.as_ref(),
        );
        let rep_losses = tracker_core::velocity_loss_percent(&metrics);
        let rep_means = metrics.iter().map(|m| m.mean_concentric_velocity).collect();

        let min_v = cfg.min_velocity();
        let last = velocity.last()?;
        let current_phase = if last.vy < -min_v {
            LivePhase::Concentric
        } else if last.vy > min_v {
            LivePhase::Eccentric
        } else {
            // Near zero velocity: if the most recent non-idle motion in the
            // last ~1.0s was descending, report Bottom; otherwise Idle.
            let lookback = (timebase.fps().round() as usize).clamp(10, 240);
            let recent_desc = velocity
                .iter()
                .rev()
                .take(lookback)
                .find(|s| s.vy.abs() > min_v)
                .is_some_and(|s| s.vy > min_v);
            if recent_desc {
                LivePhase::Bottom
            } else {
                LivePhase::Idle
            }
        };

        Some(LiveSummary {
            completed_reps: reps.len(),
            rep_means,
            rep_losses,
            current_velocity: Some(last.vy.abs()),
            current_phase,
            calibrated: calibration.is_some(),
        })
    }

    /// Recomputes a rep count from the samples collected so far, using the
    /// same smoothing window/dead-band tuning `SessionResults::build` uses
    /// for the final result (`rep_config`) so the live counter
    /// never disagrees with the final one just from different tuning.
    ///
    /// Returns `None` if there isn't enough data yet (e.g.
    /// `VelocityError::TooFewPoints` early in a run) — never panics. Callers
    /// (state.rs) treat a `None` here as "skip this recompute, keep
    /// whatever count was last shown" rather than resetting the counter to
    /// nothing, since a transient failure (or a coasting stretch with too
    /// few *tracked* points) shouldn't make an already-correct number
    /// disappear.
    pub fn live_rep_count(
        &self,
        timebase: Timebase,
        calibration: Option<Calibration>,
        lift: tracker_core::LiftType,
    ) -> Option<usize> {
        if self.samples.is_empty() {
            return None;
        }
        let bar_path = BarPath::new(&self.samples, &[], timebase, 0);
        let velocity = tracker_core::velocity_series(bar_path.points(), 5, calibration.as_ref());
        match velocity {
            Ok(v) => Some(
                tracker_core::segment_reps_for_lift(
                    lift,
                    &v,
                    rep_config(calibration.as_ref(), self.plate_px),
                )
                .len(),
            ),
            Err(e) => {
                tracing::debug!(error = %e, "live rep recompute skipped: not enough data yet");
                None
            }
        }
    }
}

/// A handle to a running/paused tracking worker: the read side of its
/// progress channel and the write side of its reseed channel.
pub struct TrackingHandle {
    pub messages: Receiver<TrackingMessage>,
    pub(super) reseed_tx: Sender<ReseedCommand>,
    pub(super) control_tx: Sender<ControlCommand>,
    /// `None` when no thread feeds `messages` (tests).
    pub(super) worker: Option<Worker>,
}

impl TrackingHandle {
    /// Test back door: a handle fed by the returned sender instead of a real
    /// worker, so tests can inject finished-tracking messages into
    /// `AppState::poll_tracking`.
    #[cfg(test)]
    pub(crate) fn for_test() -> (Self, std::sync::mpsc::Sender<TrackingMessage>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let (reseed_tx, _) = std::sync::mpsc::channel();
        let (control_tx, _) = std::sync::mpsc::channel();
        (
            Self {
                messages: rx,
                reseed_tx,
                control_tx,
                worker: None,
            },
            tx,
        )
    }

    /// A handle fed by the test instead of by a worker.
    #[cfg(test)]
    pub(crate) fn from_receiver(messages: Receiver<TrackingMessage>) -> Self {
        let (reseed_tx, _) = std::sync::mpsc::channel();
        Self::from_channels(messages, reseed_tx)
    }

    /// The same, for a test that reads the reseed commands too.
    #[cfg(test)]
    pub(crate) fn from_channels(
        messages: Receiver<TrackingMessage>,
        reseed_tx: Sender<ReseedCommand>,
    ) -> Self {
        let (control_tx, _) = std::sync::mpsc::channel();
        Self {
            messages,
            reseed_tx,
            control_tx,
            worker: None,
        }
    }

    /// Stops the run, handing back its thread to be waited for.
    pub(crate) fn into_worker(mut self) -> Option<Worker> {
        let worker = self.worker.take()?;
        worker.cancel();
        Some(worker)
    }

    /// Takes every message the worker has sent so far, without blocking. A
    /// worker that ended without saying how the run did is reported by a
    /// final `Error`.
    pub fn drain(&self) -> Vec<TrackingMessage> {
        let mut messages = Vec::new();
        loop {
            match self.messages.try_recv() {
                Ok(message) => messages.push(message),
                Err(TryRecvError::Empty) => return messages,
                Err(TryRecvError::Disconnected) => break,
            }
        }
        // `Done` or `Error` is the last thing a worker sends.
        if !matches!(
            messages.last(),
            Some(TrackingMessage::Done(_) | TrackingMessage::Error(_))
        ) {
            messages.push(TrackingMessage::Error(
                "the tracking run stopped unexpectedly".to_string(),
            ));
        }
        messages
    }

    /// Lets a paused worker go on from a new Seed: the user clicked on the bar.
    /// If the worker has already exited (e.g. after an error), the command is
    /// silently dropped — the UI will already be showing that error from the
    /// last `TrackingMessage`.
    pub fn reseed(&self, video_frame_index: u64, position: Point) {
        let _ = self.reseed_tx.send(ReseedCommand::Click {
            video_frame_index,
            position,
        });
    }

    /// Lets a paused worker look on for the bar without a click.
    pub fn search_on(&self) {
        let _ = self.reseed_tx.send(ReseedCommand::SearchOn);
    }

    /// Task 10.4: pause the worker (stops frame consumption at the next
    /// checkpoint) / resume a paused worker / stop the run early, keeping
    /// whatever samples have been collected so far. Silently dropped if the
    /// worker has already exited, same rationale as `reseed`.
    pub fn pause(&self) {
        let _ = self.control_tx.send(ControlCommand::Pause);
    }

    pub fn unpause(&self) {
        let _ = self.control_tx.send(ControlCommand::Resume);
    }

    pub fn stop(&self) {
        let _ = self.control_tx.send(ControlCommand::Stop);
    }
}

/// Dropping the handle ends the run: with no one left to read it, the worker
/// and its ffmpeg would otherwise decode to the end of the video. `stop` alone
/// is not seen before the seed frame is reached, hence the cancel.
impl Drop for TrackingHandle {
    fn drop(&mut self) {
        self.stop();
        if let Some(worker) = &self.worker {
            worker.cancel();
        }
    }
}

/// All the inputs `spawn_tracking`/`run_tracking_worker` need to run one
/// tracking pass: the video to decode, its dimensions/framerate, where to
/// seed, and the tuning to track with. Grouped into one struct (task 3.7)
/// so callers build it once with plain field syntax instead of threading
/// nine positional args through the spawn call.
pub struct TrackingJob {
    pub video_path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub fps_num: u64,
    pub fps_den: u64,
    pub seed_frame_index: u64,
    pub seed_position: Point,
    pub tracker_config: TemplateTrackerConfig,
    pub session_config: TrackingSessionConfig,
    /// Which tracker to use once the seed frame is decoded (task 4.3).
    pub tracker_selection: TrackerSelection,
    /// `ColorTracker` tuning, used only when the resolved kind is `Color`.
    pub color_tracker_config: ColorTrackerConfig,
}

#[cfg(test)]
mod tests {
    use super::*;
    use tracker_core::Timebase;

    #[test]
    fn only_a_run_that_no_longer_trusts_what_it_sees_gave_up() {
        let mut run = TrackingRunState::started();
        assert!(!run.gave_up());
        for (state, gave_up) in [
            (SessionState::Tracking, false),
            (SessionState::NeedsReseed, false),
            (SessionState::Lost, true),
        ] {
            run.apply(TrackingMessage::Progress {
                video_frame_index: 1,
                position: Point::new(1.0, 1.0),
                source: SampleSource::Tracked,
                state,
            });
            assert_eq!(run.gave_up(), gave_up, "{state:?}");
        }
        // The path it leaves behind does not change that.
        let timebase = Timebase::new(30, 1).unwrap();
        run.apply(TrackingMessage::Done(BarPath::new(&[], &[], timebase, 0)));
        assert!(run.gave_up());
    }

    #[test]
    fn dropping_the_handle_cancels_its_thread() {
        let (ended_tx, ended) = std::sync::mpsc::channel();
        let (_messages_tx, messages) = std::sync::mpsc::channel();
        let mut handle = TrackingHandle::from_receiver(messages);
        handle.worker = Some(Worker::spawn(move |cancel| {
            while !cancel.load(std::sync::atomic::Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            let _ = ended_tx.send(());
        }));

        drop(handle);

        ended
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the thread kept running");
    }

    #[test]
    fn started_state_is_running_with_no_data_yet() {
        let state = TrackingRunState::started();
        assert!(state.running);
        assert!(state.last_frame_index.is_none());
        assert!(state.status_line().contains("starting"));
    }

    #[test]
    fn progress_message_updates_live_fields_and_keeps_running() {
        let mut state = TrackingRunState::started();
        let finished = state.apply(TrackingMessage::Progress {
            video_frame_index: 42,
            position: Point::new(10.0, 20.0),
            source: SampleSource::Tracked,
            state: SessionState::Tracking,
        });
        assert!(!finished);
        assert!(state.running);
        assert_eq!(state.last_frame_index, Some(42));
        assert_eq!(state.last_position, Some(Point::new(10.0, 20.0)));
        assert_eq!(state.frames_processed, 1);
        assert!(state.status_line().contains("frame 42"));
    }

    #[test]
    fn needs_reseed_progress_is_reported_as_paused() {
        let mut state = TrackingRunState::started();
        state.apply(TrackingMessage::Progress {
            video_frame_index: 7,
            position: Point::new(0.0, 0.0),
            source: SampleSource::Tracked,
            state: SessionState::NeedsReseed,
        });
        assert_eq!(state.session_state, Some(SessionState::NeedsReseed));
        let line = state.status_line();
        assert!(line.contains("paused"));
        assert!(line.contains('7'));
    }

    #[test]
    fn coasting_progress_is_reported_as_searching_and_freezes_tracked_position() {
        let mut state = TrackingRunState::started();
        state.apply(TrackingMessage::Progress {
            video_frame_index: 4,
            position: Point::new(10.0, 10.0),
            source: SampleSource::Tracked,
            state: SessionState::Tracking,
        });
        assert_eq!(state.last_tracked_position, Some(Point::new(10.0, 10.0)));
        assert!(!state.is_searching());

        // Gap opens: the session keeps coasting (still `Tracking`, not yet
        // `NeedsReseed`), but the sample source is `Interpolated`.
        state.apply(TrackingMessage::Progress {
            video_frame_index: 5,
            position: Point::new(25.0, 25.0), // interpolated toward garbage
            source: SampleSource::Interpolated,
            state: SessionState::Tracking,
        });
        assert!(state.is_searching());
        let line = state.status_line();
        assert!(line.contains("lost"));
        assert!(line.contains("searching"));
        // The frozen position stays at the last real tracked sample, not
        // wherever the interpolation currently sits.
        assert_eq!(state.last_tracked_position, Some(Point::new(10.0, 10.0)));
        assert_eq!(state.last_position, Some(Point::new(25.0, 25.0)));
    }

    #[test]
    fn paused_state_is_also_reported_as_searching() {
        let mut state = TrackingRunState::started();
        state.apply(TrackingMessage::Progress {
            video_frame_index: 7,
            position: Point::new(0.0, 0.0),
            source: SampleSource::Interpolated,
            state: SessionState::NeedsReseed,
        });
        assert!(state.is_searching());
    }

    #[test]
    fn needs_reseed_progress_increments_gap_count_only_once_per_pause() {
        let mut state = TrackingRunState::started();
        let paused = |frame| TrackingMessage::Progress {
            video_frame_index: frame,
            position: Point::new(0.0, 0.0),
            source: SampleSource::Interpolated,
            state: SessionState::NeedsReseed,
        };
        state.apply(paused(5));
        state.apply(paused(5)); // still paused: no second increment
        assert_eq!(state.gap_count, 1);

        // Resumes, tracks a bit, then pauses again: second gap.
        state.apply(TrackingMessage::Progress {
            video_frame_index: 6,
            position: Point::new(1.0, 1.0),
            source: SampleSource::Tracked,
            state: SessionState::Tracking,
        });
        state.apply(paused(9));
        assert_eq!(state.gap_count, 2);
    }

    #[test]
    fn a_finished_run_reports_the_gap_count_of_its_bar_path() {
        // Ended while still coasting: the path records no gap for it.
        let mut state = TrackingRunState::started();
        state.apply(TrackingMessage::Progress {
            video_frame_index: 3,
            position: Point::new(0.0, 0.0),
            source: SampleSource::Interpolated,
            state: SessionState::Tracking,
        });
        assert_eq!(state.gap_count, 1);
        let tb = Timebase::new(30, 1).unwrap();
        state.apply(TrackingMessage::Done(BarPath::new(&[], &[], tb, 0)));
        assert_eq!(state.gap_count, 0);
    }

    #[test]
    fn done_message_stores_bar_path_and_stops_running() {
        let mut state = TrackingRunState::started();
        let tb = Timebase::new(30, 1).unwrap();
        let bar_path = BarPath::new(&[], &[], tb, 0);
        let finished = state.apply(TrackingMessage::Done(bar_path.clone()));
        assert!(finished);
        assert!(!state.running);
        assert_eq!(state.bar_path, Some(bar_path));
        assert!(state.status_line().contains("complete"));
    }

    #[test]
    fn error_message_stops_running_and_is_reported() {
        let mut state = TrackingRunState::started();
        let finished = state.apply(TrackingMessage::Error("boom".to_string()));
        assert!(finished);
        assert!(!state.running);
        assert_eq!(state.error, Some("boom".to_string()));
        assert!(state.status_line().contains("boom"));
    }

    // -- Task 10.8: live rep counter ---------------------------------------

    fn progress(frame: u64, y: f64) -> TrackingMessage {
        TrackingMessage::Progress {
            video_frame_index: frame,
            position: Point::new(0.0, y),
            source: SampleSource::Tracked,
            state: SessionState::Tracking,
        }
    }

    #[test]
    fn should_recompute_live_reps_fires_every_30th_processed_frame() {
        let mut state = TrackingRunState::started();
        for frame in 0..90u64 {
            state.apply(progress(frame, frame as f64));
            let should = state.should_recompute_live_reps();
            if state
                .frames_processed
                .is_multiple_of(LIVE_REP_RECOMPUTE_INTERVAL)
            {
                assert!(should, "frame {frame}: expected a recompute trigger");
            } else {
                assert!(!should, "frame {frame}: expected no recompute trigger");
            }
        }
    }

    #[test]
    fn should_recompute_live_reps_is_false_before_any_frame_processed() {
        let state = TrackingRunState::started();
        assert!(!state.should_recompute_live_reps());
    }

    #[test]
    fn apply_progress_accumulates_samples_for_partial_rep_compute() {
        let mut state = TrackingRunState::started();
        state.apply(progress(0, 0.0));
        state.apply(progress(1, 5.0));
        assert_eq!(state.samples.len(), 2);
        assert_eq!(state.samples[1].frame_index, 1);
    }

    #[test]
    fn live_rep_count_is_none_with_too_few_samples() {
        let state = TrackingRunState::started();
        let tb = Timebase::new(30, 1).unwrap();
        assert_eq!(
            state.live_rep_count(tb, None, tracker_core::LiftType::Unknown),
            None
        );
    }

    /// A synthetic one-rep descent/ascent, fed in as partial `Progress`
    /// samples the same way a live run would accumulate them, must be
    /// detected by `live_rep_count` exactly like `SessionResults::build`
    /// detects it from the final `BarPath` (state.rs's
    /// `session_results_build_detects_reps_and_reports_units` test uses the
    /// same shape) — the live and final counters must never disagree on
    /// tuning.
    #[test]
    fn live_rep_count_detects_a_rep_from_partial_samples() {
        let mut state = TrackingRunState::started();
        for i in 0..=10u64 {
            state.apply(progress(i, i as f64 * 10.0));
        }
        for i in 11..=20u64 {
            state.apply(progress(i, (20 - i) as f64 * 10.0));
        }
        let tb = Timebase::new(30, 1).unwrap();
        assert_eq!(
            state.live_rep_count(tb, None, tracker_core::LiftType::Unknown),
            Some(1)
        );
    }

    /// A deadlift pulls first (y 100 -> 0) then lowers back and rests. A
    /// confirmed `Deadlift` lift counts it concentric-first as one rep; the
    /// `Unknown` default behaves exactly as before (see the test above).
    #[test]
    fn live_rep_count_counts_a_deadlift_concentric_first() {
        let mut state = TrackingRunState::started();
        let mut frame = 0u64;
        let mut push = |state: &mut TrackingRunState, y: f64| {
            state.apply(progress(frame, y));
            frame += 1;
        };
        for _ in 0..5 {
            push(&mut state, 100.0);
        }
        for i in 0..=10u64 {
            push(&mut state, 100.0 - i as f64 * 10.0);
        }
        for i in 1..=10u64 {
            push(&mut state, i as f64 * 10.0);
        }
        for _ in 0..10 {
            push(&mut state, 100.0);
        }
        let tb = Timebase::new(30, 1).unwrap();
        assert_eq!(
            state.live_rep_count(tb, None, tracker_core::LiftType::Deadlift),
            Some(1)
        );
        let unknown = state.live_rep_count(tb, None, tracker_core::LiftType::Unknown);
        let expected = {
            let bar = BarPath::new(&state.samples, &[], tb, 0);
            let v = tracker_core::velocity_series(bar.points(), 5, None).unwrap();
            tracker_core::segment_reps_for_lift(
                tracker_core::LiftType::Unknown,
                &v,
                rep_config(None, None),
            )
            .len()
        };
        assert_eq!(unknown, Some(expected), "Unknown keeps the default path");
    }

    #[test]
    fn message_video_frame_index_is_some_only_for_progress() {
        let progress = TrackingMessage::Progress {
            video_frame_index: 3,
            position: Point::new(0.0, 0.0),
            source: SampleSource::Tracked,
            state: SessionState::Tracking,
        };
        assert_eq!(progress.video_frame_index(), Some(3));

        let tb = Timebase::new(30, 1).unwrap();
        let done = TrackingMessage::Done(BarPath::new(&[], &[], tb, 0));
        assert_eq!(done.video_frame_index(), None);

        let err = TrackingMessage::Error("x".to_string());
        assert_eq!(err.video_frame_index(), None);
    }

    #[test]
    fn live_summary_detects_eccentric_bottom_concentric_and_completed_reps() {
        let tb = Timebase::new(30, 1).unwrap();
        let mut state = TrackingRunState::started();
        assert_eq!(
            state.live_summary(tb, None, tracker_core::LiftType::Unknown),
            None
        );

        // Descent (y increasing -> vy > 0 -> Eccentric)
        for i in 0..=10u64 {
            state.apply(progress(i, i as f64 * 12.0));
        }
        let desc = state
            .live_summary(tb, None, tracker_core::LiftType::Unknown)
            .unwrap();
        assert_eq!(desc.current_phase, LivePhase::Eccentric);
        assert_eq!(desc.completed_reps, 0);

        // Brief pause at the bottom -> Bottom (recent motion was descending)
        for i in 11..=16u64 {
            state.apply(progress(i, 120.0));
        }
        let bot = state
            .live_summary(tb, None, tracker_core::LiftType::Unknown)
            .unwrap();
        assert_eq!(bot.current_phase, LivePhase::Bottom);

        // Ascent (y decreasing -> vy < 0 -> Concentric) completing 1 rep
        for i in 17..=26u64 {
            state.apply(progress(i, (26 - i) as f64 * 12.0));
        }
        let asc = state
            .live_summary(tb, None, tracker_core::LiftType::Unknown)
            .unwrap();
        assert_eq!(asc.current_phase, LivePhase::Concentric);
        assert_eq!(asc.completed_reps, 1);
        assert_eq!(asc.rep_means.len(), 1);
        assert_eq!(asc.rep_losses, vec![None]);
        assert!(asc.current_velocity.unwrap() > 0.0);

        // Rest at lockout -> Idle (recent motion was ascending, not descending)
        for i in 27..=34u64 {
            state.apply(progress(i, 0.0));
        }
        let rest = state
            .live_summary(tb, None, tracker_core::LiftType::Unknown)
            .unwrap();
        assert_eq!(rest.current_phase, LivePhase::Idle);
    }

    #[test]
    fn live_summary_does_not_count_an_ascent_that_is_only_half_done() {
        let tb = Timebase::new(30, 1).unwrap();
        let mut state = TrackingRunState::started();
        // One full rep and a short rest, then down again and half way up.
        let mut ys: Vec<f64> = (0..=30).map(|i| i as f64 * 6.0).collect();
        ys.extend((1..=30).map(|i| 180.0 - i as f64 * 6.0));
        ys.extend([0.0; 15]);
        ys.extend((1..=30).map(|i| i as f64 * 6.0));
        ys.extend((1..=15).map(|i| 180.0 - i as f64 * 6.0));
        for (frame, &y) in (0u64..).zip(&ys) {
            state.apply(progress(frame, y));
        }
        assert_eq!(
            state
                .live_summary(tb, None, tracker_core::LiftType::Unknown)
                .unwrap()
                .completed_reps,
            1
        );

        for (frame, i) in (ys.len() as u64..).zip(16..=30) {
            state.apply(progress(frame, 180.0 - f64::from(i) * 6.0));
        }
        assert_eq!(
            state
                .live_summary(tb, None, tracker_core::LiftType::Unknown)
                .unwrap()
                .completed_reps,
            2
        );
    }

    #[test]
    fn reseed_at_same_frame_index_overwrites_sample_so_live_summary_stays_valid() {
        let tb = Timebase::new(30, 1).unwrap();
        let mut state = TrackingRunState::started();
        for i in 0..=10u64 {
            state.apply(progress(i, i as f64 * 12.0));
        }
        // Pause at frame 11, then reseed at the same frame 11.
        state.apply(TrackingMessage::Progress {
            video_frame_index: 11,
            position: Point::new(0.0, 120.0),
            source: SampleSource::Interpolated,
            state: SessionState::NeedsReseed,
        });
        state.apply(TrackingMessage::Progress {
            video_frame_index: 11,
            position: Point::new(0.0, 125.0),
            source: SampleSource::Tracked,
            state: SessionState::Tracking,
        });
        state.apply(progress(12, 130.0));
        assert!(
            state
                .samples
                .windows(2)
                .all(|w| w[1].frame_index > w[0].frame_index),
            "sample frame indices must stay strictly increasing after reseed"
        );
        assert!(
            state
                .live_summary(tb, None, tracker_core::LiftType::Unknown)
                .is_some(),
            "live_summary must keep working after reseed instead of failing NonMonotonicTime"
        );
    }
}
