//! The ring and label marking the proposed bar (not yet a Seed) on the
//! frame it was found on. Painter overlay only.

use eframe::egui;

use super::video_panel::{draw_crosshair, image_px_to_screen};

/// Draws the proposed-bar marker: a ring of `radius_px` image pixels (half the
/// proposed plate diameter) around `center_px`, a crosshair at the centre and
/// a label beside it on a translucent backdrop. Painter overlay only.
pub(super) fn draw_proposal_marker(
    painter: &egui::Painter,
    image_rect: egui::Rect,
    image_native_size: egui::Vec2,
    center_px: tracker_core::Point,
    radius_px: f64,
    label: &str,
) {
    let Some(center) = image_px_to_screen(image_rect, image_native_size, center_px) else {
        return;
    };
    let scale = image_rect.width() / image_native_size.x.max(1.0);
    let radius = (radius_px as f32 * scale).max(6.0);
    let color = egui::Color32::from_rgb(255, 200, 40);
    painter.circle_stroke(
        center,
        radius + 1.0,
        egui::Stroke::new(1.0f32, egui::Color32::from_black_alpha(180)),
    );
    painter.circle_stroke(center, radius, egui::Stroke::new(2.5f32, color));
    draw_crosshair(painter, image_rect, image_native_size, center_px, color);
    let galley = painter.layout_no_wrap(
        label.to_string(),
        egui::FontId::proportional(12.0),
        egui::Color32::WHITE,
    );
    let anchor = label_anchor(
        center,
        radius,
        galley.size(),
        image_rect.intersect(painter.clip_rect()),
    );
    let text_rect = egui::Align2::LEFT_CENTER.anchor_size(anchor, galley.size());
    painter.rect_filled(
        text_rect.expand(LABEL_PAD),
        3.0,
        egui::Color32::from_black_alpha(160),
    );
    painter.galley(text_rect.min, galley, egui::Color32::WHITE);
}

/// Gap between the proposal ring and its label, in points.
pub(super) const LABEL_GAP: f32 = 8.0;
/// Padding the label background adds around the text, in points.
pub(super) const LABEL_PAD: f32 = 3.0;

/// Left-center anchor for the proposal label: right of the ring when it fits
/// inside `panel_rect`, otherwise left of the ring (right edge of the label
/// at the ring's left edge minus the gap). The result is clamped so the
/// padded label stays inside the panel horizontally whenever it can.
pub(super) fn label_anchor(
    center: egui::Pos2,
    radius: f32,
    label_size: egui::Vec2,
    panel_rect: egui::Rect,
) -> egui::Pos2 {
    let right_x = center.x + radius + LABEL_GAP;
    let fits_right = right_x + label_size.x + LABEL_PAD <= panel_rect.right();
    let x = if fits_right {
        right_x
    } else {
        center.x - radius - LABEL_GAP - label_size.x
    };
    let min_x = panel_rect.left() + LABEL_PAD;
    let max_x = (panel_rect.right() - LABEL_PAD - label_size.x).max(min_x);
    egui::pos2(x.clamp(min_x, max_x), center.y)
}
