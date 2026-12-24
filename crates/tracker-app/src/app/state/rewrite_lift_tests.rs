//! A changed lift marks the files written before, and rewriting settles them.

use std::path::Path;
use std::time::{Duration, Instant};

use super::super::test_support::{deadlift_bar_path, rendered_text, state_in_review};
use super::*;
use crate::run_info::{read_run_info, ChosenBy};
use crate::test_clips::TempDir;

const DATA_NOTE: &str = "The lift changed after these files were written.";
const OVERLAY_NOTE: &str = "The overlay video still uses the earlier lift, so its rep marks can \
                            differ. Re-track to update it.";
const CLIPS_NOTE: &str = "The rep clips still use the earlier lift. Export all rep clips again \
                          to update them.";

fn finish(state: &mut AppState) {
    let started = Instant::now();
    while state.is_exporting() {
        state.poll_export();
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "never finished"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn shows(state: &mut AppState, text: &str) -> bool {
    rendered_text(state).iter().any(|t| t == text)
}

/// A finished run with no lift chosen, exported into `dir`. There is no video,
/// so the overlay fails and is listed by hand.
fn exported(dir: &Path) -> AppState {
    let mut state = state_in_review();
    state.video_path = dir.join("lift.mp4");
    let seed = state.seed.expect("seeded");
    state.note_run_start(seed);
    state.bar_path = Some(deadlift_bar_path());
    let results = state.build_results(deadlift_bar_path());
    state.start_export(&results);
    state.set_results(results);
    finish(&mut state);
    state.export_errors.clear();
    state.exported_files.push(dir.join("lift.overlay.mp4"));
    state
}

fn run_file(dir: &Path) -> crate::run_info::RunInfo {
    read_run_info(&dir.join("lift.run.json"))
        .expect("readable")
        .expect("written")
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).expect("read")
}

#[test]
fn the_export_lists_the_run_file_with_the_data_files() {
    let dir = TempDir::new("lift-run-file");
    let state = exported(dir.path());
    assert!(state
        .exported_files()
        .contains(&dir.path().join("lift.run.json")));
    let info = run_file(dir.path());
    assert_eq!(info.lift, "unknown");
    assert_eq!(info.lift_chosen_by, ChosenBy::App);
    assert!(!state.exports_are_stale());
}

#[test]
fn a_changed_lift_marks_the_files_and_a_rewrite_brings_them_up_to_date() {
    let dir = TempDir::new("lift-rewrite");
    let mut state = exported(dir.path());
    let reps = dir.path().join("lift.reps.json");
    let before = read(&reps);

    state.choose_lift(LiftType::Deadlift);
    assert_eq!(state.data_change(), Some(Changed::Lift));
    assert!(shows(&mut state, DATA_NOTE));
    assert!(shows(&mut state, "Rewrite CSV/JSON"));
    assert!(!shows(&mut state, OVERLAY_NOTE), "one message is enough");
    assert_eq!(read(&reps), before, "nothing is written before the button");

    state.start_data_rewrite();
    finish(&mut state);
    assert!(!state.exports_are_stale());
    assert!(!shows(&mut state, DATA_NOTE));
    assert!(shows(&mut state, OVERLAY_NOTE));
    let results = state.results.as_ref().expect("results");
    assert_eq!(
        read(&reps),
        tracker_core::export_reps_json(&results.metrics)
    );
    assert_ne!(read(&reps), before);
    let info = run_file(dir.path());
    assert_eq!(info.lift, "deadlift");
    assert_eq!(info.lift_chosen_by, ChosenBy::Person);
}

#[test]
fn choosing_the_exported_lift_again_leaves_nothing_out_of_date() {
    let dir = TempDir::new("lift-back");
    let mut state = exported(dir.path());
    state.choose_lift(LiftType::Deadlift);
    state.start_data_rewrite();
    finish(&mut state);
    state.choose_lift(LiftType::Squat);
    assert!(state.exports_are_stale());
    state.choose_lift(LiftType::Deadlift);
    assert!(!state.exports_are_stale());
    assert_eq!(state.overlay_change(), Some(Changed::Lift));
}

#[test]
fn choosing_the_lift_the_app_named_records_the_person_at_once() {
    let dir = TempDir::new("lift-same");
    let mut state = exported(dir.path());
    state.choose_lift(LiftType::Deadlift);
    state.start_data_rewrite();
    finish(&mut state);
    // As if the app had named it: forget that a person chose.
    state.chosen_lift = None;

    state.choose_lift(LiftType::Deadlift);
    assert!(!state.exports_are_stale());
    assert_eq!(run_file(dir.path()).lift_chosen_by, ChosenBy::Person);
}

#[test]
fn rep_clips_of_an_earlier_lift_are_said_to_be_out_of_date() {
    let dir = TempDir::new("lift-clips");
    let mut state = exported(dir.path());
    state.choose_lift(LiftType::Deadlift);
    state.start_data_rewrite();
    finish(&mut state);
    state.start_rep_clip_export();
    finish(&mut state);
    state.export_errors.clear();
    assert!(!shows(&mut state, CLIPS_NOTE));

    state.choose_lift(LiftType::Squat);
    state.start_data_rewrite();
    finish(&mut state);
    assert_eq!(state.rep_clips_change(), Some(Changed::Lift));
    assert!(shows(&mut state, CLIPS_NOTE));
}

#[test]
fn rep_clips_left_by_an_earlier_run_are_still_warned_about() {
    let dir = TempDir::new("lift-clips-retrack");
    let mut state = exported(dir.path());
    state.choose_lift(LiftType::Deadlift);
    state.start_data_rewrite();
    finish(&mut state);
    state.start_rep_clip_export();
    finish(&mut state);
    state.export_errors.clear();
    assert!(!state.rep_clips_are_of_an_earlier_run());

    // As a finished Re-track does.
    let results = state.results.clone().expect("results");
    state.start_export(&results);
    finish(&mut state);
    assert!(shows(
        &mut state,
        "The rep clips are from the earlier run. Export all rep clips again to update them."
    ));

    state.export_errors.clear();
    state.start_rep_clip_export();
    finish(&mut state);
    assert!(!state.rep_clips_are_of_an_earlier_run());
}

#[test]
fn both_changes_are_named() {
    let dir = TempDir::new("lift-both");
    let mut state = exported(dir.path());
    state.choose_lift(LiftType::Deadlift);
    state.calibration = None;
    state.rebuild_results();
    assert_eq!(state.data_change(), Some(Changed::Both));
    assert!(shows(
        &mut state,
        "The calibration and the lift changed after these files were written."
    ));
}
