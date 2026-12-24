//! A bar search that ends while the person is doing something: nothing on
//! screen moves under their pointer, and only a bar they can see is confirmed.

use std::path::PathBuf;
use std::sync::mpsc::Sender;

use eframe::egui;
use tracker_core::{LiftClassification, LiftType, Point, SeedProposal};

use super::state::test_support::state_with_failed_export;
use super::state::AppState;
use super::*;
use crate::ffprobe::VideoMetadata;
use crate::prepass_job::{PrepassHandle, PrepassMessage};

const LARGE: [f32; 2] = [1728.0, 1080.0];

/// A window on a portrait clip, with the bar being searched for.
struct Window {
    ctx: egui::Context,
    app: TrackerApp,
    size: [f32; 2],
    search: Option<Sender<PrepassMessage>>,
}

/// What one frame of the window showed.
struct Shown {
    picture: egui::Rect,
    /// Texts that are wholly inside their clip rectangle, with their places.
    texts: Vec<(String, egui::Rect)>,
    ring: Option<egui::Pos2>,
    /// The part of the window the picture is drawn in.
    canvas: egui::Rect,
}

impl Shown {
    fn button(&self, label: &str) -> Option<egui::Pos2> {
        self.texts
            .iter()
            .find(|(t, _)| t == label)
            .map(|(_, r)| r.center())
    }
}

impl Window {
    fn open(size: [f32; 2]) -> Self {
        let ctx = egui::Context::default();
        let meta = VideoMetadata {
            width: 576,
            height: 1024,
            fps_num: 30,
            fps_den: 1,
            frame_count: Some(300),
            rotation: None,
        };
        let mut app = TrackerApp::empty();
        let mut state = AppState::new(PathBuf::from("x.mp4"), meta);
        let (tx, rx) = std::sync::mpsc::channel();
        state.attach_prepass(PrepassHandle::new(rx, Default::default()));
        app.state = Some(state);
        let picture = egui::ColorImage::new([576, 1024], egui::Color32::DARK_GRAY);
        app.texture = Some(ctx.load_texture("frame", picture, Default::default()));
        app.texture_frame = Some(0);
        let mut window = Self {
            ctx,
            app,
            size,
            search: Some(tx),
        };
        window.settle();
        window
    }

    fn state(&mut self) -> &mut AppState {
        self.app.state.as_mut().expect("open")
    }

    fn frame(&mut self, events: Vec<egui::Event>) -> Shown {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(self.size[0], self.size[1]),
            )),
            events,
            ..Default::default()
        };
        let app = &mut self.app;
        // The decoder would deliver the frame on screen.
        app.texture_frame = app.state.as_ref().map(|s| s.current_frame());
        let out = self.ctx.run(input, |ctx| app.draw(ctx, None));
        let texture = app.texture.as_ref().expect("picture").id();
        let mut shown = Shown {
            picture: egui::Rect::NOTHING,
            texts: Vec::new(),
            ring: None,
            canvas: app.canvas.expect("drawn"),
        };
        for s in &out.shapes {
            match &s.shape {
                egui::Shape::Mesh(m) if m.texture_id == texture => shown.picture = m.calc_bounds(),
                egui::Shape::Circle(c) if c.stroke.color == proposal_marker::RING => {
                    shown.ring = Some(c.center)
                }
                egui::Shape::Text(t) => {
                    let rect = t.visual_bounding_rect();
                    if s.clip_rect.expand(1.0).contains_rect(rect) {
                        shown.texts.push((t.galley.text().to_string(), rect));
                    }
                }
                _ => {}
            }
        }
        shown
    }

    /// Panels take a few frames to find their sizes.
    fn settle(&mut self) -> Shown {
        for _ in 0..3 {
            self.frame(vec![]);
        }
        self.frame(vec![])
    }

    fn send(&mut self, message: PrepassMessage) -> Shown {
        let tx = self.search.as_ref().expect("searching");
        tx.send(message).expect("send");
        assert!(self.state().poll_prepass());
        self.settle()
    }

    fn click(&mut self, at: egui::Pos2) -> Shown {
        for pressed in [true, false] {
            self.frame(vec![
                egui::Event::PointerMoved(at),
                egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
        }
        self.settle()
    }

    fn zoom_into_a_corner(&mut self) -> Shown {
        let canvas = self.app.canvas.expect("drawn");
        let at = canvas.center() + egui::vec2(0.0, canvas.height() * 0.45);
        for _ in 0..4 {
            self.frame(vec![egui::Event::PointerMoved(at), egui::Event::Zoom(1.8)]);
        }
        self.settle()
    }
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
fn a_run_gives_the_picture_the_room_that_a_proposal_needed() {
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
        let won = during.height() - before.height();
        assert!(won >= 40.0, "{size:?}: {won} points");
        // The longest instruction is in sight and moves nothing.
        window.state().toggle_calibrating();
        let shown = window.settle();
        assert_eq!(shown.picture, during, "{size:?}");
        let text = window.state().banner_text();
        assert!(shown.texts.iter().any(|(t, _)| *t == text), "{size:?}");
    }
}

#[test]
fn an_error_of_two_lines_is_readable_after_a_run() {
    let mut window = Window::open(MIN_WINDOW_SIZE);
    let file = "/Volumes/Training/Videos/2026/heavy singles and back-off sets/squat, third set.csv";
    let error = format!("could not write {file}: Permission denied (os error 13)");
    *window.state() = state_with_failed_export(&error);

    let shown = window.settle();

    let text = window.state().banner_text();
    let place = shown.texts.iter().find(|(t, _)| *t == text);
    let (_, place) = place.expect("wholly in sight");
    assert!(place.height() > 20.0, "one line proves nothing: {place:?}");
}

#[test]
fn no_bar_found_while_calibrating_asks_for_no_seed() {
    let mut window = Window::open(LARGE);
    window.state().toggle_calibrating();

    window.send(PrepassMessage::Done(Ok(None)));

    let text = window.state().banner_text();
    assert!(text.starts_with("Could not find the bar automatically.\nClick one edge"));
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
fn the_banners_buttons_fit_in_the_smallest_window() {
    for (what, doing) in DOING {
        let mut window = Window::open(MIN_WINDOW_SIZE);
        doing(&mut window);
        let mut shown = window.send(found());
        // Every line of the banner is in sight, too.
        for line in window.state().banner_text().lines() {
            let start: String = line.chars().take(20).collect();
            let on_screen = shown.texts.iter().any(|(t, _)| t.starts_with(&start));
            assert!(on_screen, "{what}: {line}: {:?}", shown.texts);
        }
        if let Some(show) = shown.button("Show the bar") {
            shown = window.click(show);
        }
        for wanted in ["Confirm", "Not the bar"] {
            assert!(shown.button(wanted).is_some(), "{what}: {wanted}");
        }
    }
}

#[test]
fn zooming_counts_as_doing_something() {
    let mut window = Window::open(LARGE);
    window.zoom_into_a_corner();

    let shown = window.send(found());

    assert_eq!(window.state().current_frame(), 0, "the frame stays");
    assert_eq!(shown.button("Confirm"), None);
}

#[test]
fn a_bar_out_of_view_is_not_confirmed_and_show_the_bar_shows_it() {
    let mut window = Window::open(LARGE);
    let shown = window.send(found());
    assert!(shown.button("Confirm").is_some(), "seen: it moved there");

    let shown = window.zoom_into_a_corner();
    assert_eq!(shown.button("Confirm"), None, "the bar is off the screen");
    assert_eq!(window.state().confirm_proposal(), None);

    let show = shown.button("Show the bar").expect("a way back");
    let shown = window.click(show);

    let ring = shown.ring.expect("ring");
    assert!(shown.canvas.contains(ring), "{ring:?} {:?}", shown.canvas);
    assert!(shown.button("Confirm").is_some());
}

#[test]
fn a_bar_on_another_frame_is_not_confirmed() {
    let mut window = Window::open(LARGE);
    window.send(found());
    window.state().scrub_frame(10);

    let shown = window.settle();

    assert_eq!(shown.button("Confirm"), None);
    assert!(shown.button("Show the bar").is_some());
}
