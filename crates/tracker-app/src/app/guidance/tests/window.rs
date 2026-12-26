//! The card and the step strip in a whole window.

use eframe::egui;

use super::results::{fail_to_save, finished, squats, with_gaps};
use super::*;
use crate::app::guidance::TIMES_WORKED_OUT;
use crate::app::state::test_support::start_export;
use crate::app::state::ExportKind;
use crate::app::test_window::{Shown, Window};
use crate::app::MIN_WINDOW_SIZE;
use crate::export_job::ExportMessage;
use crate::save_error::SaveProblem;

const USUAL: [f32; 2] = [1280.0, 820.0];

/// Keeps the far end of a job's channel, so that the job goes on.
type Job = Box<dyn std::any::Any>;

fn done(app: TrackerApp) -> (TrackerApp, Job) {
    (app, Box::new(()))
}

/// A window in each state that has a card of its own, with a video open.
fn with_a_picture() -> Vec<(&'static str, (TrackerApp, Job))> {
    let after = |change: fn(&mut TrackerApp)| {
        let mut app = with_bar(3);
        change(&mut app);
        done(app)
    };
    let found = |frame| {
        let mut app = with_video();
        deliver_proposal(state(&mut app), proposal(frame, LiftType::Squat));
        app
    };
    let job = |app: &mut TrackerApp, change: fn(&mut TrackerApp) -> Job| change(app);
    let running = |mut app: TrackerApp, change: fn(&mut TrackerApp) -> Job| {
        let keep = job(&mut app, change);
        (app, keep)
    };
    let mut no_bar = with_video();
    search(&mut no_bar)
        .send(PrepassMessage::Done(Ok(None)))
        .unwrap();
    assert!(state(&mut no_bar).poll_prepass());
    vec![
        ("nothing done", done(with_video())),
        ("clicked too early", after(|app| app.early_click = Some(3))),
        (
            "no picture",
            after(|app| app.failed_picture = Some((3, "broken".to_string()))),
        ),
        (
            "searching",
            running(with_video(), |app| Box::new(search(app))),
        ),
        ("bar found", done(found(0))),
        ("no bar found", done(no_bar)),
        (
            "lift unknown",
            after(|app| state(app).choose_lift(LiftType::Unknown)),
        ),
        (
            "first scale click",
            after(|app| state(app).toggle_calibrating()),
        ),
        (
            "second scale click",
            after(|app| {
                state(app).toggle_calibrating();
                state(app).place_calibration_point(Point::new(0.0, 0.0));
            }),
        ),
        ("no scale", done(with_bar(3))),
        ("scale set", after(|app| set_scale(app, 134.0))),
        (
            "tracking",
            running(with_bar(3), |app| Box::new(start_run(state(app)))),
        ),
        (
            "bar lost",
            running(with_bar(3), |app| Box::new(lose_the_bar(app, 230))),
        ),
        (
            "saving",
            running(squats(), |app| {
                Box::new(start_export(state(app), ExportKind::Auto))
            }),
        ),
        ("not saved", {
            let mut app = squats();
            fail_to_save(&mut app, ExportKind::Auto, &[SaveProblem::DiskFull]);
            done(app)
        }),
        ("files in the chosen folder", {
            let mut app = squats();
            fail_to_save(&mut app, ExportKind::Auto, &[SaveProblem::DiskFull]);
            let names = (1..=9).map(|n| format!("x.rep{n:02}.mp4")).collect();
            state(&mut app).choose_export_folder(PathBuf::from("/v/Exports"), names);
            done(app)
        }),
        ("all fine", done(squats())),
    ]
}

fn states() -> Vec<(&'static str, (TrackerApp, Job))> {
    let mut states = with_a_picture();
    states.push(("no video", done(TrackerApp::empty())));
    let no_ffmpeg = failed_to_open(ProbeError::FfprobeNotFound);
    states.push(("ffmpeg missing", done(no_ffmpeg)));
    states
}

/// The texts of the side panel, from top to bottom and left to right.
fn panel(shown: &Shown) -> Vec<&str> {
    let mut texts: Vec<_> = shown
        .texts
        .iter()
        .filter(|(_, r)| shown.side_panel.contains_rect(*r))
        .collect();
    texts.sort_by(|(_, a), (_, b)| {
        (a.top(), a.left())
            .partial_cmp(&(b.top(), b.left()))
            .unwrap()
    });
    texts.into_iter().map(|(t, _)| t.as_str()).collect()
}

#[test]
fn the_card_is_the_first_thing_in_the_panel_in_every_state() {
    for size in [USUAL, MIN_WINDOW_SIZE] {
        for (what, (app, _job)) in states() {
            let mut window = Window::on(app, size);
            let shown = window.settle();
            let card = guidance(&window.app);
            assert_eq!(
                panel(&shown)[..2],
                [card.kind.word(), &card.title],
                "{what} at {size:?}"
            );
            // Nothing of it is below the window.
            for (label, _) in &card.buttons {
                assert!(shown.shows(label), "{what} at {size:?}: {label}");
            }
        }
    }
}

#[test]
fn a_frame_works_out_the_card_once() {
    for (what, (app, _job)) in states() {
        let mut window = Window::on(app, USUAL);
        let before = TIMES_WORKED_OUT.get();
        window.frame(vec![]);
        assert_eq!(TIMES_WORKED_OUT.get() - before, 1, "{what}");
    }
}

#[test]
fn one_button_at_most_stands_out() {
    for (what, (app, _job)) in states() {
        let shown = Window::on(app, USUAL).settle();
        assert!(shown.main_buttons <= 1, "{what}: {}", shown.main_buttons);
    }
    for app in [TrackerApp::empty(), with_bar(3), squats()] {
        assert_eq!(Window::on(app, USUAL).settle().main_buttons, 1);
    }
}

#[test]
fn no_message_moves_the_picture() {
    for size in [USUAL, MIN_WINDOW_SIZE] {
        // The filmstrip gets the row of reps with the results.
        let bare = Window::on(with_video(), size).settle();
        let with_results = Window::on(squats(), size).settle();
        assert!(bare.picture.is_positive() && with_results.picture.is_positive());
        for (what, (mut app, _job)) in with_a_picture() {
            let before = match state(&mut app).results() {
                Some(_) => &with_results,
                None => &bare,
            };
            let after = Window::on(app, size).settle();
            assert_eq!(after.canvas, before.canvas, "{what} at {size:?}");
            assert_eq!(after.picture, before.picture, "{what} at {size:?}");
        }
    }
}

#[test]
fn long_words_stay_inside_the_panel() {
    // Neither has a place where a line would usually break.
    let long = "x".repeat(300);
    let failed = |app: &mut TrackerApp| {
        app.open_error = Some(OpenFailure {
            path: PathBuf::from(format!("/v/{long}.mp4")),
            error: ProbeError::InvalidJson(long.clone()),
        });
    };
    let mut beside_a_video = with_bar(3);
    failed(&mut beside_a_video);
    let mut alone = TrackerApp::empty();
    failed(&mut alone);
    let mut opening = TrackerApp::empty();
    let (_probe, result) = std::sync::mpsc::channel();
    opening.probe = Some(crate::probe_worker::ProbeHandle {
        path: PathBuf::from(format!("/v/{long}.mp4")),
        result,
    });
    let usual = Window::on(with_video(), MIN_WINDOW_SIZE)
        .settle()
        .side_panel
        .x_range();
    for (app, folded) in [(beside_a_video, true), (alone, true), (opening, false)] {
        let mut window = Window::on(app, MIN_WINDOW_SIZE);
        let mut shown = window.settle();
        if folded {
            let fold = shown.button("Technical message").expect("a fold");
            window.click(fold);
            std::thread::sleep(std::time::Duration::from_millis(300));
            shown = window.settle();
        }
        assert_eq!(shown.side_panel.x_range(), usual);
        assert!(shown.cut_off.is_empty(), "{:?}", shown.cut_off);
        let place = shown.partly.iter().find(|t| t.contains(&long));
        assert!(place.is_some(), "{:?}", shown.partly);
    }
}

#[test]
fn a_new_problem_is_scrolled_to_and_an_old_one_is_not() {
    let mut window = Window::on(squats(), MIN_WINDOW_SIZE);
    let title = guidance(&window.app).title;
    let over_panel = egui::pos2(MIN_WINDOW_SIZE[0] - 60.0, 300.0);
    let scroll_down = |window: &mut Window| {
        window.frame(vec![
            egui::Event::PointerMoved(over_panel),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -2000.0),
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        for _ in 0..30 {
            window.settle();
        }
        window.settle()
    };
    assert!(!scroll_down(&mut window).shows(&title), "scrolled away");

    fail_to_save(&mut window.app, ExportKind::Auto, &[SaveProblem::Other]);
    assert!(window.settle().shows("The files were not saved"));
    assert!(!scroll_down(&mut window).shows("The files were not saved"));
}

// -- Each button does what it says ---------------------------------------

/// Clicks `label` on the card of `app`.
#[track_caller]
fn click(app: TrackerApp, label: &str) -> TrackerApp {
    let mut window = Window::on(app, USUAL);
    let shown = window.settle();
    let button = shown.button(label);
    let button = button.unwrap_or_else(|| panic!("no {label} in {:?}", panel(&shown)));
    // Near its edge: a button is at least 28 points high.
    window.click(button + egui::vec2(0.0, 13.0));
    window.app
}

fn mode(app: &mut TrackerApp) -> Mode {
    state(app).mode()
}

#[test]
fn the_buttons_about_opening() {
    let mut app = with_bar(3);
    app.open_error = failed_to_open(ProbeError::NoVideoStream).open_error;
    let app = click(app, "Back to my video");
    assert!(app.open_error.is_none());

    let app = click(failed_to_open(ProbeError::FfprobeNotFound), "Try again");
    // The missing file fails again, or is still being looked at.
    let again = app.probe.map(|p| p.path).or(app.open_error.map(|e| e.path));
    assert_eq!(again, Some(PathBuf::from("/v/squat.mp4")));
}

#[test]
fn the_command_to_install_ffmpeg_is_copied() {
    let app = failed_to_open(ProbeError::FfprobeNotFound);
    let command = guidance(&app).command.expect("a command");
    let mut window = Window::on(app, USUAL);
    let button = window.settle().button("Copy command").expect("a button");
    let mut copied = String::new();
    for pressed in [true, false] {
        let shown = window.frame(vec![
            egui::Event::PointerMoved(button),
            egui::Event::PointerButton {
                pos: button,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        copied += &shown.copied;
    }
    assert_eq!(copied, command);
    assert!(window.settle().shows("Copied"));
}

#[test]
fn the_buttons_about_a_picture() {
    let mut app = with_bar(3);
    app.failed_picture = Some((3, "broken".to_string()));
    let mut app = click(app, "Go to the next picture");
    assert_eq!(state(&mut app).current_frame(), 4);
}

#[test]
fn the_buttons_about_the_bar() {
    let found = |frame| {
        let mut app = with_video();
        deliver_proposal(state(&mut app), proposal(frame, LiftType::Squat));
        app
    };
    let mut searching = with_video();
    let _search = search(&mut searching);
    let mut app = click(searching, "Cancel");
    assert!(!state(&mut app).is_finding_bar());

    let mut app = click(found(0), "Not the bar");
    assert!(state(&mut app).proposal().is_none());
    assert_eq!(mode(&mut app), Mode::PlacingSeed);

    let mut app = found(9);
    state(&mut app).scrub_frame(0);
    let mut app = click(app, "Show the bar");
    assert_eq!(state(&mut app).current_frame(), 9);
    assert!(state(&mut app).proposal().is_some());

    let mut app = with_bar(3);
    state(&mut app).choose_lift(LiftType::Unknown);
    let mut app = click(app, "Deadlift");
    assert_eq!(state(&mut app).shown_lift(), LiftType::Deadlift);
}

#[test]
fn a_bar_clicked_during_the_search_can_be_moved_or_searched_for_again() {
    let mut window = Window::open(USUAL);
    let bar = window.settle().picture.center();
    window.click(bar);
    assert!(!window.state().is_finding_bar());
    let seed = window.state().seed().expect("clicked");
    window.click(bar + egui::vec2(30.0, 30.0));
    assert_eq!(window.state().seed(), Some(seed), "not moved by accident");

    window.state().choose_lift(LiftType::Squat);
    let app = click(window.app, "Set the scale");
    let app = click(app, "Move the bar");
    let mut app = click(app, "Keep the bar");
    assert_eq!(mode(&mut app), Mode::ViewOnly);
    assert_eq!(state(&mut app).seed(), Some(seed));
    let app = click(app, "Set the scale");
    let app = click(app, "Move the bar");
    let mut window = Window::on(app, USUAL);
    window.click(bar + egui::vec2(30.0, 30.0));
    assert_ne!(window.state().seed(), Some(seed));

    window.state().toggle_placing_seed();
    let mut app = click(window.app, "Search again");
    assert!(state(&mut app).is_finding_bar());
    assert!(state(&mut app).seed().is_none());
}

#[test]
fn the_buttons_about_the_scale() {
    let mut app = click(with_bar(3), "Set the scale");
    assert!(matches!(mode(&mut app), Mode::Calibrating { .. }));
    let top = Point::new(0.0, 0.0);
    state(&mut app).place_calibration_point(top);
    let mut app = click(app, "Undo first click");
    let undone = matches!(
        mode(&mut app),
        Mode::Calibrating {
            first_point: None,
            ..
        }
    );
    assert!(undone, "{:?}", mode(&mut app));
    let mut app = click(app, "Skip, use px/s");
    assert_eq!(mode(&mut app), Mode::ViewOnly);
    assert!(state(&mut app).scale_skipped());

    let mut app = with_bar(3);
    set_scale(&mut app, 134.0);
    let mut app = click(app, "Measure again");
    assert!(matches!(mode(&mut app), Mode::Calibrating { .. }));
}

#[test]
fn the_plates_size_is_typed_on_the_card() {
    let mut app = with_bar(3);
    set_scale(&mut app, 134.0);
    let mut window = Window::on(app, USUAL);
    let shown = window.settle();
    let mut fields = shown.texts.iter().filter(|(t, _)| t == "0.450");
    let field = fields.find(|(_, r)| shown.side_panel.contains_rect(*r));
    window.click(field.expect("a field").1.center());
    window.frame(vec![egui::Event::Text("0.4".to_string())]);
    window.frame(vec![egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    assert!(window.settle().shows("Scale set: 0.400 m is 134 px"));
}

#[test]
fn the_buttons_about_a_run() {
    let running = |app: &mut TrackerApp| start_run(state(app));
    let mut app = with_bar(3);
    let _run = running(&mut app);
    let mut app = click(app, "Pause");
    assert!(state(&mut app).is_paused());
    let mut app = click(app, "Go on");
    assert!(!state(&mut app).is_paused());

    let mut app = with_bar(3);
    let _run = lose_the_bar(&mut app, 230);
    let mut app = click(app, "Search on");
    assert!(!state(&mut app).is_awaiting_reseed());
}

#[test]
fn a_click_on_the_lost_bar_goes_on_without_another_button() {
    let mut app = with_bar(3);
    let _run = lose_the_bar(&mut app, 230);
    let mut window = Window::on(app, USUAL);
    let bar = window.settle().picture.center();
    let shown = window.click(bar);
    assert!(state(&mut window.app).is_actively_tracking());
    assert!(shown.shows("0 reps so far"));
}

#[test]
fn the_buttons_about_results() {
    let mut app = squats();
    let path = with_gaps(&two_rep_bar_path(), &[5, 9]);
    finish_run(state(&mut app), path);
    let mut app = click(app, "Go to the first one");
    assert_eq!(state(&mut app).current_frame(), 5);

    let mut app = with_bar(40);
    finish_run(state(&mut app), two_rep_bar_path());
    state(&mut app).results_mut().as_mut().unwrap().reps.clear();
    state(&mut app).set_frame(299);
    let mut app = click(app, "Start again");
    assert_eq!(state(&mut app).current_frame(), 40, "where it started");
    assert_eq!(mode(&mut app), Mode::PlacingSeed);
    assert!(
        state(&mut app).results().is_some(),
        "kept until the next run"
    );
    let mut app = click(app, "Keep these results");
    assert_eq!(mode(&mut app), Mode::ViewOnly);
}

#[test]
fn the_buttons_about_missing_reps() {
    let late = || finished(228, LiftType::Squat, two_rep_bar_path());
    let mut app = click(late(), "Start earlier");
    assert_eq!(state(&mut app).current_frame(), 0);
    assert_eq!(mode(&mut app), Mode::PlacingSeedEarlier);

    let mut app = late();
    state(&mut app).choose_lift(LiftType::Deadlift);
    finish_run(state(&mut app), two_rep_bar_path());
    state(&mut app).results_mut().as_mut().unwrap().reps.clear();
    let app = click(app, "Keep deadlift");
    assert_eq!(guidance(&app).title, "No reps found");
}

#[test]
fn the_files_in_a_chosen_folder_are_named_and_can_be_kept() {
    let not_saved = || {
        let mut app = squats();
        fail_to_save(&mut app, ExportKind::Auto, &[SaveProblem::DiskFull]);
        app
    };
    let asked = || {
        let mut app = not_saved();
        let folder = PathBuf::from("/nonexistent-tracker-test/y");
        let names = ["x.csv", "x.json"].map(String::from);
        state(&mut app).choose_export_folder(folder, names.to_vec());
        app
    };
    let mut under_another = asked();
    under_another.failed_picture = Some((0, "broken".to_string()));
    for app in [asked(), under_another] {
        let shown = Window::on(app, USUAL).settle();
        assert!(
            panel(&shown).contains(&"x.csv\nx.json"),
            "{:?}",
            panel(&shown)
        );
    }

    let before = guidance(&not_saved());
    let mut app = click(asked(), "Keep them");
    assert_eq!(guidance(&app), before);
    assert_eq!(state(&mut app).export_folder(), None);
    assert!(!state(&mut app).is_exporting(), "nothing is written");
}

#[test]
fn a_click_on_the_picture_after_starting_earlier_keeps_the_lift() {
    let app = click(
        finished(228, LiftType::Squat, two_rep_bar_path()),
        "Start earlier",
    );
    let mut window = Window::on(app, USUAL);
    let bar = window.settle().picture.center();
    window.click(bar);
    let seed = window.state().seed().expect("clicked");
    assert_eq!(seed.frame_index, 0);
    assert_eq!(window.state().lift(), LiftType::Squat);
    assert_eq!(window.state().mode(), Mode::ViewOnly);
}

#[test]
fn show_the_files_shows_the_one_written_last_where_the_files_go_now() {
    thread_local!(static SHOWN: std::cell::RefCell<Vec<PathBuf>> = Default::default());
    let show = |mut app: TrackerApp| {
        app.show_file = |file| SHOWN.with_borrow_mut(|shown| shown.push(file.to_path_buf()));
        let app = click(app, "Show the files");
        (app, SHOWN.take())
    };
    let (mut app, shown) = show(squats());
    let overlay = PathBuf::from("/nonexistent-tracker-test/x.overlay.mp4");
    assert_eq!(shown, [overlay]);

    let folder = PathBuf::from("/nonexistent-tracker-test/y");
    let state = state(&mut app);
    state.choose_export_folder(folder.clone(), vec![]);
    let tx = start_export(state, ExportKind::Auto);
    for name in ["x.csv", "x.json"] {
        tx.send(ExportMessage::Written(folder.join(name))).unwrap();
    }
    tx.send(ExportMessage::Done).unwrap();
    assert!(state.poll_export());
    let (_, shown) = show(app);
    assert_eq!(shown, [folder.join("x.json")]);
}

#[test]
fn the_buttons_about_playing_and_saving() {
    let mut app = squats();
    state(&mut app).toggle_rep_clip(1);
    state(&mut app).note_playback_failed("no such encoder");
    let mut app = click(app, "Try again");
    assert_eq!(state(&mut app).rep_clip(), Some(1));

    // The video is in a folder that does not exist, so nothing is written.
    let exporting = |app: TrackerApp, label, kind| {
        let mut app = click(app, label);
        assert_eq!(state(&mut app).exporting_kind(), Some(kind), "{label}");
    };
    let mut app = squats();
    fail_to_save(&mut app, ExportKind::Auto, &[SaveProblem::DiskFull]);
    exporting(app, "Try again", ExportKind::Auto);
    let mut app = squats();
    state(&mut app).choose_lift(LiftType::Bench);
    exporting(app, "Update the files", ExportKind::DataRewrite);
    exporting(squats(), "Export rep clips", ExportKind::RepClips);
}

#[test]
fn the_buttons_that_start_and_end_a_run() {
    let mut app = click(with_bar(3), "Track the set");
    assert!(state(&mut app).is_tracking());
    let mut app = with_bar(3);
    let _run = start_run(state(&mut app));
    let mut app = click(app, "Finish here");
    // The worker is told, and ends the run with what it has.
    let told = state(&mut app).events().back().expect("an event");
    assert!(told.message.contains("finish"), "{}", told.message);
}

#[test]
fn the_first_button_can_be_pressed_in_every_state() {
    for (what, (app, _job)) in states() {
        for (label, action) in guidance(&app).buttons.into_iter().take(1) {
            assert_eq!(app.why_it_waits(action), None, "{what}: {label}");
        }
    }
}

#[test]
fn the_timeline_marks_every_loss_and_a_click_on_a_mark_goes_there() {
    let marks = |shown: &Shown| {
        let labels = shown.texts.iter().filter(|(t, _)| t == "Bar lost");
        labels.map(|(_, r)| *r).collect::<Vec<_>>()
    };
    let mut app = with_bar(3);
    let before = Window::on(with_bar(3), USUAL).settle();
    assert!(marks(&before).is_empty());
    let _run = lose_the_bar(&mut app, 230);
    let mut window = Window::on(app, USUAL);
    let lost = window.settle();
    assert_eq!(marks(&lost).len(), 1);
    assert_eq!(lost.picture, before.picture);

    let lost_at = |frames: &[u64]| {
        let mut app = squats();
        finish_run(state(&mut app), with_gaps(&two_rep_bar_path(), frames));
        assert_eq!(guidance(&app).title, "Look at 2 moments");
        Window::on(app, USUAL)
    };
    // No label hides the line of another loss.
    assert_eq!(marks(&lost_at(&[5, 8]).settle()).len(), 1);
    let mut window = lost_at(&[5, 40]);
    let shown = window.settle();
    let [_, label] = marks(&shown)[..] else {
        panic!("{:?}", marks(&shown))
    };
    for frame in [40, 5] {
        let strip = shown.timeline;
        let x = strip.left() + frame as f32 / 299.0 * strip.width();
        window.click(egui::pos2(x + 2.0, label.center().y));
        assert_eq!(state(&mut window.app).current_frame(), frame);
    }
}
