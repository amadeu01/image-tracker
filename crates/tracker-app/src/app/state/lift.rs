//! Which lift this is: the person's choice, the app's answer, and what a run
//! records about both.
//!
//! A person's choice is kept apart from the app's answer and always wins, so
//! an automatic answer can never overwrite it. It belongs to the video: it
//! stays through Re-track, a new Seed and "New session", and goes with the
//! `AppState` when another video is opened.

use super::{AppState, EventLevel, Job, Seed};
use crate::counting_start::{counting_start_note, counting_starts_late};
use crate::lift_choice::{lift_label, plain_reason};
use crate::run_info::{self, RunInfo};
use crate::run_notes::{lost_bar_note, no_reps_note, times_lost};
use tracker_core::{LiftClassification, LiftHint, LiftType, PathPoint, SeedProposal};

/// What the automatic search said about the proposal that gave the Seed.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct AppAnswer {
    hint: Option<LiftHint>,
    reason: String,
    /// The lift the search named, whatever the person chose.
    lift: LiftType,
    plate_px: f64,
    /// The Seed as the search proposed it, before any correction by hand.
    proposed: Seed,
}

impl AppAnswer {
    pub(super) fn of(p: &SeedProposal) -> Self {
        Self {
            hint: p.lift.hint,
            reason: plain_reason(&p.lift.reason),
            lift: p.lift.lift,
            plate_px: p.plate_diameter_px,
            proposed: Seed {
                position: p.position,
                frame_index: p.frame_index,
            },
        }
    }
}

/// How the run on screen was started, for its `.run.json`.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct RunStart {
    seed: Seed,
    /// What the search said about the proposal.
    answer: Option<AppAnswer>,
    /// What the tracked path of this run said instead. It goes with the run:
    /// the next one starts from the proposal's answer again.
    from_path: Option<LiftClassification>,
}

impl AppState {
    /// The lift a run started now would count reps for.
    pub fn lift(&self) -> LiftType {
        self.chosen_lift.unwrap_or(self.confirmed_lift)
    }

    /// The lift the finished run counts reps for: the person's, else the
    /// tracked path's, else the proposal's.
    pub(super) fn run_lift(&self) -> LiftType {
        let from_path = self.run_start.as_ref().and_then(|s| s.from_path.as_ref());
        self.chosen_lift
            .or(from_path.map(|a| a.lift))
            .unwrap_or(self.confirmed_lift)
    }

    /// The lift to show as chosen: the person's, else the one behind the
    /// results, the pending proposal or the Seed, in that order.
    pub fn shown_lift(&self) -> LiftType {
        if let Some(lift) = self.chosen_lift {
            lift
        } else if let Some(results) = &self.results {
            results.lift
        } else if let Some(p) = &self.proposal {
            p.lift.lift
        } else {
            self.confirmed_lift
        }
    }

    /// What an unknown lift can still be narrowed down to.
    pub fn lift_hint(&self) -> Option<LiftHint> {
        if let Some(p) = &self.proposal {
            return p.lift.hint;
        }
        let run = self.results.as_ref().and(self.run_start.as_ref());
        match run.and_then(|s| s.from_path.as_ref()) {
            Some(from_path) => from_path.hint,
            None => self.app_answer.as_ref().and_then(|a| a.hint),
        }
    }

    /// The lift can be chosen before and after tracking. Only the automatic
    /// search may be running meanwhile: its answer never wins over a choice.
    pub fn can_choose_lift(&self) -> bool {
        matches!(self.job, Job::Idle | Job::FindingBar { .. })
    }

    /// The person says which lift this is. Results on screen are counted again
    /// at once, without tracking again.
    pub fn choose_lift(&mut self, lift: LiftType) {
        if lift == LiftType::Unknown || !self.can_choose_lift() {
            return;
        }
        let before = self.shown_lift();
        if self.chosen_lift == Some(lift) {
            return;
        }
        self.chosen_lift = Some(lift);
        self.lift_kept_without_reps = false;
        self.acted_since_search = true;
        tracing::info!(?lift, "lift chosen");
        self.push_event(
            EventLevel::Info,
            format!("lift chosen: {}", lift_label(lift)),
        );
        if before != lift && self.results.is_some() {
            self.rebuild_results();
            let reps = self.results.as_ref().map_or(0, |r| r.reps.len());
            self.push_event(EventLevel::Info, format!("reps counted again: {reps}"));
        } else {
            self.update_run_file();
        }
    }

    /// Names the lift again from the whole tracked path. That wins over what
    /// the search said before tracking and never over the person's choice. A
    /// Seed placed by hand comes without a plate size, which the rule needs.
    pub(super) fn name_lift_from_path(&mut self, path: &[PathPoint]) {
        if self.chosen_lift.is_some() {
            return;
        }
        let Some(answer) = self.run_start.as_ref().and_then(|s| s.answer.clone()) else {
            return;
        };
        let before = LiftClassification {
            lift: self.confirmed_lift,
            hint: answer.hint,
            reason: answer.reason,
        };
        let Some(after) = crate::prepass::lift_changed_by_path(&before, path, answer.plate_px)
        else {
            return;
        };
        let label = lift_label(after.lift);
        if let Some(start) = &mut self.run_start {
            let reason = plain_reason(&after.reason);
            start.from_path = Some(LiftClassification { reason, ..after });
        }
        self.push_event(
            EventLevel::Info,
            format!("lift from the tracked path: {label}"),
        );
    }

    /// The plate size every rep count of the current run uses.
    fn run_plate_px(&self) -> Option<f64> {
        let answer = self.run_start.as_ref()?.answer.as_ref()?;
        Some(answer.plate_px)
    }

    /// For results of a run from the Seed the search proposed: the frame reps
    /// are counted from, when some may have happened before it.
    pub fn counted_from(&self) -> Option<u64> {
        self.results.as_ref()?;
        let start = self.run_start.as_ref()?;
        let automatic = start.answer.as_ref()?.proposed == start.seed;
        self.late_start(start.seed.frame_index)
            .filter(|_| automatic)
    }

    /// `frame`, when counting reps from it may miss some.
    pub(super) fn late_start(&self, frame: u64) -> Option<u64> {
        counting_starts_late(frame, self.metadata.fps_num, self.metadata.fps_den).then_some(frame)
    }

    /// For results of a run from the Seed the search proposed: how often the
    /// bar was lost on the way. A Seed placed by hand is a manual run, watched
    /// by the person who placed it.
    pub fn times_lost(&self) -> u64 {
        let (Some(results), Some(start)) = (&self.results, &self.run_start) else {
            return 0;
        };
        let proposed = start.answer.as_ref().map(|a| a.proposed);
        if proposed != Some(start.seed) {
            return 0;
        }
        let quality = &results.quality;
        times_lost(quality.gap_count, quality.reseed_count, self.gave_up())
    }

    /// Whether the run ended because the tracker no longer trusted itself.
    pub fn gave_up(&self) -> bool {
        self.tracking_run.session_state == Some(tracker_core::SessionState::Lost)
    }

    /// The other lift that the tracked path looks like, for a chosen lift that
    /// found no reps. Only one that starts the other way round: that is what
    /// can turn no reps into some.
    pub fn path_looks_like(&self) -> Option<LiftClassification> {
        let results = self.results.as_ref()?;
        let chosen = self.chosen_lift?;
        if !results.reps.is_empty() || self.lift_kept_without_reps {
            return None;
        }
        let answer = self.run_start.as_ref()?.answer.as_ref()?;
        let before = LiftClassification {
            lift: answer.lift,
            hint: answer.hint,
            reason: answer.reason.clone(),
        };
        let path = results.bar_path.points();
        let app = crate::prepass::lift_after_tracking(before, path, answer.plate_px);
        let pulled = |lift| lift == LiftType::Deadlift;
        (app.lift != LiftType::Unknown && pulled(app.lift) != pulled(chosen)).then_some(app)
    }

    /// The person looked at the other lift and stays with theirs.
    pub fn keep_lift(&mut self) {
        self.lift_kept_without_reps = true;
    }

    /// Whether the Seed was placed after the run on screen, which another run
    /// would start from.
    pub fn seed_awaits_a_run(&self) -> bool {
        let ran_from = self.run_start.as_ref().map(|s| s.seed);
        self.results.is_some() && ran_from.is_some() && self.seed != ran_from
    }

    /// For results of a run from the Seed the search proposed: from when on
    /// reps are counted, when that is not the start of the clip.
    pub fn counting_start_note(&self) -> Option<String> {
        self.results.as_ref()?;
        let start = self.run_start.as_ref()?;
        let automatic = start.answer.as_ref()?.proposed == start.seed;
        automatic.then(|| self.counting_start_at(start.seed.frame_index))?
    }

    /// For results of a run from the Seed the search proposed: that the bar
    /// was lost on the way.
    pub fn lost_bar_note(&self) -> Option<String> {
        let quality = &self.results.as_ref()?.quality;
        let start = self.run_start.as_ref()?;
        if start.answer.as_ref()?.proposed != start.seed {
            return None;
        }
        let gave_up = self.tracking_run.session_state == Some(tracker_core::SessionState::Lost);
        lost_bar_note(quality.gap_count, quality.reseed_count, gave_up)
    }

    /// Says that the chosen lift found no reps where the app sees another one.
    pub fn no_reps_note(&self) -> Option<String> {
        let results = self.results.as_ref()?;
        let chosen = self.chosen_lift?;
        if !results.reps.is_empty() {
            return None;
        }
        let answer = self.run_start.as_ref()?.answer.as_ref()?;
        let before = LiftClassification {
            lift: answer.lift,
            hint: answer.hint,
            reason: answer.reason.clone(),
        };
        let path = results.bar_path.points();
        let app = crate::prepass::lift_after_tracking(before, path, answer.plate_px);
        no_reps_note(chosen, app.lift)
    }

    pub(super) fn counting_start_at(&self, frame: u64) -> Option<String> {
        counting_start_note(frame, self.metadata.fps_num, self.metadata.fps_den)
    }

    /// Whether Track was pressed on this video. The app proposes no bar after
    /// that.
    pub fn a_run_has_started(&self) -> bool {
        self.run_start.is_some()
    }

    /// Remembers how the run that is starting was seeded.
    pub(in crate::app) fn note_run_start(&mut self, seed: Seed) {
        self.run_start = Some(RunStart {
            seed,
            answer: self.app_answer.clone(),
            from_path: None,
        });
        self.tracking_run.plate_px = self.run_plate_px();
    }

    /// The `.run.json` of the results `lift` was counted for.
    pub(super) fn run_info(&self, lift: LiftType) -> Option<RunInfo> {
        let start = self.run_start.as_ref()?;
        let (lift_reason, lift_chosen_by) = run_info::lift_provenance(
            self.chosen_lift.is_some(),
            start
                .from_path
                .as_ref()
                .map(|a| a.reason.as_str())
                .or(start.answer.as_ref().map(|a| a.reason.as_str())),
        );
        Some(RunInfo {
            lift: run_info::lift_name(lift).to_string(),
            lift_reason,
            lift_chosen_by,
            // A run in the window only ever starts from a person's Seed.
            verified: true,
            seed_frame: start.seed.frame_index,
            seed: [start.seed.position.x, start.seed.position.y],
            detected_plate_px: start.answer.as_ref().map(|a| a.plate_px),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use super::super::test_support::{deadlift_bar_path, dummy_tracking_handle, meta, TempVideo};
    use super::super::Mode;
    use super::*;
    use crate::prepass_job::{PrepassHandle, PrepassMessage};
    use crate::run_info::ChosenBy;
    use crate::tracking::{self, TrackingRunState};
    use tracker_core::{PhaseOrder, Point};

    fn proposal(lift: LiftType, hint: Option<LiftHint>) -> SeedProposal {
        SeedProposal {
            frame_index: 7,
            position: Point::new(12.0, 34.0),
            plate_diameter_px: 80.0,
            lift: LiftClassification {
                lift,
                hint,
                reason: "test reason".to_string(),
            },
            confidence: 0.87,
        }
    }

    fn search(state: &mut AppState, found: SeedProposal) {
        let (tx, rx) = std::sync::mpsc::channel();
        state.attach_prepass(PrepassHandle::new(rx, Arc::default()));
        tx.send(PrepassMessage::Done(Ok(Some(found)))).unwrap();
        assert!(state.poll_prepass());
    }

    fn state_with(lift: LiftType, hint: Option<LiftHint>) -> AppState {
        let mut state = AppState::new(PathBuf::from("x.mp4"), meta(Some(30)));
        search(&mut state, proposal(lift, hint));
        state
    }

    /// Finishes a run over the deadlift path, as the tracking worker would.
    fn finish_run(state: &mut AppState) {
        let (handle, tx) = tracking::TrackingHandle::for_test();
        state.job = Job::Tracking {
            handle,
            paused: false,
        };
        state.tracking_run = TrackingRunState::started();
        state.note_run_start(state.seed.expect("seeded"));
        tx.send(tracking::TrackingMessage::Done(deadlift_bar_path()))
            .unwrap();
        assert!(state.poll_tracking());
    }

    #[test]
    fn an_automatic_answer_never_overwrites_the_persons_choice() {
        let mut state = AppState::new(PathBuf::from("x.mp4"), meta(Some(30)));
        state.choose_lift(LiftType::Bench);
        search(&mut state, proposal(LiftType::Deadlift, None));
        assert_eq!(state.shown_lift(), LiftType::Bench);
        state.confirm_proposal().unwrap();
        assert_eq!(state.lift(), LiftType::Bench);
    }

    #[test]
    fn a_run_from_a_late_proposal_says_when_counting_starts() {
        let note = "Counting starts at 0:03.0. Earlier reps are not included.";
        let found = |frame_index| SeedProposal {
            frame_index,
            ..proposal(LiftType::Deadlift, None)
        };
        let video = TempVideo::new("counting-start");
        let mut state = AppState::new(video.path.clone(), meta(Some(500)));
        search(&mut state, found(90));
        assert!(state.banner_text().contains(note));
        state.choose_lift(LiftType::Deadlift);
        assert!(state.banner_text().contains(note), "also once chosen");
        state.confirm_proposal().unwrap();
        assert_eq!(state.counting_start_note(), None, "no results yet");
        finish_run(&mut state);
        assert_eq!(state.counting_start_note().as_deref(), Some(note));

        let video = TempVideo::new("counting-start-early");
        let mut state = AppState::new(video.path.clone(), meta(Some(500)));
        search(&mut state, found(7));
        assert!(!state.banner_text().contains("Counting starts"));
        state.confirm_proposal().unwrap();
        finish_run(&mut state);
        assert_eq!(state.counting_start_note(), None);
    }

    #[test]
    fn a_seed_placed_by_hand_says_nothing_about_when_counting_starts() {
        let video = TempVideo::new("counting-start-by-hand");
        let mut state = AppState::new(video.path.clone(), meta(Some(500)));
        search(
            &mut state,
            SeedProposal {
                frame_index: 90,
                ..proposal(LiftType::Deadlift, None)
            },
        );
        // A click beside the proposal corrects it and keeps its answer.
        state.set_mode(Mode::PlacingSeed);
        assert!(state.place_seed(Point::new(20.0, 34.0)));
        assert!(state.app_answer.is_some(), "a correction");
        finish_run(&mut state);
        assert_eq!(state.counting_start_note(), None);
    }

    #[test]
    fn the_choice_can_be_made_while_the_bar_is_searched_for() {
        let (_tx, rx) = std::sync::mpsc::channel();
        let mut state = AppState::new(PathBuf::from("x.mp4"), meta(Some(30)));
        state.attach_prepass(PrepassHandle::new(rx, Arc::default()));
        state.choose_lift(LiftType::Squat);
        assert_eq!(state.lift(), LiftType::Squat);
        assert!(state.is_finding_bar());
    }

    #[test]
    fn the_person_can_correct_a_proposal_before_confirming_it() {
        let mut state = state_with(LiftType::Squat, None);
        assert_eq!(state.shown_lift(), LiftType::Squat);
        state.choose_lift(LiftType::Deadlift);
        assert_eq!(state.shown_lift(), LiftType::Deadlift);
        assert!(state.seed.is_none(), "choosing confirms nothing");
        state.confirm_proposal().unwrap();
        assert_eq!(state.lift(), LiftType::Deadlift);
    }

    #[test]
    fn the_choice_stays_when_the_bar_is_picked_again() {
        let mut state = state_with(LiftType::Squat, None);
        state.choose_lift(LiftType::Bench);
        state.reject_proposal();
        assert_eq!(state.lift(), LiftType::Bench);
        state.set_mode(Mode::PlacingSeed);
        assert!(state.place_seed(Point::new(1.0, 1.0)));
        assert_eq!(state.lift(), LiftType::Bench);
    }

    #[test]
    fn the_hint_stays_after_confirming_and_after_a_correcting_click() {
        let hint = Some(LiftHint::SquatOrBench);
        let mut state = state_with(LiftType::Unknown, hint);
        assert_eq!(state.lift_hint(), hint);
        state.confirm_proposal().unwrap();
        assert_eq!(state.lift_hint(), hint);

        let mut state = state_with(LiftType::Deadlift, None);
        state.set_mode(Mode::PlacingSeed);
        state.set_frame(7);
        assert!(state.place_seed(Point::new(12.0, 34.0)));
        state.note_run_start(state.seed.unwrap());
        let info = state.run_info(state.lift()).unwrap();
        assert_eq!(info.lift_reason, "test reason");
        assert_eq!(info.detected_plate_px, Some(80.0));
    }

    #[test]
    fn a_seed_far_from_the_proposal_forgets_the_apps_answer() {
        let mut state = state_with(LiftType::Unknown, Some(LiftHint::SquatOrBench));
        state.set_mode(Mode::PlacingSeed);
        assert!(state.place_seed(Point::new(500.0, 500.0)));
        assert_eq!(state.lift_hint(), None);
        state.note_run_start(state.seed.unwrap());
        let info = state.run_info(state.lift()).unwrap();
        assert_eq!(info.lift_reason, run_info::NOT_LOOKED_FOR);
        assert_eq!(info.detected_plate_px, None);
    }

    #[test]
    fn a_run_from_the_proposal_says_that_the_bar_was_lost() {
        let video = TempVideo::new("lift-bar-lost");
        let mut state = AppState::new(video.path.clone(), meta(Some(30)));
        search(&mut state, proposal(LiftType::Deadlift, None));
        state.confirm_proposal().unwrap();
        finish_run(&mut state);
        state.results.as_mut().unwrap().quality.reseed_count = 3;
        assert_eq!(
            state.lost_bar_note().unwrap(),
            "The bar was lost 3 times. Check the path against the video."
        );
        // A Seed placed by hand is a manual run.
        state.run_start.as_mut().unwrap().answer = None;
        assert_eq!(state.lost_bar_note(), None);
    }

    #[test]
    fn a_chosen_lift_without_reps_names_the_lift_the_path_shows() {
        let video = TempVideo::new("lift-no-reps");
        let mut state = AppState::new(video.path.clone(), meta(Some(30)));
        search(&mut state, proposal(LiftType::Deadlift, None));
        state.confirm_proposal().unwrap();
        state.choose_lift(LiftType::Squat);
        finish_run(&mut state);
        state.results.as_mut().unwrap().reps.clear();
        assert_eq!(
            state.no_reps_note().unwrap(),
            "No reps found as Squat. The path looks like a Deadlift."
        );
    }

    #[test]
    fn the_banner_asks_for_an_unknown_lift_until_one_is_chosen() {
        let mut state = state_with(LiftType::Unknown, Some(LiftHint::SquatOrBench));
        let asked = state.banner_text();
        assert!(
            asked.contains("Squat or bench press: please choose"),
            "{asked}"
        );
        state.choose_lift(LiftType::Bench);
        let told = state.banner_text();
        assert!(told.contains("chosen by you"), "{told}");
        assert!(!told.contains("please choose"), "{told}");

        let open = state_with(LiftType::Unknown, None).banner_text();
        assert!(
            open.contains("Which lift is this? Please choose."),
            "{open}"
        );
    }

    #[test]
    fn a_new_choice_counts_the_reps_again_without_tracking() {
        let video = TempVideo::new("lift-recount");
        let mut state = AppState::new(video.path.clone(), meta(Some(30)));
        search(&mut state, proposal(LiftType::Unknown, None));
        state.confirm_proposal().unwrap();
        finish_run(&mut state);
        state.job = Job::Idle; // the export has ended
        let orders = |s: &AppState| -> Vec<PhaseOrder> {
            s.results().unwrap().reps.iter().map(|r| r.order).collect()
        };
        assert!(!orders(&state).contains(&PhaseOrder::ConcentricFirst));

        state.choose_lift(LiftType::Deadlift);
        assert_eq!(orders(&state), [PhaseOrder::ConcentricFirst]);
        assert_eq!(state.shown_lift(), LiftType::Deadlift);
        assert!(state.is_idle(), "nothing was started");
        let info = state.run_info(state.results().unwrap().lift).unwrap();
        assert_eq!(info.lift, "deadlift");
        assert_eq!(info.lift_chosen_by, ChosenBy::Person);
        assert!(info.verified);
    }

    #[test]
    fn the_lift_cannot_be_changed_while_a_run_is_going() {
        let mut state = state_with(LiftType::Squat, None);
        state.job = Job::Tracking {
            handle: dummy_tracking_handle(),
            paused: false,
        };
        assert!(!state.can_choose_lift());
        state.choose_lift(LiftType::Deadlift);
        assert_ne!(state.lift(), LiftType::Deadlift);
        assert!(state.busy_hint().is_some());
    }

    /// Confirms a proposal saying `lift` with a plate of `plate` pixels,
    /// then finishes a run over `path`.
    fn run_over_path(
        state: &mut AppState,
        lift: LiftType,
        plate: f64,
        path: &[tracker_core::PathPoint],
    ) {
        let mut found = proposal(lift, None);
        found.plate_diameter_px = plate;
        search(state, found);
        state.confirm_proposal().unwrap();
        let (handle, tx) = tracking::TrackingHandle::for_test();
        state.job = Job::Tracking {
            handle,
            paused: false,
        };
        state.tracking_run = TrackingRunState::started();
        state.note_run_start(state.seed.expect("seeded"));
        let timebase = tracker_core::Timebase::new(30, 1).unwrap();
        let samples: Vec<_> = path
            .iter()
            .map(|p| {
                super::super::test_support::sample(
                    p.frame_index,
                    p.position.x,
                    p.position.y,
                    p.source,
                )
            })
            .collect();
        let bar_path = tracker_core::BarPath::new(&samples, &[], timebase, 0);
        tx.send(tracking::TrackingMessage::Done(bar_path)).unwrap();
        assert!(state.poll_tracking());
    }

    fn run_over_a_cut_off_squat(state: &mut AppState, lift: LiftType) {
        let (plate, path) = crate::recorded_paths::recorded("SQUAT_A");
        run_over_path(state, lift, plate, &path);
    }

    /// Down `depth` pixels from the top edge's reach and back, moving from
    /// the first frame.
    fn dip(depth: u32) -> Vec<tracker_core::PathPoint> {
        (0..=2 * depth)
            .map(|i| tracker_core::PathPoint {
                frame_index: u64::from(i),
                t_seconds: f64::from(i) / 30.0,
                position: tracker_core::Point::new(
                    100.0,
                    20.0 + f64::from(depth - i.abs_diff(depth)),
                ),
                source: tracker_core::Source::Tracked,
                confidence: None,
            })
            .collect()
    }

    #[test]
    fn the_tracked_path_names_the_lift_before_the_reps_are_counted() {
        for searched in [LiftType::Unknown, LiftType::Deadlift] {
            let video = TempVideo::new("lift-from-path");
            let mut state = AppState::new(video.path.clone(), meta(Some(500)));
            run_over_a_cut_off_squat(&mut state, searched);
            let results = state.results().unwrap();
            assert_eq!(results.lift, LiftType::Squat);
            assert_eq!(results.reps.len(), 2);
            assert_eq!(state.shown_lift(), LiftType::Squat);
            let info = state.run_info(results.lift).unwrap();
            assert_eq!(info.lift, "squat");
            assert_eq!(info.lift_chosen_by, ChosenBy::App);
            assert!(info.lift_reason.contains("cut off"), "{}", info.lift_reason);
        }
    }

    #[test]
    fn the_plate_size_judges_the_live_count_the_results_and_a_recount_alike() {
        // A pull of 130 beside one of 221 is under 0.8 of a 170 px plate and
        // over 0.8 of a 150 px one.
        for (plate, reps) in [(170.0, 1), (150.0, 2)] {
            let video = TempVideo::new("lift-plate");
            let mut state = AppState::new(video.path.clone(), meta(Some(500)));
            let mut found = proposal(LiftType::Deadlift, None);
            found.plate_diameter_px = plate;
            search(&mut state, found);
            state.confirm_proposal().unwrap();
            let (handle, tx) = tracking::TrackingHandle::for_test();
            state.job = Job::Tracking {
                handle,
                paused: false,
            };
            state.tracking_run = TrackingRunState::started();
            state.note_run_start(state.seed.expect("seeded"));
            let bar_path = pulls(&[221.0, 130.0]);
            for p in bar_path.points() {
                state
                    .tracking_run
                    .apply(tracking::TrackingMessage::Progress {
                        video_frame_index: p.frame_index,
                        position: p.position,
                        source: p.source,
                        state: tracker_core::SessionState::Tracking,
                    });
            }
            let timebase = tracker_core::Timebase::new(30, 1).unwrap();
            let live = state
                .tracking_run
                .live_rep_count(timebase, None, LiftType::Deadlift);
            assert_eq!(live, Some(reps), "live, plate {plate}");
            let summary = state
                .tracking_run
                .live_summary(timebase, None, LiftType::Deadlift)
                .unwrap();
            assert_eq!(summary.completed_reps, reps, "summary, plate {plate}");
            tx.send(tracking::TrackingMessage::Done(bar_path)).unwrap();
            assert!(state.poll_tracking());
            assert_eq!(state.results().unwrap().reps.len(), reps, "{plate}");

            state.job = Job::Idle;
            state.choose_lift(LiftType::Squat);
            state.choose_lift(LiftType::Deadlift);
            assert_eq!(state.results().unwrap().reps.len(), reps, "recount");
        }
    }

    /// A rest on the floor, then a pull and its lowering for each height.
    fn pulls(heights: &[f64]) -> tracker_core::BarPath {
        let floor = 600.0;
        let mut ys = vec![floor; 45];
        for &height in heights {
            let up: Vec<f64> = (1..=30)
                .map(|i| floor - height * f64::from(i) / 30.0)
                .collect();
            ys.extend(&up);
            ys.extend([floor - height; 10]);
            ys.extend(up.iter().rev());
            ys.extend([floor; 45]);
        }
        let samples: Vec<_> = (0u64..)
            .zip(ys)
            .map(|(i, y)| {
                super::super::test_support::sample(i, 100.0, y, tracker_core::Source::Tracked)
            })
            .collect();
        let timebase = tracker_core::Timebase::new(30, 1).unwrap();
        tracker_core::BarPath::new(&samples, &[], timebase, 0)
    }

    #[test]
    fn a_plate_cut_off_between_the_two_depths_asks_squat_or_bench() {
        let video = TempVideo::new("lift-path-asks");
        let mut state = AppState::new(video.path.clone(), meta(Some(500)));
        run_over_path(&mut state, LiftType::Deadlift, 100.0, &dip(87));
        assert_eq!(state.results().unwrap().lift, LiftType::Unknown);
        assert_eq!(state.lift_hint(), Some(LiftHint::SquatOrBench));
    }

    #[test]
    fn a_later_run_whose_path_says_nothing_keeps_the_proposals_answer() {
        let video = TempVideo::new("lift-retrack");
        let mut state = AppState::new(video.path.clone(), meta(Some(500)));
        run_over_a_cut_off_squat(&mut state, LiftType::Deadlift);
        assert_eq!(state.results().unwrap().lift, LiftType::Squat);

        state.job = Job::Idle;
        finish_run(&mut state);

        assert_eq!(state.results().unwrap().lift, LiftType::Deadlift);
        assert_eq!(state.shown_lift(), LiftType::Deadlift);
        let info = state.run_info(LiftType::Deadlift).unwrap();
        assert_eq!(info.lift_reason, "test reason");
    }

    #[test]
    fn the_tracked_path_never_wins_over_the_person() {
        let video = TempVideo::new("lift-path-person");
        let mut state = AppState::new(video.path.clone(), meta(Some(500)));
        state.choose_lift(LiftType::Bench);
        run_over_a_cut_off_squat(&mut state, LiftType::Unknown);
        assert_eq!(state.results().unwrap().lift, LiftType::Bench);
    }

    #[test]
    fn a_reason_that_already_asks_is_not_asked_twice() {
        let mut found = proposal(LiftType::Unknown, Some(LiftHint::SquatOrBench));
        found.lift.reason = "Squat or bench press: please choose (down and up 1 plates)".into();
        let mut state = AppState::new(PathBuf::from("x.mp4"), meta(Some(30)));
        search(&mut state, found);
        let banner = state.banner_text();
        assert_eq!(banner.matches("please choose").count(), 1, "{banner}");
        assert!(
            banner.starts_with("Proposed bar (confidence 87%). Confirm only if this is the bar."),
            "{banner}"
        );
    }

    #[test]
    fn not_chosen_cannot_be_chosen() {
        let mut state = state_with(LiftType::Squat, None);
        state.confirm_proposal().unwrap();
        state.choose_lift(LiftType::Unknown);
        assert_eq!(state.lift(), LiftType::Squat);
    }
}
