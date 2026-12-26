//! Template Tracker: locates a seeded patch in successive frames by
//! searching a window centered on the last known position and picking the
//! best ZNCC match.

use crate::geometry::{Frame, Point};
use crate::metric::PreparedZncc;
use crate::motion::{distance, gate_radius, Track};
use crate::preprocessor::PreprocessorChain;
use crate::region::{pixel, Area, Region};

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
    ///
    /// The two have to be alike to the last bit, as pictures are that were
    /// repeated while the video was read. A file whose repeats were encoded
    /// again has pictures that differ a little, and they count as new ones.
    fn has_seen(&self, _frame: &Frame) -> bool {
        false
    }

    /// A person clicked on the object at `position` in `frame`. It is what that
    /// place shows now, whatever it looked like before. A tracker that cannot
    /// start from there goes on with what it knows, and may not find the object
    /// there: the Template Tracker needs a whole patch, so it learns nothing from
    /// a click closer to the edge of the picture than its patch radius. The Color
    /// Tracker's patch is smaller (`ColorTracker::seed_patch_radius`).
    fn clicked(&mut self, _frame: &Frame, _position: Point) {}

    /// The last `Found` was not taken for the object, so nothing may be learned
    /// from it.
    fn refused(&mut self) {}
}

impl Tracker for TemplateTracker {
    fn step(&mut self, frame: &Frame, track: &Track, dt: f64) -> StepOutcome {
        TemplateTracker::step(self, frame, track, dt)
    }

    fn has_seen(&self, frame: &Frame) -> bool {
        self.memory.last_sight.frame == *frame
    }

    fn clicked(&mut self, frame: &Frame, position: Point) {
        if let Ok(fresh) = Self::new(frame, position, self.config.clone()) {
            *self = fresh;
        }
    }

    fn refused(&mut self) {
        self.memory = self.before.clone();
        self.memory.misses += 1;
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

/// The picture the bar was last seen in says nothing about it any more after
/// more misses in a row than this. With the default coast limit the session has
/// asked for the bar by then. With another one it asks earlier or later, and this
/// stays the same.
const SIGHT_HOLDS: u32 = 5;

/// How many earlier pictures are kept to look back at. They span some 150 pixels
/// of the bar's way, more than a plate's radius: a place has to be free of the
/// whole plate, and not only of its hub, to show what was there before.
const LANDMARKS: usize = 4;

/// The score from which on a place looks the same as before the bar came. On
/// real clips the bar scores 0.77 at most against what it hides, and most of the
/// background that was taken for the bar 0.95 and more.
const SAME_PLACE: f64 = 0.8;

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
/// Two things say that a match is the bar. Looked for in the picture the bar was
/// last seen in, the matched patch has to be found where the bar was: a piece of
/// background was not there, it was beside the bar. And the place has to look
/// different from what it was before the bar came: a bar that goes behind
/// something fades into it so slowly that one picture never differs much from
/// the next.
///
/// Once the bar has been out of sight for a while (`SIGHT_HOLDS`) the last
/// picture proves nothing. Then a match has to be strong and look a little like
/// the seed, or the bar has to be clicked again: a click is a new Seed, whatever
/// is there now is the bar.
#[derive(Debug, Clone)]
pub struct TemplateTracker {
    config: TemplateTrackerConfig,
    anchor: PreparedZncc,
    memory: Memory,
    /// `memory` before the last match, in case that is `refused`.
    before: Memory,
}

impl PartialEq for TemplateTracker {
    fn eq(&self, other: &Self) -> bool {
        self.config == other.config
            && self.anchor == other.anchor
            && self.memory.adaptive == other.memory.adaptive
    }
}

/// What the tracker keeps of the matches so far.
#[derive(Debug, Clone)]
struct Memory {
    adaptive: PreparedZncc,
    /// True until the adaptive template is refreshed away from the anchor,
    /// letting `step` skip the redundant second dot product on untouched runs.
    adaptive_is_anchor: bool,
    last_sight: Sight,
    /// Earlier sights, the oldest first, each with the bar well away from where
    /// it was in the one before.
    landmarks: [Sight; LANDMARKS],
    /// Misses in a row since `last_sight`.
    misses: u32,
}

/// A picture the bar was seen in, and where it was.
#[derive(Debug, Clone)]
struct Sight {
    frame: Frame,
    position: Point,
}

/// The bar in a picture.
#[derive(Debug, Clone)]
struct Match {
    position: Point,
    score: f64,
    anchor_score: f64,
    /// What the bar looks like now, if the match is good enough to learn from.
    look: Option<PreparedZncc>,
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
        let anchor =
            Region::cut(frame, area, config.patch_radius, &config.preprocessor).template_at(seed);
        let sight = Sight {
            frame: frame.clone(),
            position: seed,
        };
        let memory = Memory {
            adaptive: anchor.clone(),
            adaptive_is_anchor: true,
            landmarks: std::array::from_fn(|_| sight.clone()),
            last_sight: sight,
            misses: 0,
        };
        Ok(Self {
            config,
            anchor,
            before: memory.clone(),
            memory,
        })
    }

    /// Looks for the bar between where it was last seen and where it should be
    /// by now (`track.predicted(dt)`, 17.2), and `search_radius` around both: a
    /// bar that comes down fast may be farther on, or it may have hit the floor.
    ///
    /// The best match is a `Miss` if it scores below `min_score`, if it is too
    /// far away to be reached in time (`motion::gate_radius`, audit F2), or if
    /// it is something else than the bar.
    pub fn step(&mut self, frame: &Frame, track: &Track, dt: f64) -> StepOutcome {
        let Some(found) = self.find(frame, track, dt) else {
            self.memory.misses += 1;
            return StepOutcome::Miss;
        };
        let outcome = StepOutcome::Found {
            position: found.position,
            score: found.score,
            // The anchor score is the honest identity confidence (17.4):
            // similarity to the original seed, immune to the adaptive
            // template's self-referential inflation.
            identity_confidence: found.anchor_score,
        };
        self.remember(frame, found);
        outcome
    }

    fn find(&self, frame: &Frame, track: &Track, dt: f64) -> Option<Match> {
        let area = Area::of(frame, self.config.patch_radius).around(
            track.last_observed,
            track.predicted(dt),
            self.config.search_radius,
        )?;
        let region = self.region(frame, area);
        let (position, score) = area.best(|x, y| self.score(&region, x, y));
        let reach = gate_radius(track, self.config.max_velocity, track.unseen_for + dt);
        if score < self.config.min_score || distance(position, track.last_observed) > reach {
            return None;
        }
        let is_strong = score >= self.config.update_threshold;
        let is_the_bar = if self.memory.misses > SIGHT_HOLDS {
            let (x, y) = pixel(position);
            is_strong && region.score(&self.anchor, x, y) >= self.config.min_score
        } else {
            self.comes_from_the_bar(&region, position)
        };
        if !is_the_bar || self.was_there_before_the_bar(&region, position) {
            return None;
        }
        // `is_strong` holds for the anchor's spot too: that is the same bar, a
        // pixel or two beside the place that fits the last look best.
        let position = self.pulled_to_the_anchor(&region, area, position);
        let (x, y) = pixel(position);
        Some(Match {
            position,
            score: self.score(&region, x, y),
            anchor_score: region.score(&self.anchor, x, y),
            look: is_strong.then(|| region.template_at(position)),
        })
    }

    fn remember(&mut self, frame: &Frame, found: Match) {
        self.before = self.memory.clone();
        let memory = &mut self.memory;
        if let Some(look) = found.look {
            memory.adaptive = look;
            memory.adaptive_is_anchor = false;
        }
        memory.last_sight = Sight {
            frame: frame.clone(),
            position: found.position,
        };
        let [.., newest] = &memory.landmarks;
        if distance(newest.position, found.position) >= 2.0 * apart(&self.config) {
            memory.landmarks.rotate_left(1);
            memory.landmarks[LANDMARKS - 1] = memory.last_sight.clone();
        }
        memory.misses = 0;
    }

    fn region(&self, frame: &Frame, area: Area) -> Region {
        let config = &self.config;
        Region::cut(frame, area, config.patch_radius, &config.preprocessor)
    }

    /// The better of the two templates' scores for the patch centred on
    /// (`x`, `y`), or negative infinity where the anchor vetoes it
    /// (`TemplateTrackerConfig::anchor_floor`).
    fn score(&self, region: &Region, x: i64, y: i64) -> f64 {
        let adaptive = &self.memory.adaptive;
        let (left, top) = region.corner(x, y);
        let (plane, width) = (&region.plane, region.width);
        let (anchor_score, b0, inv_std_b) =
            self.anchor.score_window_with_stats(plane, width, left, top);
        if anchor_score < self.config.anchor_floor {
            f64::NEG_INFINITY
        } else if self.memory.adaptive_is_anchor {
            anchor_score
        } else if inv_std_b != 0.0 {
            anchor_score.max(adaptive.score_window_dot_only(plane, width, left, top, b0, inv_std_b))
        } else if self.anchor.is_constant() {
            anchor_score.max(region.score(adaptive, x, y))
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
        } = &self.memory.last_sight;
        let patch_radius = self.config.patch_radius;
        Area::of(frame, patch_radius)
            .around(*bar, position, self.config.search_radius)
            .is_some_and(|area| {
                let then = self.region(frame, area);
                let patch = region.template_at(position);
                let (origin, _) = area.best(|x, y| then.score(&patch, x, y));
                distance(origin, *bar) <= f64::from(patch_radius) * ORIGIN_TOLERANCE
            })
    }

    /// Whether `position` looked the same when the bar was somewhere else.
    fn was_there_before_the_bar(&self, region: &Region, position: Point) -> bool {
        let away = |sight: &Sight| distance(sight.position, position);
        let landmarks = self.memory.landmarks.iter();
        let farthest = landmarks
            .filter(|sight| away(sight) >= apart(&self.config))
            .max_by(|a, b| away(a).total_cmp(&away(b)));
        let Some(sight) = farthest else {
            return false;
        };
        let place = Area::of(&sight.frame, self.config.patch_radius).around(position, position, 0);
        place.is_some_and(|place| {
            let then = self.region(&sight.frame, place).template_at(position);
            let (x, y) = pixel(position);
            region.score(&then, x, y) >= SAME_PLACE
        })
    }

    /// The place next to `position` that looks most like the seed, or `position`
    /// itself if nothing there does.
    fn pulled_to_the_anchor(&self, region: &Region, area: Area, position: Point) -> Point {
        area.around(position, position, self.config.patch_radius / ANCHOR_PULL)
            .map(|near| near.best(|x, y| region.score(&self.anchor, x, y)))
            .filter(|&(_, anchor_score)| anchor_score >= self.config.min_score)
            .map_or(position, |(pulled, _)| pulled)
    }
}

/// How far the bar has to be from a place, in pixels, to leave it free: two
/// patches that far apart have nothing in common.
fn apart(config: &TemplateTrackerConfig) -> f64 {
    f64::from(2 * config.patch_radius + 1)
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

    /// The bar may go as fast as `max_velocity` and look as little like itself as
    /// `min_score`, and no further.
    #[test]
    fn a_match_exactly_at_the_limits_is_the_bar() {
        // The pattern of the test above: its score is 1 without a rounding error.
        let frame = |left: usize| {
            let light = |x, y| match (x, y) {
                (0, 0) | (2, 2) => 128,
                (2, 0) | (1, 2) => 0,
                _ => 64,
            };
            let at = |x: usize, y: usize| match (x.checked_sub(left), y.checked_sub(4)) {
                (Some(x), Some(y)) => light(x, y),
                _ => 64,
            };
            let pixels = (0..16 * 11).flat_map(|i| [at(i % 16, i / 16); 3]);
            Frame::new(16, 11, pixels.collect()).unwrap()
        };
        let seed = Point::new(5.0, 5.0);
        for (max_velocity, found) in [(3.0, true), (2.9, false)] {
            let config = TemplateTrackerConfig::builder()
                .patch_radius(1)
                .search_radius(4)
                .min_score(1.0)
                .max_velocity(max_velocity)
                .build();
            let mut tracker = TemplateTracker::new(&frame(4), seed, config).unwrap();
            let expected = StepOutcome::Found {
                position: Point::new(8.0, 5.0),
                score: 1.0,
                identity_confidence: 1.0,
            };
            let outcome = tracker.step(&frame(7), &Track::new(seed), 1.0);
            assert_eq!(outcome == expected, found, "{outcome:?}");
        }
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

    /// Stripes that all look alike, up to column `covered` hidden by something.
    fn stripes(covered: u32) -> Frame {
        let light = |x: u32, y: u32| match x {
            _ if x < covered => 128,
            _ if x.is_multiple_of(3) => 140 + y * 17 % 40 + x * x / 12,
            _ => 40 + y * 17 % 40 + x * x / 12,
        };
        let pixels = (0..900).flat_map(|i| [light(i % 30, i / 30) as u8; 3]);
        Frame::new(30, 30, pixels.collect()).unwrap()
    }

    /// When something covers the bar, the next stripe is the best match, but it
    /// was already there beside the bar.
    #[test]
    fn a_lookalike_right_beside_the_bar_is_not_the_bar() {
        let seed = Point::new(15.0, 15.0);
        let config = TemplateTrackerConfig::builder()
            .patch_radius(3)
            .search_radius(3)
            .build();
        let mut tracker = TemplateTracker::new(&stripes(0), seed, config).unwrap();

        let everywhere = Area::of(&stripes(15), 3).around(seed, seed, 3).unwrap();
        let region = tracker.region(&stripes(15), everywhere);
        let (place, score) = everywhere.best(|x, y| tracker.score(&region, x, y));
        assert!(place == Point::new(18.0, 15.0) && score > 0.8, "{place:?}");

        let outcome = tracker.step(&stripes(15), &Track::new(seed), 1.0);
        assert_eq!(outcome, StepOutcome::Miss);
    }

    /// The stripe beside the bar is refused as long as the last picture says
    /// something about the bar. After that it counts if it is a strong match.
    #[test]
    fn a_bar_out_of_sight_for_long_is_only_found_by_a_strong_match() {
        let seed = Point::new(15.0, 15.0);
        let tracker = |update_threshold| {
            let config = TemplateTrackerConfig::builder()
                .patch_radius(3)
                .search_radius(3)
                .update_threshold(update_threshold)
                .build();
            TemplateTracker::new(&stripes(0), seed, config).unwrap()
        };
        let finds = |tracker: &mut TemplateTracker, frame: &Frame| {
            let outcome = tracker.step(frame, &Track::new(seed), 1.0);
            matches!(outcome, StepOutcome::Found { .. })
        };
        let covered = stripes(15);
        for (update_threshold, found_at_last) in [(0.8, true), (1.0, false)] {
            let mut tracker = tracker(update_threshold);
            for _ in 0..6 {
                assert!(!finds(&mut tracker, &covered));
            }
            assert_eq!(finds(&mut tracker, &covered), found_at_last);
        }

        // A match that did not count is one more miss, and not a new start.
        let mut tracker = tracker(0.8);
        for _ in 0..5 {
            assert!(!finds(&mut tracker, &covered));
        }
        assert!(finds(&mut tracker, &stripes(0)));
        Tracker::refused(&mut tracker);
        assert!(finds(&mut tracker, &covered));
    }

    /// What the bar looked like last is a good guide while it is in sight. After
    /// that something else may look like it, for example another part of the
    /// plate, so it has to look a little like the Seed as well.
    #[test]
    fn a_bar_out_of_sight_for_long_is_only_found_if_it_looks_like_the_seed() {
        let at = |t| frame_with_blended_pattern(30, 30, 15, 15, 3, t);
        let seed = Point::new(15.0, 15.0);
        let mut tracker = TemplateTracker::new(&at(0.0), seed, plain_config()).unwrap();
        let mut score_at = |t: f64| match tracker.step(&at(t), &Track::new(seed), 1.0) {
            StepOutcome::Found { score, .. } => Some(score),
            StepOutcome::Miss => None,
        };
        for t in [0.2, 0.4, 0.6, 0.8, 1.0] {
            assert!(score_at(t).is_some(), "{t}");
        }
        assert!(score_at(1.0).unwrap() > 0.99);
        let gray = Frame::new(30, 30, vec![128; 30 * 30 * 3]).unwrap();
        for _ in 0..6 {
            let outcome = tracker.step(&gray, &Track::new(seed), 1.0);
            assert_eq!(outcome, StepOutcome::Miss);
        }
        let outcome = tracker.step(&at(1.0), &Track::new(seed), 1.0);
        assert_eq!(outcome, StepOutcome::Miss);
        let outcome = tracker.step(&at(0.0), &Track::new(seed), 1.0);
        assert!(matches!(outcome, StepOutcome::Found { score, .. } if score > 0.99));
    }

    #[test]
    fn nothing_is_learned_from_a_match_that_did_not_count() {
        let at = |t| frame_with_blended_pattern(30, 30, 15, 15, 3, t);
        let seed = Point::new(15.0, 15.0);
        let mut tracker = TemplateTracker::new(&at(0.0), seed, plain_config()).unwrap();
        let before = tracker.clone();
        tracker.step(&at(0.3), &Track::new(seed), 1.0);
        assert_ne!(tracker, before);
        assert!(tracker.has_seen(&at(0.3)));

        Tracker::refused(&mut tracker);
        assert_eq!(tracker, before);
        assert!(tracker.has_seen(&at(0.0)));
    }

    /// A click is a new start: the tracker is the one that it would be if it had
    /// been seeded there. Too close to the edge there is nothing to learn.
    #[test]
    fn what_was_clicked_is_the_bar_from_then_on() {
        let old = frame_with_blended_pattern(40, 30, 12, 15, 3, 0.0);
        let new = frame_with_blended_pattern(40, 30, 25, 15, 3, 1.0);
        let (seed, click) = (Point::new(12.0, 15.0), Point::new(25.0, 15.0));
        let mut tracker = TemplateTracker::new(&old, seed, plain_config()).unwrap();
        tracker.clicked(&new, click);
        let fresh = TemplateTracker::new(&new, click, plain_config()).unwrap();
        assert_eq!(tracker, fresh);
        assert!(tracker.has_seen(&new));

        tracker.clicked(&old, Point::new(1.0, 15.0));
        assert_eq!(tracker, fresh);
    }

    type Place = (i64, i64);

    /// A gray wall with copies of one 7 by 7 pattern, each centred on a place.
    fn wall_with(copies: &[Place]) -> Frame {
        let light = |x: i64, y: i64| {
            let mut near = copies.iter().map(|&(cx, cy)| (x - cx, y - cy));
            match near.find(|(dx, dy)| dx.abs() <= 3 && dy.abs() <= 3) {
                Some((dx, dy)) => 128 + (dx * 37 + dy * 59 + dx * dy * 23) % 90,
                None => 128,
            }
        };
        let pixels = (0..80 * 24).flat_map(|i| [light(i % 80, i / 80) as u8; 3]);
        Frame::new(80, 24, pixels.collect()).unwrap()
    }

    /// Follows the bar through pictures with the given copies, the bar one of
    /// them, and tells whether the copy that is left at last is taken for it.
    #[track_caller]
    fn is_taken_for_the_bar(copy: Place, seen: &[(&[Place], Place)]) -> bool {
        let point = |(x, y): Place| Point::new(x as f64, y as f64);
        let config = TemplateTrackerConfig::builder()
            .patch_radius(3)
            .search_radius(20)
            .build();
        let seed = point(seen[0].1);
        let mut tracker = TemplateTracker::new(&wall_with(seen[0].0), seed, config).unwrap();
        let mut track = Track::new(seed);
        for &(copies, bar) in &seen[1..] {
            let outcome = tracker.step(&wall_with(copies), &track, 1.0);
            let found =
                matches!(outcome, StepOutcome::Found { position, .. } if position == point(bar));
            assert!(found, "{outcome:?} and not {bar:?}");
            track = Track::new(point(bar));
        }
        let outcome = tracker.step(&wall_with(&[copy]), &track, 1.0);
        matches!(outcome, StepOutcome::Found { .. })
    }

    /// In the last picture the bar is found before the copy, which is further
    /// along the rows, so only an earlier picture tells the two apart: one in
    /// which the bar was well away from the copy's place.
    #[test]
    fn a_copy_of_the_bar_that_was_there_before_is_not_the_bar() {
        let bar = (20, 10);
        let (below, beside) = ((20, 17), (34, 17));
        assert!(!is_taken_for_the_bar(below, &[(&[bar, below], bar)]));
        assert!(is_taken_for_the_bar(below, &[(&[bar], bar)]));

        // The bar went 14 pixels, twice the size of a patch: far enough for that
        // picture to be kept beside the first one.
        let there = (34, 10);
        let copy_came = [(&[bar][..], bar), (&[there, below][..], there)];
        assert!(!is_taken_for_the_bar(below, &copy_came));
        let copy_went = [(&[bar, beside][..], bar), (&[there][..], there)];
        assert!(!is_taken_for_the_bar(beside, &copy_went));

        let not_so_far = (33, 10);
        let copy_came = [(&[bar][..], bar), (&[not_so_far, below][..], not_so_far)];
        assert!(is_taken_for_the_bar(below, &copy_came));
    }

    /// The more of the bar's way the kept pictures span, the surer it is that all
    /// of the plate was away from a place in one of them.
    #[test]
    fn a_copy_is_remembered_while_the_bar_goes_a_long_way() {
        let copy = (52, 17);
        let first = [(10, 10), copy];
        let later = [[(24, 10)], [(38, 10)], [(52, 10)], [(66, 10)]];
        let mut seen: Vec<(&[Place], Place)> = vec![(&first, first[0])];
        seen.extend(later.iter().map(|bar| (&bar[..], bar[0])));
        assert!(!is_taken_for_the_bar(copy, &seen[..4]));
        assert!(is_taken_for_the_bar(copy, &seen));
    }

    #[test]
    fn a_place_is_free_of_the_bar_from_a_patch_away() {
        assert_eq!(apart(&plain_config()), 7.0);
    }
}
