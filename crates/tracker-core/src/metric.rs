//! Correlation metrics for comparing two patches (e.g. template vs. search window).

use crate::patch::Patch;

/// A pluggable similarity metric between two equally-shaped `Patch`es.
///
/// Implementations return `None` when the patches have mismatched sizes
/// (different `side()`), since a per-pixel comparison is undefined in that
/// case. Otherwise they return `Some(score)`.
pub trait CorrelationMetric {
    /// Score `a` against `b`. Higher is more similar.
    fn score(&self, a: &Patch, b: &Patch) -> Option<f64>;
}

/// Zero-mean Normalized Cross-Correlation.
///
/// Invariant to linear brightness/contrast changes (a positive affine
/// transform of pixel values does not change the score). Range is
/// `[-1.0, 1.0]` for non-constant patches; a zero-variance (constant) patch
/// yields `0.0` rather than dividing by zero / producing `NaN`.
#[derive(Debug, Clone, Copy, Default)]
pub struct Zncc;

impl CorrelationMetric for Zncc {
    fn score(&self, a: &Patch, b: &Patch) -> Option<f64> {
        if a.side() != b.side() {
            return None;
        }

        let av = a.values();
        let bv = b.values();

        let n = av.len() as f64;
        if n == 0.0 {
            return Some(0.0);
        }

        let mean_a: f64 = av.iter().map(|&v| v as f64).sum::<f64>() / n;
        let mean_b: f64 = bv.iter().map(|&v| v as f64).sum::<f64>() / n;

        let mut num = 0.0;
        let mut var_a = 0.0;
        let mut var_b = 0.0;
        for i in 0..av.len() {
            let da = av[i] as f64 - mean_a;
            let db = bv[i] as f64 - mean_b;
            num += da * db;
            var_a += da * da;
            var_b += db * db;
        }

        let denom = (var_a * var_b).sqrt();
        if denom == 0.0 {
            return Some(0.0);
        }

        Some(num / denom)
    }
}

/// How many sums run side by side over a window. One sum of floats has to be made
/// in order, value by value; several can be made at once, which is what the time
/// of a tracking run hangs on.
const LANES: usize = 8;

/// Calls `add` with every pair of values and the lane that it belongs to.
#[inline]
fn in_lanes(a_row: &[f64], b_row: &[f32], mut add: impl FnMut(usize, f64, f32)) {
    let (a_blocks, a_rest) = a_row.as_chunks::<LANES>();
    let (b_blocks, b_rest) = b_row.as_chunks::<LANES>();
    for (a, b) in a_blocks.iter().zip(b_blocks) {
        for lane in 0..LANES {
            add(lane, a[lane], b[lane]);
        }
    }
    for (lane, (&a, &b)) in a_rest.iter().zip(b_rest).enumerate() {
        add(lane, a, b);
    }
}

/// Precomputed zero-mean, unit-L2-norm template for fast repeated ZNCC
/// evaluation over strided candidate windows inside an ROI plane.
///
/// Mathematically equivalent to [`Zncc::score`] while avoiding redundant
/// template mean/variance recomputation and per-candidate `Patch` allocations.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PreparedZncc {
    side: usize,
    /// Row-major `(a_i - mean_a) / ||a - mean_a||_2`. Empty when the template
    /// is constant (zero variance) or empty, in which case all scores are `0.0`.
    normalized: Vec<f64>,
}

impl PreparedZncc {
    /// Precomputes zero-mean, unit-L2-norm weights from row-major `side x side`
    /// luma samples.
    pub(crate) fn from_values(side: usize, values: &[f32]) -> Self {
        if side == 0 || values.len() != side * side {
            return Self {
                side,
                normalized: Vec::new(),
            };
        }
        let n = values.len() as f64;
        let mean: f64 = values.iter().map(|&v| v as f64).sum::<f64>() / n;
        let mut var = 0.0;
        for &v in values {
            let d = v as f64 - mean;
            var += d * d;
        }
        if var == 0.0 {
            return Self {
                side,
                normalized: Vec::new(),
            };
        }
        let inv_norm = 1.0 / var.sqrt();
        let normalized = values
            .iter()
            .map(|&v| (v as f64 - mean) * inv_norm)
            .collect();
        Self { side, normalized }
    }

    pub(crate) fn is_constant(&self) -> bool {
        self.normalized.is_empty()
    }

    /// Scores the `side x side` candidate window at `(top_left_x, top_left_y)`
    /// in `plane` (row stride `stride`), returning `(score, b0, inv_std_b)`.
    ///
    /// Shifting candidate values by the top-left sample `b0` keeps constant
    /// windows exact (`d == 0.0` everywhere, avoiding catastrophic cancellation
    /// in `sum_dd - sum_d^2 / n`) and leaves `dot(a_hat, b)` invariant since
    /// `sum(a_hat) == 0`.
    pub(crate) fn score_window_with_stats(
        &self,
        plane: &[f32],
        stride: usize,
        top_left_x: usize,
        top_left_y: usize,
    ) -> (f64, f64, f64) {
        if self.normalized.is_empty() {
            return (0.0, 0.0, 0.0);
        }
        let side = self.side;
        let n = (side * side) as f64;
        let b0 = plane[top_left_y * stride + top_left_x] as f64;
        let mut sum_d = [0.0; LANES];
        let mut sum_dd = [0.0; LANES];
        let mut dot = [0.0; LANES];
        for row in 0..side {
            let p_start = (top_left_y + row) * stride + top_left_x;
            let p_row = &plane[p_start..p_start + side];
            let a_row = &self.normalized[row * side..(row + 1) * side];
            in_lanes(a_row, p_row, |lane, a, p| {
                let d = p as f64 - b0;
                sum_d[lane] += d;
                sum_dd[lane] += d * d;
                dot[lane] += a * d;
            });
        }
        let [sum_d, sum_dd, dot] = [sum_d, sum_dd, dot].map(|lanes| lanes.iter().sum::<f64>());
        let var_b = sum_dd - (sum_d * sum_d) / n;
        if var_b <= 0.0 {
            return (0.0, b0, 0.0);
        }
        let inv_std_b = 1.0 / var_b.sqrt();
        let score = (dot * inv_std_b).clamp(-1.0, 1.0);
        (score, b0, inv_std_b)
    }

    /// Evaluates ZNCC against a candidate window whose `(b0, inv_std_b)` were
    /// already computed by [`Self::score_window_with_stats`].
    pub(crate) fn score_window_dot_only(
        &self,
        plane: &[f32],
        stride: usize,
        top_left_x: usize,
        top_left_y: usize,
        b0: f64,
        inv_std_b: f64,
    ) -> f64 {
        if self.normalized.is_empty() || inv_std_b == 0.0 {
            return 0.0;
        }
        let side = self.side;
        let mut dot = [0.0; LANES];
        for row in 0..side {
            let p_start = (top_left_y + row) * stride + top_left_x;
            let p_row = &plane[p_start..p_start + side];
            let a_row = &self.normalized[row * side..(row + 1) * side];
            in_lanes(a_row, p_row, |lane, a, p| {
                dot[lane] += a * (p as f64 - b0);
            });
        }
        (dot.iter().sum::<f64>() * inv_std_b).clamp(-1.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::Frame;
    use crate::patch::extract_patch;

    fn checker_frame() -> Frame {
        // 3x3 frame with a non-constant pattern.
        let vals = [10u8, 200, 30, 90, 5, 250, 60, 120, 180];
        let mut rgb = Vec::new();
        for v in vals {
            rgb.extend_from_slice(&[v, v, v]);
        }
        Frame::new(3, 3, rgb).unwrap()
    }

    fn uniform_frame(width: u32, height: u32, color: [u8; 3]) -> Frame {
        let mut rgb = Vec::with_capacity(width as usize * height as usize * 3);
        for _ in 0..(width * height) {
            rgb.extend_from_slice(&color);
        }
        Frame::new(width, height, rgb).unwrap()
    }

    #[test]
    fn zncc_of_patch_with_itself_is_one() {
        let frame = checker_frame();
        let patch = extract_patch(&frame, 1, 1, 1).unwrap();
        let score = Zncc.score(&patch, &patch).unwrap();
        assert!((score - 1.0).abs() < 1e-9);
    }

    #[test]
    fn zncc_is_invariant_to_brightness_and_contrast_change() {
        let frame = checker_frame();
        let patch = extract_patch(&frame, 1, 1, 1).unwrap();

        // b = 0.5*a + 10: positive affine transform of every value (kept
        // within the 0..=255 byte range so the round-trip through `Frame`
        // doesn't clamp and break linearity).
        let side = patch.side();
        let transformed: Vec<f32> = patch.values().iter().map(|&v| 0.5 * v + 10.0).collect();
        let mut rgb = Vec::new();
        for &v in &transformed {
            let byte = v.round().clamp(0.0, 255.0) as u8;
            rgb.extend_from_slice(&[byte, byte, byte]);
        }
        let transformed_frame = Frame::new(side, side, rgb).unwrap();
        let transformed_patch = extract_patch(
            &transformed_frame,
            (side / 2) as i64,
            (side / 2) as i64,
            side / 2,
        )
        .unwrap();

        let score = Zncc.score(&patch, &transformed_patch).unwrap();
        assert!((score - 1.0).abs() < 1e-4);
    }

    #[test]
    fn zncc_of_constant_patch_is_zero_not_nan() {
        let frame = uniform_frame(3, 3, [100, 100, 100]);
        let patch = extract_patch(&frame, 1, 1, 1).unwrap();
        let score = Zncc.score(&patch, &patch).unwrap();
        assert_eq!(score, 0.0);
        assert!(!score.is_nan());
    }

    #[test]
    fn zncc_returns_none_for_mismatched_patch_sizes() {
        let frame = checker_frame();
        let big_frame = uniform_frame(10, 10, [50, 50, 50]);
        let small = extract_patch(&frame, 1, 1, 0).unwrap();
        let big = extract_patch(&big_frame, 5, 5, 1).unwrap();
        assert_eq!(Zncc.score(&small, &big), None);
    }

    #[test]
    fn prepared_zncc_matches_zncc_across_strided_windows_and_constant_patches() {
        // Textured 7x7 plane so multiple overlapping 3x3 candidate windows exist.
        let width = 7usize;
        let height = 7usize;
        let plane: Vec<f32> = (0..(width * height))
            .map(|i| ((i * 37 + (i / width) * 19) % 251) as f32)
            .collect();

        let plane_ref: &[f32] = &plane;
        let template_vals: Vec<f32> = (0..3)
            .flat_map(|dy| (0..3).map(move |dx| plane_ref[(2 + dy) * width + (2 + dx)]))
            .collect();
        let template_patch = Patch::from_values(1, template_vals.clone()).unwrap();
        let prepared = PreparedZncc::from_values(3, &template_vals);

        for y in 0..=(height - 3) {
            for x in 0..=(width - 3) {
                let cand_vals: Vec<f32> = (0..3)
                    .flat_map(|dy| (0..3).map(move |dx| plane_ref[(y + dy) * width + (x + dx)]))
                    .collect();
                let cand_patch = Patch::from_values(1, cand_vals).unwrap();
                let expected = Zncc.score(&template_patch, &cand_patch).unwrap();
                let (actual, b0, inv_std_b) = prepared.score_window_with_stats(&plane, width, x, y);
                assert!(
                    (actual - expected).abs() < 1e-12,
                    "at ({x},{y}): prepared={actual} vs zncc={expected}"
                );
                let dot_only = prepared.score_window_dot_only(&plane, width, x, y, b0, inv_std_b);
                assert!(
                    (dot_only - expected).abs() < 1e-12,
                    "dot_only at ({x},{y}): {dot_only} vs {expected}"
                );
            }
        }

        // Constant candidate plane must score 0.0 (not NaN) even at large brightness.
        let flat = vec![213.75f32; width * height];
        let (flat_score, _, inv_std) = prepared.score_window_with_stats(&flat, width, 1, 1);
        assert_eq!(flat_score, 0.0);
        assert_eq!(inv_std, 0.0);
        assert!(!flat_score.is_nan());

        // Constant template must also score 0.0 against textured candidates.
        let const_tpl = PreparedZncc::from_values(3, &[100.0; 9]);
        let (const_score, _, _) = const_tpl.score_window_with_stats(&plane, width, 1, 1);
        assert_eq!(const_score, 0.0);
        assert!(!const_score.is_nan());
    }

    /// The size the app uses: wider than the sums run side by side, and not by a
    /// whole number of times.
    #[test]
    fn a_wide_window_scores_the_same_as_two_patches() {
        const SIDE: usize = 25;
        const WIDTH: usize = 28;
        let plane: Vec<f32> = (0..WIDTH * WIDTH)
            .map(|i| ((i * 37 + (i / WIDTH) * 19) % 251) as f32)
            .collect();
        let window = |left: usize, top: usize| -> Vec<f32> {
            let rows = plane.as_chunks::<WIDTH>().0.iter().skip(top).take(SIDE);
            rows.flat_map(|row| &row[left..left + SIDE])
                .copied()
                .collect()
        };
        let template = PreparedZncc::from_values(SIDE, &window(1, 2));
        let patch = |left, top| Patch::from_values(12, window(left, top)).unwrap();
        for (left, top) in [(1, 2), (0, 0), (3, 3), (2, 1)] {
            let expected = Zncc.score(&patch(1, 2), &patch(left, top)).unwrap();
            let (score, b0, inv_std_b) = template.score_window_with_stats(&plane, WIDTH, left, top);
            let dot_only = template.score_window_dot_only(&plane, WIDTH, left, top, b0, inv_std_b);
            assert!((score - expected).abs() < 1e-12, "{score} and {expected}");
            assert!(
                (dot_only - expected).abs() < 1e-12,
                "{dot_only} and {expected}"
            );
        }
    }
}
