//! The ring and label marking the proposed bar (not yet a Seed) on the
//! frame it was found on. Painter overlay only.

use eframe::egui;

use super::video_panel::{draw_crosshair, image_px_to_screen};

pub(super) const RING: egui::Color32 = egui::Color32::from_rgb(255, 200, 40);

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
    let color = RING;
    painter.circle_stroke(
        center,
        radius + 1.0,
        egui::Stroke::new(1.0f32, egui::Color32::from_black_alpha(180)),
    );
    painter.circle_stroke(center, radius, egui::Stroke::new(2.5f32, color));
    draw_crosshair(painter, image_rect, image_native_size, center_px, color);
    let room = image_rect.intersect(painter.clip_rect());
    // In a small window the label is wider than a portrait picture.
    let galley = painter.layout(
        label.to_string(),
        egui::FontId::proportional(12.0),
        egui::Color32::WHITE,
        room.width() - 2.0 * LABEL_PAD,
    );
    let anchor = label_anchor(center, radius, galley.size(), room);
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

/// Whether all of the ring that lies on the picture is inside `canvas`.
pub(super) fn ring_in_view(
    canvas: egui::Rect,
    image_rect: egui::Rect,
    image_native_size: egui::Vec2,
    center_px: tracker_core::Point,
    radius_px: f64,
) -> bool {
    let Some(center) = image_px_to_screen(image_rect, image_native_size, center_px) else {
        return false;
    };
    let radius = radius_px as f32 * image_rect.width() / image_native_size.x;
    let ring = egui::Rect::from_center_size(center, egui::Vec2::splat(2.0 * radius));
    canvas.expand(0.5).contains_rect(ring.intersect(image_rect))
}

/// Left-center anchor for the proposal label: right of the ring when it fits
/// inside `panel_rect`, else left of it, else above or below, so that it never
/// covers the ring and the crosshair in it.
pub(super) fn label_anchor(
    center: egui::Pos2,
    radius: f32,
    label_size: egui::Vec2,
    panel_rect: egui::Rect,
) -> egui::Pos2 {
    let right_x = center.x + radius + LABEL_GAP;
    let left_x = center.x - radius - LABEL_GAP - label_size.x;
    let min_x = panel_rect.left() + LABEL_PAD;
    let max_x = (panel_rect.right() - LABEL_PAD - label_size.x).max(min_x);
    if right_x <= max_x {
        return egui::pos2(right_x.max(min_x), center.y);
    }
    if left_x >= min_x {
        return egui::pos2(left_x.min(max_x), center.y);
    }
    let clear = radius + LABEL_GAP + label_size.y / 2.0;
    let above = center.y - clear;
    let y = if above - label_size.y / 2.0 - LABEL_PAD >= panel_rect.top() {
        above
    } else {
        center.y + clear
    };
    egui::pos2((center.x - label_size.x / 2.0).clamp(min_x, max_x), y)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::super::state::test_support::{deliver_proposal, meta};
    use super::super::{video_panel, AppState, TrackerApp};
    use super::*;

    #[test]
    fn with_a_proposal_on_screen_the_ring_is_drawn_at_the_proposed_bar() {
        let ctx = egui::Context::default();
        let mut app = TrackerApp::empty();
        let mut state = AppState::new(PathBuf::from("x.mp4"), meta(Some(30)));
        deliver_proposal(
            &mut state,
            tracker_core::SeedProposal {
                frame_index: 0,
                position: tracker_core::Point::new(144.0, 256.0),
                plate_diameter_px: 80.0,
                lift: tracker_core::LiftClassification {
                    lift: tracker_core::LiftType::Squat,
                    hint: None,
                    reason: "test reason".to_string(),
                },
                confidence: 0.9,
            },
        );
        let size = [
            state.metadata().display_width() as usize,
            state.metadata().display_height() as usize,
        ];
        app.state = Some(state);
        let picture = egui::ColorImage::new(size, egui::Color32::DARK_GRAY);
        app.texture = Some(ctx.load_texture("frame", picture, Default::default()));
        app.texture_frame = Some(0);

        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 900.0),
            )),
            ..Default::default()
        };
        let mut shapes = Vec::new();
        for _ in 0..2 {
            shapes = ctx
                .run(input.clone(), |ctx| video_panel::show(&mut app, ctx))
                .shapes;
        }

        let picture = shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Mesh(m) if m.texture_id != egui::TextureId::default() => {
                    Some(m.calc_bounds())
                }
                _ => None,
            })
            .expect("the picture");
        let expected = picture.min
            + egui::vec2(
                144.0 / size[0] as f32 * picture.width(),
                256.0 / size[1] as f32 * picture.height(),
            );
        let ring = shapes.iter().any(|s| {
            matches!(&s.shape, egui::Shape::Circle(c)
                if c.stroke.color == RING && c.center.distance(expected) < 1.0)
        });
        assert!(ring, "no ring at {expected:?}");
    }
}
