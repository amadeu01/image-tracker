//! Template Tracker: locates a seeded patch in successive frames by
//! searching a window centered on the last known position and picking the
//! best ZNCC match.

use crate::geometry::{Frame, Point};
use crate::metric::PreparedZncc;
use crate::motion::{distance, gate_radius, Track};
use crate::patch::extract_luma_roi;
use crate::preprocessor::PreprocessorChain;

/// Configuration for a `TemplateTracker`, built via `TemplateTrackerConfig::builder()`.
#[derive(Debug, Clone, PartialEq)]
pub struct TemplateTrackerConfig {
    patch_radius: u32,
    search_radius: u32,
    min_score: f64,
    update_threshold: f64,
    anchor_floor: f64,
    max_velocity: f64,
    preprocessor: PreprocessorChain,
}

impl TemplateTrackerConfig {
    /// Starts a builder with sensible defaults (patch radius 5, search
    /// radius 15, min score 0.5, update threshold 0.7).
    pub fn builder() -> TemplateTrackerConfigBuilder {
        TemplateTrackerConfigBuilder::default()
    }

    pub fn patch_radius(&self) -> u32 {
        self.patch_radius
    }

    pub fn search_radius(&self) -> u32 {
        self.search_radius
    }

    pub fn min_score(&self) -> f64 {
        self.min_score
    }

    /// Minimum effective (winning) score required to refresh the adaptive
    /// template with the newly matched patch. Marginal matches (below this
    /// but still above `min_score`) are accepted as `Found` without letting
    /// the adaptive template drift toward them.
    pub fn update_threshold(&self) -> f64 {
        self.update_threshold
    }

    /// Minimum score against the *anchor* template (captured once at the
    /// seed, never changed) for a candidate to be eligible at all: the
    /// anchor's veto (17.3). Off by default (-1, the lowest score there is).
    /// It was made against drift (audit F3), but a bar that turns in the hands
    /// falls below any useful floor while it is in plain sight, and then the
    /// next best place in the picture won. See `TemplateTracker` for what keeps
    /// drift away now.
    pub fn anchor_floor(&self) -> f64 {
        self.anchor_floor
    }

    /// The physically-plausible velocity bound (px/s, 17.2) used by
    /// `motion::gate_radius`: how far the object could travel in one frame
    /// (`max_velocity * dt`). An observation farther than that from the last
    /// position is rejected as the same object. Applies on *every* step, gap
    /// open or not (audit F2): the mid-gap-only
    /// `max_reacquire_distance`/`reacquire_min_score` guards in `session.rs`
    /// never see silent, gap-free drift, because a drifting tracker never
    /// misses. This gate is evaluated inside `step` itself.
    ///
    /// It is a *velocity* bound, not acceleration-from-rest: a fresh
    /// seed/reseed has zero estimated velocity, and velocity is only learned
    /// *after* an observation is accepted, so an accel-only gate off a
    /// stationary prediction rejects the object's first real motion forever
    /// (the frame-25 false-loss this replaces). Deliberately generous — it
    /// rejects gross teleports onto clutter, not slow drift (that's the
    /// anchor's job). Not a Kalman filter (PLAN.md 17.2).
    pub fn max_velocity(&self) -> f64 {
        self.max_velocity
    }

    /// The `Preprocessor` chain applied to the reference patch (at
    /// construction) and to every candidate patch (per step). Empty
    /// (identity/no-op) by default.
    pub fn preprocessor(&self) -> &PreprocessorChain {
        &self.preprocessor
    }
}

/// Builder for `TemplateTrackerConfig`.
#[derive(Debug, Clone, PartialEq)]
pub struct TemplateTrackerConfigBuilder {
    patch_radius: u32,
    search_radius: u32,
    min_score: f64,
    update_threshold: f64,
    anchor_floor: f64,
    max_velocity: f64,
    preprocessor: PreprocessorChain,
}

impl Default for TemplateTrackerConfigBuilder {
    fn default() -> Self {
        Self {
            patch_radius: 5,
            search_radius: 15,
            min_score: 0.5,
            update_threshold: 0.7,
            anchor_floor: -1.0,
            // Velocity reachability bound (px/s, 17.2): 3000 px/s admits
            // ~50px of motion per frame at 60fps and ~100px at 30fps — well
            // above real barbell motion (a fast descent is ~10-15px/frame at
            // 60fps in this footage), so it never rejects genuine motion,
            // only gross teleports onto adjacent clutter. Slow drift is the
            // anchor's job, not this gate's.
            max_velocity: 3000.0,
            preprocessor: PreprocessorChain::new(),
        }
    }
}

impl TemplateTrackerConfigBuilder {
    /// Half-width of the square template patch extracted around the seed.
    pub fn patch_radius(mut self, radius: u32) -> Self {
        self.patch_radius = radius;
        self
    }

    /// Half-width of the square search window around the last known position.
    pub fn search_radius(mut self, radius: u32) -> Self {
        self.search_radius = radius;
        self
    }

    /// Minimum ZNCC score for a candidate to count as found rather than a miss.
    pub fn min_score(mut self, score: f64) -> Self {
        self.min_score = score;
        self
    }

    /// Minimum winning score required to refresh the adaptive template.
    pub fn update_threshold(mut self, threshold: f64) -> Self {
        self.update_threshold = threshold;
        self
    }

    /// Minimum anchor score for a candidate to be eligible (17.3 veto).
    pub fn anchor_floor(mut self, floor: f64) -> Self {
        self.anchor_floor = floor;
        self
    }

    /// Sets the velocity bound (px/s, 17.2) the gating radius is derived
    /// from — see `TemplateTrackerConfig::max_velocity`.
    pub fn max_velocity(mut self, max_velocity: f64) -> Self {
        self.max_velocity = max_velocity;
        self
    }

    /// Sets the `Preprocessor` chain applied to the reference patch and
    /// every candidate patch (see CONTEXT.md, "Preprocessor").
    pub fn preprocessor(mut self, chain: PreprocessorChain) -> Self {
        self.preprocessor = chain;
        self
    }

    pub fn build(self) -> TemplateTrackerConfig {
        TemplateTrackerConfig {
            patch_radius: self.patch_radius,
            search_radius: self.search_radius,
            min_score: self.min_score,
            update_threshold: self.update_threshold,
            anchor_floor: self.anchor_floor,
            max_velocity: self.max_velocity,
            preprocessor: self.preprocessor,
        }
    }
}

/// Errors constructing a `TemplateTracker`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemplateTrackerError {
    /// The seed patch (seed position ± patch_radius) falls outside the
    /// reference frame's bounds.
    SeedPatchOutOfBounds,
}

/// Result of a single tracking `step`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StepOutcome {
    /// The template was located above the configured `min_score` threshold.
    ///
    /// `score` is the *effective* winning score used for accept/reacquire
    /// gating. `identity_confidence` (17.4) is the honest "is this still the
    /// seeded object?" signal: for `TemplateTracker` it is the score against
    /// the never-changing **anchor**, not the effective `max(anchor,
    /// adaptive)` — the adaptive self-matches at ~1.0 once it locks onto
    /// anything, so the effective score is useless as a confidence measure
    /// (audit F5, measured: a background false lock reports effective 1.000
    /// while its anchor score sits at ~0.45). For `ColorTracker` the two are
    /// the same (its fill-fraction is already an honest confidence).
    Found {
        position: Point,
        score: f64,
        identity_confidence: f64,
    },
    /// No candidate in the search window scored above the threshold (or no
    /// candidate patch was available, e.g. window fully off-frame). Feeds
    /// the Gap logic (1.6): a miss signal.
    Miss,
}

/// Anything that, given a frame and the current motion `Track`, produces a
/// `StepOutcome` for the current frame (see CONTEXT.md, "Tracker"). Lets
/// `TrackingSession`'s gap/coast logic (1.6) drive either a `TemplateTracker`
/// or a `ColorTracker` (4.2) interchangeably.
///
/// `track` carries position, velocity and uncertainty (17.2, audit F1); `dt`
/// is the time in seconds since the last step. Implementations search around
/// `track.predicted(dt)` rather than only the raw last
/// position, and reject candidates too far from that prediction to be
/// physically plausible — see `motion::gate_radius`. This applies on every
/// step, not just while a gap is open (audit F2): it is the tracker's own
/// job to refuse an implausible jump, not something bolted on afterward by
/// the session.
pub trait Tracker {
    fn step(&mut self, frame: &Frame, track: &Track, dt: f64) -> StepOutcome;

    /// Whether `frame` is the very picture the object was last found in. A video
    /// whose frame rate varies is brought to an even one by repeating pictures,
    /// and a repeated picture does not say that the object stood still.
    fn has_seen(&self, _frame: &Frame) -> bool {
        false
    }
}

impl Tracker for TemplateTracker {
    fn step(&mut self, frame: &Frame, track: &Track, dt: f64) -> StepOutcome {
        TemplateTracker::step(self, frame, track, dt)
    }

    fn has_seen(&self, frame: &Frame) -> bool {
        self.last_sight.frame == *frame
    }
}

/// How far from where the bar was the origin of a match may be, in patch radii.
/// On real clips the bar itself is hardly ever off by more than a quarter, and
/// a piece of background hardly ever by less than one.
const ORIGIN_TOLERANCE: f64 = 0.5;

/// The anchor moves a match by up to the patch radius divided by this: more than
/// a match can slip in one step, and less than the way to the next thing that
/// looks a little like the seed.
const ANCHOR_PULL: u32 = 4;

/// Tracks a template patch (captured from a seed point on a reference
/// frame) across successive frames by searching around the last known and the
/// predicted position and returning the best ZNCC match.
///
/// Two templates (3.6): the *anchor* is captured once at the seed and never
/// changes. The *adaptive* starts out identical to it but is refreshed with the
/// freshly matched patch whenever a match is strong (`update_threshold`), so it
/// follows a bar that turns or comes into another light. A place is as good as
/// the better of its two scores.
///
/// Each refresh can be off by a pixel, and nothing but the anchor remembers
/// where on the bar the seed was. So the anchor pulls every match back to the
/// spot next to it that it knows best, as long as it knows one at all. It has
/// no say in *which* match is taken: a bar that turned away from its first look
/// is still the bar, and the second best place in the picture never is.
///
/// What says that a match is the bar is where it comes from: looked for in the
/// picture the bar was last seen in, the matched patch has to be found where
/// the bar was. A piece of background was not there, it was beside the bar.
#[derive(Debug, Clone)]
pub struct TemplateTracker {
    config: TemplateTrackerConfig,
    anchor: PreparedZncc,
    adaptive: PreparedZncc,
    /// True until the adaptive template is refreshed away from the anchor,
    /// letting `step` skip the redundant second dot product on untouched runs.
    adaptive_is_anchor: bool,
    last_sight: Sight,
}

impl PartialEq for TemplateTracker {
    fn eq(&self, other: &Self) -> bool {
        self.config == other.config
            && self.anchor == other.anchor
            && self.adaptive == other.adaptive
    }
}

/// The picture the bar was last seen in, and where it was.
#[derive(Debug, Clone)]
struct Sight {
    frame: Frame,
    position: Point,
}

/// The best place of a search.
#[derive(Debug, Clone, Copy)]
struct Match {
    position: Point,
    score: f64,
    anchor_score: f64,
}

/// A rectangle of whole pixels, its edges included, to look for a patch in:
/// each pixel stands for the patch centred on it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Area {
    min_x: i64,
    max_x: i64,
    min_y: i64,
    max_y: i64,
}

impl Area {
    /// Every pixel of `frame` around which a patch fits into it.
    fn of(frame: &Frame, patch_radius: u32) -> Self {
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
    fn around(self, a: Point, b: Point, reach: u32) -> Option<Self> {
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
    fn best(self, score: impl Fn(i64, i64) -> f64) -> (Point, f64) {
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

fn pixel(p: Point) -> (i64, i64) {
    (p.x.round() as i64, p.y.round() as i64)
}

/// The brightness of a part of a frame, filtered: all that the patches of an
/// `Area` cover. Templates and candidates are both cut from one, so they are
/// always filtered alike (CONTEXT.md, "Preprocessor").
struct Region {
    plane: Vec<f32>,
    width: usize,
    /// The pixel whose patch starts at the first value of `plane`.
    origin: (i64, i64),
    patch_side: usize,
}

impl Region {
    fn cut(frame: &Frame, area: Area, config: &TemplateTrackerConfig) -> Self {
        // What the filter reads beyond the patches, so that it runs once over
        // the region instead of once per patch.
        let halo = config.preprocessor.kernel_radius() as i64;
        let margin = i64::from(config.patch_radius) + halo;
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
        if !config.preprocessor.is_identity() {
            plane = config.preprocessor.apply_plane(&plane, width, height);
        }
        Self {
            plane,
            width,
            origin: (area.min_x - halo, area.min_y - halo),
            patch_side: 2 * config.patch_radius as usize + 1,
        }
    }

    /// Column and row in `plane` where the patch centred on (`x`, `y`) starts.
    fn corner(&self, x: i64, y: i64) -> (usize, usize) {
        ((x - self.origin.0) as usize, (y - self.origin.1) as usize)
    }

    fn template_at(&self, position: Point) -> PreparedZncc {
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
    fn score(&self, template: &PreparedZncc, x: i64, y: i64) -> f64 {
        let (left, top) = self.corner(x, y);
        let (score, ..) = template.score_window_with_stats(&self.plane, self.width, left, top);
        score
    }
}

impl TemplateTracker {
    /// Captures the reference patch around `seed` in `frame`. Used as both
    /// the anchor and the initial adaptive template.
    ///
    /// Fails with `SeedPatchOutOfBounds` if the seed patch would extend
    /// past the frame's edges.
    pub fn new(
        frame: &Frame,
        seed: Point,
        config: TemplateTrackerConfig,
    ) -> Result<Self, TemplateTrackerError> {
        let area = Area::of(frame, config.patch_radius)
            .around(seed, seed, 0)
            .ok_or(TemplateTrackerError::SeedPatchOutOfBounds)?;
        let anchor = Region::cut(frame, area, &config).template_at(seed);
        Ok(Self {
            adaptive: anchor.clone(),
            adaptive_is_anchor: true,
            anchor,
            config,
            last_sight: Sight {
                frame: frame.clone(),
                position: seed,
            },
        })
    }

    /// Looks for the bar between where it was last seen and where it should be
    /// by now (`track.predicted(dt)`, 17.2), and `search_radius` around both: a
    /// bar that comes down fast may be farther on, or it may have hit the floor.
    ///
    /// The best match is a `Miss` if it scores below `min_score`, if it is too
    /// far away to be reached in time (`motion::gate_radius`, audit F2), or if
    /// it is something that was already in the last picture beside the bar.
    pub fn step(&mut self, frame: &Frame, track: &Track, dt: f64) -> StepOutcome {
        let Some(area) = Area::of(frame, self.config.patch_radius).around(
            track.last_observed,
            track.predicted(dt),
            self.config.search_radius,
        ) else {
            return StepOutcome::Miss;
        };
        let region = Region::cut(frame, area, &self.config);
        let (position, score) = area.best(|x, y| self.score(&region, x, y));
        let seen_ago = track.unseen_for + dt;
        let reach = gate_radius(track, self.config.max_velocity, seen_ago);
        if score < self.config.min_score
            || distance(position, track.last_observed) > reach
            || !self.comes_from_the_bar(&region, position)
        {
            return StepOutcome::Miss;
        }

        let found = self.pulled_to_the_anchor(&region, area, position, score);
        if found.score >= self.config.update_threshold {
            self.adaptive = region.template_at(found.position);
            self.adaptive_is_anchor = false;
        }
        self.last_sight = Sight {
            frame: frame.clone(),
            position: found.position,
        };
        StepOutcome::Found {
            position: found.position,
            score: found.score,
            // The anchor score is the honest identity confidence (17.4):
            // similarity to the original seed, immune to the adaptive
            // template's self-referential inflation.
            identity_confidence: found.anchor_score,
        }
    }

    /// The better of the two templates' scores for the patch centred on
    /// (`x`, `y`), or negative infinity where the anchor vetoes it
    /// (`TemplateTrackerConfig::anchor_floor`).
    fn score(&self, region: &Region, x: i64, y: i64) -> f64 {
        let (left, top) = region.corner(x, y);
        let (plane, width) = (&region.plane, region.width);
        let (anchor_score, b0, inv_std_b) =
            self.anchor.score_window_with_stats(plane, width, left, top);
        if anchor_score < self.config.anchor_floor {
            f64::NEG_INFINITY
        } else if self.adaptive_is_anchor {
            anchor_score
        } else if inv_std_b != 0.0 {
            let adaptive = &self.adaptive;
            anchor_score.max(adaptive.score_window_dot_only(plane, width, left, top, b0, inv_std_b))
        } else if self.anchor.is_constant() {
            anchor_score.max(region.score(&self.adaptive, x, y))
        } else {
            anchor_score
        }
    }

    /// Whether the patch at `position` is found where the bar was, when it is
    /// looked for in the picture the bar was last seen in.
    fn comes_from_the_bar(&self, region: &Region, position: Point) -> bool {
        let Sight {
            frame,
            position: bar,
        } = &self.last_sight;
        let patch_radius = self.config.patch_radius;
        Area::of(frame, patch_radius)
            .around(*bar, position, self.config.search_radius)
            .is_some_and(|area| {
                let then = Region::cut(frame, area, &self.config);
                let patch = region.template_at(position);
                let (origin, _) = area.best(|x, y| then.score(&patch, x, y));
                distance(origin, *bar) <= f64::from(patch_radius) * ORIGIN_TOLERANCE
            })
    }

    /// The match at `position`, moved to the place next to it that looks most
    /// like the seed. It stays where it is if nothing there does.
    fn pulled_to_the_anchor(
        &self,
        region: &Region,
        area: Area,
        position: Point,
        score: f64,
    ) -> Match {
        let looks_like_the_seed = |x, y| region.score(&self.anchor, x, y);
        let (x, y) = pixel(position);
        let unmoved = Match {
            position,
            score,
            anchor_score: looks_like_the_seed(x, y),
        };
        area.around(position, position, self.config.patch_radius / ANCHOR_PULL)
            .map(|near| near.best(looks_like_the_seed))
            .filter(|&(_, anchor_score)| anchor_score >= self.config.min_score)
            .map_or(unmoved, |(position, anchor_score)| Match {
                position,
                score: score.max(anchor_score),
                anchor_score,
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metric::{CorrelationMetric, Zncc};
    use crate::patch::{extract_patch, Patch};

    /// Builds a frame with a bright `size`x`size` square (value 220) on a
    /// dark background (value 20), with the square's top-left corner at
    /// `(sx, sy)`.
    fn frame_with_square(width: u32, height: u32, sx: i64, sy: i64, size: i64) -> Frame {
        let mut rgb = Vec::with_capacity(width as usize * height as usize * 3);
        for y in 0..height as i64 {
            for x in 0..width as i64 {
                let inside = x >= sx && x < sx + size && y >= sy && y < sy + size;
                let v = if inside { 220u8 } else { 20u8 };
                rgb.extend_from_slice(&[v, v, v]);
            }
        }
        Frame::new(width, height, rgb).unwrap()
    }

    fn plain_config() -> TemplateTrackerConfig {
        TemplateTrackerConfig::builder()
            .patch_radius(3)
            .search_radius(6)
            .min_score(0.5)
            .build()
    }

    #[test]
    fn config_builder_has_defaults() {
        let config = TemplateTrackerConfig::builder().build();
        assert_eq!(config.patch_radius(), 5);
        assert_eq!(config.search_radius(), 15);
        assert_eq!(config.min_score(), 0.5);
        assert_eq!(config.update_threshold(), 0.7);
        assert_eq!(config.anchor_floor(), -1.0);
        assert_eq!(config.max_velocity(), 3000.0);
    }

    /// Builds a frame whose left half is one gray value and right half
    /// another, so a patch's appearance depends on where it sits — used to
    /// exercise anchor vs adaptive disagreement.
    fn split_frame(width: u32, height: u32, boundary: i64, left: u8, right: u8) -> Frame {
        let mut rgb = Vec::with_capacity(width as usize * height as usize * 3);
        for _y in 0..height as i64 {
            for x in 0..width as i64 {
                let v = if x < boundary { left } else { right };
                rgb.extend_from_slice(&[v, v, v]);
            }
        }
        Frame::new(width, height, rgb).unwrap()
    }

    /// 17.3: a candidate the anchor rejects (below `anchor_floor`) must not
    /// be selected, even if it is the best available match — the anchor's
    /// veto. Regression against the `max(anchor, adaptive)` ratchet.
    #[test]
    fn anchor_floor_vetoes_candidates_the_anchor_rejects() {
        // Seed on a bright square: anchor learns "bright patch on dark".
        let seed_frame = frame_with_square(40, 40, 18, 18, 5);
        let config = TemplateTrackerConfig::builder()
            .patch_radius(3)
            .search_radius(6)
            .min_score(0.3)
            .anchor_floor(0.5)
            .build();
        let mut tracker =
            TemplateTracker::new(&seed_frame, Point::new(20.0, 20.0), config).unwrap();

        // Next frame: the square is gone entirely (uniform field). Nothing
        // resembles the anchor, so every candidate is vetoed → Miss, rather
        // than locking onto whatever scored least-badly.
        let empty = split_frame(40, 40, 40, 20, 20);
        assert_eq!(
            tracker.step(&empty, &Track::new(Point::new(20.0, 20.0)), 1.0),
            StepOutcome::Miss
        );
    }

    /// 17.3: with a permissive (zero) floor the veto is disabled and the
    /// tracker behaves as before — guards against the floor silently
    /// breaking legitimate tracking.
    /// Regression (frame-25 false loss): a bar already in motion at seed
    /// time must be tracked from a *fresh* `Track` (zero estimated velocity)
    /// at a real per-frame `dt`. The old accel-from-rest gate
    /// (`0.5*a*dt²` off a stationary prediction) evaluated to ~0.8px at 60fps
    /// and rejected the object's very first motion, so it never bootstrapped
    /// velocity and reseeded every few frames. The velocity reachability gate
    /// must admit it.
    #[test]
    fn fast_motion_from_a_fresh_seed_is_tracked_not_lost() {
        let seed_frame = frame_with_square(60, 60, 18, 28, 5);
        let config = TemplateTrackerConfig::builder()
            .patch_radius(3)
            .search_radius(15)
            .min_score(0.3)
            .build(); // default max_velocity 3000 px/s
        let mut tracker =
            TemplateTracker::new(&seed_frame, Point::new(20.0, 30.0), config).unwrap();
        // Square jumps 8px right in one 60fps frame — ~480 px/s, well within
        // a barbell's range but ~10x the *old* gate's 0.8px allowance.
        let dt = 1.0 / 60.0;
        let moved = frame_with_square(60, 60, 26, 28, 5);
        match tracker.step(&moved, &Track::new(Point::new(20.0, 30.0)), dt) {
            StepOutcome::Found { position, .. } => {
                assert!((position.x - 28.0).abs() <= 1.0, "x was {}", position.x);
            }
            StepOutcome::Miss => {
                panic!("fresh-seed fast motion must be Found, not a false loss")
            }
        }
    }

    #[test]
    fn zero_anchor_floor_preserves_normal_tracking() {
        let seed_frame = frame_with_square(40, 40, 18, 18, 5);
        let config = TemplateTrackerConfig::builder()
            .patch_radius(3)
            .search_radius(6)
            .min_score(0.5)
            .anchor_floor(0.0)
            .build();
        let mut tracker =
            TemplateTracker::new(&seed_frame, Point::new(20.0, 20.0), config).unwrap();
        // Same square shifted right by 2px: should be found near (22,20).
        let moved = frame_with_square(40, 40, 20, 18, 5);
        match tracker.step(&moved, &Track::new(Point::new(20.0, 20.0)), 1.0) {
            StepOutcome::Found { position, .. } => {
                assert!((position.x - 22.0).abs() <= 1.0, "x was {}", position.x);
            }
            StepOutcome::Miss => panic!("should have found the shifted square"),
        }
    }

    #[test]
    fn config_builder_overrides_fields() {
        let config = plain_config();
        assert_eq!(config.patch_radius(), 3);
        assert_eq!(config.search_radius(), 6);
        assert_eq!(config.min_score(), 0.5);
    }

    #[test]
    fn config_builder_overrides_update_threshold() {
        let config = TemplateTrackerConfig::builder()
            .update_threshold(0.8)
            .build();
        assert_eq!(config.update_threshold(), 0.8);
    }

    #[test]
    fn config_builder_overrides_the_anchor_floor() {
        let config = TemplateTrackerConfig::builder().anchor_floor(0.25).build();
        assert_eq!(config.anchor_floor(), 0.25);
    }

    #[test]
    fn new_fails_when_seed_patch_out_of_bounds() {
        let frame = frame_with_square(20, 20, 8, 8, 4);
        let seed = Point::new(0.0, 0.0); // radius 3 patch would go negative
        let result = TemplateTracker::new(&frame, seed, plain_config());
        assert_eq!(result, Err(TemplateTrackerError::SeedPatchOutOfBounds));
    }

    #[test]
    fn new_succeeds_when_seed_patch_in_bounds() {
        let frame = frame_with_square(20, 20, 8, 8, 4);
        let seed = Point::new(10.0, 10.0);
        assert!(TemplateTracker::new(&frame, seed, plain_config()).is_ok());
    }

    #[test]
    fn step_finds_object_moved_by_known_offset() {
        let width = 40;
        let height = 40;
        let size = 6;
        // Reference frame: square centered near (12, 12).
        let ref_frame = frame_with_square(width, height, 10, 10, size);
        let seed = Point::new(12.0, 12.0);
        let mut tracker = TemplateTracker::new(&ref_frame, seed, plain_config()).unwrap();

        // Next frame: same square moved by (dx, dy) = (5, -3).
        let moved_frame = frame_with_square(width, height, 15, 7, size);
        let last_pos = seed; // tracker starts searching around the last known position
        let outcome = tracker.step(&moved_frame, &Track::new(last_pos), 1.0);

        match outcome {
            StepOutcome::Found {
                position, score, ..
            } => {
                assert_eq!(position, Point::new(17.0, 9.0));
                assert!(score > 0.9, "expected high score, got {score}");
            }
            StepOutcome::Miss => panic!("expected Found, got Miss"),
        }
    }

    #[test]
    fn step_misses_when_object_absent() {
        let width = 40;
        let height = 40;
        let ref_frame = frame_with_square(width, height, 10, 10, 6);
        let seed = Point::new(12.0, 12.0);
        let mut tracker = TemplateTracker::new(&ref_frame, seed, plain_config()).unwrap();

        // Blank frame: no bright square anywhere.
        let blank = frame_with_square(width, height, -100, -100, 0);
        let outcome = tracker.step(&blank, &Track::new(seed), 1.0);
        assert_eq!(outcome, StepOutcome::Miss);
    }

    #[test]
    fn step_respects_frame_edges_without_panicking() {
        let width = 20;
        let height = 20;
        let size = 4;
        // Square right at the top-left corner.
        let ref_frame = frame_with_square(width, height, 0, 0, size);
        let seed = Point::new(2.0, 2.0);
        let config = TemplateTrackerConfig::builder()
            .patch_radius(2)
            .search_radius(5)
            .min_score(0.5)
            .build();
        let mut tracker = TemplateTracker::new(&ref_frame, seed, config).unwrap();

        // Same frame, same position: search window extends past the
        // frame's negative edge but must not panic, and should still find
        // the object at its known location.
        let outcome = tracker.step(&ref_frame, &Track::new(seed), 1.0);
        match outcome {
            StepOutcome::Found {
                position, score, ..
            } => {
                assert_eq!(position, seed);
                assert!(score > 0.9);
            }
            StepOutcome::Miss => panic!("expected Found near border, got Miss"),
        }
    }

    /// Two hand-picked pseudo-random patterns (not affine transforms of one
    /// another) used to synthesize gradual, per-pixel, non-affine appearance
    /// change — ZNCC is invariant to a single global affine transform of a
    /// patch's values, so a uniform brightness ramp would not actually
    /// exercise the adaptive template at all. Blending two independent
    /// patterns pixel-by-pixel does.
    fn pattern_a(dx: i64, dy: i64) -> u8 {
        (dx * 37 + dy * 17).rem_euclid(256) as u8
    }
    fn pattern_b(dx: i64, dy: i64) -> u8 {
        (dx * 83 + dy * 61 + 129).rem_euclid(256) as u8
    }

    /// Builds a frame with a `2*radius+1` square patch centered at `(cx,
    /// cy)` whose pixels are `t`-blended between `pattern_a` and
    /// `pattern_b`, on a flat mid-gray background.
    fn frame_with_blended_pattern(
        width: u32,
        height: u32,
        cx: i64,
        cy: i64,
        radius: i64,
        t: f64,
    ) -> Frame {
        let mut rgb = vec![128u8; (width * height * 3) as usize];
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                let x = cx + dx;
                let y = cy + dy;
                if x < 0 || y < 0 || x >= width as i64 || y >= height as i64 {
                    continue;
                }
                let a = pattern_a(dx, dy) as f64;
                let b = pattern_b(dx, dy) as f64;
                let v = ((1.0 - t) * a + t * b).round().clamp(0.0, 255.0) as u8;
                let idx = (y as usize * width as usize + x as usize) * 3;
                rgb[idx] = v;
                rgb[idx + 1] = v;
                rgb[idx + 2] = v;
            }
        }
        Frame::new(width, height, rgb).unwrap()
    }

    fn dual_template_config() -> TemplateTrackerConfig {
        TemplateTrackerConfig::builder()
            .patch_radius(3)
            .search_radius(2)
            .min_score(0.5)
            .update_threshold(0.7)
            .build()
    }

    /// The adaptive template still absorbs *partial* appearance change —
    /// change the anchor no longer scores at `min_score` but still
    /// recognizes above `anchor_floor`. This is the legitimate half of the
    /// 3.6 dual-template design that 17.3 preserves. (In this synthetic
    /// walk, anchor score decays 1.0 → 0.63 by t=0.5; the real target, the
    /// rotation-invariant sleeve end, decays far less.)
    #[test]
    fn adaptive_absorbs_partial_appearance_change_above_the_anchor_floor() {
        let (width, height, cx, cy, radius) = (30u32, 30u32, 15i64, 15i64, 3i64);
        let pos = Point::new(15.0, 15.0);
        let seed_frame = frame_with_blended_pattern(width, height, cx, cy, radius, 0.0);
        // Floor low enough to admit the partial walk (anchor >= 0.6 through t=0.5).
        let config = TemplateTrackerConfig::builder()
            .patch_radius(3)
            .search_radius(2)
            .min_score(0.5)
            .update_threshold(0.7)
            .anchor_floor(0.3)
            .build();
        let mut tracker = TemplateTracker::new(&seed_frame, pos, config).unwrap();

        for step in 1..=5 {
            let t = step as f64 / 10.0; // up to t=0.5, anchor still ~0.63
            let frame = frame_with_blended_pattern(width, height, cx, cy, radius, t);
            match tracker.step(&frame, &Track::new(pos), 1.0) {
                StepOutcome::Found { position, .. } => assert_eq!(position, pos),
                StepOutcome::Miss => panic!("dual-template lost the object at t={t}"),
            }
        }
    }

    /// 17.3, the ratchet-stopper: once appearance walks far enough that the
    /// anchor no longer recognizes the patch at all (score below
    /// `anchor_floor`), the tracker Misses rather than following the
    /// adaptive onto what is, by the anchor's judgement, a different object.
    /// Under the old `max(anchor, adaptive)` combinator this walked all the
    /// way to an anti-correlated pattern (anchor score -0.19) while still
    /// reporting Found — the drift that audit F3 traced onto rack hardware.
    #[test]
    fn veto_stops_tracking_once_appearance_leaves_the_anchor_behind() {
        let (width, height, cx, cy, radius) = (30u32, 30u32, 15i64, 15i64, 3i64);
        let pos = Point::new(15.0, 15.0);
        let seed_frame = frame_with_blended_pattern(width, height, cx, cy, radius, 0.0);
        let config = TemplateTrackerConfig::builder()
            .patch_radius(3)
            .search_radius(2)
            .min_score(0.5)
            .update_threshold(0.7)
            .anchor_floor(0.3)
            .build();
        let mut tracker = TemplateTracker::new(&seed_frame, pos, config).unwrap();

        // Walk the whole way to the anti-correlated pattern_b. Somewhere
        // past the floor (~t=0.65) the veto must engage and stay engaged.
        let mut missed = false;
        for step in 1..=10 {
            let t = step as f64 / 10.0;
            let frame = frame_with_blended_pattern(width, height, cx, cy, radius, t);
            if tracker.step(&frame, &Track::new(pos), 1.0) == StepOutcome::Miss {
                missed = true;
            }
        }
        assert!(
            missed,
            "veto never engaged despite appearance fully leaving the anchor"
        );
    }

    #[test]
    fn occlusion_misses_without_corrupting_the_adaptive_template() {
        let width = 30;
        let height = 30;
        let pos = Point::new(15.0, 15.0);
        let cx = 15i64;
        let cy = 15i64;
        let radius = 3i64;

        let seed_frame = frame_with_blended_pattern(width, height, cx, cy, radius, 0.0);
        let config = dual_template_config();
        let mut tracker = TemplateTracker::new(&seed_frame, pos, config).unwrap();

        // Occlusion: the object is replaced by something wholly unrelated
        // (pattern_b, t=1.0) — far below min_score against both anchor and
        // adaptive (which still equals the anchor at this point).
        let occluder = frame_with_blended_pattern(width, height, cx, cy, radius, 1.0);
        assert_eq!(
            tracker.step(&occluder, &Track::new(pos), 1.0),
            StepOutcome::Miss
        );

        // The object reappears exactly as it was at the seed. If the miss
        // had corrupted the adaptive template (e.g. adopted the occluder),
        // this would no longer score a near-perfect match.
        let outcome = tracker.step(&seed_frame, &Track::new(pos), 1.0);
        match outcome {
            StepOutcome::Found {
                position, score, ..
            } => {
                assert_eq!(position, pos);
                assert!(
                    score > 0.99,
                    "expected near-perfect self-match after occlusion, got {score}"
                );
            }
            StepOutcome::Miss => panic!("expected Found: object reappeared unchanged"),
        }
    }

    #[test]
    fn marginal_match_below_update_threshold_does_not_refresh_adaptive_template() {
        let width = 30;
        let height = 30;
        let pos = Point::new(15.0, 15.0);
        let cx = 15i64;
        let cy = 15i64;
        let radius = 3i64;

        let seed_frame = frame_with_blended_pattern(width, height, cx, cy, radius, 0.0);
        let config = dual_template_config();
        let mut tracker = TemplateTracker::new(&seed_frame, pos, config.clone()).unwrap();

        // t=0.55: scores ~0.53 against the anchor — above min_score (0.5)
        // but below update_threshold (0.7), a marginal match that should be
        // accepted as Found without refreshing the adaptive template.
        let marginal = frame_with_blended_pattern(width, height, cx, cy, radius, 0.55);
        let first = tracker.step(&marginal, &Track::new(pos), 1.0);
        let first_score = match first {
            StepOutcome::Found { score, .. } => {
                assert!(score >= config.min_score() && score < config.update_threshold());
                score
            }
            StepOutcome::Miss => panic!("expected a marginal Found, got Miss"),
        };

        // Stepping against the exact same marginal frame again: if the
        // adaptive template had been replaced by that marginal patch, this
        // would now self-match at ~1.0. Since neither anchor nor adaptive
        // changed, the score should reproduce the same marginal value.
        let second = tracker.step(&marginal, &Track::new(pos), 1.0);
        match second {
            StepOutcome::Found { score, .. } => {
                assert!(
                    (score - first_score).abs() < 1e-9,
                    "expected unchanged marginal score, got {score} vs {first_score} \
                     (adaptive template was likely refreshed on a marginal match)"
                );
            }
            StepOutcome::Miss => panic!("expected Found on repeat of the same marginal frame"),
        }
    }

    #[test]
    fn step_search_window_stays_local_to_last_pos() {
        // Two identical squares far apart; tracker seeded near the first
        // must not jump to the second, distant one when it's just as good a
        // match but outside the search window.
        let width = 60;
        let height = 20;
        let size = 4;
        let mut rgb = vec![20u8; (width * height * 3) as usize];
        let mut set_square = |sx: i64, sy: i64| {
            for y in sy..sy + size {
                for x in sx..sx + size {
                    let idx = (y as usize * width as usize + x as usize) * 3;
                    rgb[idx] = 220;
                    rgb[idx + 1] = 220;
                    rgb[idx + 2] = 220;
                }
            }
        };
        set_square(5, 8);
        set_square(50, 8);
        let frame = Frame::new(width, height, rgb).unwrap();

        let seed = Point::new(7.0, 10.0);
        let config = TemplateTrackerConfig::builder()
            .patch_radius(2)
            .search_radius(5)
            .min_score(0.5)
            .build();
        let mut tracker = TemplateTracker::new(&frame, seed, config).unwrap();

        let outcome = tracker.step(&frame, &Track::new(seed), 1.0);
        match outcome {
            StepOutcome::Found { position, .. } => {
                // Must find the nearby square, not jump to the far one.
                assert!(position.x < 20.0);
            }
            StepOutcome::Miss => panic!("expected Found near seed"),
        }
    }

    // --- Preprocessor integration (task 11.2) ---

    use crate::preprocessor::{Preprocessor, PreprocessorChain};

    #[test]
    fn filtered_tracker_self_matches_the_seed_frame_at_score_near_one() {
        // Same-space invariant (CONTEXT.md "Preprocessor"): if the chain is
        // applied identically to the reference and every candidate, a
        // tracker stepping on its own seed frame must still self-match
        // near-perfectly, exactly as an unfiltered tracker would.
        let width = 30;
        let height = 30;
        let seed_frame = frame_with_square(width, height, 12, 12, 6);
        let seed = Point::new(15.0, 15.0);
        let chain = PreprocessorChain::from_steps(vec![Preprocessor::GaussianBlur { sigma: 1.2 }]);
        let config = TemplateTrackerConfig::builder()
            .patch_radius(4)
            .search_radius(4)
            .min_score(0.5)
            .preprocessor(chain)
            .build();
        let mut tracker = TemplateTracker::new(&seed_frame, seed, config).unwrap();

        let outcome = tracker.step(&seed_frame, &Track::new(seed), 1.0);
        match outcome {
            StepOutcome::Found {
                position, score, ..
            } => {
                assert_eq!(position, seed);
                assert!(
                    score > 0.99,
                    "expected near-perfect self-match, got {score}"
                );
            }
            StepOutcome::Miss => panic!("expected Found: filtered tracker must self-match"),
        }
    }

    /// A simple xorshift-style LCG for reproducible per-pixel noise.
    fn lcg_next(state: &mut u32) -> u32 {
        *state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        *state
    }

    /// Builds a frame with a bright moving square plus independent per-pixel
    /// noise (salt/pepper style: occasional large jumps), seeded
    /// deterministically from `frame_index` so consecutive frames are
    /// independent noise draws over the same moving object.
    fn noisy_frame_with_square(
        width: u32,
        height: u32,
        sx: i64,
        sy: i64,
        size: i64,
        frame_index: u32,
    ) -> Frame {
        let mut rgb = Vec::with_capacity(width as usize * height as usize * 3);
        let mut state = 0x9e3779b9u32.wrapping_add(frame_index.wrapping_mul(2654435761));
        for y in 0..height as i64 {
            for x in 0..width as i64 {
                let inside = x >= sx && x < sx + size && y >= sy && y < sy + size;
                let base = if inside { 220i32 } else { 20i32 };
                let r = lcg_next(&mut state);
                // Heavy-tailed impulse noise: most pixels are clean, roughly
                // 1 in 6 gets knocked to a near-random extreme value —
                // enough to routinely flip the ZNCC winner among nearby
                // candidates without a denoising preprocessor.
                let v = if r.is_multiple_of(6) {
                    (r >> 8) % 256
                } else {
                    base.clamp(0, 255) as u32
                };
                let v = v as u8;
                rgb.extend_from_slice(&[v, v, v]);
            }
        }
        Frame::new(width, height, rgb).unwrap()
    }

    #[test]
    fn gaussian_chain_tracks_a_moving_noisy_square_at_least_as_well_as_unfiltered() {
        let width = 50;
        let height = 50;
        let size = 6;
        let seed = Point::new(13.0, 13.0);
        // Moves by (1, 1) every frame, plus per-frame impulse noise.
        let positions: Vec<(i64, i64)> = (0..10).map(|i| (10 + i, 10 + i)).collect();

        let run = |chain: PreprocessorChain| -> (u32, f64) {
            let seed_frame = noisy_frame_with_square(width, height, 10, 10, size, 0);
            let config = TemplateTrackerConfig::builder()
                .patch_radius(4)
                .search_radius(4)
                .min_score(0.0) // count every step so score sums are comparable
                .preprocessor(chain)
                .build();
            let mut tracker = TemplateTracker::new(&seed_frame, seed, config).unwrap();
            let mut last_pos = seed;
            let mut found_count = 0u32;
            let mut score_sum = 0.0;
            for (i, &(sx, sy)) in positions.iter().enumerate() {
                let frame = noisy_frame_with_square(width, height, sx, sy, size, i as u32 + 1);
                match tracker.step(&frame, &Track::new(last_pos), 1.0) {
                    StepOutcome::Found {
                        position, score, ..
                    } => {
                        found_count += 1;
                        score_sum += score;
                        last_pos = position;
                    }
                    StepOutcome::Miss => {}
                }
            }
            (found_count, score_sum)
        };

        let (_, unfiltered_score_sum) = run(PreprocessorChain::new());
        let (_, filtered_score_sum) = run(PreprocessorChain::from_steps(vec![
            Preprocessor::GaussianBlur { sigma: 1.2 },
        ]));

        assert!(
            filtered_score_sum >= unfiltered_score_sum,
            "expected the gaussian-filtered chain to score at least as well as unfiltered on \
             this noisy moving-square sequence: filtered={filtered_score_sum}, \
             unfiltered={unfiltered_score_sum}"
        );
    }

    // --- 17.2: Track state + constant-velocity motion model ---

    /// Audit F2, the core silent-drift case: a `Found` that jumps far in a
    /// single frame is rejected by the tracker itself — no open gap
    /// required. Object teleports from (12,12) to (34,12): well within the
    /// generous search window (so it's still the best-scoring candidate),
    /// but far outside the tight acceleration-derived gate for a
    /// stationary track (zero velocity) over this `dt`.
    #[test]
    fn step_rejects_observation_beyond_gate_radius_even_without_a_gap() {
        let width = 60;
        let height = 30;
        let size = 6;
        let ref_frame = frame_with_square(width, height, 9, 9, size);
        let seed = Point::new(12.0, 12.0);
        let config = TemplateTrackerConfig::builder()
            .patch_radius(3)
            .search_radius(25) // wide enough that the teleport is still in-window
            .min_score(0.5)
            .max_velocity(10.0) // tiny: gate radius ~= 0 at dt=1.0
            .build();
        let mut tracker = TemplateTracker::new(&ref_frame, seed, config).unwrap();

        // The object appears far away next frame — no plausible barbell
        // acceleration explains this, given the track was stationary.
        let teleported = frame_with_square(width, height, 31, 9, size);
        let track = Track::new(seed); // zero velocity: prediction stays at seed
        let outcome = tracker.step(&teleported, &track, 1.0);
        assert_eq!(
            outcome,
            StepOutcome::Miss,
            "a same-frame teleport must be gated out even with no open gap (audit F2)"
        );
    }

    /// A candidate within the gate is still accepted normally — the gate
    /// must not reject legitimate small motion.
    #[test]
    fn step_accepts_observation_within_gate_radius() {
        let width = 40;
        let height = 30;
        let size = 6;
        let ref_frame = frame_with_square(width, height, 9, 9, size);
        let seed = Point::new(12.0, 12.0);
        let config = TemplateTrackerConfig::builder()
            .patch_radius(3)
            .search_radius(10)
            .min_score(0.5)
            .max_velocity(10_000.0) // generous: small shift stays within gate
            .build();
        let mut tracker = TemplateTracker::new(&ref_frame, seed, config).unwrap();

        let moved = frame_with_square(width, height, 12, 9, size); // shift by 3px
        let track = Track::new(seed);
        match tracker.step(&moved, &track, 1.0) {
            StepOutcome::Found { position, .. } => {
                assert_eq!(position, Point::new(15.0, 12.0));
            }
            StepOutcome::Miss => panic!("small, plausible motion must not be gated out"),
        }
    }

    /// The search window is centred on the *predicted* position
    /// (`track.predicted(dt)`), not the last raw observation: an object
    /// moving steadily is found even when a last-pos-centred window (with
    /// this small a radius) would miss it entirely.
    #[test]
    fn step_centers_search_on_predicted_position_not_last_observation() {
        let width = 60;
        let height = 30;
        let size = 6;
        let ref_frame = frame_with_square(width, height, 9, 9, size);
        let last_pos = Point::new(12.0, 12.0);
        let config = TemplateTrackerConfig::builder()
            .patch_radius(3)
            .search_radius(4) // too small to reach the new position from last_pos
            .min_score(0.5)
            .max_velocity(10_000.0)
            .build();
        let mut tracker = TemplateTracker::new(&ref_frame, last_pos, config).unwrap();

        // Object has been moving at (10, 0) px/s; over dt=1.0s it lands at
        // (22, 12) — 10px from last_pos, outside a last-pos-centred radius-4
        // window, but exactly where the constant-velocity prediction says
        // to look.
        let track = Track {
            position: last_pos,
            velocity: Point::new(10.0, 0.0),
            ..Track::new(last_pos)
        };
        let next_frame = frame_with_square(width, height, 19, 9, size);
        match tracker.step(&next_frame, &track, 1.0) {
            StepOutcome::Found { position, .. } => {
                assert_eq!(position, Point::new(22.0, 12.0));
            }
            StepOutcome::Miss => {
                panic!("a last-pos-centred window would miss this; prediction-centred must not")
            }
        }
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "longer than the limit when the rule arrived; split in a later change"
    )]
    fn unfiltered_tracker_matches_naive_extract_patch_zncc_reference() {
        // Textured background + moving target with partial appearance change,
        // exercising both initial anchor scoring and post-refresh dual-template
        // scoring against the brute-force `extract_patch` + `Zncc::score` loop.
        let make_frame = |cx: i64, cy: i64, blend: f64| -> Frame {
            let (w, h) = (48u32, 48u32);
            let mut rgb = Vec::with_capacity((w * h * 3) as usize);
            for y in 0..h as i64 {
                for x in 0..w as i64 {
                    let dx = x - cx;
                    let dy = y - cy;
                    if dx.abs() <= 4 && dy.abs() <= 4 {
                        let a = pattern_a(dx, dy) as f64;
                        let b = pattern_b(dx, dy) as f64;
                        let v = ((1.0 - blend) * a + blend * b).round().clamp(0.0, 255.0) as u8;
                        rgb.extend_from_slice(&[v, v.saturating_add(10), v.saturating_sub(5)]);
                    } else {
                        let bg = ((x * 13 + y * 29) % 180 + 20) as u8;
                        rgb.extend_from_slice(&[bg, bg.wrapping_add(15), bg]);
                    }
                }
            }
            Frame::new(w, h, rgb).unwrap()
        };

        let config = TemplateTrackerConfig::builder()
            .patch_radius(4)
            .search_radius(8)
            .min_score(0.4)
            .update_threshold(0.7)
            .anchor_floor(0.3)
            .build();

        let seed = Point::new(20.0, 20.0);
        let seed_frame = make_frame(20, 20, 0.0);
        let mut tracker = TemplateTracker::new(&seed_frame, seed, config.clone()).unwrap();

        // Naive reference state.
        let mut ref_anchor = extract_patch(&seed_frame, 20, 20, 4).unwrap();
        let mut ref_adaptive = ref_anchor.clone();
        let _ = &mut ref_anchor; // anchor never changes
        let mut track = Track::new(seed);

        for (step_idx, &(tx, ty, blend)) in [
            (22, 19, 0.05),
            (25, 21, 0.15),
            (23, 24, 0.25),
            (20, 22, 0.35),
        ]
        .iter()
        .enumerate()
        {
            let frame = make_frame(tx, ty, blend);
            let actual = tracker.step(&frame, &track, 1.0);

            // Brute-force reference step.
            let pred = track.predicted(1.0);
            let pcx = pred.x.round() as i64;
            let pcy = pred.y.round() as i64;
            let sr = config.search_radius() as i64;
            let mut best: Option<(Point, f64, f64, Patch)> = None;
            for dy in -sr..=sr {
                for dx in -sr..=sr {
                    let x = pcx + dx;
                    let y = pcy + dy;
                    let Some(cand) = extract_patch(&frame, x, y, config.patch_radius()) else {
                        continue;
                    };
                    let Some(a_score) = Zncc
                        .score(&ref_anchor, &cand)
                        .filter(|a| *a >= config.anchor_floor())
                    else {
                        continue;
                    };
                    let ad_score = Zncc.score(&ref_adaptive, &cand).unwrap_or(a_score);
                    let eff = a_score.max(ad_score);
                    if best.as_ref().is_none_or(|(_, bs, _, _)| eff > *bs) {
                        best = Some((Point::new(x as f64, y as f64), eff, a_score, cand));
                    }
                }
            }
            let expected = match best {
                Some((pos, score, a_score, cand))
                    if score >= config.min_score()
                        && distance(pos, track.position)
                            <= gate_radius(&track, config.max_velocity(), 1.0) =>
                {
                    if score >= config.update_threshold() {
                        ref_adaptive = cand;
                    }
                    StepOutcome::Found {
                        position: pos,
                        score,
                        identity_confidence: a_score,
                    }
                }
                _ => StepOutcome::Miss,
            };

            match (actual, expected) {
                (
                    StepOutcome::Found {
                        position: ap,
                        score: as_,
                        identity_confidence: ac,
                    },
                    StepOutcome::Found {
                        position: ep,
                        score: es,
                        identity_confidence: ec,
                    },
                ) => {
                    assert_eq!(ap, ep, "step {step_idx} position mismatch");
                    assert!(
                        (as_ - es).abs() < 1e-12,
                        "step {step_idx} score mismatch: {as_} vs {es}"
                    );
                    assert!(
                        (ac - ec).abs() < 1e-12,
                        "step {step_idx} confidence mismatch: {ac} vs {ec}"
                    );
                    track = track.observed(ap, 1.0);
                }
                (a, e) => panic!("step {step_idx} outcome mismatch: actual={a:?}, expected={e:?}"),
            }
        }
    }

    #[test]
    fn filtered_tracker_with_multi_step_chain_self_matches_at_one_and_tracks_motion() {
        let seed_frame = frame_with_square(40, 40, 15, 15, 6);
        let seed = Point::new(18.0, 18.0);
        let chain = PreprocessorChain::from_steps(vec![
            Preprocessor::GaussianBlur { sigma: 1.5 },
            Preprocessor::Median { k: 3 },
        ]);
        let config = TemplateTrackerConfig::builder()
            .patch_radius(4)
            .search_radius(6)
            .min_score(0.5)
            .preprocessor(chain)
            .build();
        let mut tracker = TemplateTracker::new(&seed_frame, seed, config).unwrap();

        match tracker.step(&seed_frame, &Track::new(seed), 1.0) {
            StepOutcome::Found {
                position,
                score,
                identity_confidence,
            } => {
                assert_eq!(position, seed);
                assert!(
                    (score - 1.0).abs() < 1e-9,
                    "expected exact self-match under same-space ROI filter, got {score}"
                );
                assert!((identity_confidence - 1.0).abs() < 1e-9);
            }
            StepOutcome::Miss => panic!("expected exact self-match on seed frame"),
        }

        let moved = frame_with_square(40, 40, 19, 13, 6);
        match tracker.step(&moved, &Track::new(seed), 1.0) {
            StepOutcome::Found {
                position, score, ..
            } => {
                assert_eq!(position, Point::new(22.0, 16.0));
                assert!(
                    score > 0.99,
                    "expected high match on shifted square, got {score}"
                );
            }
            StepOutcome::Miss => panic!("expected Found on shifted square"),
        }
    }

    #[test]
    fn step_returns_miss_when_predicted_search_window_is_fully_off_frame() {
        let seed_frame = frame_with_square(30, 30, 12, 12, 6);
        let seed = Point::new(15.0, 15.0);
        let mut tracker = TemplateTracker::new(&seed_frame, seed, plain_config()).unwrap();

        let off_frame_track = Track {
            velocity: Point::new(10_000.0, -10_000.0),
            ..Track::new(Point::new(45.0, -15.0))
        };
        assert_eq!(
            tracker.step(&seed_frame, &off_frame_track, 1.0),
            StepOutcome::Miss
        );
    }

    /// The prediction may point far out of the picture while the bar has
    /// stopped where it was last seen.
    #[test]
    fn an_object_that_stopped_is_found_though_it_should_have_left_the_frame() {
        let frame = frame_with_square(30, 30, 12, 12, 6);
        let seed = Point::new(15.0, 15.0);
        let mut tracker = TemplateTracker::new(&frame, seed, plain_config()).unwrap();
        let track = Track {
            velocity: Point::new(10_000.0, -10_000.0),
            ..Track::new(seed)
        };
        let outcome = tracker.step(&frame, &track, 1.0);
        assert!(
            matches!(outcome, StepOutcome::Found { position, .. } if position == seed),
            "{outcome:?}"
        );
    }

    // --- What is searched, and what is refused ---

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
        let frame = split_frame(30, 20, 15, 0, 200);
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
        let frame = split_frame(30, 20, 15, 0, 200);
        let region = Region::cut(&frame, area((10, 14), (8, 9)), &plain_config());
        assert_eq!(region.width, 5 + 2 * 3);
        assert_eq!(region.plane.len(), region.width * (2 + 2 * 3));
    }

    /// A bright speck is noise to a median filter, so the bar looks as before.
    #[test]
    fn the_filter_is_applied_to_what_is_compared() {
        let clean = frame_with_square(30, 30, 12, 12, 6);
        let mut rgb = clean.rgb().to_vec();
        for (x, y) in [(10, 17), (19, 11), (10, 11), (20, 19)] {
            rgb[(y * 30 + x) * 3..][..3].fill(220);
        }
        let speckled = Frame::new(30, 30, rgb).unwrap();
        let score = |chain| {
            let seed = Point::new(15.0, 15.0);
            let config = TemplateTrackerConfig::builder().preprocessor(chain).build();
            let mut tracker = TemplateTracker::new(&clean, seed, config).unwrap();
            match tracker.step(&speckled, &Track::new(seed), 1.0) {
                StepOutcome::Found { score, .. } => score,
                StepOutcome::Miss => panic!("expected Found under a few specks"),
            }
        };
        let median = PreprocessorChain::from_steps(vec![Preprocessor::Median { k: 3 }]);
        let (raw, filtered) = (score(PreprocessorChain::new()), score(median));
        assert!(raw < 0.95 && filtered > 0.999, "{raw} {filtered}");
    }

    /// Two lighter and two darker pixels, all powers of two: a patch whose score
    /// against itself is 1 without a rounding error.
    #[test]
    fn a_match_exactly_at_the_anchor_floor_is_eligible() {
        let light = |x, y| match (x, y) {
            (4, 4) | (6, 6) => 128,
            (6, 4) | (5, 6) => 0,
            _ => 64,
        };
        let pixels = (0..121).flat_map(|i| [light(i % 11, i / 11); 3]);
        let frame = Frame::new(11, 11, pixels.collect()).unwrap();
        let seed = Point::new(5.0, 5.0);
        let config = TemplateTrackerConfig::builder()
            .patch_radius(1)
            .search_radius(1)
            .anchor_floor(1.0)
            .build();
        let mut tracker = TemplateTracker::new(&frame, seed, config).unwrap();
        let outcome = tracker.step(&frame, &Track::new(seed), 1.0);
        assert!(
            matches!(outcome, StepOutcome::Found { score, .. } if score == 1.0),
            "{outcome:?}"
        );
    }

    /// What is at the place of the bar but hardly looks like it any more is not
    /// enough, wherever it comes from.
    #[test]
    fn a_match_below_the_minimum_score_is_a_miss() {
        let at = |t| frame_with_blended_pattern(30, 30, 15, 15, 3, t);
        let seed = Point::new(15.0, 15.0);
        let outcome = |min_score| {
            let config = TemplateTrackerConfig::builder()
                .patch_radius(3)
                .search_radius(2)
                .min_score(min_score)
                .build();
            let mut tracker = TemplateTracker::new(&at(0.0), seed, config).unwrap();
            tracker.step(&at(0.55), &Track::new(seed), 1.0)
        };
        assert!(
            matches!(outcome(0.5), StepOutcome::Found { score, .. } if score < 0.55),
            "{:?}",
            outcome(0.5)
        );
        assert_eq!(outcome(0.55), StepOutcome::Miss);
    }

    /// Stripes all look alike. When something covers the bar, the next stripe
    /// is the best match, but it was already there beside the bar.
    #[test]
    fn a_lookalike_right_beside_the_bar_is_not_the_bar() {
        let stripes = |covered: u32| {
            let light = |x: u32, y: u32| match x {
                _ if x < covered => 128,
                _ if x.is_multiple_of(3) => 140 + y * 17 % 40 + x * x / 12,
                _ => 40 + y * 17 % 40 + x * x / 12,
            };
            let pixels = (0..900).flat_map(|i| [light(i % 30, i / 30) as u8; 3]);
            Frame::new(30, 30, pixels.collect()).unwrap()
        };
        let seed = Point::new(15.0, 15.0);
        let config = TemplateTrackerConfig::builder()
            .patch_radius(3)
            .search_radius(3)
            .build();
        let mut tracker = TemplateTracker::new(&stripes(0), seed, config).unwrap();

        let everywhere = area((12, 18), (12, 18));
        let region = Region::cut(&stripes(15), everywhere, &tracker.config);
        let (place, score) = everywhere.best(|x, y| tracker.score(&region, x, y));
        assert!(place == Point::new(18.0, 15.0) && score > 0.8, "{place:?}");

        let outcome = tracker.step(&stripes(15), &Track::new(seed), 1.0);
        assert_eq!(outcome, StepOutcome::Miss);
    }
}
