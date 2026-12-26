//! What comes first when several rows are true at once, and that nothing is
//! dropped for it.

use super::results::{finished, with_gaps};
use super::*;
use crate::app::guidance::{steps, StepState};
use crate::app::state::test_support::{remove_scale, start_export};
use crate::app::state::ExportKind;
use crate::export_job::ExportMessage;
use crate::save_error::SaveError;

fn also(card: &Guidance) -> Vec<&str> {
    card.also.iter().map(|c| c.title.as_str()).collect()
}

fn save_fails(app: &mut TrackerApp) {
    let tx = start_export(state(app), ExportKind::Auto);
    tx.send(ExportMessage::Error(SaveError::other("raw words")))
        .unwrap();
    tx.send(ExportMessage::Done).unwrap();
    assert!(state(app).poll_export());
}

#[test]
fn files_not_saved_come_before_a_missing_scale_and_both_are_said() {
    let mut app = with_bar(0);
    finish_run(state(&mut app), two_rep_bar_path());
    save_fails(&mut app);
    let card = guidance(&app);
    assert_eq!(card.title, "The files were not saved");
    assert_eq!(also(&card), ["Speeds are in pixels"]);
    let set = card.also[0].button.as_ref().unwrap();
    assert_eq!(set.1, GuidanceAction::SetScale);
}

#[test]
fn the_order_of_importance_is_the_designs() {
    // Everything that can be wrong at once with a finished run.
    let path = with_gaps(&two_rep_bar_path(), &[5]);
    let mut app = finished(228, LiftType::Squat, path);
    let state_ = state(&mut app);
    remove_scale(state_);
    state_.choose_lift(LiftType::Bench);
    let reps = std::mem::take(&mut state_.results_mut().as_mut().unwrap().reps);
    state_.note_playback_failed("no such encoder");
    let checks = [
        "No reps found",
        "Look at 1 moment",
        "Reps before 0:07.6 may be missing",
        "Speeds are in pixels",
        "Your saved files are out of date",
        "This rep can't be played",
    ];
    let card = guidance(&app);
    assert_eq!(card.title, checks[0]);
    assert_eq!(also(&card), checks[1..]);

    let tx = start_export(state(&mut app), ExportKind::RepClips);
    let card = guidance(&app);
    assert_eq!(card.title, "Saving your files");
    assert_eq!(also(&card), checks);
    drop(tx);
    state(&mut app).poll_export();
    let card = guidance(&app);
    assert_eq!(card.title, checks[0], "no clip is missing without reps");
    assert_eq!(also(&card), checks[1..]);
    state(&mut app).results_mut().as_mut().unwrap().reps = reps;
    let card = guidance(&app);
    assert_eq!(card.title, "The rep clips were not saved");
    assert_eq!(also(&card), checks[1..]);

    save_fails(&mut app);
    let card = guidance(&app);
    assert_eq!(card.title, "The files were not saved");
    assert_eq!(also(&card)[0], "The rep clips were not saved");
    // "Try again" writes them all, so they are not called out of date too.
    let mut rest = checks[1..].to_vec();
    rest.retain(|t| *t != "Your saved files are out of date");
    assert_eq!(also(&card)[1..], rest);

    state(&mut app).toggle_calibrating();
    let card = guidance(&app);
    assert_eq!(card.title, "Click the top edge of the plate");
    assert_eq!(also(&card)[0], "The files were not saved");

    state(&mut app).set_frame(60);
    app.failed_picture = Some((60, "broken".to_string()));
    assert_eq!(guidance(&app).title, "The picture at 0:02.0 can't be read");

    app.open_error = Some(OpenFailure {
        path: PathBuf::from("/v/a.mp4"),
        error: ProbeError::NoVideoStream,
    });
    let card = guidance(&app);
    assert_eq!(card.title, "There is no video in this file");
    assert_eq!(also(&card)[0], "The picture at 0:02.0 can't be read");
}

#[test]
fn a_failed_open_leaves_a_way_back_to_the_loaded_video() {
    let mut app = with_bar(0);
    app.open_error = Some(OpenFailure {
        path: PathBuf::from("/v/a.mp4"),
        error: ProbeError::NoVideoStream,
    });
    let card = guidance(&app);
    assert_eq!(labels(&card), ["Open another video", "Back to my video"]);
}

#[test]
fn a_bar_found_while_the_plate_is_clicked_waits_beside_the_clicks() {
    let mut app = with_video();
    state(&mut app).toggle_calibrating();
    deliver_proposal(state(&mut app), proposal(7, LiftType::Squat));
    let card = guidance(&app);
    assert_eq!(card.title, "Click the top edge of the plate");
    assert_eq!(also(&card), ["The app found a bar"]);
    let show = card.also[0].button.as_ref().unwrap();
    assert_eq!(show.1, GuidanceAction::ShowBar);
}

#[test]
fn a_problem_beside_a_card_that_waits_is_not_hidden() {
    // A bar found late, while the plate is clicked and then in every state
    // that comes before both.
    let mut app = with_video();
    state(&mut app).toggle_calibrating();
    deliver_proposal(state(&mut app), proposal(228, LiftType::Squat));
    let late = "Reps before 0:07.6 may be missing";
    let card = guidance(&app);
    assert_eq!(card.title, "Click the top edge of the plate");
    assert_eq!(also(&card), ["The app found a bar", late]);

    let frame = state(&mut app).current_frame();
    app.failed_picture = Some((frame, "broken".to_string()));
    let card = guidance(&app);
    assert_eq!(card.title, "The picture at 0:00.0 can't be read");
    assert_eq!(also(&card), ["The app found a bar", late]);

    app.open_error = failed_to_open(ProbeError::NoVideoStream).open_error;
    let card = guidance(&app);
    assert_eq!(also(&card)[1..], ["The app found a bar", late]);

    // The same bar, not looked at yet while the person is about to click it.
    let mut app = with_video();
    state(&mut app).toggle_placing_seed();
    deliver_proposal(state(&mut app), proposal(228, LiftType::Squat));
    let card = guidance(&app);
    assert_eq!(card.title, "Click the end of your bar");
    assert_eq!(also(&card), ["The app found a bar", late]);
}

#[test]
fn raw_errors_are_only_in_the_technical_message() {
    let raw = "raw words";
    let mut opened = TrackerApp::empty();
    let stderr = raw.to_string();
    opened.open_error = Some(OpenFailure {
        path: PathBuf::from("/v/a.mp4"),
        error: ProbeError::FfprobeFailed { stderr },
    });

    let mut picture = with_video();
    picture.failed_picture = Some((0, raw.to_string()));

    let mut searched = with_video();
    let tx = search(&mut searched);
    tx.send(PrepassMessage::Done(Err(raw.to_string()))).unwrap();
    state(&mut searched).poll_prepass();

    let mut tracked = with_bar(0);
    let tx = start_run(state(&mut tracked));
    tx.send(TrackingMessage::Error(raw.to_string())).unwrap();
    state(&mut tracked).poll_tracking();

    let mut saved = finished(0, LiftType::Squat, two_rep_bar_path());
    save_fails(&mut saved);

    let mut played = finished(0, LiftType::Squat, two_rep_bar_path());
    state(&mut played).note_playback_failed(raw);

    for app in [opened, picture, searched, tracked, saved, played] {
        let card = guidance(&app);
        let said = format!("{} {} {:?}", card.title, card.text, card.steps);
        assert!(!said.contains(raw), "{said}");
        assert!(card.technical.unwrap().contains(raw), "{}", card.title);
    }
}

#[test]
fn an_error_of_an_earlier_run_is_gone_when_a_new_one_starts() {
    let mut app = finished(0, LiftType::Squat, two_rep_bar_path());
    save_fails(&mut app);
    state(&mut app).note_playback_failed("broken");
    let _tx = start_run(state(&mut app));
    let card = guidance(&app);
    assert_eq!(card.title, "0 reps so far");
    assert!(card.also.is_empty(), "{:?}", card.also);
}

// -- The step strip --------------------------------------------------------

fn strip(app: &TrackerApp) -> [(&'static str, StepState); 4] {
    steps(app, &guidance(app)).map(|s| (s.label, s.state))
}

#[test]
fn the_steps_follow_the_work() {
    use Kind::{CheckThis, Done as AllDone, Stopped, Working, YourTurn};
    use StepState::{Current, Done, Skipped, Todo};
    let names = |states: [StepState; 4]| {
        let scale = if states[1] == Skipped {
            "Scale skipped"
        } else {
            "Scale"
        };
        ["Bar", scale, "Track", "Results"]
            .iter()
            .copied()
            .zip(states)
            .collect::<Vec<_>>()
    };
    let check = |app: &TrackerApp, states: [StepState; 4]| {
        assert_eq!(strip(app).to_vec(), names(states));
    };

    check(&TrackerApp::empty(), [Todo; 4]);
    let failed = failed_to_open(ProbeError::NoVideoStream);
    check(&failed, [Current(Stopped), Todo, Todo, Todo]);

    let mut app = with_video();
    check(&app, [Current(YourTurn), Todo, Todo, Todo]);
    let tx = search(&mut app);
    check(&app, [Current(Working), Todo, Todo, Todo]);
    drop(tx);

    let mut app = with_bar(0);
    check(&app, [Done, Current(YourTurn), Todo, Todo]);
    set_scale(&mut app, 100.0);
    check(&app, [Done, Done, Current(AllDone), Todo]);
    state(&mut app).toggle_placing_seed();
    check(&app, [Current(YourTurn), Done, Todo, Todo]);

    let mut app = with_bar(0);
    state(&mut app).toggle_calibrating();
    state(&mut app).skip_scale();
    assert_eq!(state(&mut app).mode(), Mode::ViewOnly);
    check(&app, [Done, Skipped, Current(YourTurn), Todo]);
    let _tx = lose_the_bar(&mut app, 230);
    check(&app, [Done, Skipped, Current(CheckThis), Todo]);
    finish_run(state(&mut app), two_rep_bar_path());
    check(&app, [Done, Skipped, Done, Current(CheckThis)]);
    state(&mut app).toggle_calibrating();
    check(&app, [Done, Current(YourTurn), Done, Done]);
}

#[test]
fn a_new_bar_beside_results_can_be_tracked_or_left() {
    let mut app = finished(0, LiftType::Squat, two_rep_bar_path());
    state(&mut app).set_mode(Mode::PlacingSeed);
    let card = guidance(&app);
    assert_eq!(card.title, "Click the end of your bar");
    assert_eq!(labels(&card), ["Keep these results"]);
    assert_eq!(strip(&app)[0].1, StepState::Current(Kind::YourTurn));

    assert!(state(&mut app).place_seed(Point::new(200.0, 1.0)));
    assert!(
        state(&mut app).results().is_some(),
        "kept until the next run"
    );
    let card = guidance(&app);
    assert_eq!(card.buttons[0].1, GuidanceAction::Track);
    assert_eq!(strip(&app)[2].1, StepState::Current(Kind::Done));
}
