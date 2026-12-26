//! Each row of the design's table, word for word, and what comes first when
//! several rows are true at once.

mod order;
mod results;
mod window;

use std::path::PathBuf;
use std::sync::mpsc::Sender;

use tracker_core::{LiftClassification, LiftType, Point, SeedProposal, SessionState, Source};

use super::{guidance, Guidance, GuidanceAction, Kind};
use crate::app::state::test_support::{
    deliver_proposal, finish_run, meta, press, start_run, start_strategy_test, two_rep_bar_path,
};
use crate::app::state::{AppState, Mode};
use crate::app::{OpenFailure, TrackerApp};
use crate::ffprobe::ProbeError;
use crate::prepass_job::{PrepassHandle, PrepassMessage};
use crate::tracking::TrackingMessage;

/// A window on a clip of ten seconds.
fn with_video() -> TrackerApp {
    let mut app = TrackerApp::empty();
    let path = PathBuf::from("/nonexistent-tracker-test/x.mp4");
    app.state = Some(AppState::new(path, meta(Some(300))));
    app.texture_frame = Some(0);
    app
}

fn state(app: &mut TrackerApp) -> &mut AppState {
    app.state.as_mut().expect("open")
}

/// The same with a Seed on `frame` and the lift chosen.
fn with_bar(frame: i64) -> TrackerApp {
    let mut app = with_video();
    state(&mut app).set_frame(frame);
    state(&mut app).set_mode(Mode::PlacingSeed);
    assert!(state(&mut app).place_seed(Point::new(1.0, 1.0)));
    state(&mut app).choose_lift(LiftType::Squat);
    app
}

fn proposal(frame_index: u64, lift: LiftType) -> SeedProposal {
    SeedProposal {
        frame_index,
        position: Point::new(12.0, 34.0),
        plate_diameter_px: 80.0,
        lift: LiftClassification {
            lift,
            hint: None,
            reason: "test reason".to_string(),
        },
        confidence: 0.87,
    }
}

fn search(app: &mut TrackerApp) -> Sender<PrepassMessage> {
    let (tx, rx) = std::sync::mpsc::channel();
    state(app).attach_prepass(PrepassHandle::new(rx, Default::default()));
    tx
}

/// Two clicks on the plate `px` pixels apart.
fn set_scale(app: &mut TrackerApp, px: f64) {
    let state = state(app);
    state.toggle_calibrating();
    state.place_calibration_point(Point::new(0.0, 0.0));
    state.place_calibration_point(Point::new(0.0, px));
}

fn progress(frame: u64, source: Source, state: SessionState) -> TrackingMessage {
    TrackingMessage::Progress {
        video_frame_index: frame,
        position: Point::new(1.0, 1.0),
        source,
        state,
    }
}

/// Tracks to `frame` and loses the bar there, waiting for a click.
fn lose_the_bar(app: &mut TrackerApp, frame: u64) -> Sender<TrackingMessage> {
    let state = state(app);
    state.settings_mut().auto_resume_on_loss = false;
    let tx = start_run(state);
    let before = progress(frame - 1, Source::Tracked, SessionState::Tracking);
    let lost = progress(frame, Source::Interpolated, SessionState::NeedsReseed);
    for message in [before, lost] {
        tx.send(message).unwrap();
    }
    assert!(state.poll_tracking());
    tx
}

fn labels(card: &Guidance) -> Vec<&str> {
    card.buttons.iter().map(|b| b.0.as_str()).collect()
}

/// Checks one row: kind, title, text and buttons.
#[track_caller]
fn says(app: &TrackerApp, kind: Kind, title: &str, text: &str, buttons: &[&str]) -> Guidance {
    let card = guidance(app);
    assert_eq!(card.title, title);
    assert_eq!(card.text, text);
    assert_eq!(card.kind, kind);
    assert_eq!(labels(&card), buttons);
    card
}

// -- Opening ---------------------------------------------------------------

fn failed_to_open(error: ProbeError) -> TrackerApp {
    let mut app = TrackerApp::empty();
    app.open_error = Some(OpenFailure {
        path: PathBuf::from("/v/squat.mp4"),
        error,
    });
    app
}

#[test]
fn no_video() {
    says(
        &TrackerApp::empty(),
        Kind::YourTurn,
        "Open a video of your set",
        "Film from the side, with the end of the bar in the picture.",
        &["Open video…"],
    );
}

#[test]
fn ffmpeg_missing() {
    let card = says(
        &failed_to_open(ProbeError::FfprobeNotFound),
        Kind::Stopped,
        "This video can't be opened yet",
        "The app needs ffmpeg to read videos, and it can't find it on this computer.",
        &["Try again"],
    );
    let command = card.command.expect("a command to copy");
    if cfg!(target_os = "macos") {
        assert_eq!(command, "brew install ffmpeg");
    } else if cfg!(target_os = "linux") {
        assert_eq!(command, "sudo apt install ffmpeg");
    }
    assert_eq!(card.steps.len(), 2);
    assert!(card.technical.unwrap().contains("/v/squat.mp4"));
}

#[test]
fn file_has_no_video() {
    says(
        &failed_to_open(ProbeError::NoVideoStream),
        Kind::Stopped,
        "There is no video in this file",
        "Choose an MP4, MOV, MKV, AVI or WebM file.",
        &["Open another video"],
    );
}

#[test]
fn any_other_open_failure() {
    let stderr = "ffmpeg not found, no video stream".to_string();
    for error in [
        // The words of an error do not decide, its type does.
        ProbeError::FfprobeFailed { stderr },
        ProbeError::InvalidJson("eof".to_string()),
        ProbeError::InvalidFrameRate("0/0".to_string()),
    ] {
        says(
            &failed_to_open(error),
            Kind::Stopped,
            "This video can't be opened",
            "The file may be damaged or still being copied.",
            &["Try again", "Open another video"],
        );
    }
}

#[test]
fn a_video_being_opened_is_named() {
    let mut app = TrackerApp::empty();
    let (_tx, result) = std::sync::mpsc::channel();
    app.probe = Some(crate::probe_worker::ProbeHandle {
        path: PathBuf::from("/v/squat.mp4"),
        result,
    });
    says(&app, Kind::Working, "Opening your video", "squat.mp4", &[]);
}

#[test]
fn a_picture_cannot_be_read() {
    let mut app = with_video();
    state(&mut app).set_frame(60);
    app.failed_picture = Some((60, "broken".to_string()));
    let card = says(
        &app,
        Kind::CheckThis,
        "The picture at 0:02.0 can't be read",
        "The rest of the video may be fine.",
        &["Go to the next picture"],
    );
    assert_eq!(
        card.technical.as_deref(),
        Some("failed to decode frame 60: broken")
    );

    // There is no next one after the last.
    state(&mut app).set_frame(299);
    app.failed_picture = Some((299, "broken".to_string()));
    assert_eq!(labels(&guidance(&app)), ["Go to the previous picture"]);

    state(&mut app).set_frame(61);
    assert_ne!(guidance(&app).kind, Kind::CheckThis, "another picture");
}

#[test]
fn clicked_too_early() {
    let mut app = with_video();
    state(&mut app).set_frame(60);
    app.early_click = Some(60);
    says(
        &app,
        Kind::CheckThis,
        "This picture is still loading",
        "Click again when it shows.",
        &[],
    );
    app.texture_frame = Some(60);
    assert_ne!(guidance(&app).kind, Kind::CheckThis, "it shows now");
}

// -- The bar ---------------------------------------------------------------

#[test]
fn searching_the_bar() {
    let mut app = with_video();
    let tx = search(&mut app);
    tx.send(PrepassMessage::Progress { done: 1, total: 4 })
        .unwrap();
    state(&mut app).poll_prepass();
    let card = says(
        &app,
        Kind::Working,
        "Looking for your bar",
        "You can also click the end of the bar yourself.",
        &["Cancel"],
    );
    assert_eq!(card.progress, Some(0.25));
}

#[test]
fn bar_found() {
    let mut app = with_video();
    deliver_proposal(state(&mut app), proposal(7, LiftType::Squat));
    let card = says(
        &app,
        Kind::YourTurn,
        "Is this your bar?",
        "Look at the marker in the video.",
        &["Yes, that's my bar", "Not the bar"],
    );
    assert!(card.also.is_empty(), "found at the start: {:?}", card.also);
}

#[test]
fn bar_found_after_the_start_says_which_reps_are_missing() {
    let mut app = with_video();
    deliver_proposal(state(&mut app), proposal(228, LiftType::Squat));
    let card = guidance(&app);
    assert_eq!(card.title, "Is this your bar?");
    assert_eq!(card.also[0].title, "Reps before 0:07.6 may be missing");
}

#[test]
fn bar_found_not_in_view() {
    let mut app = with_video();
    deliver_proposal(state(&mut app), proposal(7, LiftType::Squat));
    state(&mut app).set_proposal_in_view(false);
    says(
        &app,
        Kind::YourTurn,
        "The app found a bar",
        "Look at it before you confirm.",
        &["Show the bar", "Not the bar"],
    );
}

#[test]
fn no_bar_found() {
    let mut app = with_video();
    let tx = search(&mut app);
    tx.send(PrepassMessage::Done(Err("broken".to_string())))
        .unwrap();
    state(&mut app).poll_prepass();
    let card = says(
        &app,
        Kind::YourTurn,
        "Click the end of your bar",
        "The app looked for a moving plate and found none.",
        &["Search again"],
    );
    assert_eq!(card.technical.as_deref(), Some("broken"));
}

#[test]
fn without_a_search_nothing_is_said_about_one() {
    let mut app = with_video();
    let _tx = search(&mut app);
    state(&mut app).cancel_prepass();
    says(
        &app,
        Kind::YourTurn,
        "Click the end of your bar",
        "Go to a picture that shows it. The app follows it from there.",
        &["Search again"],
    );
}

#[test]
fn lift_not_clear() {
    let mut app = with_video();
    deliver_proposal(state(&mut app), proposal(7, LiftType::Unknown));
    assert_eq!(guidance(&app).title, "Is this your bar?", "the bar first");
    state(&mut app).confirm_proposal().unwrap();
    let card = says(
        &app,
        Kind::YourTurn,
        "Which lift is this?",
        "Squat and bench press go down first, a deadlift goes up first.",
        &["Squat", "Bench press", "Deadlift"],
    );
    let bench = GuidanceAction::ChooseLift(LiftType::Bench);
    assert_eq!(card.buttons[1].1, bench);
}

// -- The scale -------------------------------------------------------------

#[test]
fn scale_first_click() {
    let mut app = with_bar(0);
    state(&mut app).toggle_calibrating();
    says(
        &app,
        Kind::YourTurn,
        "Click the top edge of the plate",
        "Two clicks on the plate turn pixels into metres.",
        &["Skip, use px/s", "Move the bar"],
    );
}

#[test]
fn scale_second_click() {
    let mut app = with_bar(0);
    state(&mut app).toggle_calibrating();
    state(&mut app).place_calibration_point(Point::new(1.0, 1.0));
    says(
        &app,
        Kind::YourTurn,
        "Now click the bottom edge",
        "The top edge is set. Click straight below it.",
        &["Undo first click", "Move the bar"],
    );
    state(&mut app).undo_first_click();
    assert_eq!(guidance(&app).title, "Click the top edge of the plate");
}

#[test]
fn clicks_too_close() {
    let mut app = with_bar(0);
    state(&mut app).toggle_calibrating();
    for _ in 0..2 {
        state(&mut app).place_calibration_point(Point::new(1.0, 1.0));
    }
    let card = says(
        &app,
        Kind::CheckThis,
        "These two clicks are too close",
        "Click two opposite edges of the plate.",
        &[],
    );
    assert!(card.technical.is_some());
    // The next click is the first of a new pair.
    state(&mut app).place_calibration_point(Point::new(1.0, 1.0));
    assert_eq!(guidance(&app).title, "Now click the bottom edge");
}

#[test]
fn scale_set() {
    let mut app = with_bar(0);
    set_scale(&mut app, 134.2);
    let card = says(
        &app,
        Kind::Done,
        "Scale set: 0.450 m is 134 px",
        "The line should touch both edges of the plate.",
        &["Track the set", "Measure again"],
    );
    assert_eq!(card.plate.map(|p| p.edges_clicked), Some(2));

    state(&mut app).toggle_calibrating();
    assert_eq!(labels(&guidance(&app)), ["Keep the scale", "Move the bar"]);
    state(&mut app).skip_scale();
    assert_eq!(guidance(&app), card);
}

#[test]
fn without_a_bar_to_move_or_after_a_run_the_scale_is_all_that_is_asked() {
    let mut no_bar = with_video();
    let mut tracked = with_bar(0);
    finish_run(state(&mut tracked), two_rep_bar_path());
    for app in [&mut no_bar, &mut tracked] {
        state(app).toggle_calibrating();
        assert_eq!(labels(&guidance(app)), ["Skip, use px/s"]);
    }
}

#[test]
fn moving_the_bar() {
    // With the button on the card and with Place Seed in the toolbar.
    let mut by_button = with_bar(0);
    state(&mut by_button).toggle_calibrating();
    press(state(&mut by_button), "Move the bar");
    let mut by_toolbar = with_bar(0);
    state(&mut by_toolbar).toggle_placing_seed();
    for mut app in [by_button, by_toolbar] {
        let card = says(
            &app,
            Kind::YourTurn,
            "Click the end of your bar",
            "Go to a picture that shows it. The app follows it from there.",
            &["Keep the bar", "Search again"],
        );
        let keep = card.buttons[0].1;
        assert!(!keep.is_the_way_on(card.kind), "a click on the bar is");
        assert!(state(&mut app).seed().is_some(), "until the click");
        assert!(state(&mut app).place_seed(Point::new(3.0, 3.0)));
        assert_ne!(guidance(&app).title, "Click the end of your bar");
    }
}

#[test]
fn keeping_the_bar_changes_nothing() {
    let mut app = with_video();
    deliver_proposal(state(&mut app), proposal(7, LiftType::Squat));
    state(&mut app).confirm_proposal().unwrap();
    set_scale(&mut app, 134.0);
    let (seed, before) = (state(&mut app).seed(), guidance(&app));
    state(&mut app).toggle_placing_seed();
    press(state(&mut app), "Keep the bar");
    assert_eq!(guidance(&app), before);
    assert_eq!(state(&mut app).seed(), seed);
    assert_eq!(state(&mut app).lift(), LiftType::Squat);
    assert_eq!(state(&mut app).mode(), Mode::ViewOnly);
    assert!(!state(&mut app).is_finding_bar());
}

#[test]
fn searching_again_removes_the_bar_and_looks_for_one() {
    let mut app = with_bar(0);
    set_scale(&mut app, 134.0);
    let mut failed = with_bar(0);
    let tx = start_run(state(&mut failed));
    tx.send(TrackingMessage::Error("broken".to_string()))
        .unwrap();
    state(&mut failed).poll_tracking();
    for app in [&mut app, &mut failed] {
        state(app).toggle_placing_seed();
        press(state(app), "Search again");
        assert!(state(app).seed().is_none());
        assert!(state(app).is_finding_bar());
        let card = guidance(app);
        assert_eq!(card.title, "Looking for your bar");
        assert!(card.also.is_empty(), "{:?}", card.also);
    }
    assert!(state(&mut app).calibration().is_some(), "the scale stays");
}

#[test]
fn bar_set_no_scale() {
    let mut app = with_bar(0);
    says(
        &app,
        Kind::YourTurn,
        "Set the scale or start tracking",
        "Without a scale, speeds are in pixels.",
        &["Set the scale", "Track the set"],
    );
    let _tx = start_strategy_test(state(&mut app));
    let card = guidance(&app);
    assert_eq!(card.title, "Testing strategies", "tracking has to wait");
    assert_eq!(card.progress, Some(0.25));
}

// -- A run -----------------------------------------------------------------

#[test]
fn tracking() {
    let mut app = with_bar(0);
    let tx = start_run(state(&mut app));
    let card = says(
        &app,
        Kind::Working,
        "0 reps so far",
        "The app follows the bar to the end of the video and saves the files by itself.",
        &["Pause", "Finish here"],
    );
    assert_eq!(card.progress, Some(0.0));
    // Every rep takes 31 frames of this clip; the count follows the tracker.
    for point in crate::app::state::test_support::two_rep_bar_path().points() {
        tx.send(TrackingMessage::Progress {
            video_frame_index: point.frame_index,
            position: point.position,
            source: Source::Tracked,
            state: SessionState::Tracking,
        })
        .unwrap();
    }
    state(&mut app).poll_tracking();
    let card = guidance(&app);
    assert!(card.title.ends_with(" so far"), "{}", card.title);
    assert_ne!(card.title, "0 reps so far");
    assert!(card.progress > Some(0.1));
}

/// By default nobody is asked for a lost bar. The card must not say then that the
/// app follows it. A short miss is coasted over, and is no loss to speak of.
#[test]
fn a_run_that_looks_for_the_bar_by_itself_says_since_when() {
    use SessionState::{NeedsReseed, Tracking};
    let follows = "The app follows the bar to the end of the video and saves the files by itself.";
    let first = "The bar has been lost since 0:01.0. The app is looking for it.";
    let second = "The bar has been lost since 0:04.0. The app is looking for it.";
    let mut app = with_bar(0);
    let tx = start_run(state(&mut app));
    for (frames, source, session, text) in [
        (1..=29, Source::Tracked, Tracking, follows),
        (30..=34, Source::Interpolated, Tracking, follows),
        (35..=35, Source::Interpolated, NeedsReseed, first),
        (36..=90, Source::Interpolated, Tracking, first),
        (91..=119, Source::Tracked, Tracking, follows),
        (120..=124, Source::Interpolated, Tracking, follows),
        (125..=125, Source::Interpolated, Tracking, second),
        (126..=126, Source::Tracked, Tracking, follows),
    ] {
        for frame in frames {
            tx.send(progress(frame, source, session)).unwrap();
            state(&mut app).poll_tracking();
            let card = guidance(&app);
            assert_eq!(card.text, text, "frame {frame}");
            assert_eq!(card.kind, Kind::Working, "frame {frame}");
            assert_eq!(labels(&card), ["Pause", "Finish here"], "frame {frame}");
        }
    }
}

#[test]
fn paused_by_the_person() {
    let mut app = with_bar(0);
    let _tx = start_run(state(&mut app));
    state(&mut app).pause_tracking();
    says(
        &app,
        Kind::YourTurn,
        "Tracking is paused",
        "Everything so far is kept.",
        &["Go on", "Finish here"],
    );
}

#[test]
fn bar_lost() {
    let mut app = with_bar(0);
    let _tx = lose_the_bar(&mut app, 230);
    let card = says(
        &app,
        Kind::CheckThis,
        "The bar is lost at 0:07.7",
        "The app can't see the plate any more. Everything before 0:07.7 is kept.",
        &["Search on", "Finish here"],
    );
    assert_eq!(
        card.steps,
        [
            "Click the end of the bar in this picture. Tracking goes on from there.",
            "Can't see the bar? Let the app search on. It asks again only after it has found it.",
        ]
    );
}

/// While the run follows the bar there is nothing to search for, and starting
/// again would throw it away.
#[test]
fn only_a_run_that_waits_can_search_on_or_be_given_another_bar() {
    use GuidanceAction::{MoveBar, SearchOn, StartAgain, StartEarlier};
    let until_it_ends = Some("available when the tracking run finishes");
    let mut app = with_bar(0);
    let tx = start_run(state(&mut app));
    for action in [SearchOn, StartAgain, StartEarlier, MoveBar] {
        assert_eq!(app.why_it_waits(action), until_it_ends, "{action:?}");
    }
    let lost = progress(9, Source::Interpolated, SessionState::NeedsReseed);
    state(&mut app).settings_mut().auto_resume_on_loss = false;
    tx.send(lost).unwrap();
    state(&mut app).poll_tracking();
    for action in [SearchOn, StartAgain, StartEarlier, MoveBar] {
        assert_eq!(app.why_it_waits(action), None, "{action:?}");
    }
    state(&mut app).search_on();
    assert_eq!(app.why_it_waits(SearchOn), until_it_ends);
}

/// The tracker cannot learn what the bar looks like where the picture ends, so
/// the run still waits, and says why.
#[test]
fn a_click_on_the_lost_bar_too_close_to_the_edge() {
    let mut app = with_bar(0);
    let _tx = lose_the_bar(&mut app, 230);
    let mut click = |x: f64, y: f64| {
        state(&mut app).set_mode(Mode::PlacingSeed);
        state(&mut app).place_seed(Point::new(x, y))
    };
    // The picture is 160 pixels wide, and the patch reaches 12 to each side.
    for (x, y) in [(11.4, 30.0), (30.0, 11.4), (147.6, 30.0), (30.0, 147.6)] {
        assert!(!click(x, y), "{x} {y}");
    }
    says(
        &app,
        Kind::CheckThis,
        "The bar is lost at 0:07.7",
        "That was too close to the edge of the picture. The app can't follow the bar from there.",
        &["Search on", "Finish here"],
    );
    assert!(state(&mut app).is_awaiting_reseed());

    for (x, y) in [(11.6, 30.0), (30.0, 11.6), (147.4, 30.0), (30.0, 147.4)] {
        let mut app = with_bar(0);
        let _tx = lose_the_bar(&mut app, 230);
        state(&mut app).set_mode(Mode::PlacingSeed);
        assert!(state(&mut app).place_seed(Point::new(x, y)), "{x} {y}");
        assert!(state(&mut app).is_actively_tracking());
    }
}

/// How near the edge a click may be depends on the tracker that follows the bar.
/// `Auto` is none: the run says what it stands for.
#[test]
fn a_click_near_the_edge_is_refused_only_if_the_tracker_learns_nothing_from_it() {
    use crate::tracking::TrackerSelection::{Auto, Color, Template};
    // The picture is 160 pixels wide. Template takes 12 to each side, Color 5.
    for (selected, runs, reach) in [
        (Auto, Template, 12.0),
        (Auto, Color, 5.0),
        (Color, Color, 5.0),
    ] {
        for (from_edge, taken) in [(reach - 0.6, false), (reach - 0.4, true)] {
            let far = 159.0 - from_edge;
            for (x, y) in [
                (from_edge, 80.0),
                (80.0, from_edge),
                (far, 80.0),
                (80.0, far),
            ] {
                let mut app = with_bar(0);
                state(&mut app).settings_mut().tracker_selection = selected;
                let tx = lose_the_bar(&mut app, 230);
                tx.send(TrackingMessage::TrackerChosen(runs)).unwrap();
                state(&mut app).poll_tracking();
                state(&mut app).set_mode(Mode::PlacingSeed);
                let click = state(&mut app).place_seed(Point::new(x, y));
                assert_eq!(click, taken, "{selected:?} is {runs:?}: {x} {y}");
                assert_eq!(state(&mut app).is_awaiting_reseed(), !taken);
                let refused = guidance(&app).text.contains("too close to the edge");
                assert_eq!(refused, !taken, "{selected:?} is {runs:?}: {x} {y}");
            }
        }
    }
}

/// The Circle Tracker looks for a rim around the click and needs no patch.
#[test]
fn a_tracker_without_a_patch_takes_a_click_at_the_edge() {
    use crate::tracking::TrackerSelection as T;
    for (tracker, taken) in [(T::Template, false), (T::Color, false), (T::Circle, true)] {
        let mut app = with_bar(0);
        let _tx = lose_the_bar(&mut app, 230);
        let state = state(&mut app);
        state.settings_mut().tracker_selection = tracker;
        state.set_mode(Mode::PlacingSeed);
        assert_eq!(state.place_seed(Point::new(1.0, 1.0)), taken, "{tracker:?}");
    }
}

/// What was said about a click is over when the run goes on.
#[test]
fn the_next_loss_does_not_speak_of_the_last_click() {
    let mut app = with_bar(0);
    let tx = lose_the_bar(&mut app, 230);
    state(&mut app).set_mode(Mode::PlacingSeed);
    assert!(!state(&mut app).place_seed(Point::new(1.0, 1.0)));
    state(&mut app).search_on();
    tx.send(progress(240, Source::Tracked, SessionState::Tracking))
        .unwrap();
    tx.send(progress(
        260,
        Source::Interpolated,
        SessionState::NeedsReseed,
    ))
    .unwrap();
    state(&mut app).poll_tracking();
    let card = guidance(&app);
    assert!(card.text.contains("can't see the plate"), "{}", card.text);
}

#[test]
fn the_card_and_the_timeline_name_the_same_moment_of_a_loss() {
    let mut app = with_bar(0);
    state(&mut app).settings_mut().auto_resume_on_loss = false;
    let tx = start_run(state(&mut app));
    // Not seen from frame 200 on; the app gives up looking on frame 230.
    for frame in 199..=230 {
        let (source, session) = match frame {
            199 => (Source::Tracked, SessionState::Tracking),
            230 => (Source::Interpolated, SessionState::NeedsReseed),
            _ => (Source::Interpolated, SessionState::Tracking),
        };
        tx.send(progress(frame, source, session)).unwrap();
    }
    assert!(state(&mut app).poll_tracking());
    let state = state(&mut app);
    assert_eq!(state.lost_moments(), [200]);
    let mark = crate::app::lost_marks::tooltip(state, 200);
    assert_eq!(mark, "Bar lost at 0:06.7");
    let card = guidance(&app);
    assert_eq!(card.title, "The bar is lost at 0:06.7");
    assert!(card.text.contains("before 0:06.7 is kept"), "{}", card.text);
}

#[test]
fn tracking_failed() {
    let mut app = with_bar(0);
    let tx = start_run(state(&mut app));
    tx.send(progress(230, Source::Tracked, SessionState::Tracking))
        .unwrap();
    tx.send(TrackingMessage::Error("decode error".to_string()))
        .unwrap();
    state(&mut app).poll_tracking();
    let card = says(
        &app,
        Kind::Stopped,
        "Tracking stopped at 0:07.7",
        "The video could not be read any further.",
        &["Track again"],
    );
    assert_eq!(card.technical.as_deref(), Some("decode error"));
}
