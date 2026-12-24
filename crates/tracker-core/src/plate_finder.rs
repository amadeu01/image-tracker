//! Whole-frame plate finder.
//!
//! Finds weight plates (seen end-on as circles) anywhere in a frame, with no
//! seed. Unlike `CircleTracker`, which only searches near a known position,
//! this scans the whole image.
//!
//! Algorithm: gradient-directed circular Hough transform.
//!
//! 1. The frame is box-downsampled by an integer factor so its shorter side is
//!    about [`TARGET_SHORT_SIDE`] pixels (keeps the cost per frame small).
//! 2. Edge pixels (Sobel magnitude above a threshold) vote, along their
//!    gradient direction in both senses, for a centre at each candidate radius.
//!    Voting along the gradient is what rejects long straight edges (rack
//!    uprights): a line casts one vote per accumulator cell per radius, far
//!    below the `2*pi*r` votes a real circle collects.
//! 3. The score of a centre is its best radius' vote count (summed over a
//!    3x3 centre neighbourhood) divided by the circumference: the share of
//!    the rim with edge support.
//! 4. Peaks are taken greedily best-first with centre suppression, then each
//!    is refined at full resolution in a small window.
//! 5. The collar (`sleeve_end`) is a second, small-radius Hough run over the
//!    edges inside the plate, refined in the same way.
//!
//! The radius range is a fraction of the frame's shorter side, never pixels,
//! so the finder is resolution independent.

use crate::geometry::{Frame, Point};
use crate::patch::luma;
use std::f64::consts::PI;
use std::ops::RangeInclusive;

/// The coarse stage works on an image whose shorter side is about this.
const TARGET_SHORT_SIDE: usize = 96;
/// In a smaller picture there is no telling a plate.
const MIN_SHORT_SIDE: usize = 16;
/// Smallest and largest plate radius, as a fraction of the shorter frame side.
const MIN_RADIUS_FRACTION: f64 = 0.12;
const MAX_RADIUS_FRACTION: f64 = 0.30;
/// Minimum Sobel gradient (luma units per pixel) for an edge pixel.
const EDGE_THRESHOLD: f32 = 4.0;
/// Minimum share of the rim that must be seen for a coarse circle.
const MIN_SUPPORT: f64 = 0.25;
/// Candidates whose rim score is below this are dropped.
const MIN_SCORE: f64 = 0.4;
/// Smallest and largest hub, and how far its middle may be from that of the
/// plate, as fractions of the plate's radius.
const MIN_HUB_RADIUS: f64 = 0.10;
const MAX_HUB_RADIUS: f64 = 0.55;
const MAX_HUB_SHIFT: f64 = 0.25;
/// Maximum number of candidates returned.
const MAX_CANDIDATES: usize = 5;

/// A detected plate.
#[derive(Debug, Clone, PartialEq)]
pub struct PlateCandidate {
    /// Plate centre in full-frame pixels.
    pub center: Point,
    /// Plate radius in full-frame pixels.
    pub radius_px: f64,
    /// Centre of the small inner collar circle, when found. This is the point
    /// the Bar Point maps to.
    pub sleeve_end: Option<Point>,
    /// Rim score: thin radial edge pixels within 1.5 px of the refined circle,
    /// divided by its circumference. About 1 for a complete clean rim, lower
    /// for occluded or weak ones; deliberately not clamped, so it is a
    /// monotone measure of rim evidence comparable across frames.
    pub score: f64,
}

/// Single-channel float image.
struct Gray {
    w: usize,
    h: usize,
    data: Vec<f32>,
}

impl Gray {
    /// Luma of `rect`, which lies in the frame, box-downsampled by `scale`.
    fn from_frame(frame: &Frame, rect: Rect, scale: usize) -> Self {
        let (w, h) = (rect.w() / scale, rect.h() / scale);
        let (fw, x0, y0) = (frame.width() as usize, rect.x0 as usize, rect.y0 as usize);
        let (pixels, _) = frame.rgb().as_chunks::<3>();
        let norm = 1.0 / (scale * scale) as f32;
        let mut data = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                let first = (y0 + y * scale) * fw + x0 + x * scale;
                let rows = pixels[first..].chunks(fw).take(scale);
                let sum: f32 = rows.flat_map(|row| &row[..scale]).map(|&p| luma(p)).sum();
                data.push(sum * norm);
            }
        }
        Self { w, h, data }
    }

    fn rect(&self) -> Rect {
        Rect::sized(self.w, self.h)
    }

    /// Sobel gradient (normalised to luma units per pixel); none on the
    /// outermost pixels, which have no neighbours on one side.
    #[inline]
    fn gradient(&self, x: usize, y: usize) -> (f32, f32) {
        if x == 0 || y == 0 || x + 1 == self.w || y + 1 == self.h {
            return (0.0, 0.0);
        }
        let row = |y: usize| &self.data[y * self.w + x - 1..][..3];
        let (above, beside, below) = (row(y - 1), row(y), row(y + 1));
        let gx = (above[2] + 2.0 * beside[2] + below[2]) - (above[0] + 2.0 * beside[0] + below[0]);
        let gy = (below[0] + 2.0 * below[1] + below[2]) - (above[0] + 2.0 * above[1] + above[2]);
        (gx * 0.125, gy * 0.125)
    }
}

/// Integer rectangle `[x0, x1) x [y0, y1)`.
#[derive(Clone, Copy)]
struct Rect {
    x0: i64,
    y0: i64,
    x1: i64,
    y1: i64,
}

impl Rect {
    fn sized(w: usize, h: usize) -> Self {
        Rect {
            x0: 0,
            y0: 0,
            x1: w as i64,
            y1: h as i64,
        }
    }
    /// The part of `self` within `reach` pixels of (`x`, `y`) on each side.
    fn around(self, x: f64, y: f64, reach: i64) -> Self {
        let (x, y) = (x.round() as i64, y.round() as i64);
        Rect {
            x0: (x - reach).clamp(self.x0, self.x1),
            y0: (y - reach).clamp(self.y0, self.y1),
            x1: (x + reach + 1).clamp(self.x0, self.x1),
            y1: (y + reach + 1).clamp(self.y0, self.y1),
        }
    }
    fn w(&self) -> usize {
        (self.x1 - self.x0) as usize
    }
    fn h(&self) -> usize {
        (self.y1 - self.y0) as usize
    }
    /// Place of a pixel when the rectangle is stored row by row.
    #[inline]
    fn index(&self, x: i64, y: i64) -> Option<usize> {
        let inside = (self.x0..self.x1).contains(&x) && (self.y0..self.y1).contains(&y);
        inside.then(|| (y - self.y0) as usize * self.w() + (x - self.x0) as usize)
    }
}

#[derive(Clone, Copy, Debug)]
struct Peak {
    cx: f64,
    cy: f64,
    r: f64,
    support: f64,
}

/// A thin (non-maximum-suppressed) edge pixel with unit gradient direction.
#[derive(Clone, Copy)]
struct EdgePt {
    x: f32,
    y: f32,
    ux: f32,
    uy: f32,
}

/// Thin edge pixels whose gradient reaches [`EDGE_THRESHOLD`].
fn edge_points(gray: &Gray) -> Vec<EdgePt> {
    let mut gradients = Vec::with_capacity(gray.data.len());
    for y in 0..gray.h {
        for x in 0..gray.w {
            let (gx, gy) = gray.gradient(x, y);
            gradients.push((gx, gy, gx * gx + gy * gy));
        }
    }
    let mut out = Vec::new();
    for (i, &(gx, gy, m2)) in gradients.iter().enumerate() {
        if m2 < EDGE_THRESHOLD.powi(2) {
            continue;
        }
        let inv = 1.0 / m2.sqrt();
        let (ux, uy) = (gx * inv, gy * inv);
        // Non-maximum suppression along the gradient: keep thin edges only.
        // The outermost pixels have no gradient, so both neighbours exist.
        let step = uy.round() as isize * gray.w as isize + ux.round() as isize;
        let strength = |i: usize| gradients[i].2;
        if m2 >= strength(i.wrapping_add_signed(step))
            && m2 > strength(i.wrapping_add_signed(-step))
        {
            out.push(EdgePt {
                x: (i % gray.w) as f32,
                y: (i / gray.w) as f32,
                ux,
                uy,
            });
        }
    }
    out
}

/// Least-squares circle refinement (Kasa fit) on edge points lying within
/// `band` of the rough circle, with two outlier-trimming passes.
fn refine_circle(pts: &[EdgePt], cx: f64, cy: f64, r: f64, band: f64) -> Option<(f64, f64, f64)> {
    let (mut cx, mut cy, mut r) = (cx, cy, r);
    let mut band = band;
    let mut fitted = None;
    for _ in 0..3 {
        let sel: Vec<(f64, f64)> = pts
            .iter()
            .map(|e| (e.x as f64, e.y as f64))
            .filter(|&(x, y)| (((x - cx).powi(2) + (y - cy).powi(2)).sqrt() - r).abs() <= band)
            .collect();
        if sel.len() < 12 {
            return fitted;
        }
        // Kasa: x^2+y^2 + D x + E y + F = 0, solved via 3x3 normal equations
        // on coordinates centred at the current estimate.
        let (mut sxx, mut sxy, mut syy, mut sx, mut sy, mut sxz, mut syz, mut sz) =
            (0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
        let n = sel.len() as f64;
        for &(x, y) in &sel {
            let (u, v) = (x - cx, y - cy);
            let z = u * u + v * v;
            sxx += u * u;
            sxy += u * v;
            syy += v * v;
            sx += u;
            sy += v;
            sxz += u * z;
            syz += v * z;
            sz += z;
        }
        // Solve [sxx sxy sx; sxy syy sy; sx sy n] [a b c]^T = [sxz syz sz]^T
        // where centre = (a/2, b/2), r^2 = c + (a^2+b^2)/4.
        let m = [[sxx, sxy, sx], [sxy, syy, sy], [sx, sy, n]];
        let rhs = [sxz, syz, sz];
        let det = |m: &[[f64; 3]; 3]| {
            m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
                - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
                + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
        };
        let d = det(&m);
        if d.abs() < 1e-9 {
            return fitted;
        }
        let mut sol = [0.0; 3];
        for (k, s) in sol.iter_mut().enumerate() {
            let mut mk = m;
            for i in 0..3 {
                mk[i][k] = rhs[i];
            }
            *s = det(&mk) / d;
        }
        let (a, b, c) = (sol[0], sol[1], sol[2]);
        let r2 = c + (a * a + b * b) / 4.0;
        if r2 <= 0.0 {
            return fitted;
        }
        cx += a / 2.0;
        cy += b / 2.0;
        r = r2.sqrt();
        fitted = Some((cx, cy, r));
        band = (band * 0.6).max(1.5);
    }
    fitted
}

/// Gradient-directed circular Hough. `edges` vote for centres inside `centers`
/// at the given radii. Returns per-centre best peaks with enough support, highest
/// `key` first, with greedy suppression of nearby centres.
fn hough(
    edges: &[EdgePt],
    centers: Rect,
    radii: RangeInclusive<usize>,
    max_peaks: usize,
    key: impl Fn(&Peak) -> f64,
) -> Vec<Peak> {
    // Votes per radius and centre. Each one counts for the pixels around it as
    // well, as the edges of a real rim do not point at one pixel exactly.
    let mut votes: Vec<(f64, Vec<u32>)> = Vec::new();
    for r in radii {
        let mut plane = vec![0; centers.w() * centers.h()];
        for e in edges {
            for r in [r as f32, -(r as f32)] {
                let x = (e.x + e.ux * r).round() as i64;
                let y = (e.y + e.uy * r).round() as i64;
                if centers.index(x, y).is_none() {
                    continue;
                }
                for y in y - 1..=y + 1 {
                    for x in x - 1..=x + 1 {
                        if let Some(i) = centers.index(x, y) {
                            plane[i] += 1;
                        }
                    }
                }
            }
        }
        votes.push((r as f64, plane));
    }

    let mut cells: Vec<Peak> = Vec::new();
    for y in centers.y0..centers.y1 {
        for x in centers.x0..centers.x1 {
            let i = (y - centers.y0) as usize * centers.w() + (x - centers.x0) as usize;
            let mut best: Option<Peak> = None;
            for (r, plane) in &votes {
                let peak = Peak {
                    cx: x as f64,
                    cy: y as f64,
                    r: *r,
                    support: plane[i] as f64 / (2.0 * PI * r),
                };
                if best.is_none_or(|b| key(&peak) > key(&b)) {
                    best = Some(peak);
                }
            }
            cells.extend(best.filter(|b| b.support >= MIN_SUPPORT));
        }
    }
    cells.sort_by(|a, b| key(b).total_cmp(&key(a)));

    let mut out: Vec<Peak> = Vec::new();
    for c in cells {
        if out.len() >= max_peaks {
            break;
        }
        let clash = |p: &Peak| (p.cx - c.cx).hypot(p.cy - c.cy) < 0.5 * p.r.max(c.r);
        if !out.iter().any(clash) {
            out.push(c);
        }
    }
    out
}

/// Rim score of a circle: radial thin edge pixels within 1.5 px of it per
/// unit of circumference.
fn rim_score(pts: &[EdgePt], cx: f64, cy: f64, r: f64) -> f64 {
    let n = pts
        .iter()
        .filter(|e| {
            let dx = e.x as f64 - cx;
            let dy = e.y as f64 - cy;
            let d = dx.hypot(dy);
            (d - r).abs() <= 1.5 && ((dx * e.ux as f64 + dy * e.uy as f64) / d).abs() >= 0.7
        })
        .count();
    n as f64 / (2.0 * PI * r)
}

/// Fit a circle near (`cx`, `cy`, `r`) (full-frame pixels) on a full-resolution
/// crop around it. Returns the refined circle (falling back to the input if the
/// fit is unusable or drifts more than `max_shift`) and its rim score.
fn refine_in_crop(
    frame: &Frame,
    (cx, cy, r): (f64, f64, f64),
    band: f64,
    max_shift: f64,
) -> ((f64, f64, f64), f64) {
    let reach = (r + band + max_shift).ceil() as i64 + 2;
    let rect = Rect::sized(frame.width() as usize, frame.height() as usize).around(cx, cy, reach);
    let pts = edge_points(&Gray::from_frame(frame, rect, 1));
    let (ox, oy) = (rect.x0 as f64, rect.y0 as f64);
    let (lx, ly) = (cx - ox, cy - oy);
    let (fx, fy, fr) = refine_circle(&pts, lx, ly, r, band)
        .filter(|(fx, fy, fr)| (fx - lx).hypot(fy - ly) <= max_shift && (fr - r).abs() <= max_shift)
        .unwrap_or((lx, ly, r));
    ((fx + ox, fy + oy, fr), rim_score(&pts, fx, fy, fr))
}

/// Find plates anywhere in `frame`, best (highest rim score) first.
///
/// Pass 1 (outer plate): the frame is box-downsampled by an integer factor so
/// its shorter side is about 96 px, and a gradient-directed circular Hough runs
/// over the radii a plate can have. Each peak is then refined by a
/// least-squares fit on a full-resolution crop around it (never the whole
/// frame) and scored; candidates below [`MIN_SCORE`] are dropped.
///
/// Pass 2 (collar/hub): for each kept plate, a small-radius Hough inside the
/// plate ([`MIN_HUB_RADIUS`] to [`MAX_HUB_RADIUS`]) on the same downsampled
/// image, so its cost does not grow with the plate size; the hub centre is
/// refined on a crop and becomes `sleeve_end`.
pub fn find_plates(frame: &Frame) -> Vec<PlateCandidate> {
    plates_scoring(frame, MIN_SCORE)
}

fn plates_scoring(frame: &Frame, min_score: f64) -> Vec<PlateCandidate> {
    let whole = Rect::sized(frame.width() as usize, frame.height() as usize);
    let short = whole.w().min(whole.h());
    if short < MIN_SHORT_SIDE {
        return Vec::new();
    }
    let scale = (short / TARGET_SHORT_SIDE).max(1);
    let small = Gray::from_frame(frame, whole, scale);
    let edges = edge_points(&small);
    let s = scale as f64;
    let radius = |fraction: f64| (fraction * short as f64 / s).round() as usize;
    let radii = radius(MIN_RADIUS_FRACTION).max(3)..=radius(MAX_RADIUS_FRACTION);

    let mut out = Vec::new();
    for p in hough(&edges, small.rect(), radii, MAX_CANDIDATES, |p| p.support) {
        let rough = (full_pixel(p.cx, s), full_pixel(p.cy, s), p.r * s);
        let ((cx, cy, r), score) = refine_in_crop(frame, rough, s * 2.5, s * 3.0);
        if score < min_score {
            continue;
        }
        let center = Point::new(cx, cy);
        out.push(PlateCandidate {
            center,
            radius_px: r,
            sleeve_end: find_collar(frame, &edges, small.rect(), s, center, r),
            score,
        });
    }
    out.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then(b.radius_px.total_cmp(&a.radius_px))
    });
    out
}

/// Middle, in the frame, of pixel `coarse` of the image downsampled by `s`,
/// which covers the pixels `[coarse * s, (coarse + 1) * s)`.
fn full_pixel(coarse: f64, s: f64) -> f64 {
    (coarse + 0.5) * s - 0.5
}

/// Search for the collar/hub circle inside a plate, at the coarse scale.
fn find_collar(
    frame: &Frame,
    edges: &[EdgePt],
    small: Rect,
    s: f64,
    center: Point,
    plate_r: f64,
) -> Option<Point> {
    let rc = plate_r / s;
    let coarse = |full: f64| (full + 0.5) / s - 0.5;
    let (cx, cy) = (coarse(center.x), coarse(center.y));
    let near_center = small.around(cx, cy, (MAX_HUB_SHIFT * rc).ceil() as i64);
    let smallest = ((MIN_HUB_RADIUS * rc).round() as usize).max(2);
    let largest = (MAX_HUB_RADIUS * rc).round() as usize;
    if largest <= smallest {
        return None;
    }
    // No hub reaches farther out; the rim of the plate would pass for one.
    let reach = (MAX_HUB_SHIFT + MAX_HUB_RADIUS) * rc;
    let edges: Vec<EdgePt> = edges
        .iter()
        .filter(|e| (e.x as f64 - cx).hypot(e.y as f64 - cy) <= reach)
        .copied()
        .collect();
    // Rank by absolute vote count so the hub beats the tiny axle circle.
    let peaks = hough(&edges, near_center, smallest..=largest, 1, |p| {
        p.support * p.r
    });
    let p = peaks.first()?;
    let rough = (full_pixel(p.cx, s), full_pixel(p.cy, s), p.r * s);
    let ((x, y, _), _) = refine_in_crop(frame, rough, s * 2.0, s * 2.0);
    Some(Point::new(x, y))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blank(w: u32, h: u32, v: u8) -> Frame {
        Frame::new(w, h, vec![v; (w * h * 3) as usize]).unwrap()
    }

    fn fill_disc(f: &mut Frame, cx: f64, cy: f64, r: f64, rgb: [u8; 3]) {
        for y in 0..f.height() as i64 {
            for x in 0..f.width() as i64 {
                let dx = x as f64 - cx;
                let dy = y as f64 - cy;
                if dx * dx + dy * dy <= r * r {
                    f.set_pixel(x, y, rgb);
                }
            }
        }
    }

    fn dist(p: Point, x: f64, y: f64) -> f64 {
        ((p.x - x).powi(2) + (p.y - y).powi(2)).sqrt()
    }

    #[test]
    fn finds_filled_disc_within_two_pixels_of_true_centre() {
        let mut f = blank(300, 400, 90);
        fill_disc(&mut f, 140.3, 210.7, 50.0, [20, 40, 200]);
        let found = find_plates(&f);
        assert!(!found.is_empty());
        let best = &found[0];
        assert!(dist(best.center, 140.3, 210.7) <= 2.0, "{:?}", best);
        assert!((best.radius_px - 50.0).abs() <= 3.0, "{:?}", best);
        assert!(best.sleeve_end.is_none(), "{:?}", best);
    }

    #[test]
    fn finds_inner_collar_circle_as_sleeve_end() {
        let mut f = blank(300, 400, 90);
        fill_disc(&mut f, 150.0, 200.0, 60.0, [20, 40, 200]);
        fill_disc(&mut f, 153.0, 201.0, 9.0, [240, 240, 240]);
        let found = find_plates(&f);
        assert!(!found.is_empty());
        let best = &found[0];
        assert!(dist(best.center, 150.0, 200.0) <= 2.0, "{:?}", best);
        let sleeve = best.sleeve_end.expect("collar should be found");
        assert!(dist(sleeve, 153.0, 201.0) <= 2.0, "{:?}", sleeve);
    }

    #[test]
    fn ignores_long_straight_edges_like_rack_uprights() {
        let mut f = blank(300, 400, 90);
        for y in 0..400 {
            for x in 60..100 {
                f.set_pixel(x, y, [220, 220, 220]);
            }
            for x in 200..204 {
                f.set_pixel(x, y, [20, 20, 20]);
            }
        }
        for x in 0..300 {
            for y in 300..306 {
                f.set_pixel(x, y, [250, 250, 250]);
            }
        }
        let found = find_plates(&f);
        assert!(found.is_empty(), "{:?}", found);
    }

    #[test]
    fn two_discs_are_both_returned_best_first() {
        let mut f = blank(300, 400, 90);
        fill_disc(&mut f, 90.0, 100.0, 45.0, [20, 40, 200]);
        fill_disc(&mut f, 200.0, 290.0, 45.0, [250, 220, 20]);
        // Occlude part of the second so it has weaker edge support.
        for y in 290..340 {
            for x in 150..250 {
                f.set_pixel(x, y, [90, 90, 90]);
            }
        }
        let found = find_plates(&f);
        assert!(found.len() >= 2, "{:?}", found);
        assert!(found[0].score > found[1].score, "{:?}", found);
        assert!(dist(found[0].center, 90.0, 100.0) <= 2.5, "{:?}", found);
        assert!(dist(found[1].center, 200.0, 290.0) <= 6.0, "{:?}", found);
    }

    #[test]
    fn blank_frame_returns_no_candidates() {
        let f = blank(300, 400, 120);
        assert!(find_plates(&f).is_empty());
    }

    #[test]
    fn radius_range_is_a_fraction_of_the_shorter_side() {
        // Same scene at 2x resolution must give the same result scaled by 2.
        let mut f = blank(600, 800, 90);
        fill_disc(&mut f, 280.0, 420.0, 100.0, [20, 40, 200]);
        let found = find_plates(&f);
        assert!(!found.is_empty());
        assert!(dist(found[0].center, 280.0, 420.0) <= 3.0, "{:?}", found[0]);
        assert!((found[0].radius_px - 100.0).abs() <= 5.0);
    }

    #[test]
    fn timing_on_portrait_576x1024() {
        let mut f = blank(576, 1024, 90);
        fill_disc(&mut f, 300.0, 500.0, 90.0, [20, 40, 200]);
        fill_disc(&mut f, 300.0, 500.0, 18.0, [240, 240, 240]);
        for y in 0..1024 {
            for x in 40..70 {
                f.set_pixel(x, y, [200, 200, 200]);
            }
        }
        let t = std::time::Instant::now();
        let n = 5;
        let mut found = Vec::new();
        for _ in 0..n {
            found = find_plates(&f);
        }
        eprintln!("find_plates: {:?}/frame", t.elapsed() / n);
        assert!(!found.is_empty());
        assert!(dist(found[0].center, 300.0, 500.0) <= 3.0, "{:?}", found[0]);
    }

    fn lcg_noise(f: &mut Frame, amp: i32, seed: u64) {
        let mut st = seed;
        let (w, h) = (f.width() as i64, f.height() as i64);
        for y in 0..h {
            for x in 0..w {
                st = st
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let n = ((st >> 33) as i32 % (2 * amp + 1)) - amp;
                let p = f.pixel(x as u32, y as u32).unwrap();
                let q = [
                    (p[0] as i32 + n).clamp(0, 255) as u8,
                    (p[1] as i32 + n).clamp(0, 255) as u8,
                    (p[2] as i32 + n).clamp(0, 255) as u8,
                ];
                f.set_pixel(x, y, q);
            }
        }
    }

    #[test]
    fn noisy_texture_scene_yields_only_the_real_disc() {
        let mut f = blank(300, 400, 120);
        fill_disc(&mut f, 150.0, 200.0, 60.0, [20, 40, 200]);
        for y in 0..400 {
            f.set_pixel(30, y, [250, 250, 250]);
            f.set_pixel(31, y, [250, 250, 250]);
        }
        for x in 0..300 {
            f.set_pixel(x, 350, [10, 10, 10]);
            f.set_pixel(x, 351, [10, 10, 10]);
        }
        lcg_noise(&mut f, 8, 7);
        let found = find_plates(&f);
        assert_eq!(found.len(), 1, "{:?}", found);
        assert!(dist(found[0].center, 150.0, 200.0) <= 2.5, "{:?}", found);
    }

    #[test]
    fn pure_speckle_floor_has_no_candidates_above_min_score() {
        let mut f = blank(300, 400, 120);
        lcg_noise(&mut f, 10, 99);
        let found = find_plates(&f);
        assert!(found.is_empty(), "{:?}", found);
    }

    #[test]
    fn same_scene_at_two_resolutions_scales_radius() {
        for k in [1.0f64, 2.0, 3.0] {
            let (w, h) = ((300.0 * k) as u32, (400.0 * k) as u32);
            let mut f = blank(w, h, 90);
            fill_disc(&mut f, 140.0 * k, 210.0 * k, 50.0 * k, [20, 40, 200]);
            let found = find_plates(&f);
            assert!(!found.is_empty(), "k={k}");
            assert!(
                dist(found[0].center, 140.0 * k, 210.0 * k) <= 1.0 + k,
                "k={k} {:?}",
                found[0]
            );
            assert!(
                (found[0].radius_px - 50.0 * k).abs() <= 2.0 * k + 1.0,
                "k={k} {:?}",
                found[0]
            );
        }
    }

    #[test]
    fn out_of_range_radius_discs_are_not_returned() {
        let mut small = blank(300, 400, 90);
        fill_disc(&mut small, 150.0, 200.0, 18.0, [20, 40, 200]);
        assert!(find_plates(&small).is_empty());
        let mut big = blank(300, 400, 90);
        fill_disc(&mut big, 150.0, 200.0, 140.0, [20, 40, 200]);
        let found = find_plates(&big);
        assert!(
            found.iter().all(|c| c.radius_px <= 0.30 * 300.0 + 3.0),
            "{:?}",
            found
        );
    }

    #[test]
    fn degenerate_frames_do_not_panic() {
        for (w, h) in [
            (1u32, 1u32),
            (3, 3),
            (15, 200),
            (200, 15),
            (2000, 20),
            (20, 2000),
            (16, 16),
        ] {
            let mut f = blank(w, h, 100);
            fill_disc(
                &mut f,
                w as f64 / 2.0,
                h as f64 / 2.0,
                (w.min(h) as f64) / 3.0,
                [250, 10, 10],
            );
            let _ = find_plates(&f);
        }
    }

    #[test]
    fn disc_partly_off_frame_does_not_panic_and_stays_in_range() {
        let mut f = blank(300, 400, 90);
        fill_disc(&mut f, 12.0, 200.0, 60.0, [20, 40, 200]);
        let found = find_plates(&f);
        for c in &found {
            assert!(c.radius_px >= 30.0 && c.radius_px <= 100.0, "{:?}", c);
        }
    }

    #[test]
    fn outer_plate_radius_not_hub_radius() {
        let mut f = blank(300, 400, 90);
        fill_disc(&mut f, 150.0, 200.0, 70.0, [20, 40, 200]);
        fill_disc(&mut f, 152.0, 201.0, 30.0, [225, 215, 180]);
        let found = find_plates(&f);
        assert!(!found.is_empty());
        let best = &found[0];
        assert!((best.radius_px - 70.0).abs() <= 4.0, "{:?}", best);
        assert!(dist(best.center, 150.0, 200.0) <= 2.5, "{:?}", best);
        let sleeve = best.sleeve_end.expect("hub should give a sleeve_end");
        assert!(dist(sleeve, 152.0, 201.0) <= 3.0, "{:?}", sleeve);
    }

    #[test]
    fn candidates_below_min_score_are_dropped() {
        let mut f = blank(300, 400, 90);
        fill_disc(&mut f, 150.0, 200.0, 60.0, [20, 40, 200]);
        let all = plates_scoring(&f, 0.0);
        assert!(!all.is_empty());
        let none = plates_scoring(&f, 100.0);
        assert!(none.is_empty(), "{:?}", none);
        const { assert!(MIN_SCORE > 0.0) };
    }

    #[test]
    fn a_plate_of_which_a_third_is_seen_is_too_little_to_go_by() {
        // The same plate with its lower half and with all but a third hidden.
        for (hidden_from, plates) in [(200, 1), (175, 0)] {
            let mut f = blank(300, 400, 90);
            fill_disc(&mut f, 150.0, 200.0, 60.0, [20, 40, 200]);
            for y in hidden_from..400 {
                for x in 0..300 {
                    f.set_pixel(x, y, [90, 90, 90]);
                }
            }
            assert_eq!(find_plates(&f).len(), plates, "from {hidden_from}");
        }
    }

    #[test]
    fn scores_are_not_saturated_at_one() {
        // A clean full disc and a half-occluded one must score differently.
        let mut f = blank(300, 400, 90);
        fill_disc(&mut f, 90.0, 100.0, 45.0, [20, 40, 200]);
        fill_disc(&mut f, 200.0, 290.0, 45.0, [250, 220, 20]);
        for y in 290..340 {
            for x in 150..250 {
                f.set_pixel(x, y, [90, 90, 90]);
            }
        }
        let found = plates_scoring(&f, 0.0);
        assert!(found.len() >= 2);
        assert!(found[0].score != found[1].score);
    }

    #[test]
    fn timing_on_1080x1920() {
        let mut f = blank(1080, 1920, 90);
        fill_disc(&mut f, 540.0, 900.0, 190.0, [20, 40, 200]);
        fill_disc(&mut f, 540.0, 900.0, 80.0, [225, 215, 180]);
        for y in 0..1920 {
            for x in 80..130 {
                f.set_pixel(x, y, [200, 200, 200]);
            }
        }
        // The fastest of a few runs: other programs can only make a run slower,
        // so slow code fails every run, and a busy computer fails some.
        let mut found = Vec::new();
        let el = (0..5)
            .map(|_| {
                let t = std::time::Instant::now();
                found = find_plates(&f);
                t.elapsed()
            })
            .min()
            .expect("five runs");
        let bound = if cfg!(debug_assertions) { 1500 } else { 50 };
        eprintln!("1080x1920: {el:?}");
        assert!(el.as_millis() < bound, "{el:?}");
        assert!(!found.is_empty());
        assert!((found[0].radius_px - 190.0).abs() <= 8.0, "{:?}", found[0]);
        let sl = found[0].sleeve_end.expect("hub");
        assert!(dist(sl, 540.0, 900.0) <= 8.0, "{:?}", sl);
    }

    #[test]
    fn a_picture_of_a_few_pixels_has_no_plates() {
        // A file can have any size. A spot of three pixels is round too.
        for (w, h, r) in [(15, 200, 4.0), (200, 15, 4.0), (18, 40, 1.5)] {
            let mut f = blank(w, h, 100);
            fill_disc(&mut f, w as f64 / 2.0, h as f64 / 2.0, r, [250, 10, 10]);
            assert_eq!(find_plates(&f), vec![], "{w} x {h}");
        }
    }

    /// Edge pixels on the circle around (50, 50), at `n` places of `of`.
    fn rim(r: f64, n: usize, of: usize) -> Vec<EdgePt> {
        (0..n)
            .map(|k| (k as f64 / of as f64 * 2.0 * PI).sin_cos())
            .map(|(uy, ux)| EdgePt {
                x: (50.0 + r * ux) as f32,
                y: (50.0 + r * uy) as f32,
                ux: ux as f32,
                uy: uy as f32,
            })
            .collect()
    }

    #[test]
    fn too_few_edges_or_a_straight_line_give_no_circle() {
        let (x, y, r) = refine_circle(&rim(20.0, 12, 12), 51.0, 49.0, 20.0, 3.0).unwrap();
        assert!((x - 50.0).hypot(y - 50.0) + (r - 20.0).abs() < 1e-3);
        assert_eq!(
            refine_circle(&rim(20.0, 11, 12), 51.0, 49.0, 20.0, 3.0),
            None
        );
        let line: Vec<EdgePt> = (0..30)
            .map(|k| EdgePt {
                x: 70.0,
                y: 35.0 + k as f32,
                ux: 1.0,
                uy: 0.0,
            })
            .collect();
        assert_eq!(refine_circle(&line, 50.0, 50.0, 20.0, 8.0), None);
    }

    #[test]
    fn a_fit_far_from_the_rough_circle_is_refused() {
        let mut f = blank(200, 200, 90);
        fill_disc(&mut f, 100.0, 100.0, 50.0, [20, 40, 200]);
        let fit = |rough| refine_in_crop(&f, rough, 12.0, 6.0).0;
        let (x, y, r) = fit((103.0, 98.0, 47.0));
        assert!((x - 100.0).hypot(y - 100.0) + (r - 50.0).abs() < 0.5);
        // Another place, another size.
        for rough in [
            (108.0, 100.0, 50.0),
            (100.0, 92.0, 50.0),
            (100.0, 100.0, 41.0),
        ] {
            assert_eq!(fit(rough), rough);
        }
    }

    #[test]
    fn a_dot_on_a_large_plate_is_no_hub() {
        let mut f = blank(288, 512, 115);
        fill_disc(&mut f, 130.0, 260.0, 82.0, [20, 40, 200]);
        fill_disc(&mut f, 144.0, 260.0, 4.0, [225, 225, 225]);
        assert_eq!(find_plates(&f)[0].sleeve_end, None);
    }

    #[test]
    fn a_hub_of_a_pixel_or_two_is_found_in_its_place_or_not_at_all() {
        let mut f = blank(96, 192, 100);
        fill_disc(&mut f, 48.0, 96.0, 12.0, [20, 40, 200]);
        fill_disc(&mut f, 50.0, 96.0, 1.0, [240, 240, 240]);
        let hub = find_plates(&f)[0].sleeve_end.expect("a hub");
        assert!(dist(hub, 50.0, 96.0) < 0.5, "{hub:?}");
        // Here the plate itself has a radius of 3.5 pixels.
        let mut f = blank(24, 48, 100);
        fill_disc(&mut f, 12.0, 24.0, 3.5, [20, 40, 200]);
        fill_disc(&mut f, 12.0, 24.0, 2.0, [240, 240, 240]);
        let found = find_plates(&f);
        assert!(!found.is_empty());
        assert!(found.iter().all(|p| p.sleeve_end.is_none()), "{found:?}");
    }
}
