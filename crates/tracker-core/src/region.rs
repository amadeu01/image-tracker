//! Where a patch is looked for in a picture (`Area`) and the brightness of that
//! part of the picture (`Region`), which templates and candidates are cut from.

use crate::geometry::{Frame, Point};
use crate::metric::PreparedZncc;
use crate::patch::extract_luma_roi;
use crate::preprocessor::PreprocessorChain;

/// A rectangle of whole pixels, its edges included, to look for a patch in:
/// each pixel stands for the patch centred on it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Area {
    pub(crate) min_x: i64,
    pub(crate) max_x: i64,
    pub(crate) min_y: i64,
    pub(crate) max_y: i64,
}

impl Area {
    /// Every pixel of `frame` around which a patch fits into it.
    pub(crate) fn of(frame: &Frame, patch_radius: u32) -> Self {
        let edge = i64::from(patch_radius);
        Self {
            min_x: edge,
            max_x: i64::from(frame.width()) - 1 - edge,
            min_y: edge,
            max_y: i64::from(frame.height()) - 1 - edge,
        }
    }

    /// The part of this area between `a` and `b` and up to `reach` around them,
    /// `None` if there is no such part.
    pub(crate) fn around(self, a: Point, b: Point, reach: u32) -> Option<Self> {
        let reach = i64::from(reach);
        let ((ax, ay), (bx, by)) = (pixel(a), pixel(b));
        let part = Self {
            min_x: ax.min(bx).saturating_sub(reach).max(self.min_x),
            max_x: ax.max(bx).saturating_add(reach).min(self.max_x),
            min_y: ay.min(by).saturating_sub(reach).max(self.min_y),
            max_y: ay.max(by).saturating_add(reach).min(self.max_y),
        };
        (part.min_x <= part.max_x && part.min_y <= part.max_y).then_some(part)
    }

    /// The pixel with the highest `score`, the first one if there are several.
    pub(crate) fn best(self, score: impl Fn(i64, i64) -> f64) -> (Point, f64) {
        let mut best = (self.min_x, self.min_y, f64::NEG_INFINITY);
        for y in self.min_y..=self.max_y {
            for x in self.min_x..=self.max_x {
                let score = score(x, y);
                if score > best.2 {
                    best = (x, y, score);
                }
            }
        }
        (Point::new(best.0 as f64, best.1 as f64), best.2)
    }
}

/// The pixel `p` lies in.
pub(crate) fn pixel(p: Point) -> (i64, i64) {
    (p.x.round() as i64, p.y.round() as i64)
}

/// The brightness of a part of a frame, filtered: all that the patches of an
/// `Area` cover. Templates and candidates are both cut from one, so they are
/// always filtered alike (CONTEXT.md, "Preprocessor").
pub(crate) struct Region {
    pub(crate) plane: Vec<f32>,
    pub(crate) width: usize,
    /// The pixel whose patch starts at the first value of `plane`.
    origin: (i64, i64),
    patch_side: usize,
}

impl Region {
    pub(crate) fn cut(
        frame: &Frame,
        area: Area,
        patch_radius: u32,
        filter: &PreprocessorChain,
    ) -> Self {
        // What the filter reads beyond the patches, so that it runs once over
        // the region instead of once per patch.
        let halo = filter.kernel_radius() as i64;
        let margin = i64::from(patch_radius) + halo;
        let width = (area.max_x - area.min_x + 2 * margin + 1) as usize;
        let height = (area.max_y - area.min_y + 2 * margin + 1) as usize;
        let mut plane = Vec::new();
        extract_luma_roi(
            frame,
            area.min_x - margin,
            area.min_y - margin,
            width,
            height,
            &mut plane,
        );
        if !filter.is_identity() {
            plane = filter.apply_plane(&plane, width, height);
        }
        Self {
            plane,
            width,
            origin: (area.min_x - halo, area.min_y - halo),
            patch_side: 2 * patch_radius as usize + 1,
        }
    }

    /// Column and row in `plane` where the patch centred on (`x`, `y`) starts.
    pub(crate) fn corner(&self, x: i64, y: i64) -> (usize, usize) {
        ((x - self.origin.0) as usize, (y - self.origin.1) as usize)
    }

    pub(crate) fn template_at(&self, position: Point) -> PreparedZncc {
        let (x, y) = pixel(position);
        let (left, top) = self.corner(x, y);
        let rows = self.plane.chunks_exact(self.width).skip(top);
        let patch: Vec<f32> = rows
            .take(self.patch_side)
            .flat_map(|row| &row[left..left + self.patch_side])
            .copied()
            .collect();
        PreparedZncc::from_values(self.patch_side, &patch)
    }

    /// How much the patch centred on (`x`, `y`) looks like `template`.
    pub(crate) fn score(&self, template: &PreparedZncc, x: i64, y: i64) -> f64 {
        let (left, top) = self.corner(x, y);
        let (score, ..) = template.score_window_with_stats(&self.plane, self.width, left, top);
        score
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area((min_x, max_x): (i64, i64), (min_y, max_y): (i64, i64)) -> Area {
        Area {
            min_x,
            max_x,
            min_y,
            max_y,
        }
    }

    #[test]
    fn a_patch_fits_around_every_pixel_of_the_area_of_a_frame() {
        let frame = Frame::new(30, 20, vec![90; 30 * 20 * 3]).unwrap();
        assert_eq!(Area::of(&frame, 3), area((3, 26), (3, 16)));
    }

    #[test]
    fn the_searched_area_spans_both_places_and_ends_at_the_frame() {
        let whole = area((3, 26), (3, 16));
        let around = |a, b| whole.around(a, b, 4);
        let (here, there) = (Point::new(10.4, 9.0), Point::new(17.6, 12.0));
        let both = Some(area((6, 22), (5, 16)));
        assert_eq!(around(here, there), both);
        assert_eq!(around(there, here), both);
    }

    #[test]
    fn nothing_is_searched_beside_or_below_the_frame() {
        let whole = area((3, 26), (3, 16));
        for outside in [Point::new(60.0, 9.0), Point::new(10.0, -60.0)] {
            assert_eq!(whole.around(outside, outside, 4), None, "{outside:?}");
        }
    }

    #[test]
    fn the_first_of_equally_good_places_is_the_best() {
        let (place, score) = area((3, 9), (4, 8)).best(|x, _| if x < 5 { 0.2 } else { 0.7 });
        assert_eq!((place, score), (Point::new(5.0, 4.0), 0.7));
    }

    /// The filter runs over the whole region, so every pixel too many costs time
    /// in every frame.
    #[test]
    fn a_region_holds_what_its_patches_cover_and_no_more() {
        let frame = Frame::new(30, 20, vec![90; 30 * 20 * 3]).unwrap();
        let region = Region::cut(&frame, area((10, 14), (8, 9)), 3, &PreprocessorChain::new());
        assert_eq!(region.width, 5 + 2 * 3);
        assert_eq!(region.plane.len(), region.width * (2 + 2 * 3));
    }
}
