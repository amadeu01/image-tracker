//! Crisp painter-drawn vector icons and platform shortcut labels (UI U1.2).
//!
//! Replaces raw Unicode emojis (`☀`, `🌙`, `🎞`, `👁`) that render inconsistently
//! or as tofu boxes in egui's default font across macOS and minimal Linux
//! installations. Every icon here is drawn directly with `egui::Painter`
//! geometric primitives so it stays razor-sharp at any HiDPI / Retina scale.

use eframe::egui::{self, Color32, Pos2, Rect, Stroke, Vec2};

/// Platform-native shortcut label for "Open video…" (`⌘O` on macOS, `Ctrl+O`
/// on Linux/Windows).
#[cfg(target_os = "macos")]
pub const OPEN_SHORTCUT_LABEL: &str = "⌘O";
#[cfg(not(target_os = "macos"))]
pub const OPEN_SHORTCUT_LABEL: &str = "Ctrl+O";

/// Platform-native primary modifier name for tooltips (`⌘` on macOS, `Ctrl`
/// on Linux/Windows).
#[cfg(target_os = "macos")]
pub const CMD_MODIFIER_LABEL: &str = "⌘";
#[cfg(not(target_os = "macos"))]
pub const CMD_MODIFIER_LABEL: &str = "Ctrl";

/// Vector icon kinds used across toolbar, scrub bar, and filmstrip chrome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    /// Half-filled circle representing "follow OS theme".
    ThemeSystem,
    /// Sun rays representing light theme.
    ThemeLight,
    /// Crescent moon representing dark theme.
    ThemeDark,
    /// Filmstrip frames icon.
    Filmstrip,
    /// Open eye (full bar path shown).
    Eye,
    /// Slashed eye (per-rep bar path only).
    EyeOff,
    /// Right-pointing triangle (play rep clip).
    Play,
    /// Filled square (stop rep clip).
    Stop,
}

/// Paints `icon` centered inside `rect` using `color`.
#[expect(
    clippy::too_many_lines,
    reason = "longer than the limit when the rule arrived; split in a later change"
)]
pub fn paint_icon(painter: &egui::Painter, rect: Rect, icon: Icon, color: Color32) {
    let c = rect.center();
    let s = rect.width().min(rect.height());
    let stroke = Stroke::new((s * 0.11).clamp(1.2, 1.8), color);

    match icon {
        Icon::ThemeSystem => {
            let r = s * 0.38;
            painter.circle_stroke(c, r, stroke);
            // Right-half fill via a small fan polygon so it reads cleanly as
            // split light/dark at 14px.
            let steps = 10;
            let mut pts = Vec::with_capacity(steps + 1);
            for i in 0..=steps {
                let a =
                    -std::f32::consts::FRAC_PI_2 + std::f32::consts::PI * (i as f32 / steps as f32);
                pts.push(Pos2::new(c.x + r * a.cos(), c.y + r * a.sin()));
            }
            painter.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
        }
        Icon::ThemeLight => {
            let r = s * 0.21;
            painter.circle_stroke(c, r, stroke);
            let r_in = s * 0.31;
            let r_out = s * 0.44;
            for k in 0..8 {
                let a = k as f32 * std::f32::consts::FRAC_PI_4;
                let dir = Vec2::new(a.cos(), a.sin());
                painter.line_segment([c + dir * r_in, c + dir * r_out], stroke);
            }
        }
        Icon::ThemeDark => {
            // Crescent moon built from a closed outer/inner arc polyline.
            let r = s * 0.38;
            let steps = 12;
            let mut pts = Vec::with_capacity(steps * 2);
            // Outer arc (~250 degrees around the left/bottom).
            for i in 0..=steps {
                let t = i as f32 / steps as f32;
                let a = 0.35 * std::f32::consts::PI + t * 1.35 * std::f32::consts::PI;
                pts.push(Pos2::new(c.x + r * a.cos(), c.y + r * a.sin()));
            }
            // Inner cutaway arc shifted up-right.
            let ic = Pos2::new(c.x + r * 0.42, c.y - r * 0.28);
            let ir = r * 0.78;
            for i in (0..=steps).rev() {
                let t = i as f32 / steps as f32;
                let a = 0.55 * std::f32::consts::PI + t * 0.95 * std::f32::consts::PI;
                pts.push(Pos2::new(ic.x + ir * a.cos(), ic.y + ir * a.sin()));
            }
            painter.add(egui::Shape::closed_line(pts, stroke));
        }
        Icon::Filmstrip => {
            let w = s * 0.84;
            let h = s * 0.62;
            let frame = Rect::from_center_size(c, Vec2::new(w, h));
            painter.rect_stroke(frame, 1.5, stroke);
            // Two vertical dividers creating three frames.
            let x1 = frame.left() + w / 3.0;
            let x2 = frame.left() + 2.0 * w / 3.0;
            painter.line_segment(
                [Pos2::new(x1, frame.top()), Pos2::new(x1, frame.bottom())],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(x2, frame.top()), Pos2::new(x2, frame.bottom())],
                stroke,
            );
        }
        Icon::Eye | Icon::EyeOff => {
            let rx = s * 0.42;
            let ry = s * 0.24;
            let steps = 10;
            let mut top = Vec::with_capacity(steps + 1);
            let mut bot = Vec::with_capacity(steps + 1);
            for i in 0..=steps {
                let t = i as f32 / steps as f32;
                let x = c.x - rx + 2.0 * rx * t;
                let arch = (t * std::f32::consts::PI).sin() * ry;
                top.push(Pos2::new(x, c.y - arch));
                bot.push(Pos2::new(x, c.y + arch));
            }
            painter.add(egui::Shape::line(top, stroke));
            painter.add(egui::Shape::line(bot, stroke));
            painter.circle_filled(c, s * 0.13, color);
            if matches!(icon, Icon::EyeOff) {
                painter.line_segment(
                    [
                        Pos2::new(c.x - rx * 0.85, c.y + ry * 1.25),
                        Pos2::new(c.x + rx * 0.85, c.y - ry * 1.25),
                    ],
                    stroke,
                );
            }
        }
        Icon::Play => {
            let r = s * 0.34;
            let pts = vec![
                Pos2::new(c.x - r * 0.65, c.y - r),
                Pos2::new(c.x + r * 0.95, c.y),
                Pos2::new(c.x - r * 0.65, c.y + r),
            ];
            painter.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
        }
        Icon::Stop => {
            let side = s * 0.56;
            let sq = Rect::from_center_size(c, Vec2::splat(side));
            painter.rect_filled(sq, 1.5, color);
        }
    }
}

/// Renders a compact button containing a vector `icon` and optional text `label`.
/// When `selected` is true, uses egui's selection highlight fill/border.
pub fn icon_label_button(
    ui: &mut egui::Ui,
    icon: Icon,
    label: Option<&str>,
    selected: bool,
) -> egui::Response {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let text_color = if selected {
        ui.visuals().strong_text_color()
    } else {
        ui.visuals().text_color()
    };
    let galley = label.map(|t| ui.painter().layout_no_wrap(t.to_string(), font, text_color));
    let icon_size = 14.0_f32;
    let pad_x = 7.0_f32;
    let pad_y = 4.0_f32;
    let gap = if galley.is_some() { 5.0 } else { 0.0 };
    let text_w = galley.as_ref().map(|g| g.size().x).unwrap_or(0.0);
    let text_h = galley.as_ref().map(|g| g.size().y).unwrap_or(icon_size);
    let desired = Vec2::new(
        pad_x * 2.0 + icon_size + gap + text_w,
        (icon_size.max(text_h) + pad_y * 2.0).max(22.0),
    );
    let (rect, response) = ui.allocate_exact_size(desired, egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let visuals = ui.style().interact_selectable(&response, selected);
        ui.painter()
            .rect(rect, visuals.rounding, visuals.bg_fill, visuals.bg_stroke);
        let icon_rect = Rect::from_center_size(
            Pos2::new(rect.left() + pad_x + icon_size * 0.5, rect.center().y),
            Vec2::splat(icon_size),
        );
        paint_icon(ui.painter(), icon_rect, icon, visuals.fg_stroke.color);
        if let Some(galley) = galley {
            let text_pos = Pos2::new(
                icon_rect.right() + gap,
                rect.center().y - galley.size().y * 0.5,
            );
            ui.painter()
                .galley(text_pos, galley, visuals.fg_stroke.color);
        }
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_shortcut_label_is_non_empty_and_matches_target_os() {
        #[cfg(target_os = "macos")]
        {
            assert_eq!(OPEN_SHORTCUT_LABEL, "⌘O");
            assert_eq!(CMD_MODIFIER_LABEL, "⌘");
        }
        #[cfg(not(target_os = "macos"))]
        {
            assert_eq!(OPEN_SHORTCUT_LABEL, "Ctrl+O");
            assert_eq!(CMD_MODIFIER_LABEL, "Ctrl");
        }
    }
}
