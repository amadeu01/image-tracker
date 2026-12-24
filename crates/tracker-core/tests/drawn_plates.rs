//! The plate finder on drawn pictures, where the right answer is known.

use tracker_core::{find_plates, Frame, PlateCandidate, PlateFinderConfig, Point};

type Color = [f64; 3];
/// Centre and radius.
type Circle = (f64, f64, f64);

const WALL: Color = [120.0, 115.0, 105.0];
const BLUE: Color = [25.0, 45.0, 170.0];
const YELLOW: Color = [235.0, 205.0, 40.0];
const STEEL: Color = [205.0, 205.0, 210.0];
const TROUSERS: Color = [40.0, 40.0, 40.0];

/// Pictures as wide as the finder's coarse image and three times as wide.
const WIDTHS: [f64; 2] = [96.0, 288.0];

/// A picture being drawn, with edges as soft as those of a video.
#[derive(Clone)]
struct Picture {
    w: usize,
    h: usize,
    px: Vec<Color>,
}

#[cfg(test)]
impl Picture {
    fn new(w: f64) -> Self {
        let (w, h) = (w as usize, (w * 16.0 / 9.0) as usize);
        let px = vec![WALL; w * h];
        Self { w, h, px }
    }

    /// Paints `color` over the pixels whose way to the edge, `inside`, is
    /// positive.
    fn paint(mut self, color: Color, inside: impl Fn(f64, f64) -> f64) -> Self {
        for (i, p) in self.px.iter_mut().enumerate() {
            let (x, y) = ((i % self.w) as f64, (i / self.w) as f64);
            let part = (inside(x, y) / 1.5 + 0.5).clamp(0.0, 1.0);
            for (old, new) in p.iter_mut().zip(color) {
                *old += part * (new - *old);
            }
        }
        self
    }

    fn disc(self, (cx, cy, r): Circle, color: Color) -> Self {
        self.paint(color, |x, y| r - (x - cx).hypot(y - cy))
    }

    /// Everything from `x0` to `x1` and from `y0` to `y1`.
    fn cover(self, (x0, x1): (f64, f64), (y0, y1): (f64, f64), color: Color) -> Self {
        self.paint(color, |x, y| (x - x0).min(x1 - x).min(y - y0).min(y1 - y))
    }

    /// Hides what is farther than `past` from (`x`, `y`) towards `degrees`,
    /// counted from the right, clockwise.
    fn lean(self, (x, y): (f64, f64), degrees: f64, past: f64) -> Self {
        let (dy, dx) = degrees.to_radians().sin_cos();
        self.paint(TROUSERS, |px, py| (px - x) * dx + (py - y) * dy - past)
    }

    fn plates(&self) -> Vec<PlateCandidate> {
        let rgb = self.px.iter().flatten().map(|v| v.round() as u8).collect();
        let frame = Frame::new(self.w as u32, self.h as u32, rgb).unwrap();
        find_plates(&frame, &PlateFinderConfig::default_config())
    }

    /// The only plate in the picture.
    fn plate(&self) -> PlateCandidate {
        let found = self.plates();
        assert_eq!(found.len(), 1, "{found:?}");
        found[0].clone()
    }
}

fn off(p: Point, x: f64, y: f64) -> f64 {
    (p.x - x).hypot(p.y - y)
}

#[track_caller]
fn assert_is(found: &PlateCandidate, (x, y, r): Circle, tolerance: f64) {
    let far = off(found.center, x, y).max((found.radius_px - r).abs());
    assert!(
        far <= tolerance,
        "{far:.3} px off ({x}, {y}, {r}): {found:?}"
    );
}

/// `circle` in widths of the picture.
fn scaled((x, y, r): Circle, w: f64) -> Circle {
    (x * w, y * w, r * w)
}

/// What the score of a rim is when all of it is seen.
const WHOLE_RIM: f64 = 1.09;

#[test]
fn a_whole_plate_is_measured_to_a_tenth_of_a_pixel() {
    for w in [96.0, 288.0, 576.0] {
        for circle in [
            (0.42, 0.945, 0.213),
            (0.52, 0.63, 0.13),
            (0.47, 0.83, 0.291),
        ] {
            for color in [BLUE, YELLOW] {
                let circle = scaled(circle, w);
                let found = Picture::new(w).disc(circle, color).plate();
                assert_is(&found, circle, 0.1);
                assert!((found.score - WHOLE_RIM).abs() < 0.03, "{found:?}");
                assert_eq!(found.sleeve_end, None);
            }
        }
    }
}

#[test]
fn a_plate_behind_a_leg_is_measured_as_well_and_scored_by_what_is_seen() {
    for w in WIDTHS {
        let (x, y, r) = scaled((0.45, 0.9, 0.22), w);
        let all = (-w, 3.0 * w);
        for (what, across, down, seen, tolerance) in [
            ("left half", (-w, x), all, 0.5, 0.4),
            ("right half", (x, w * 2.0), all, 0.5, 0.4),
            ("upper half", all, (-w, y), 0.5, 0.4),
            ("lower half", all, (y, w * 3.0), 0.5, 0.4),
            ("a quarter", (-w, x), (-w, y), 0.75, 0.2),
            ("another quarter", (x, w * 2.0), (-w, y), 0.75, 0.2),
            (
                "a leg before it",
                (x - 0.3 * r, x + 0.5 * r),
                all,
                0.736,
                0.2,
            ),
        ] {
            let found = Picture::new(w)
                .disc((x, y, r), BLUE)
                .cover(across, down, TROUSERS)
                .plate();
            assert_is(&found, (x, y, r), tolerance);
            assert!(
                (found.score / seen - WHOLE_RIM).abs() < 0.08,
                "{what}: {found:?}"
            );
        }
    }
}

#[test]
fn a_plate_cut_off_by_the_edge_of_the_picture_is_measured_as_well() {
    for w in WIDTHS {
        let h = (w * 16.0 / 9.0).floor();
        let r = 0.22 * w;
        for (x, y) in [
            (0.6 * r, 0.8 * w),
            (w - 0.6 * r, 0.8 * w),
            (0.5 * w, 0.6 * r),
            (0.5 * w, h - 0.6 * r),
        ] {
            let found = Picture::new(w).disc((x, y, r), BLUE).plate();
            assert_is(&found, (x, y, r), 0.3);
            // The edge hides 106 of 360 degrees.
            assert!((found.score / 0.705 - WHOLE_RIM).abs() < 0.08, "{found:?}");
        }
    }
}

#[test]
fn a_pale_plate_is_found_and_marks_on_the_wall_are_not() {
    let paler = |by: f64| WALL.map(|v| v + by);
    for w in WIDTHS {
        let circle = scaled((0.45, 0.9, 0.22), w);
        assert_is(
            &Picture::new(w).disc(circle, paler(12.0)).plate(),
            circle,
            0.3,
        );
        // Round marks do not crowd out a plate of which half is seen.
        let mut wall = Picture::new(w);
        for (x, y) in [
            (0.2, 0.2),
            (0.8, 0.2),
            (0.5, 0.35),
            (0.2, 1.5),
            (0.8, 1.5),
            (0.5, 1.4),
        ] {
            wall = wall.disc(scaled((x, y, 0.14), w), paler(6.5));
        }
        assert_eq!(wall.plates(), vec![]);
        let half = wall
            .disc(circle, BLUE)
            .cover((-w, circle.0), (0.55 * w, 1.25 * w), TROUSERS);
        assert_is(&half.plate(), circle, 0.4);
    }
}

#[test]
fn two_plates_are_two_wherever_they_are() {
    for w in WIDTHS {
        let first = scaled((0.3, 0.6, 0.2), w);
        for second in [
            (0.75, 0.6, 0.2),
            (0.3, 1.2, 0.2),
            (0.47, 0.6, 0.2),
            (0.3, 0.77, 0.2),
            (0.42, 0.72, 0.2),
            (0.7, 1.2, 0.14),
        ] {
            let second = scaled(second, w);
            let found = Picture::new(w)
                .disc(first, BLUE)
                .disc(second, YELLOW)
                .plates();
            assert_eq!(found.len(), 2, "{found:?}");
            for circle in [first, second] {
                let nearest = found.iter().min_by(|a, b| {
                    off(a.center, circle.0, circle.1).total_cmp(&off(b.center, circle.0, circle.1))
                });
                assert_is(nearest.unwrap(), circle, 0.5);
            }
        }
    }
}

#[test]
fn the_sleeve_is_the_middle_of_the_hub_and_not_of_the_plate_or_the_axle() {
    for w in WIDTHS {
        let (x, y, r) = scaled((0.45, 0.9, 0.24), w);
        for (dx, dy) in [
            (0.0, 0.0),
            (0.2, 0.0),
            (-0.2, 0.0),
            (0.0, 0.2),
            (0.0, -0.2),
            (0.12, -0.12),
        ] {
            for hub in [0.2, 0.35, 0.45] {
                let (hx, hy) = (x + dx * r, y + dy * r);
                let found = Picture::new(w)
                    .disc((x, y, r), BLUE)
                    .disc((hx, hy, hub * r), STEEL)
                    .disc((hx + 0.03 * r, hy, 0.1 * r), TROUSERS)
                    .plate();
                let sleeve = found.sleeve_end.expect("a hub");
                assert_is(&found, (x, y, r), 0.2);
                assert!(
                    off(sleeve, hx, hy) <= 0.3,
                    "hub {hub} at ({hx}, {hy}): {sleeve:?}"
                );
            }
        }
    }
}

#[test]
fn other_things_are_no_plates() {
    for w in WIDTHS {
        let (x, y, r) = scaled((0.45, 0.9, 0.22), w);
        let plain = Picture::new(w);
        let all = (-w, 3.0 * w);
        let crate_ = plain.clone().cover((x - r, x + r), (y - r, y + r), BLUE);
        let from_the_side = plain.clone().paint(BLUE, |px, py| {
            (1.0 - ((px - x) / (0.55 * r)).hypot((py - y) / r)) * 0.55 * r
        });
        let ball = plain.clone().disc((x, y, 0.08 * w), YELLOW);
        let arch = plain
            .clone()
            .disc((x, y, r), BLUE)
            .cover(all, (y - 0.6 * r, 3.0 * w), WALL);
        // Bright and dark spokes across the missing part of the rim.
        let spokes = arch.clone().paint(TROUSERS, |px, py| {
            let (dx, dy) = (px - x, py - y);
            let across = (dy.atan2(dx) * 20.0).sin() * r / 20.0;
            across
                .min(0.3 * r - (dx.hypot(dy) - r).abs())
                .min(dy + 0.55 * r)
        });
        for (what, picture) in [
            ("a box", crate_),
            ("a plate seen from the side", from_the_side),
            ("a ball", ball),
            ("an arch", arch),
            ("an arch and spokes", spokes),
        ] {
            assert_eq!(picture.plates(), vec![], "{what}, {w} wide");
        }
    }
}

#[test]
fn a_plate_behind_someone_leaning_before_it_is_measured_as_well() {
    for w in WIDTHS {
        let (x, y, r) = scaled((0.45, 0.9, 0.22), w);
        for degrees in [30.0, 60.0, 120.0, 150.0, 210.0, 240.0, 300.0, 330.0] {
            // Of its rim 47 % is seen, and then 40 %.
            for (past, tolerance) in [(0.1, 0.5), (0.3, 0.8)] {
                let found = Picture::new(w)
                    .disc((x, y, r), BLUE)
                    .lean((x, y), degrees, -past * r)
                    .plate();
                assert_is(&found, (x, y, r), tolerance);
            }
        }
    }
}

#[test]
fn a_plate_without_a_hub_has_none() {
    for w in WIDTHS {
        for size in [0.126, 0.145, 0.18, 0.25] {
            for step in 0..16 {
                let shift = |k: i32| 0.77 * f64::from(k);
                let (x, y, r) = scaled((0.45, 0.9, size), w);
                let circle = (x + shift(step % 4), y + shift(step / 4), r);
                let found = Picture::new(w).disc(circle, BLUE).plate();
                assert_eq!(found.sleeve_end, None, "{circle:?}, {w} wide");
            }
        }
    }
}

#[test]
fn a_hole_to_grip_the_plate_by_is_no_hub() {
    for w in WIDTHS {
        let (x, y, r) = scaled((0.45, 0.9, 0.25), w);
        for (dx, dy) in [(0.55, 0.0), (-0.55, 0.0), (0.0, 0.55), (0.0, -0.55)] {
            let found = Picture::new(w)
                .disc((x, y, r), BLUE)
                .disc((x + dx * r, y + dy * r, 0.17 * r), WALL)
                .plate();
            assert_eq!(found.sleeve_end, None, "hole at ({dx}, {dy}), {w} wide");
        }
    }
}

#[test]
fn the_sleeve_stays_on_a_hub_that_a_strap_nearly_hides() {
    let w = 288.0;
    let (x, y, r) = scaled((0.45, 0.9, 0.25), w);
    let hub = 0.3 * r;
    for (hx, above, below) in [(x, 0.28, 0.3), (x, 0.3, 0.28), (x + 0.1 * r, 0.28, 0.3)] {
        let strap = (y - above * r, y + below * r);
        let found = Picture::new(w)
            .disc((x, y, r), BLUE)
            .disc((hx, y, hub), STEEL)
            .cover((-w, 3.0 * w), strap, STEEL)
            .plate();
        let sleeve = found.sleeve_end.expect("a hub");
        assert!(off(sleeve, hx, y) <= hub, "{hub} px large: {sleeve:?}");
    }
}

#[test]
fn a_plate_turned_a_little_away_and_half_hidden_is_found() {
    for w in WIDTHS {
        let (x, y, r) = scaled((0.45, 0.9, 0.22), w);
        for degrees in [0.0, 90.0, 180.0, 270.0] {
            let found = Picture::new(w)
                .paint(BLUE, |px, py| {
                    r * (1.0 - ((px - x) / (0.92 * r)).hypot((py - y) / r))
                })
                .lean((x, y), degrees, 0.0)
                .plate();
            assert_is(&found, (x, y, r), 0.15 * r);
        }
    }
}
