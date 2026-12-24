//! Grayscale patch extraction with bounds handling.

use crate::geometry::Frame;

/// A square grayscale patch extracted from a `Frame`.
///
/// Values are luma (f32), row-major, size `(2*radius+1)^2`.
#[derive(Debug, Clone, PartialEq)]
pub struct Patch {
    radius: u32,
    values: Vec<f32>,
}

impl Patch {
    /// The radius the patch was extracted with.
    pub fn radius(&self) -> u32 {
        self.radius
    }

    /// The side length of the square patch: `2*radius + 1`.
    pub fn side(&self) -> u32 {
        2 * self.radius + 1
    }

    /// Row-major luma values, length `side()^2`.
    pub fn values(&self) -> &[f32] {
        &self.values
    }

    /// The luma value at local offset `(dx, dy)` within the patch,
    /// where `dx, dy` are in `0..side()`.
    pub fn get(&self, dx: u32, dy: u32) -> Option<f32> {
        let side = self.side();
        if dx >= side || dy >= side {
            return None;
        }
        self.values.get((dy * side + dx) as usize).copied()
    }

    /// Rebuilds a `Patch` of the given `radius` from a row-major `values`
    /// buffer (e.g. the output of a `Preprocessor` applied to
    /// `self.values()`). Returns `None` if `values.len() != side()^2`,
    /// where `side = 2*radius + 1`.
    pub fn from_values(radius: u32, values: Vec<f32>) -> Option<Patch> {
        let side = (2 * radius + 1) as usize;
        if values.len() != side * side {
            return None;
        }
        Some(Patch { radius, values })
    }
}

/// Converts an RGB triple to luma using standard broadcast weights.
pub(crate) fn luma(rgb: [u8; 3]) -> f32 {
    0.299 * rgb[0] as f32 + 0.587 * rgb[1] as f32 + 0.114 * rgb[2] as f32
}

/// Extracts a square grayscale patch of radius `radius` centered at integer
/// pixel `(cx, cy)` in `frame`.
///
/// Returns `None` if any part of the patch would fall outside the frame's
/// bounds.
pub fn extract_patch(frame: &Frame, cx: i64, cy: i64, radius: u32) -> Option<Patch> {
    let r = radius as i64;
    let min_x = cx - r;
    let max_x = cx + r;
    let min_y = cy - r;
    let max_y = cy + r;
    if min_x < 0 || min_y < 0 {
        return None;
    }
    if max_x >= frame.width() as i64 || max_y >= frame.height() as i64 {
        return None;
    }

    let side = (2 * radius + 1) as usize;
    let mut values = Vec::with_capacity(side * side);
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let rgb = frame.pixel(x as u32, y as u32)?;
            values.push(luma(rgb));
        }
    }
    Some(Patch { radius, values })
}

/// Extracts a row-major luma region of size `width x height` starting at
/// `(x0, y0)` into `buf` (reusing its allocation).
///
/// Coordinates outside the frame are clamped to the nearest border pixel,
/// matching `Preprocessor`'s clamp-to-edge boundary convention so a halo-padded
/// ROI can be filtered once per step rather than once per candidate patch.
pub(crate) fn extract_luma_roi(
    frame: &Frame,
    x0: i64,
    y0: i64,
    width: usize,
    height: usize,
    buf: &mut Vec<f32>,
) {
    buf.clear();
    let fw = frame.width() as i64;
    let fh = frame.height() as i64;
    if fw == 0 || fh == 0 || width == 0 || height == 0 {
        return;
    }
    buf.reserve(width * height);
    let rgb = frame.rgb();
    let row_stride = frame.width() as usize * 3;
    let max_fx = fw - 1;
    let max_fy = fh - 1;

    if x0 >= 0 && y0 >= 0 && x0 + width as i64 <= fw && y0 + height as i64 <= fh {
        let start_col_byte = x0 as usize * 3;
        let end_col_byte = start_col_byte + width * 3;
        for dy in 0..height {
            let row_start = (y0 as usize + dy) * row_stride;
            let row = &rgb[row_start + start_col_byte..row_start + end_col_byte];
            for &px in row.as_chunks::<3>().0 {
                buf.push(luma(px));
            }
        }
        return;
    }

    for dy in 0..height {
        let fy = (y0 + dy as i64).clamp(0, max_fy) as usize;
        let row_start = fy * row_stride;
        for dx in 0..width {
            let fx = (x0 + dx as i64).clamp(0, max_fx) as usize;
            let idx = row_start + fx * 3;
            buf.push(luma([rgb[idx], rgb[idx + 1], rgb[idx + 2]]));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uniform_frame(width: u32, height: u32, color: [u8; 3]) -> Frame {
        let mut rgb = Vec::with_capacity(width as usize * height as usize * 3);
        for _ in 0..(width * height) {
            rgb.extend_from_slice(&color);
        }
        Frame::new(width, height, rgb).unwrap()
    }

    #[test]
    fn extract_patch_from_uniform_frame_has_expected_size_and_values() {
        let frame = uniform_frame(10, 10, [100, 100, 100]);
        let patch = extract_patch(&frame, 5, 5, 1).unwrap();
        assert_eq!(patch.side(), 3);
        assert_eq!(patch.values().len(), 9);
        for &v in patch.values() {
            assert!((v - 100.0).abs() < 1e-6);
        }
    }

    #[test]
    fn extract_patch_computes_luma_from_standard_weights() {
        // Pure red: luma = 0.299 * 255
        let frame = uniform_frame(3, 3, [255, 0, 0]);
        let patch = extract_patch(&frame, 1, 1, 0).unwrap();
        assert_eq!(patch.values().len(), 1);
        assert!((patch.values()[0] - 0.299 * 255.0).abs() < 1e-4);
    }

    #[test]
    fn extract_patch_returns_none_when_exceeding_left_top_bounds() {
        let frame = uniform_frame(10, 10, [0, 0, 0]);
        assert_eq!(extract_patch(&frame, 0, 5, 1), None);
        assert_eq!(extract_patch(&frame, 5, 0, 1), None);
    }

    #[test]
    fn extract_patch_returns_none_when_exceeding_right_bottom_bounds() {
        let frame = uniform_frame(10, 10, [0, 0, 0]);
        assert_eq!(extract_patch(&frame, 9, 5, 1), None);
        assert_eq!(extract_patch(&frame, 5, 9, 1), None);
    }

    #[test]
    fn extract_patch_succeeds_at_exact_corner_boundary() {
        let frame = uniform_frame(10, 10, [50, 50, 50]);
        // radius 0 at the very corner is valid.
        assert!(extract_patch(&frame, 0, 0, 0).is_some());
        assert!(extract_patch(&frame, 9, 9, 0).is_some());
    }

    #[test]
    fn extract_patch_is_row_major() {
        // 3x3 frame with distinct luma per column, radius 1 centered at (1, 1).
        let mut rgb = Vec::new();
        for _ in 0..3 {
            for v in [0u8, 100, 200] {
                rgb.extend_from_slice(&[v, v, v]);
            }
        }
        let frame = Frame::new(3, 3, rgb).unwrap();
        let patch = extract_patch(&frame, 1, 1, 1).unwrap();
        assert_eq!(patch.side(), 3);
        // Only one row; values should be left-to-right: 0, 100, 200 (as luma).
        assert!(patch.values()[0] < patch.values()[1]);
        assert!(patch.values()[1] < patch.values()[2]);
    }

    #[test]
    fn patch_get_returns_value_at_local_offset() {
        let mut rgb = Vec::new();
        for _ in 0..3 {
            for v in [0u8, 100, 200] {
                rgb.extend_from_slice(&[v, v, v]);
            }
        }
        let frame = Frame::new(3, 3, rgb).unwrap();
        let patch = extract_patch(&frame, 1, 1, 1).unwrap();
        assert!(patch.get(0, 0).unwrap() < patch.get(2, 0).unwrap());
        assert_eq!(patch.get(3, 0), None);
    }

    #[test]
    fn extract_luma_roi_matches_extract_patch_and_clamps_out_of_bounds_edges() {
        // 4x3 frame with unique RGB per pixel so luma weights and indexing are exercised.
        let mut rgb = Vec::with_capacity(4 * 3 * 3);
        for y in 0..3u8 {
            for x in 0..4u8 {
                rgb.extend_from_slice(&[x * 40 + 10, y * 60 + 20, (x + y) * 25]);
            }
        }
        let frame = Frame::new(4, 3, rgb).unwrap();

        // Interior 3x3 window matches extract_patch bit-for-bit.
        let patch = extract_patch(&frame, 1, 1, 1).unwrap();
        let mut roi = Vec::new();
        extract_luma_roi(&frame, 0, 0, 3, 3, &mut roi);
        assert_eq!(roi, patch.values());

        // Padded ROI extending 1px past top-left and bottom-right clamps to edge pixels.
        extract_luma_roi(&frame, -1, -1, 6, 5, &mut roi);
        assert_eq!(roi.len(), 30);
        // (-1, -1) clamps to (0, 0) -> same luma as (0, 0) at (1, 1) in padded ROI.
        assert_eq!(roi[0], roi[6 + 1]);
        // (4, 3) clamps to (3, 2) -> same luma as (3, 2) at (4, 3) in padded ROI.
        assert_eq!(roi[4 * 6 + 5], roi[3 * 6 + 4]);
    }
}
