//! The small drawings of the card and the step strip. Each kind has a shape
//! of its own, so that none is told by its colour alone.

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Shape, Stroke, Vec2};

use super::Kind;
use crate::app::palette::CardColors;

const SIZE: f32 = 16.0;
/// Of the circle a number stands in.
const NUMBER: f32 = 20.0;
const PLATE: f32 = 84.0;

pub(super) fn show(ui: &mut egui::Ui, kind: Kind, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(SIZE), egui::Sense::hover());
    paint(ui.painter(), rect, kind, color);
}

fn paint(painter: &egui::Painter, rect: Rect, kind: Kind, color: Color32) {
    let stroke = Stroke::new(1.5f32, color);
    let at = |x: f32, y: f32| rect.center() + Vec2::new(x, y) * rect.width() / 2.0;
    let r = rect.width() * 0.45;
    match kind {
        // A pointer.
        Kind::YourTurn => {
            let tip = [at(-0.7, -0.8), at(0.75, -0.1), at(0.1, 0.1), at(-0.2, 0.8)];
            painter.add(Shape::closed_line(tip.to_vec(), stroke));
        }
        // A clock.
        Kind::Working => {
            painter.circle_stroke(rect.center(), r, stroke);
            painter.line_segment([at(0.0, -0.5), at(0.0, 0.0)], stroke);
            painter.line_segment([at(0.0, 0.0), at(0.4, 0.2)], stroke);
        }
        Kind::CheckThis => {
            let triangle = vec![at(0.0, -0.85), at(0.95, 0.8), at(-0.95, 0.8)];
            painter.add(Shape::closed_line(triangle, stroke));
            painter.line_segment([at(0.0, -0.3), at(0.0, 0.25)], stroke);
            painter.circle_filled(at(0.0, 0.52), 1.0, color);
        }
        Kind::Stopped => {
            painter.circle_stroke(rect.center(), r, stroke);
            painter.line_segment([at(-0.35, -0.35), at(0.35, 0.35)], stroke);
            painter.line_segment([at(-0.35, 0.35), at(0.35, -0.35)], stroke);
        }
        Kind::Done => {
            painter.circle_stroke(rect.center(), r, stroke);
            check_mark(painter, rect.center(), color);
        }
    }
}

pub(super) fn check_mark(painter: &egui::Painter, center: Pos2, color: Color32) {
    let mark = [(-3.6, 0.2), (-1.0, 2.8), (3.8, -2.8)];
    let points = mark.map(|(x, y)| center + Vec2::new(x, y));
    painter.add(Shape::line(points.to_vec(), Stroke::new(1.8f32, color)));
}

/// `number` in a circle, at the start of a line of text.
pub(super) fn numbered(ui: &mut egui::Ui, number: usize, colors: &CardColors) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(NUMBER), egui::Sense::hover());
    let painter = ui.painter();
    painter.circle_filled(rect.center(), NUMBER / 2.0, colors.ground);
    in_circle(painter, rect.center(), &number.to_string(), colors.text);
}

pub(super) fn in_circle(painter: &egui::Painter, center: Pos2, sign: &str, color: Color32) {
    let font = FontId::proportional(12.0);
    painter.text(center, Align2::CENTER_CENTER, sign, font, color);
}

/// A plate with its top and bottom edge, the one to click next in yellow and
/// larger, and those already clicked filled.
pub(super) fn plate(ui: &mut egui::Ui, edges_clicked: usize) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(PLATE), egui::Sense::hover());
    let painter = ui.painter();
    let center = rect.center();
    let radius = PLATE / 2.0 - 8.0;
    let rim = Stroke::new(1.5f32, Color32::from_gray(0x70));
    painter.circle(center, radius, Color32::from_gray(0x2a), rim);
    painter.circle_stroke(center, radius * 0.7, rim);
    painter.circle_filled(center, 6.0, Color32::from_gray(0xa0));
    let blue = Color32::from_rgb(0x4a, 0x90, 0xf0);
    let edges = [
        center - Vec2::new(0.0, radius),
        center + Vec2::new(0.0, radius),
    ];
    let line = Stroke::new(2.0f32, blue);
    if edges_clicked == edges.len() {
        painter.line_segment(edges, line);
    } else {
        painter.extend(Shape::dashed_line(&edges, line, 4.0, 4.0));
    }
    for (i, edge) in edges.into_iter().enumerate() {
        let (size, fill) = match i.cmp(&edges_clicked) {
            std::cmp::Ordering::Less => (5.0, blue),
            std::cmp::Ordering::Equal => (6.5, Color32::from_rgb(0xff, 0xcf, 0x4a)),
            std::cmp::Ordering::Greater => (4.0, Color32::WHITE),
        };
        painter.circle(edge, size, fill, line);
    }
}
