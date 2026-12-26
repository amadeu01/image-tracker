//! Marks on the timeline where the bar was lost. A click on one goes there.

use eframe::egui::{self, Align2, FontId, Rect, Vec2};

use super::guidance::Kind;
use super::palette::{self, StatusKind};
use super::state::{format_clip_time, AppState};

/// How far from a mark's line the pointer may be to mean it.
const REACH: f32 = 4.0;

/// The marks of one strip: where each line stands and which frame it is of.
pub(super) struct LostMarks(Vec<(f32, u64)>);

impl LostMarks {
    /// `x_of` gives a frame's place on the strip.
    pub(super) fn new(state: &AppState, x_of: impl Fn(u64) -> f32) -> Self {
        let moments = state.lost_moments().into_iter();
        Self(moments.map(|frame| (x_of(frame), frame)).collect())
    }

    /// The frame of the mark at `x`, the nearest if there are several.
    pub(super) fn at(&self, x: f32) -> Option<u64> {
        let away = |&(line, _): &(f32, u64)| (line - x).abs();
        let near = self.0.iter().filter(|mark| away(mark) <= REACH);
        near.min_by(|a, b| away(a).total_cmp(&away(b)))
            .map(|&(_, frame)| frame)
    }

    /// A line for every loss, and words beside it where they do not hide
    /// another line.
    pub(super) fn paint(&self, painter: &egui::Painter, strip: Rect, dark_mode: bool) {
        let line = palette::status_color(dark_mode, StatusKind::Warn);
        let label = palette::card_colors(dark_mode, Kind::CheckThis);
        for (i, &(x, _)) in self.0.iter().enumerate() {
            let words = "Bar lost".to_string();
            let words = painter.layout_no_wrap(words, FontId::proportional(10.0), label.text);
            let size = words.size() + Vec2::new(6.0, 2.0);
            let left = if x + 2.0 + size.x > strip.right() {
                x - 2.0 - size.x
            } else {
                x + 2.0
            };
            let tag = Rect::from_min_size(egui::pos2(left, strip.top() + 1.0), size);
            let hides_a_line = self
                .0
                .iter()
                .enumerate()
                .any(|(j, &(other, _))| j != i && tag.x_range().expand(2.0).contains(other));
            if !hides_a_line {
                painter.rect_filled(tag, 2.0, label.ground);
                let at = Align2::CENTER_CENTER.anchor_size(tag.center(), words.size());
                painter.galley(at.min, words, label.text);
            }
        }
        for &(x, _) in &self.0 {
            painter.vline(x, strip.y_range(), egui::Stroke::new(2.0f32, line));
        }
    }
}

/// What the pointer over the mark of `frame` is told.
pub(super) fn tooltip(state: &AppState, frame: u64) -> String {
    let meta = state.metadata();
    let time = format_clip_time(frame, meta.fps_num, meta.fps_den);
    format!("Bar lost at {time}")
}
