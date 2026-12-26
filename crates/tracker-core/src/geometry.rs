//! Geometry primitives: `Point` and `Frame` (owned RGB pixel buffer).

use std::fmt;
use std::sync::Arc;

/// A 2D point in image-pixel coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Point {
    pub fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

/// Errors that can occur when constructing a `Frame`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameError {
    /// The provided byte buffer length does not match `width * height * 3`.
    BufferLengthMismatch { expected: usize, actual: usize },
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FrameError::BufferLengthMismatch { expected, actual } => write!(
                f,
                "frame buffer length mismatch: expected {expected} bytes, got {actual}"
            ),
        }
    }
}

/// An RGB image buffer (8-bit per channel, no padding). A clone shares the
/// pixels, so that a tracker can keep the pictures it needs to look back at;
/// drawing on one of the two copies them first.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    width: u32,
    height: u32,
    rgb: Arc<Vec<u8>>,
}

impl Frame {
    /// Construct a `Frame` from raw RGB bytes.
    ///
    /// `rgb` must have exactly `width * height * 3` bytes, otherwise
    /// `FrameError::BufferLengthMismatch` is returned.
    pub fn new(width: u32, height: u32, rgb: Vec<u8>) -> Result<Self, FrameError> {
        let expected = width as usize * height as usize * 3;
        if rgb.len() != expected {
            return Err(FrameError::BufferLengthMismatch {
                expected,
                actual: rgb.len(),
            });
        }
        Ok(Self {
            width,
            height,
            rgb: Arc::new(rgb),
        })
    }

    /// A frame from one RGB triple per position, `pixel(i)` for position `i`
    /// in row order. The buffer cannot have the wrong length, so unlike
    /// [`Frame::new`] this cannot fail.
    pub(crate) fn from_pixels(
        width: u32,
        height: u32,
        pixel: impl FnMut(usize) -> [u8; 3],
    ) -> Self {
        let rgb = (0..width as usize * height as usize)
            .flat_map(pixel)
            .collect();
        Self {
            width,
            height,
            rgb: Arc::new(rgb),
        }
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// Returns the RGB triple at `(x, y)`, or `None` if out of bounds.
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 3]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let idx = (y as usize * self.width as usize + x as usize) * 3;
        Some([self.rgb[idx], self.rgb[idx + 1], self.rgb[idx + 2]])
    }

    /// The raw interleaved RGB buffer (`width * height * 3` bytes, no
    /// padding). For adapters that need to hand pixels to something else
    /// wholesale (e.g. an egui texture upload) rather than pixel-by-pixel.
    pub fn rgb(&self) -> &[u8] {
        &self.rgb
    }

    /// Sets the RGB triple at `(x, y)`. Silently does nothing if `(x, y)`
    /// is out of bounds — callers doing pixel-math drawing (lines, markers)
    /// routinely compute off-frame coordinates and must never panic.
    pub fn set_pixel(&mut self, x: i64, y: i64, rgb: [u8; 3]) {
        if x < 0 || y < 0 || x as u32 >= self.width || y as u32 >= self.height {
            return;
        }
        let idx = (y as usize * self.width as usize + x as usize) * 3;
        Arc::make_mut(&mut self.rgb)[idx..idx + 3].copy_from_slice(&rgb);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn point_construction_and_equality() {
        let a = Point::new(1.5, -2.0);
        let b = a; // Copy
        assert_eq!(a, b);
        assert_eq!(format!("{a:?}"), "Point { x: 1.5, y: -2.0 }");
    }

    #[test]
    fn frame_new_rejects_wrong_buffer_length() {
        let result = Frame::new(2, 2, vec![0u8; 5]);
        assert_eq!(
            result,
            Err(FrameError::BufferLengthMismatch {
                expected: 12,
                actual: 5
            })
        );
    }

    #[test]
    fn frame_new_accepts_correct_buffer_length() {
        let frame = Frame::new(2, 1, vec![10, 20, 30, 40, 50, 60]).unwrap();
        assert_eq!(frame.width(), 2);
        assert_eq!(frame.height(), 1);
    }

    #[test]
    fn frame_from_pixels_lays_the_positions_out_in_row_order() {
        let frame = Frame::from_pixels(2, 2, |i| [i as u8, 0, 0]);
        assert_eq!(frame.width(), 2);
        assert_eq!(frame.height(), 2);
        assert_eq!(frame.rgb(), [0, 0, 0, 1, 0, 0, 2, 0, 0, 3, 0, 0]);
    }

    #[test]
    fn frame_pixel_reads_correct_rgb_triple() {
        let frame = Frame::new(2, 1, vec![10, 20, 30, 40, 50, 60]).unwrap();
        assert_eq!(frame.pixel(0, 0), Some([10, 20, 30]));
        assert_eq!(frame.pixel(1, 0), Some([40, 50, 60]));
    }

    #[test]
    fn frame_pixel_out_of_bounds_returns_none() {
        let frame = Frame::new(2, 1, vec![0; 6]).unwrap();
        assert_eq!(frame.pixel(2, 0), None);
        assert_eq!(frame.pixel(0, 1), None);
    }

    #[test]
    fn frame_set_pixel_writes_rgb_triple() {
        let mut frame = Frame::new(2, 1, vec![0; 6]).unwrap();
        frame.set_pixel(1, 0, [7, 8, 9]);
        assert_eq!(frame.pixel(1, 0), Some([7, 8, 9]));
        assert_eq!(frame.pixel(0, 0), Some([0, 0, 0]));
    }

    #[test]
    fn frame_set_pixel_out_of_bounds_does_not_panic() {
        let mut frame = Frame::new(2, 1, vec![0; 6]).unwrap();
        frame.set_pixel(-1, 0, [1, 2, 3]);
        frame.set_pixel(2, 0, [1, 2, 3]);
        frame.set_pixel(0, 1, [1, 2, 3]);
        frame.set_pixel(i64::MAX, i64::MAX, [1, 2, 3]);
        assert_eq!(frame.pixel(0, 0), Some([0, 0, 0]));
    }

    #[test]
    fn frame_error_display_message() {
        let err = FrameError::BufferLengthMismatch {
            expected: 12,
            actual: 5,
        };
        assert_eq!(
            err.to_string(),
            "frame buffer length mismatch: expected 12 bytes, got 5"
        );
    }
}
