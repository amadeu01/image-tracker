//! A bar search that ends while the person is doing something: nothing on
//! screen moves under their pointer, and only a bar they can see is confirmed.

use eframe::egui;
use tracker_core::{LiftClassification, LiftType, Point, SeedProposal};

use super::guidance;
use super::state::test_support::state_with_failed_export;
use super::test_window::Window;
use super::MIN_WINDOW_SIZE;
use crate::prepass_job::PrepassMessage;

const LARGE: [f32; 2] = [1728.0, 1080.0];
const CONFIRM: &str = "Yes, that's my bar";

fn title(window: &Window) -> String {
    guidance::guidance(&window.app).title
}

/// A bar high in the picture, found late in the clip.
fn found() -> PrepassMessage {
    PrepassMessage::Done(Ok(Some(SeedProposal {
        frame_index: 192,
        position: Point::new(300.0, 80.0),
        plate_diameter_px: 100.0,
        lift: LiftClassification {
            lift: LiftType::Unknown,
            hint: Some(tracker_core::LiftHint::SquatOrBench),
            reason: "test reason".to_string(),
        },
        confidence: 0.95,
    })))
}

type Doing = fn(&mut Window);

const DOING: [(&str, Doing); 4] = [
    ("nothing", |_| {}),
    ("placing the seed", |w| w.state().toggle_placing_seed()),
    ("calibrating", |w| w.state().toggle_calibrating()),
    ("bench press chosen", |w| {
        w.state().choose_lift(LiftType::Bench)
    }),
];

#[test]
fn nothing_the_search_says_moves_the_picture() {
    for size in [MIN_WINDOW_SIZE, LARGE] {
        for (what, doing) in DOING {
            for (answer, message) in [
                ("a bar", found as fn() -> PrepassMessage),
                ("no bar", || PrepassMessage::Done(Ok(None))),
                ("an error", || PrepassMessage::Done(Err("broken".into()))),
            ] {
                let mut window = Window::open(size);
                doing(&mut window);
                let before = window.settle().picture;
                let progress = PrepassMessage::Progress { done: 1, total: 3 };
                let during = window.send(progress).picture;
                assert_eq!(during, before, "{size:?} {what}: progress");

                let after = window.send(message()).picture;

                assert_eq!(after, before, "{size:?} {what}: {answer}");
            }
        }
    }
}

#[test]
fn a_run_leaves_the_picture_the_room_it_had_before() {
    for size in [MIN_WINDOW_SIZE, LARGE] {
        let mut window = Window::open(size);
        // Without a bar the app waits for a click on it.
        let before = window.send(PrepassMessage::Done(Ok(None))).picture;
        window.click(before.center());
        let seed = window.state().seed().expect("clicked");

        // Away from the picture, or its magnifier is what gets measured.
        window.frame(vec![egui::Event::PointerGone]);

        window.state().note_run_start(seed);

        let during = window.settle().picture;
        assert_eq!(during, before, "{size:?}");
        // The longest instruction is in sight and moves nothing.
        window.state().toggle_calibrating();
        let shown = window.settle();
        assert_eq!(shown.picture, during, "{size:?}");
        assert!(shown.shows("Click the top edge of the plate"), "{size:?}");
        assert!(shown.shows("Skip, use px/s"), "{size:?}");
    }
}

#[test]
fn an_error_of_many_lines_is_readable_after_a_run() {
    let mut window = Window::open(MIN_WINDOW_SIZE);
    let file = "/Volumes/Training/Videos/2026/heavy singles and back-off sets/squat, third set.csv";
    let error = format!("could not write {file}: Permission denied (os error 13)");
    *window.state() = state_with_failed_export(&error);
    let shown = window.settle();
    assert!(shown.shows("The files were not saved"));
    assert!(!shown.shows(&error), "folded");

    let fold = shown.button("Technical message").expect("a way to it");
    window.click(fold);
    // The fold opens over a few frames.
    std::thread::sleep(std::time::Duration::from_millis(300));
    let shown = window.settle();

    let place = shown.texts.iter().find(|(t, _)| *t == error);
    let (_, place) = place.expect("wholly in sight");
    assert!(place.height() > 20.0, "one line proves nothing: {place:?}");
}

#[test]
fn no_bar_found_while_calibrating_asks_for_no_seed() {
    let mut window = Window::open(LARGE);
    window.state().toggle_calibrating();

    window.send(PrepassMessage::Done(Ok(None)));

    assert_eq!(title(&window), "Click the top edge of the plate");
}

#[test]
fn the_rings_label_is_never_wider_than_the_picture() {
    let mut window = Window::open(MIN_WINDOW_SIZE);
    window.state().choose_lift(LiftType::Bench);

    let shown = window.send(found());
    let shown = window.click(shown.button("Show the bar").expect("not seen yet"));

    let label = shown
        .texts
        .iter()
        .filter(|(t, _)| t.contains("chosen by you") && t.contains("Proposed bar"))
        .find(|(_, r)| shown.picture.expand(0.5).contains_rect(*r));
    assert!(label.is_some(), "{:?}", shown.texts);
}

#[test]
fn the_cards_buttons_fit_in_the_smallest_window() {
    for (what, doing) in DOING {
        let mut window = Window::open(MIN_WINDOW_SIZE);
        doing(&mut window);
        let mut shown = window.send(found());
        assert!(shown.shows(&title(&window)), "{what}: {:?}", shown.texts);
        if let Some(show) = shown.button("Show the bar") {
            shown = window.click(show);
            assert!(shown.shows(&title(&window)), "{what}: {:?}", shown.texts);
        }
        assert!(shown.button(CONFIRM).is_some(), "{what}");
        // Beside a calibration only the way on is offered.
        if what != "calibrating" {
            assert!(shown.button("Not the bar").is_some(), "{what}");
        }
    }
}

#[test]
fn zooming_counts_as_doing_something() {
    let mut window = Window::open(LARGE);
    window.zoom_into_a_corner();

    let shown = window.send(found());

    assert_eq!(window.state().current_frame(), 0, "the frame stays");
    assert_eq!(shown.button(CONFIRM), None);
}

#[test]
fn a_bar_out_of_view_is_not_confirmed_and_show_the_bar_shows_it() {
    let mut window = Window::open(LARGE);
    let shown = window.send(found());
    assert!(shown.button(CONFIRM).is_some(), "seen: it moved there");

    let shown = window.zoom_into_a_corner();
    assert_eq!(shown.button(CONFIRM), None, "the bar is off the screen");
    assert_eq!(window.state().confirm_proposal(), None);

    let show = shown.button("Show the bar").expect("a way back");
    let shown = window.click(show);

    let ring = shown.ring.expect("ring");
    assert!(shown.canvas.contains(ring), "{ring:?} {:?}", shown.canvas);
    assert!(shown.button(CONFIRM).is_some());
}

#[test]
fn a_bar_on_another_frame_is_not_confirmed() {
    let mut window = Window::open(LARGE);
    window.send(found());
    window.state().scrub_frame(10);

    let shown = window.settle();

    assert_eq!(shown.button(CONFIRM), None);
    assert!(shown.button("Show the bar").is_some());
}
