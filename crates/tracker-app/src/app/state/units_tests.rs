//! Results numbers carry their unit, and the data files can be written again
//! under a new Calibration.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::test_support::{one_rep_bar_path, rendered_text, state_in_review};
use super::{AppState, Mode, SessionResults};
use crate::test_clips::TempDir;

fn calibrate(state: &mut AppState, meters: f64) {
    state.toggle_calibrating();
    state.place_calibration_point(tracker_core::Point::new(0.0, 0.0));
    state.place_calibration_point(tracker_core::Point::new(100.0, 0.0));
    state.set_calibration_length(meters);
}

fn shows(state: &mut AppState, text: &str) -> bool {
    rendered_text(state).iter().any(|t| t == text)
}

#[test]
fn every_rep_table_column_and_the_chart_say_their_unit() {
    let mut state = state_in_review();
    state.calibration = None;
    state.rebuild_results();
    for header in ["DEPTH\npx", "PEAK V\npx/s", "MEAN V\npx/s"] {
        assert!(shows(&mut state, header), "no {header:?}");
    }
    assert!(shows(&mut state, "MEAN CONCENTRIC VELOCITY BY REP (px/s)"));

    calibrate(&mut state, 1.0);
    for header in ["DEPTH\nm", "PEAK V\nm/s", "MEAN V\nm/s"] {
        assert!(shows(&mut state, header), "no {header:?}");
    }
    assert!(shows(&mut state, "MEAN CONCENTRIC VELOCITY BY REP (m/s)"));
}

/// A finished run whose files were written uncalibrated, on a video in `dir`,
/// then calibrated.
fn state_with_stale_files(dir: &Path) -> (AppState, Vec<PathBuf>) {
    let mut state = state_in_review();
    state.calibration = None;
    state.choose_lift(tracker_core::LiftType::Squat);
    state.data_basis = state.file_basis(tracker_core::LiftType::Squat);
    state.overlay_basis = state.data_basis;
    state.video_path = dir.join("lift.mp4");
    let files: Vec<PathBuf> = [
        "lift.csv",
        "lift.json",
        "lift.reps.csv",
        "lift.reps.json",
        "lift.overlay.mp4",
    ]
    .iter()
    .map(|name| dir.join(name))
    .collect();
    for file in &files {
        std::fs::write(file, "old").expect("write");
    }
    state.exported_files = files.clone();
    calibrate(&mut state, 1.0);
    (state, files)
}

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

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).expect("read")
}

#[test]
fn rewriting_writes_the_four_data_files_from_what_is_on_screen() {
    let dir = TempDir::new("rewrite");
    let (mut state, files) = state_with_stale_files(dir.path());
    assert!(state.exports_are_stale());
    assert!(state.can_rewrite_data_files());

    state.start_data_rewrite();
    assert!(state.is_exporting(), "the rewrite is a job");
    assert!(!state.can_rewrite_data_files(), "one job at a time");
    assert!(!state.can_start_tracking() && !state.can_export_rep_clips());
    finish(&mut state);

    let results = SessionResults::build(one_rep_bar_path(), state.calibration, 0);
    let velocity = results.velocity.as_ref().ok().map(Vec::as_slice);
    let cal = state.calibration.as_ref();
    let path = &results.bar_path;
    let expected = [
        tracker_core::export_csv(path, cal, velocity),
        tracker_core::export_json(path, cal, velocity),
        tracker_core::export_reps_csv(&results.metrics),
        tracker_core::export_reps_json(&results.metrics),
    ];
    for (file, expected) in files.iter().zip(expected) {
        assert_eq!(read(file), expected, "{}", file.display());
    }
    assert_eq!(read(&files[4]), "old", "the overlay video is left alone");
    assert_eq!(state.exported_files(), files, "no file listed twice");
    assert!(state.export_errors().is_empty());
    assert!(!state.exports_are_stale());
    assert_eq!(std::fs::read_dir(dir.path()).expect("dir").count(), 5);
}

#[test]
fn a_rewrite_that_fails_says_so_and_the_files_stay_out_of_date() {
    let dir = TempDir::new("rewrite-fails");
    let (mut state, files) = state_with_stale_files(dir.path());
    std::fs::remove_file(&files[1]).expect("remove");
    std::fs::create_dir(&files[1]).expect("a folder where the JSON goes");

    state.start_data_rewrite();
    finish(&mut state);

    assert_eq!(
        state.export_errors().len(),
        1,
        "{:?}",
        state.export_errors()
    );
    assert!(state.export_errors()[0].message.contains("lift.json"));
    assert!(state.exports_are_stale());
    assert!(state.can_rewrite_data_files(), "it can be tried again");
}

#[test]
fn a_calibration_changed_during_the_rewrite_leaves_the_files_out_of_date() {
    let dir = TempDir::new("rewrite-recalibrated");
    let (mut state, _) = state_with_stale_files(dir.path());

    state.start_data_rewrite();
    state.set_calibration_length(0.5);
    finish(&mut state);

    assert!(state.exports_are_stale());
}

#[test]
fn the_rewrite_button_is_offered_only_while_the_files_are_out_of_date() {
    let dir = TempDir::new("rewrite-button");
    let (mut state, _) = state_with_stale_files(dir.path());
    assert!(shows(&mut state, "Update the files"));

    state.start_data_rewrite();
    finish(&mut state);
    assert!(!shows(&mut state, "Update the files"));
}

const OVERLAY_NOTE: &str = "The overlay video is out of date";
const MIXED_NOTE: &str = "The last update did not finish, so they may not match each other.";

#[test]
fn after_a_rewrite_the_overlay_is_said_to_use_the_earlier_calibration() {
    let dir = TempDir::new("overlay-note");
    let (mut state, _) = state_with_stale_files(dir.path());
    assert!(!shows(&mut state, OVERLAY_NOTE), "one message is enough");

    state.start_data_rewrite();
    finish(&mut state);
    assert!(shows(&mut state, OVERLAY_NOTE));

    // Back to the calibration the overlay was made with.
    state.calibration = None;
    state.rebuild_results();
    assert!(!shows(&mut state, OVERLAY_NOTE));
}

#[test]
fn the_overlays_calibration_is_the_one_the_run_exported_with() {
    let dir = TempDir::new("overlay-calibration");
    let mut state = state_in_review();
    state.video_path = dir.path().join("lift.mp4");
    let results = state.results.clone().expect("results");
    // The overlay itself fails here, there being no video: list it by hand.
    state.start_export(&results);
    finish(&mut state);
    state
        .exported_files
        .push(dir.path().join("lift.overlay.mp4"));
    state.export_errors.clear();
    assert!(!shows(&mut state, OVERLAY_NOTE));

    calibrate(&mut state, 0.5);
    state.start_data_rewrite();
    finish(&mut state);
    assert!(shows(&mut state, OVERLAY_NOTE));
}

#[test]
fn no_overlay_is_mentioned_if_none_was_written() {
    let dir = TempDir::new("overlay-none");
    let (mut state, files) = state_with_stale_files(dir.path());
    state.exported_files = files[..4].to_vec();

    state.start_data_rewrite();
    finish(&mut state);
    assert!(!shows(&mut state, OVERLAY_NOTE));
}

#[test]
fn files_left_by_a_failed_rewrite_stay_out_of_date_until_one_succeeds() {
    let dir = TempDir::new("rewrite-mixed");
    let (mut state, files) = state_with_stale_files(dir.path());
    state.start_data_rewrite();
    finish(&mut state);
    assert!(!state.exports_are_stale());

    // Written at 1 m; rewrite at 2 m, the JSON failing; back to 1 m.
    state.set_calibration_length(2.0);
    std::fs::remove_file(&files[1]).expect("remove");
    std::fs::create_dir(&files[1]).expect("a folder where the JSON goes");
    state.start_data_rewrite();
    finish(&mut state);
    state.set_calibration_length(1.0);
    state.set_mode(Mode::ViewOnly);

    assert!(state.exports_are_stale(), "the CSV holds 2 m values");
    assert!(shows(&mut state, "The files were not saved"));
    assert!(shows(&mut state, "Choose another folder…"));
    // As exporting the rep clips does.
    state.export_errors.clear();
    assert!(shows(&mut state, MIXED_NOTE));
    assert!(shows(&mut state, "Update the files"));

    std::fs::remove_dir(&files[1]).expect("remove");
    state.start_data_rewrite();
    finish(&mut state);
    assert!(!state.exports_are_stale());
    assert!(!shows(&mut state, MIXED_NOTE));
}

#[test]
fn a_rewrite_that_is_still_running_is_not_said_to_have_failed() {
    let dir = TempDir::new("rewrite-running");
    let (mut state, _) = state_with_stale_files(dir.path());
    state.start_data_rewrite();
    assert!(state.is_exporting());
    assert!(!shows(&mut state, MIXED_NOTE));
    finish(&mut state);
    assert!(!shows(&mut state, MIXED_NOTE));
}
