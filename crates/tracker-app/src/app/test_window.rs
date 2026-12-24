//! A whole window on a made-up clip, drawn and clicked without a screen.

use std::path::PathBuf;
use std::sync::mpsc::Sender;

use eframe::egui;

use super::state::AppState;
use super::{bottom_bar, palette, proposal_marker, TrackerApp};
use crate::ffprobe::VideoMetadata;
use crate::prepass_job::{PrepassHandle, PrepassMessage};

/// A window on a portrait clip, with the bar being searched for.
pub(super) struct Window {
    pub(super) ctx: egui::Context,
    pub(super) app: TrackerApp,
    size: [f32; 2],
    search: Option<Sender<PrepassMessage>>,
}

/// What one frame of the window showed.
pub(super) struct Shown {
    pub(super) picture: egui::Rect,
    /// Texts that are wholly inside their clip rectangle, with their places.
    pub(super) texts: Vec<(String, egui::Rect)>,
    pub(super) ring: Option<egui::Pos2>,
    /// The part of the window the picture is drawn in.
    pub(super) canvas: egui::Rect,
    /// Texts of which some can be seen.
    pub(super) partly: Vec<String>,
    /// Texts of which the left or right end is out of sight.
    pub(super) cut_off: Vec<String>,
    /// How many buttons stand out as the way on.
    pub(super) main_buttons: usize,
    pub(super) side_panel: egui::Rect,
    pub(super) timeline: egui::Rect,
    /// What was put on the clipboard.
    pub(super) copied: String,
}

impl Shown {
    /// Whether all of `text` is in sight.
    pub(super) fn shows(&self, text: &str) -> bool {
        self.texts.iter().any(|(t, _)| t == text)
    }

    pub(super) fn button(&self, label: &str) -> Option<egui::Pos2> {
        self.texts
            .iter()
            .find(|(t, _)| t == label)
            .map(|(_, r)| r.center())
    }
}

impl Window {
    pub(super) fn open(size: [f32; 2]) -> Self {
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
        let mut window = Self::on(app, size);
        window.search = Some(tx);
        window
    }

    /// A window on `app`, with a picture if a video is open.
    pub(super) fn on(mut app: TrackerApp, size: [f32; 2]) -> Self {
        let ctx = egui::Context::default();
        if app.state.is_some() {
            let picture = egui::ColorImage::new([576, 1024], egui::Color32::DARK_GRAY);
            app.texture = Some(ctx.load_texture("frame", picture, Default::default()));
        }
        let mut window = Self {
            ctx,
            app,
            size,
            search: None,
        };
        window.settle();
        window
    }

    pub(super) fn state(&mut self) -> &mut AppState {
        self.app.state.as_mut().expect("open")
    }

    pub(super) fn frame(&mut self, events: Vec<egui::Event>) -> Shown {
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
        let texture = app.texture.as_ref().map(egui::TextureHandle::id);
        let mut shown = Shown {
            picture: egui::Rect::NOTHING,
            texts: Vec::new(),
            ring: None,
            canvas: app.canvas.unwrap_or(egui::Rect::NOTHING),
            partly: Vec::new(),
            cut_off: Vec::new(),
            main_buttons: 0,
            side_panel: egui::panel::PanelState::load(&self.ctx, "side_panel".into())
                .expect("drawn")
                .rect,
            timeline: self
                .ctx
                .read_response(egui::Id::new(bottom_bar::TIMELINE))
                .map_or(egui::Rect::NOTHING, |r| r.rect),
            copied: out.platform_output.copied_text,
        };
        for s in &out.shapes {
            match &s.shape {
                egui::Shape::Mesh(m) if Some(m.texture_id) == texture => {
                    shown.picture = m.calc_bounds()
                }
                egui::Shape::Rect(r) if r.fill == palette::MAIN_BUTTON => shown.main_buttons += 1,
                egui::Shape::Circle(c) if c.stroke.color == proposal_marker::RING => {
                    shown.ring = Some(c.center)
                }
                egui::Shape::Text(t) => {
                    let rect = t.visual_bounding_rect();
                    if s.clip_rect.intersects(rect) {
                        shown.partly.push(t.galley.text().to_string());
                    }
                    let across = s.clip_rect.x_range().expand(1.0);
                    if !across.contains(rect.left()) || !across.contains(rect.right()) {
                        shown.cut_off.push(t.galley.text().to_string());
                    }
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
    pub(super) fn settle(&mut self) -> Shown {
        for _ in 0..3 {
            self.frame(vec![]);
        }
        self.frame(vec![])
    }

    pub(super) fn send(&mut self, message: PrepassMessage) -> Shown {
        let tx = self.search.as_ref().expect("searching");
        tx.send(message).expect("send");
        assert!(self.state().poll_prepass());
        self.settle()
    }

    pub(super) fn click(&mut self, at: egui::Pos2) -> Shown {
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

    pub(super) fn zoom_into_a_corner(&mut self) -> Shown {
        let canvas = self.app.canvas.expect("drawn");
        let at = canvas.center() + egui::vec2(0.0, canvas.height() * 0.45);
        for _ in 0..4 {
            self.frame(vec![egui::Event::PointerMoved(at), egui::Event::Zoom(1.8)]);
        }
        self.settle()
    }
}
