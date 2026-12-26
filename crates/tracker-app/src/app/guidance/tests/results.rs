//! The rows about a finished run and its files.

use super::*;
use crate::app::guidance::review;
use crate::app::state::test_support::{deadlift_bar_path, one_rep_bar_path, start_export};
use crate::app::state::ExportKind;
use crate::export_job::ExportMessage;
use crate::save_error::{SaveError, SaveProblem};
use tracker_core::{BarPath, Gap, Sample, Timebase};

/// Results of `path` with a scale, the way a run from the app's own proposal
/// on `frame` leaves them.
pub(super) fn finished(frame: u64, lift: LiftType, path: BarPath) -> TrackerApp {
    let mut app = with_video();
    deliver_proposal(state(&mut app), proposal(frame, lift));
    state(&mut app).confirm_proposal().unwrap();
    set_scale(&mut app, 134.0);
    finish_run(state(&mut app), path);
    app
}

pub(super) fn squats() -> TrackerApp {
    finished(0, LiftType::Squat, two_rep_bar_path())
}

/// The same path, lost at each of `starts`.
pub(super) fn with_gaps(path: &BarPath, starts: &[u64]) -> BarPath {
    let samples: Vec<Sample> = path
        .points()
        .iter()
        .map(|p| Sample {
            frame_index: p.frame_index,
            position: p.position,
            source: p.source,
            confidence: None,
        })
        .collect();
    let gaps: Vec<Gap> = starts
        .iter()
        .map(|&start| Gap { start, end: start })
        .collect();
    BarPath::new(&samples, &gaps, Timebase::new(30, 1).unwrap(), 0)
}

fn still() -> BarPath {
    let samples: Vec<Sample> = (0..30)
        .map(|frame_index| Sample {
            frame_index,
            position: Point::new(1.0, 1.0),
            source: Source::Tracked,
            confidence: None,
        })
        .collect();
    BarPath::new(&samples, &[], Timebase::new(30, 1).unwrap(), 0)
}

pub(super) fn fail_to_save(app: &mut TrackerApp, kind: ExportKind, problems: &[SaveProblem]) {
    let tx = start_export(state(app), kind);
    for &problem in problems {
        let message = format!("{problem:?} for x.csv");
        tx.send(ExportMessage::Error(SaveError { problem, message }))
            .unwrap();
    }
    tx.send(ExportMessage::Done).unwrap();
    assert!(state(app).poll_export());
}

#[test]
fn files_being_written() {
    let mut app = squats();
    let _tx = start_export(state(&mut app), ExportKind::Auto);
    says(
        &app,
        Kind::Working,
        "Saving your files",
        "Your results are ready below.",
        &[],
    );
}

#[test]
fn files_cannot_be_written() {
    use SaveProblem::{DiskFull, NoPermission, Other};
    let cases = [
        (
            vec![NoPermission; 2],
            "You don't have permission to write in this folder.",
        ),
        (vec![DiskFull], "The disk is full."),
        (vec![Other], "Something went wrong while writing."),
        // What the person can do something about is said, wherever it is.
        (vec![Other, DiskFull], "The disk is full."),
    ];
    for (problems, reason) in cases {
        let mut app = squats();
        fail_to_save(&mut app, ExportKind::Auto, &problems);
        let card = says(
            &app,
            Kind::Stopped,
            "The files were not saved",
            &format!("{reason} Your results are still here."),
            &["Choose another folder…", "Try again"],
        );
        let raw = card.technical.expect("the raw errors");
        assert_eq!(raw.lines().count(), problems.len(), "{raw}");
    }
}

#[test]
fn a_folder_chosen_while_a_job_ran() {
    let choose = |app: &mut TrackerApp| {
        let folder = PathBuf::from("/nonexistent-tracker-test/y");
        state(app).choose_export_folder(folder, vec![]);
    };
    let mut app = squats();
    let tx = start_export(state(&mut app), ExportKind::RepClips);
    choose(&mut app);
    tx.send(ExportMessage::Done).unwrap();
    assert!(state(&mut app).poll_export());
    says(
        &app,
        Kind::CheckThis,
        "Your folder was not used",
        "The app was still busy when you chose it.",
        &["Choose another folder…", "Leave it"],
    );

    // There is a word about it during a run too.
    let mut app = squats();
    let _tx = start_run(state(&mut app));
    choose(&mut app);
    let card = guidance(&app);
    assert_eq!(card.title, "0 reps so far");
    assert_eq!(card.also[0].title, "Your folder was not used");
    let choose_again = card.also[0].button.as_ref().unwrap().1;
    assert!(app.why_it_waits(choose_again).is_some());
}

#[test]
fn a_chosen_folder_with_files_of_the_same_names() {
    let mut app = squats();
    fail_to_save(&mut app, ExportKind::Auto, &[SaveProblem::DiskFull]);
    let folder = PathBuf::from("/v/Exports");
    let names = ["x.csv", "x.json", "x.overlay.mp4"].map(String::from);
    state(&mut app).choose_export_folder(folder.clone(), names.to_vec());
    let card = says(
        &app,
        Kind::CheckThis,
        "This folder already has files with these names",
        "",
        &["Keep them", "Replace them"],
    );
    assert_eq!(card.files, names);
    assert!(card.buttons[0].1.is_the_way_on(card.kind));
    let raw = card.technical.as_deref();
    assert_eq!(raw, Some("/v/Exports\nx.csv\nx.json\nx.overlay.mp4"));
    assert_eq!(card.also[0].title, "The files were not saved");

    // Under another card it has the button that destroys nothing.
    app.failed_picture = Some((state(&mut app).current_frame(), "broken".to_string()));
    let card = guidance(&app);
    assert_eq!(
        card.also[0].title,
        "This folder already has files with these names"
    );
    assert_eq!(card.also[0].files, names);
    let (label, action) = card.also[0].button.as_ref().unwrap();
    assert_eq!(
        (&**label, *action),
        ("Keep them", GuidanceAction::LeaveFolder)
    );
    app.failed_picture = None;

    // A long list does not push the buttons out of sight.
    let clips: Vec<_> = (1..=9).map(|n| format!("x.rep{n:02}.mp4")).collect();
    state(&mut app).choose_export_folder(folder, clips.clone());
    let card = guidance(&app);
    assert_eq!(card.files[..6], clips[..6]);
    assert_eq!(card.files[6..], ["and 3 more"]);
    let raw = card.technical.unwrap();
    assert_eq!(raw, format!("/v/Exports\n{}", clips.join("\n")));
}

#[test]
fn no_reps_other_lift_fits() {
    let mut app = finished(0, LiftType::Deadlift, one_rep_bar_path());
    state(&mut app).choose_lift(LiftType::Squat);
    finish_run(state(&mut app), deadlift_bar_path());
    state(&mut app).results_mut().as_mut().unwrap().reps.clear();
    let card = says(
        &app,
        Kind::CheckThis,
        "No squats found",
        "The bar went up first and then down. That looks like a deadlift.",
        &["Count as deadlift", "Keep squat"],
    );
    let deadlift = GuidanceAction::ChooseLift(LiftType::Deadlift);
    assert_eq!(card.buttons[0].1, deadlift);
    let titles: Vec<_> = card.also.iter().map(|c| c.title.as_str()).collect();
    assert!(!titles.contains(&"No reps found"), "said once: {titles:?}");

    state(&mut app).keep_lift();
    assert_eq!(guidance(&app).title, "No reps found");
}

#[test]
fn no_deadlifts_found_when_the_bar_went_down_first() {
    let mut app = finished(0, LiftType::Squat, two_rep_bar_path());
    state(&mut app).choose_lift(LiftType::Deadlift);
    finish_run(state(&mut app), two_rep_bar_path());
    state(&mut app).results_mut().as_mut().unwrap().reps.clear();
    says(
        &app,
        Kind::CheckThis,
        "No deadlifts found",
        "The bar went down first and then up. That looks like a squat.",
        &["Count as squat", "Keep deadlift"],
    );
}

#[test]
fn no_reps() {
    let app = finished(0, LiftType::Squat, still());
    says(
        &app,
        Kind::CheckThis,
        "No reps found",
        "Look at the line. If it isn't on your bar, start again.",
        &["Start again"],
    );
}

#[test]
fn lost_and_found_again() {
    let path = with_gaps(&two_rep_bar_path(), &[5, 12, 40]);
    let app = finished(0, LiftType::Squat, path);
    says(
        &app,
        Kind::CheckThis,
        "Look at 3 moments",
        "The bar was lost there and found again. Is the line still on your bar?",
        &["Go to the first one"],
    );
    let path = with_gaps(&two_rep_bar_path(), &[5]);
    let app = finished(0, LiftType::Squat, path);
    assert_eq!(guidance(&app).title, "Look at 1 moment");
}

#[test]
fn a_bar_placed_by_hand_is_said_to_be_lost_too() {
    let mut app = with_bar(228);
    set_scale(&mut app, 134.0);
    let path = with_gaps(&two_rep_bar_path(), &[5, 12]);
    finish_run(state(&mut app), path);
    let card = guidance(&app);
    assert_eq!(card.title, "Look at 2 moments");
    // The person chose where to start.
    assert!(card.also.is_empty(), "{:?}", card.also);
}

/// The bar was lost at each of `starts`, the last time for good: the clip or
/// "Finish here" ended the run before it was found.
fn lost_for_good(starts: &[u64]) -> TrackerApp {
    let path = with_gaps(&two_rep_bar_path(), starts);
    let end = path.points().last().unwrap().frame_index;
    let lost = starts.last().unwrap();
    let seen: Vec<Sample> = path
        .points()
        .iter()
        .filter(|p| p.frame_index < *lost)
        .map(|p| Sample {
            frame_index: p.frame_index,
            position: p.position,
            source: p.source,
            confidence: None,
        })
        .collect();
    let mut gaps = path.gaps().to_vec();
    gaps.last_mut().unwrap().end = end;
    let path = BarPath::new(&seen, &gaps, path.timebase(), 0);
    finished(0, LiftType::Squat, path)
}

#[test]
fn a_run_finished_while_the_bar_was_lost_does_not_say_it_was_found() {
    // "Finish here" while the app waits for a click: the run stays at the loss.
    let mut app = lost_for_good(&[5, 50]);
    state(&mut app).tracking_run_mut().session_state = Some(SessionState::NeedsReseed);
    says(
        &app,
        Kind::CheckThis,
        "Look at 2 moments",
        "The bar was lost there, and not found again after the last one. \
         Reps after that are not counted.",
        &["Go to the first one", "Track again"],
    );
}

#[test]
fn a_bar_that_was_not_found_again_is_not_said_to_be_found() {
    let app = lost_for_good(&[5, 50]);
    let card = says(
        &app,
        Kind::CheckThis,
        "Look at 2 moments",
        "The bar was lost there, and not found again after the last one. \
         Reps after that are not counted.",
        &["Go to the first one", "Track again"],
    );
    assert_eq!(
        card.steps,
        [
            "Turn off \"Search on by itself after a loss\" in the tracking settings.",
            "Track again. When the app loses the bar, click on it.",
        ]
    );

    let mut app = lost_for_good(&[50]);
    state(&mut app).settings_mut().auto_resume_on_loss = false;
    let card = says(
        &app,
        Kind::CheckThis,
        "Look at 1 moment",
        "The bar was lost there and not found again. Reps after that are not counted.",
        &["Go to the first one", "Track again"],
    );
    // It asks for a click already.
    assert_eq!(card.steps.len(), 1, "{:?}", card.steps);
}

#[test]
fn counting_starts_late() {
    let app = finished(228, LiftType::Squat, two_rep_bar_path());
    says(
        &app,
        Kind::CheckThis,
        "Reps before 0:07.6 may be missing",
        "The app first saw the bar there.",
        &["Start earlier"],
    );
}

#[test]
fn no_scale() {
    let mut app = with_bar(0);
    finish_run(state(&mut app), two_rep_bar_path());
    says(
        &app,
        Kind::CheckThis,
        "Speeds are in pixels",
        "Set the scale to see metres per second. You don't have to track again.",
        &["Set the scale"],
    );
}

#[test]
fn files_out_of_date() {
    let title = "Your saved files are out of date";
    let buttons = &["Update the files"];
    let mut app = squats();
    state(&mut app).choose_lift(LiftType::Bench);
    let text = "You changed the lift after they were saved.";
    says(&app, Kind::CheckThis, title, text, buttons);

    let mut app = squats();
    set_scale(&mut app, 100.0);
    let text = "You changed the scale after they were saved.";
    says(&app, Kind::CheckThis, title, text, buttons);

    state(&mut app).choose_lift(LiftType::Bench);
    let text = "You changed the scale and the lift after they were saved.";
    says(&app, Kind::CheckThis, title, text, buttons);
}

#[test]
fn an_old_overlay_video_is_said_with_a_way_to_renew_it() {
    let mut app = squats();
    let state = state(&mut app);
    state.choose_lift(LiftType::Bench);
    // The data files are written again, and the overlay video is not.
    let tx = start_export(state, ExportKind::DataRewrite);
    tx.send(ExportMessage::Done).unwrap();
    assert!(state.poll_export());
    says(
        &app,
        Kind::CheckThis,
        "The overlay video is out of date",
        "You changed the lift after it was made, so its rep marks can differ.",
        &["Make it again"],
    );
}

/// The card called `title` among all there are about the results.
fn card_about(app: &mut TrackerApp, title: &str) -> Guidance {
    let mut cards = review::cards(state(app)).into_iter();
    let card = cards.find(|card| card.title == title);
    card.unwrap_or_else(|| panic!("nothing about {title}"))
}

#[test]
fn every_change_is_named_in_a_whole_sentence() {
    let changes = [
        ("the lift", false, true),
        ("the scale", true, false),
        ("the scale and the lift", true, true),
    ];
    let ends_well = |app: &mut TrackerApp, kind| {
        let tx = start_export(state(app), kind);
        tx.send(ExportMessage::Done).unwrap();
        assert!(state(app).poll_export());
    };
    for (what, scale, lift) in changes {
        let mut app = squats();
        state(&mut app).start_rep_clip_export();
        ends_well(&mut app, ExportKind::RepClips);
        if scale {
            set_scale(&mut app, 100.0);
        }
        if lift {
            state(&mut app).choose_lift(LiftType::Bench);
        }
        let files = card_about(&mut app, "Your saved files are out of date");
        let said = format!("You changed {what} after they were saved.");
        assert_eq!(files.text, said);

        ends_well(&mut app, ExportKind::DataRewrite);
        let overlay = card_about(&mut app, "The overlay video is out of date");
        let said = format!("You changed {what} after it was made, so its rep marks can differ.");
        assert_eq!(overlay.text, said);
        let clips = card_about(&mut app, "The rep clips are out of date");
        assert_eq!(
            clips.text,
            format!("You changed {what} after they were made.")
        );
        assert_eq!(labels(&clips), ["Export rep clips"]);
    }
}

#[test]
fn a_rep_does_not_play() {
    let mut app = squats();
    state(&mut app).toggle_rep_clip(1);
    state(&mut app).note_playback_failed("no such encoder");
    let card = says(
        &app,
        Kind::CheckThis,
        "This rep can't be played",
        "Your results are not affected.",
        &["Try again"],
    );
    assert_eq!(card.technical.as_deref(), Some("no such encoder"));
}

#[test]
fn all_fine() {
    let mut app = squats();
    let results = state(&mut app).results_mut().as_mut().unwrap();
    let seconds = results.set_duration_seconds().unwrap();
    results.loss_percent = vec![None, Some(14.46)];
    let card = says(
        &app,
        Kind::Done,
        &format!("2 reps in {seconds:.1} s"),
        "Rep 2 was 14.5% slower than rep 1. Your limit is 20%. \
         The files are saved next to the video.",
        &["Show the files", "Export rep clips"],
    );
    assert!(card.also.is_empty(), "{:?}", card.also);

    for (loss, words) in [(-3.0, "3.0% faster than"), (0.02, "as fast as")] {
        let results = state(&mut app).results_mut().as_mut().unwrap();
        results.loss_percent = vec![None, Some(loss)];
        let text = guidance(&app).text;
        assert!(
            text.contains(&format!("Rep 2 was {words} rep 1.")),
            "{text}"
        );
    }
}

#[test]
fn a_single_rep_is_compared_with_nothing() {
    let app = finished(0, LiftType::Squat, one_rep_bar_path());
    let card = guidance(&app);
    assert!(card.title.starts_with("1 rep in "), "{}", card.title);
    assert_eq!(card.text, "The files are saved next to the video.");
}
