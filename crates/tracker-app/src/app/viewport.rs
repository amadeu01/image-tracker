//! Video canvas viewport state (U1.3 + U3.1): centered letterboxing, zoom
//! (`1.0..=6.0`), pan offset, zoom-around-pointer, coordinate transforms, and
//! smooth trackpad scroll accumulation for `patch_radius` resizing.
//!
//! Pure math (no `egui::Context`), so every transform and clamp is unit-tested.

use eframe::egui::{Pos2, Rect, Vec2};

pub const MIN_ZOOM: f32 = 1.0;
pub const MAX_ZOOM: f32 = 6.0;
/// Logical scroll points needed to step `patch_radius` by ±1 px. Prevents
/// macOS 60–120 Hz smooth trackpad scroll events from resizing the patch box
/// wildly on a tiny finger flick.
pub const PATCH_SCROLL_POINTS_PER_STEP: f32 = 14.0;

/// Interactive viewport transform for the central video canvas.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VideoViewport {
    /// Zoom multiplier relative to fit-to-panel (`1.0` = fitted, up to `6.0`).
    pub zoom: f32,
    /// Pan offset in screen points relative to the centered fitted rect.
    pub pan: Vec2,
    /// Accumulated scroll delta (points) for `patch_radius` stepping.
    scroll_accum: f32,
}

impl Default for VideoViewport {
    fn default() -> Self {
        Self {
            zoom: MIN_ZOOM,
            pan: Vec2::ZERO,
            scroll_accum: 0.0,
        }
    }
}

impl VideoViewport {
    pub fn reset(&mut self) {
        self.zoom = MIN_ZOOM;
        self.pan = Vec2::ZERO;
        self.scroll_accum = 0.0;
    }

    pub fn is_zoomed(&self) -> bool {
        (self.zoom - MIN_ZOOM).abs() > 1e-3 || self.pan.length_sq() > 1e-2
    }

    /// Computes the base fitted rect centered inside `canvas_rect` (without
    /// upscaling tiny videos past 1:1 when `zoom == 1.0`, matching
    /// `screen_map::fitted_image_rect`).
    pub fn base_fitted_rect(canvas_rect: Rect, image_size: Vec2) -> Rect {
        crate::screen_map::fitted_image_rect(canvas_rect, image_size)
    }

    /// Computes the screen rect where the full image is drawn under the current
    /// zoom and pan. At `zoom == 1.0` and `pan == ZERO`, equals
    /// `base_fitted_rect` (centered in `canvas_rect`).
    pub fn image_rect(&self, canvas_rect: Rect, image_size: Vec2) -> Rect {
        let base = Self::base_fitted_rect(canvas_rect, image_size);
        let size = base.size() * self.zoom;
        let center = canvas_rect.center() + self.pan;
        Rect::from_center_size(center, size)
    }

    /// Clamps `pan` so the zoomed image never drifts completely away from
    /// `canvas_rect`. At `zoom == 1.0`, snaps `pan` back to zero.
    pub fn clamp_pan(&mut self, canvas_rect: Rect, image_size: Vec2) {
        if self.zoom <= MIN_ZOOM + 1e-4 {
            self.zoom = MIN_ZOOM;
            self.pan = Vec2::ZERO;
            return;
        }
        let base = Self::base_fitted_rect(canvas_rect, image_size);
        let scaled = base.size() * self.zoom;
        let max_x = ((scaled.x - canvas_rect.width()) * 0.5).max(0.0);
        let max_y = ((scaled.y - canvas_rect.height()) * 0.5).max(0.0);
        self.pan.x = self.pan.x.clamp(-max_x, max_x);
        self.pan.y = self.pan.y.clamp(-max_y, max_y);
    }

    /// Zooms by `factor` keeping the image point under `anchor` stationary on
    /// screen, then clamps zoom and pan.
    pub fn zoom_at(&mut self, factor: f32, anchor: Pos2, canvas_rect: Rect, image_size: Vec2) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        let old_rect = self.image_rect(canvas_rect, image_size);
        if old_rect.width() <= 0.0 || old_rect.height() <= 0.0 {
            return;
        }
        // Normalized coordinates [0..1] of `anchor` inside the old image rect.
        let norm = Vec2::new(
            (anchor.x - old_rect.left()) / old_rect.width(),
            (anchor.y - old_rect.top()) / old_rect.height(),
        );
        self.zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        let base = Self::base_fitted_rect(canvas_rect, image_size);
        let new_size = base.size() * self.zoom;
        // Solve for new center such that `new_min + norm * new_size == anchor`.
        let new_min = anchor - Vec2::new(norm.x * new_size.x, norm.y * new_size.y);
        let new_center = new_min + new_size * 0.5;
        self.pan = new_center - canvas_rect.center();
        self.clamp_pan(canvas_rect, image_size);
    }

    /// Pans by `delta` screen points and clamps within bounds.
    pub fn pan_by(&mut self, delta: Vec2, canvas_rect: Rect, image_size: Vec2) {
        self.pan += delta;
        self.clamp_pan(canvas_rect, image_size);
    }

    /// Maps a screen pointer position to image pixels, returning `None` if the
    /// pointer is outside either `canvas_rect` or the drawn image rect.
    pub fn screen_to_image_px(
        &self,
        screen: Pos2,
        canvas_rect: Rect,
        image_width: u32,
        image_height: u32,
    ) -> Option<tracker_core::Point> {
        if image_width == 0 || image_height == 0 || !canvas_rect.contains(screen) {
            return None;
        }
        let image_size = Vec2::new(image_width as f32, image_height as f32);
        let drawn = self.image_rect(canvas_rect, image_size);
        if drawn.width() <= 0.0 || drawn.height() <= 0.0 || !drawn.contains(screen) {
            return None;
        }
        let local = screen - drawn.min;
        let x = (local.x * (image_size.x / drawn.width())) as f64;
        let y = (local.y * (image_size.y / drawn.height())) as f64;
        Some(tracker_core::Point::new(x, y))
    }

    /// Accumulates vertical scroll points and returns the integer number of
    /// `patch_radius` steps to apply (positive = larger, negative = smaller).
    /// Handles both discrete mouse wheels and high-frequency macOS trackpads.
    pub fn consume_patch_scroll(&mut self, delta_y: f32) -> i64 {
        if !delta_y.is_finite() || delta_y == 0.0 {
            return 0;
        }
        self.scroll_accum += delta_y;
        let steps = (self.scroll_accum / PATCH_SCROLL_POINTS_PER_STEP).trunc() as i64;
        if steps != 0 {
            self.scroll_accum -= steps as f32 * PATCH_SCROLL_POINTS_PER_STEP;
        }
        steps
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canvas() -> Rect {
        Rect::from_min_size(Pos2::new(0.0, 0.0), Vec2::new(800.0, 600.0))
    }

    #[test]
    fn default_viewport_centers_portrait_image_in_canvas() {
        let vp = VideoViewport::default();
        // 576x1024 fitted into 800x600 -> scale = 600/1024, width ~ 337.5, centered at x=400.
        let r = vp.image_rect(canvas(), Vec2::new(576.0, 1024.0));
        assert!((r.center().x - 400.0).abs() < 1e-3);
        assert!((r.center().y - 300.0).abs() < 1e-3);
        assert!((r.height() - 600.0).abs() < 1e-3);
    }

    #[test]
    fn zoom_at_keeps_anchor_image_pixel_stationary() {
        let mut vp = VideoViewport::default();
        let img = Vec2::new(400.0, 300.0);
        let anchor = Pos2::new(450.0, 340.0);
        let before = vp.screen_to_image_px(anchor, canvas(), 400, 300).unwrap();
        vp.zoom_at(2.5, anchor, canvas(), img);
        let after = vp.screen_to_image_px(anchor, canvas(), 400, 300).unwrap();
        assert!((before.x - after.x).abs() < 0.25);
        assert!((before.y - after.y).abs() < 0.25);
    }

    #[test]
    fn zoom_clamps_to_min_and_max_and_resets_pan_at_1x() {
        let mut vp = VideoViewport::default();
        let img = Vec2::new(400.0, 300.0);
        vp.zoom_at(100.0, canvas().center(), canvas(), img);
        assert!((vp.zoom - MAX_ZOOM).abs() < 1e-4);
        vp.pan_by(Vec2::new(50.0, 50.0), canvas(), img);
        vp.zoom_at(0.01, canvas().center(), canvas(), img);
        assert!((vp.zoom - MIN_ZOOM).abs() < 1e-4);
        assert_eq!(vp.pan, Vec2::ZERO);
    }

    #[test]
    fn patch_scroll_accumulator_smooths_small_trackpad_events() {
        let mut vp = VideoViewport::default();
        // Tiny macOS trackpad ticks should accumulate before stepping.
        assert_eq!(vp.consume_patch_scroll(4.0), 0);
        assert_eq!(vp.consume_patch_scroll(4.0), 0);
        assert_eq!(vp.consume_patch_scroll(6.0), 1);
        // Discrete mouse wheel tick (~28pt) steps by 2.
        assert_eq!(vp.consume_patch_scroll(-28.0), -2);
    }
}
