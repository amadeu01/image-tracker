//! Seed proposal: pick the moving plate from per-frame plate detections.
//!
//! Candidates are linked sample to sample (a sample is one `FrameDetections`
//! entry; the pre-pass may stride over many frames) by global nearest-
//! neighbour assignment. The speed gate is expressed in plate diameters per
//! elapsed frame and every link must also keep the plate size consistent, so
//! a head-sized circle never joins a plate track. Short occlusions are
//! bridged by merging tracks whose end and start are consistent in speed and
//! size.
//!
//! What counts is a stroke: a movement straight up or down that was seen from
//! sample to sample (see `stroke.rs`). A bar that rests for most of the clip
//! has one, while floor plates, rack hardware and a track that jumps from one
//! object to the next have none, however far apart their ends are. The bar
//! makes the longest strokes, and the reps of a set are about equally long, so
//! the first stroke comparable to the longest is the first rep. The proposal
//! sits where the same circle is first seen before it. No pixel scale is baked
//! in.
//!
//! `PlateCandidate::score` saturates and is only coarsely comparable across
//! frames, so confidence is derived from track length, persistence, vertical
//! travel and ambiguity, never from score differences.

use crate::geometry::Point;
use crate::lift::{
    classify_lift, LiftClassification, LiftClassifierConfig, TrackPoint, REST_SECONDS,
};
use crate::plate_finder::PlateCandidate;
use crate::stroke::strokes;

/// Plate candidates found in one frame.
#[derive(Debug, Clone, PartialEq)]
pub struct FrameDetections {
    pub frame_index: u64,
    pub candidates: Vec<PlateCandidate>,
}

/// A proposed seed for the tracker.
#[derive(Debug, Clone, PartialEq)]
pub struct SeedProposal {
    /// Where the bar rests before its first rep, or where it is first seen.
    pub frame_index: u64,
    /// Bar Point there (sleeve end when the track has one, else plate centre).
    pub position: Point,
    /// Median plate diameter over the track, from the detections.
    pub plate_diameter_px: f64,
    pub lift: LiftClassification,
    /// In `[0, 1]`.
    pub confidence: f64,
}

/// Thresholds for `propose_seed`, in plate-diameter units, fractions or
/// sample counts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SeedProposalConfig {
    link_gate_plates_per_frame: f64,
    size_ratio_tolerance: f64,
    merge_speed_gate_plates_per_frame: f64,
    merge_size_tolerance: f64,
    max_gap_samples: usize,
    merge_gap_samples: usize,
    min_track_points: usize,
    min_track_persistence: f64,
    min_stable_samples: usize,
    stable_window_samples: usize,
    min_relative_diameter: f64,
    min_vertical_travel_plates: f64,
    stroke_slack_plates: f64,
    max_step_fraction: f64,
    comparable_stroke_fraction: f64,
    max_jump_plates: f64,
    sleeve_end_min_fraction: f64,
    ambiguity_ratio: f64,
    full_confidence_points: usize,
    full_confidence_travel_plates: f64,
    frames_per_second: f64,
    lift_classifier: LiftClassifierConfig,
}

impl SeedProposalConfig {
    pub fn builder() -> SeedProposalConfigBuilder {
        SeedProposalConfigBuilder::default()
    }

    /// Initial values, to be tuned against labelled clips.
    pub fn default_config() -> Self {
        Self {
            link_gate_plates_per_frame: 0.12,
            size_ratio_tolerance: 0.3,
            merge_speed_gate_plates_per_frame: 0.2,
            merge_size_tolerance: 0.15,
            max_gap_samples: 3,
            merge_gap_samples: 10,
            min_track_points: 5,
            min_track_persistence: 0.5,
            min_stable_samples: 4,
            stable_window_samples: 6,
            min_relative_diameter: 0.6,
            min_vertical_travel_plates: 0.5,
            stroke_slack_plates: 0.1,
            max_step_fraction: 0.5,
            comparable_stroke_fraction: 0.75,
            max_jump_plates: 0.75,
            sleeve_end_min_fraction: 0.8,
            ambiguity_ratio: 0.5,
            full_confidence_points: 30,
            full_confidence_travel_plates: 2.0,
            frames_per_second: REFERENCE_FPS,
            lift_classifier: LiftClassifierConfig::default_config(),
        }
    }

    /// Max link distance per elapsed frame, in plate diameters.
    pub fn link_gate_plates_per_frame(&self) -> f64 {
        self.link_gate_plates_per_frame
    }
    /// Allowed relative diameter deviation when linking (0.3 = +-30%).
    pub fn size_ratio_tolerance(&self) -> f64 {
        self.size_ratio_tolerance
    }
    /// Max speed, in plate diameters per elapsed frame, for merging a track
    /// end to a later track start. Looser than the link gate: a fast drop is
    /// brief and speed estimates across a gap are the least reliable.
    pub fn merge_speed_gate_plates_per_frame(&self) -> f64 {
        self.merge_speed_gate_plates_per_frame
    }
    /// Allowed relative diameter deviation when merging. Tighter than the
    /// link tolerance so a smaller false circle cannot bridge a plate track.
    pub fn merge_size_tolerance(&self) -> f64 {
        self.merge_size_tolerance
    }
    /// Consecutive samples a track may miss and still be continued.
    pub fn max_gap_samples(&self) -> usize {
        self.max_gap_samples
    }
    /// Max samples between two tracks for them to be merged.
    pub fn merge_gap_samples(&self) -> usize {
        self.merge_gap_samples
    }
    /// Minimum linked detections for a track to count.
    pub fn min_track_points(&self) -> usize {
        self.min_track_points
    }
    /// Minimum fraction of the samples between a track's first and last
    /// point that must carry a detection, in `[0, 1]`. Sparse chains of
    /// unrelated false circles fall below it.
    pub fn min_track_persistence(&self) -> f64 {
        self.min_track_persistence
    }
    /// Samples that must be present inside a stability window.
    pub fn min_stable_samples(&self) -> usize {
        self.min_stable_samples
    }
    /// Length, in consecutive samples, of the stability window.
    pub fn stable_window_samples(&self) -> usize {
        self.stable_window_samples
    }
    /// Smallest median diameter, as a fraction of the largest moving
    /// track's, that may still be proposed.
    pub fn min_relative_diameter(&self) -> f64 {
        self.min_relative_diameter
    }
    /// Minimum length of a stroke, in plate diameters.
    pub fn min_vertical_travel_plates(&self) -> f64 {
        self.min_vertical_travel_plates
    }
    /// How far a circle may come back, in plate diameters, without ending
    /// its stroke: the jitter of the plate finder.
    pub fn stroke_slack_plates(&self) -> f64 {
        self.stroke_slack_plates
    }
    /// Largest part of a stroke that a single step may make up. Above it the
    /// circle was not seen on the way and may have changed objects.
    pub fn max_step_fraction(&self) -> f64 {
        self.max_step_fraction
    }
    /// Length, as a fraction of the longest stroke, from which a stroke
    /// counts as another rep of the same set.
    pub fn comparable_stroke_fraction(&self) -> f64 {
        self.comparable_stroke_fraction
    }
    /// Step, in plate diameters, above which a track is taken to have been on
    /// another object before.
    pub fn max_jump_plates(&self) -> f64 {
        self.max_jump_plates
    }
    /// Fraction of a track's samples that must carry a sleeve end for the
    /// sleeve end to be used as the track's point.
    pub fn sleeve_end_min_fraction(&self) -> f64 {
        self.sleeve_end_min_fraction
    }
    /// Travel of the best rival / travel of the proposed bar at or above which
    /// confidence drops. A rival moves in another place.
    pub fn ambiguity_ratio(&self) -> f64 {
        self.ambiguity_ratio
    }
    /// Track length at which the length term of confidence saturates.
    pub fn full_confidence_points(&self) -> usize {
        self.full_confidence_points
    }
    /// Vertical travel (plate diameters) at which the travel term saturates.
    pub fn full_confidence_travel_plates(&self) -> f64 {
        self.full_confidence_travel_plates
    }
    /// Frame rate of the clip the detections come from.
    pub fn frames_per_second(&self) -> f64 {
        self.frames_per_second
    }
    /// Classifier thresholds used on the linked track.
    pub fn lift_classifier(&self) -> LiftClassifierConfig {
        self.lift_classifier
    }
}

/// The frame rate at which the per-frame gates and the sample counts of
/// `SeedProposalConfig` are written.
const REFERENCE_FPS: f64 = 30.0;

impl SeedProposalConfig {
    /// The gates and counts for this clip's frame rate, so that they stand
    /// for the same speeds and times as at `REFERENCE_FPS`.
    fn at_frame_rate(mut self) -> Self {
        let faster = self.frames_per_second / REFERENCE_FPS;
        let samples = |n: usize| ((n as f64 * faster).round() as usize).max(1);
        self.link_gate_plates_per_frame /= faster;
        self.merge_speed_gate_plates_per_frame /= faster;
        self.max_gap_samples = samples(self.max_gap_samples);
        self.merge_gap_samples = samples(self.merge_gap_samples);
        self.stable_window_samples = samples(self.stable_window_samples);
        self.min_stable_samples = samples(self.min_stable_samples);
        self.full_confidence_points = samples(self.full_confidence_points);
        self
    }
}

/// Builder for [`SeedProposalConfig`], starting from the defaults.
#[derive(Debug, Clone, Copy)]
pub struct SeedProposalConfigBuilder {
    cfg: SeedProposalConfig,
}

impl Default for SeedProposalConfigBuilder {
    fn default() -> Self {
        Self {
            cfg: SeedProposalConfig::default_config(),
        }
    }
}

impl SeedProposalConfigBuilder {
    pub fn link_gate_plates_per_frame(mut self, v: f64) -> Self {
        self.cfg.link_gate_plates_per_frame = v;
        self
    }
    pub fn size_ratio_tolerance(mut self, v: f64) -> Self {
        self.cfg.size_ratio_tolerance = v;
        self
    }
    pub fn merge_speed_gate_plates_per_frame(mut self, v: f64) -> Self {
        self.cfg.merge_speed_gate_plates_per_frame = v;
        self
    }
    pub fn merge_size_tolerance(mut self, v: f64) -> Self {
        self.cfg.merge_size_tolerance = v;
        self
    }
    pub fn max_gap_samples(mut self, v: usize) -> Self {
        self.cfg.max_gap_samples = v;
        self
    }
    pub fn merge_gap_samples(mut self, v: usize) -> Self {
        self.cfg.merge_gap_samples = v;
        self
    }
    pub fn min_track_points(mut self, v: usize) -> Self {
        self.cfg.min_track_points = v;
        self
    }
    pub fn min_track_persistence(mut self, v: f64) -> Self {
        self.cfg.min_track_persistence = v;
        self
    }
    pub fn min_stable_samples(mut self, v: usize) -> Self {
        self.cfg.min_stable_samples = v;
        self
    }
    pub fn stable_window_samples(mut self, v: usize) -> Self {
        self.cfg.stable_window_samples = v;
        self
    }
    pub fn min_relative_diameter(mut self, v: f64) -> Self {
        self.cfg.min_relative_diameter = v;
        self
    }
    pub fn min_vertical_travel_plates(mut self, v: f64) -> Self {
        self.cfg.min_vertical_travel_plates = v;
        self
    }
    pub fn stroke_slack_plates(mut self, v: f64) -> Self {
        self.cfg.stroke_slack_plates = v;
        self
    }
    pub fn max_step_fraction(mut self, v: f64) -> Self {
        self.cfg.max_step_fraction = v;
        self
    }
    pub fn comparable_stroke_fraction(mut self, v: f64) -> Self {
        self.cfg.comparable_stroke_fraction = v;
        self
    }
    pub fn max_jump_plates(mut self, v: f64) -> Self {
        self.cfg.max_jump_plates = v;
        self
    }
    pub fn sleeve_end_min_fraction(mut self, v: f64) -> Self {
        self.cfg.sleeve_end_min_fraction = v;
        self
    }
    pub fn ambiguity_ratio(mut self, v: f64) -> Self {
        self.cfg.ambiguity_ratio = v;
        self
    }
    pub fn full_confidence_points(mut self, v: usize) -> Self {
        self.cfg.full_confidence_points = v;
        self
    }
    pub fn full_confidence_travel_plates(mut self, v: f64) -> Self {
        self.cfg.full_confidence_travel_plates = v;
        self
    }
    /// Frame rate of the clip; a rate that is no positive number is ignored.
    pub fn frames_per_second(mut self, v: f64) -> Self {
        if v.is_finite() && v > 0.0 {
            self.cfg.frames_per_second = v;
        }
        self
    }
    pub fn lift_classifier(mut self, v: LiftClassifierConfig) -> Self {
        self.cfg.lift_classifier = v;
        self
    }
    /// Builds the config; the stability window is clamped so that
    /// `1 <= min_stable_samples <= stable_window_samples`.
    pub fn build(self) -> SeedProposalConfig {
        let mut cfg = self.cfg;
        let defaults = SeedProposalConfig::default_config();
        if !(cfg.merge_speed_gate_plates_per_frame.is_finite()
            && cfg.merge_speed_gate_plates_per_frame > 0.0)
        {
            cfg.merge_speed_gate_plates_per_frame = defaults.merge_speed_gate_plates_per_frame;
        }
        if !(cfg.merge_size_tolerance.is_finite() && cfg.merge_size_tolerance > 0.0) {
            cfg.merge_size_tolerance = defaults.merge_size_tolerance;
        }
        cfg.min_track_persistence = if cfg.min_track_persistence.is_nan() {
            SeedProposalConfig::default_config().min_track_persistence
        } else {
            cfg.min_track_persistence.clamp(0.0, 1.0)
        };
        cfg.stable_window_samples = cfg.stable_window_samples.max(1);
        cfg.min_stable_samples = cfg.min_stable_samples.clamp(1, cfg.stable_window_samples);
        cfg
    }
}

/// One linked detection.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Linked {
    sample: usize,
    frame_index: u64,
    center: Point,
    sleeve: Option<Point>,
    diameter_px: f64,
}

type Track = Vec<Linked>;

fn finite_point(p: Point) -> bool {
    p.x.is_finite() && p.y.is_finite()
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(|a, b| a.total_cmp(b));
    let n = values.len();
    if n % 2 == 1 {
        values[n / 2]
    } else {
        (values[n / 2 - 1] + values[n / 2]) / 2.0
    }
}

/// Median diameter of the last few points of a track.
fn recent_diameter(track: &[Linked]) -> f64 {
    let tail = &track[track.len().saturating_sub(5)..];
    let mut d: Vec<f64> = tail.iter().map(|p| p.diameter_px).collect();
    median(&mut d)
}

fn size_consistent(diameter: f64, reference: f64, tolerance: f64) -> bool {
    (diameter / reference - 1.0).abs() <= tolerance
}

fn dist_plates(a: Point, b: Point, diameter: f64) -> f64 {
    ((a.x - b.x).powi(2) + (a.y - b.y).powi(2)).sqrt() / diameter
}

/// Valid samples, sorted by frame index with duplicate indices merged.
fn clean_samples(detections: &[FrameDetections]) -> Vec<(u64, Vec<&PlateCandidate>)> {
    let mut frames: Vec<&FrameDetections> = detections.iter().collect();
    frames.sort_by_key(|f| f.frame_index);
    let mut out: Vec<(u64, Vec<&PlateCandidate>)> = Vec::new();
    for f in frames {
        let valid = f
            .candidates
            .iter()
            .filter(|c| finite_point(c.center) && c.radius_px.is_finite() && c.radius_px > 0.0);
        match out.last_mut() {
            Some((idx, cs)) if *idx == f.frame_index => cs.extend(valid),
            _ => out.push((f.frame_index, valid.collect())),
        }
    }
    out
}

fn linked(sample: usize, frame_index: u64, c: &PlateCandidate) -> Linked {
    Linked {
        sample,
        frame_index,
        center: c.center,
        sleeve: c.sleeve_end.filter(|p| finite_point(*p)),
        diameter_px: c.radius_px * 2.0,
    }
}

/// Tracks of circles followed from sample to sample, occlusions not bridged.
fn link_samples(detections: &[FrameDetections], config: &SeedProposalConfig) -> Vec<Track> {
    let samples = clean_samples(detections);
    let mut tracks: Vec<Track> = Vec::new();
    for (s, (frame_index, cands)) in samples.iter().enumerate() {
        // All (track, candidate) pairs inside the gates, closest first.
        let mut pairs: Vec<(f64, usize, usize)> = Vec::new();
        for (ti, track) in tracks.iter().enumerate() {
            let last = track[track.len() - 1];
            if s - last.sample > config.max_gap_samples + 1 {
                continue;
            }
            let elapsed = frame_index.saturating_sub(last.frame_index);
            if elapsed == 0 {
                continue;
            }
            let reference = recent_diameter(track);
            for (ci, c) in cands.iter().enumerate() {
                if !size_consistent(c.radius_px * 2.0, reference, config.size_ratio_tolerance) {
                    continue;
                }
                let per_frame =
                    dist_plates(c.center, last.center, last.diameter_px) / elapsed as f64;
                if per_frame <= config.link_gate_plates_per_frame {
                    pairs.push((per_frame, ti, ci));
                }
            }
        }
        pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut track_taken = vec![false; tracks.len()];
        let mut cand_taken = vec![false; cands.len()];
        let make = |c: &PlateCandidate| linked(s, *frame_index, c);
        for (_, ti, ci) in pairs {
            if track_taken[ti] || cand_taken[ci] {
                continue;
            }
            track_taken[ti] = true;
            cand_taken[ci] = true;
            tracks[ti].push(make(cands[ci]));
        }
        for (ci, c) in cands.iter().enumerate() {
            if !cand_taken[ci] {
                tracks.push(vec![make(c)]);
            }
        }
    }
    tracks
}

/// Bridge occlusions: join a track's end to a later track's start when the
/// implied speed and the diameter are consistent (merge-only gates). Pairs are
/// taken cheapest first by combined speed and size deviation.
fn merge_tracks(tracks: Vec<Track>, config: &SeedProposalConfig) -> Vec<Track> {
    let n = tracks.len();
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by_key(|&i| tracks[i][0].sample);
    let starts: Vec<usize> = order.iter().map(|&i| tracks[i][0].sample).collect();

    let mut pairs: Vec<(f64, usize, usize)> = Vec::new();
    for a in 0..n {
        let end = tracks[a][tracks[a].len() - 1];
        let lo = starts.partition_point(|&s| s <= end.sample);
        for &b in order[lo..].iter() {
            let first = tracks[b][0];
            if first.sample - end.sample > config.merge_gap_samples {
                break;
            }
            let elapsed = first.frame_index.saturating_sub(end.frame_index);
            if elapsed == 0
                || !size_consistent(
                    first.diameter_px,
                    recent_diameter(&tracks[a]),
                    config.merge_size_tolerance,
                )
            {
                continue;
            }
            let per_frame = dist_plates(first.center, end.center, end.diameter_px) / elapsed as f64;
            if per_frame <= config.merge_speed_gate_plates_per_frame {
                // Cost normalised by each gate so speed and size weigh equally;
                // the best-fitting successor takes the slot, not the first.
                let size_dev = (first.diameter_px / recent_diameter(&tracks[a]) - 1.0).abs();
                let cost = per_frame / config.merge_speed_gate_plates_per_frame
                    + size_dev / config.merge_size_tolerance;
                pairs.push((cost, a, b));
            }
        }
    }
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut next: Vec<Option<usize>> = vec![None; n];
    let mut has_prev = vec![false; n];
    for (_, a, b) in pairs {
        if next[a].is_none() && !has_prev[b] {
            next[a] = Some(b);
            has_prev[b] = true;
        }
    }
    let mut slots: Vec<Option<Track>> = tracks.into_iter().map(Some).collect();
    let mut merged = Vec::new();
    for head in 0..n {
        if has_prev[head] {
            continue;
        }
        let mut chain = slots[head].take().unwrap_or_default();
        let mut cur = head;
        while let Some(nx) = next[cur] {
            chain.extend(slots[nx].take().unwrap_or_default());
            cur = nx;
        }
        merged.push(chain);
    }
    merged
}

/// One consistent bar point per track: the sleeve end only when most samples
/// carry one, otherwise always the plate centre.
fn use_sleeve(track: &[Linked], config: &SeedProposalConfig) -> bool {
    let with = track.iter().filter(|p| p.sleeve.is_some()).count();
    with as f64 >= config.sleeve_end_min_fraction * track.len() as f64
}

fn point_of(p: &Linked, sleeve: bool) -> Point {
    if sleeve {
        p.sleeve.unwrap_or(p.center)
    } else {
        p.center
    }
}

/// Index of the first sample starting a stable run, if any.
fn first_stable(track: &[Linked], config: &SeedProposalConfig) -> Option<usize> {
    for i in 0..track.len() {
        let end = track[i].sample + config.stable_window_samples;
        let window: Vec<&Linked> = track[i..].iter().take_while(|p| p.sample < end).collect();
        if window.len() < config.min_stable_samples {
            continue;
        }
        let mut d: Vec<f64> = window.iter().map(|p| p.diameter_px).collect();
        let m = median(&mut d);
        if window
            .iter()
            .all(|p| size_consistent(p.diameter_px, m, config.size_ratio_tolerance))
        {
            return Some(i);
        }
    }
    None
}

/// Detected points over samples spanned by a track, in `(0, 1]`.
fn persistence(track: &[Linked]) -> f64 {
    let span = track[track.len() - 1].sample - track[0].sample + 1;
    (track.len() as f64 / span as f64).min(1.0)
}

fn median_diameter(track: &[Linked]) -> f64 {
    let mut d: Vec<f64> = track.iter().map(|p| p.diameter_px).collect();
    median(&mut d)
}

/// A stroke of one track: the plate moved from `from` to `to`.
struct Movement {
    from: Linked,
    to: Linked,
    travel_px: f64,
    diameter_px: f64,
    /// Share of the samples of its track in which the circle was found.
    seen: f64,
}

impl Movement {
    /// Its length, counted only as far as the circle was really seen: a long
    /// way pieced together from sparse circles weighs less than a well-seen one.
    fn weight(&self) -> f64 {
        self.travel_px * self.seen
    }
}

/// The strokes of every track that is dense, steady and large enough to be
/// the bar's plate.
fn movements(tracks: &[Track], config: &SeedProposalConfig) -> Vec<Movement> {
    // Largest persistent circle, static ones included, so a head cannot become
    // the reference merely because the real plate sits still. Limitation: a
    // persistent static circle more than 1/min_relative_diameter times the
    // real plate would hide it.
    let mut largest_px = 0.0_f64;
    let mut found = Vec::new();
    for track in tracks {
        // Sporadic false circles chained across gaps are sparse; a real plate
        // is present most of the time.
        let seen = persistence(track);
        if seen < config.min_track_persistence {
            continue;
        }
        let Some(start) = first_stable(track, config) else {
            continue;
        };
        let track = &track[start..];
        if track.len() < config.min_track_points {
            continue;
        }
        let diameter_px = median_diameter(track);
        largest_px = largest_px.max(diameter_px);
        let heights: Vec<f64> = track.iter().map(|p| p.center.y).collect();
        let slack = config.stroke_slack_plates * diameter_px;
        found.extend(
            strokes(&heights, slack, config.max_step_fraction)
                .into_iter()
                .filter(|s| s.travel >= config.min_vertical_travel_plates * diameter_px)
                .map(|s| Movement {
                    from: track[s.start],
                    to: track[s.end],
                    travel_px: s.travel,
                    diameter_px,
                    seen,
                }),
        );
    }
    found.retain(|m| m.diameter_px >= config.min_relative_diameter * largest_px);
    found
}

/// The first movement about as long as the longest one, by weight.
fn first_rep<'a>(movements: &'a [Movement], config: &SeedProposalConfig) -> Option<&'a Movement> {
    let longest = movements.iter().map(Movement::weight).fold(0.0, f64::max);
    movements
        .iter()
        .filter(|m| m.weight() >= config.comparable_stroke_fraction * longest)
        .min_by(|a, b| {
            (a.from.frame_index.cmp(&b.from.frame_index)).then(b.travel_px.total_cmp(&a.travel_px))
        })
}

/// Whether both movements go between the same two places: another rep of the
/// same bar, or another ring of the same plate, and no rival.
fn same_place(a: &Movement, b: &Movement) -> bool {
    let ends = |m: &Movement| {
        let (from, to) = (m.from.center, m.to.center);
        if from.y < to.y {
            (from, to)
        } else {
            (to, from)
        }
    };
    let ((top_a, bottom_a), (top_b, bottom_b)) = (ends(a), ends(b));
    dist_plates(top_a, top_b, b.diameter_px) < 1.0
        && dist_plates(bottom_a, bottom_b, b.diameter_px) < 1.0
}

/// `track` from where the object of `movement` is first seen: back from the
/// movement without a jump, and then on to the first stable sample.
fn from_first_sight<'a>(
    track: &'a [Linked],
    movement: &Movement,
    config: &SeedProposalConfig,
) -> &'a [Linked] {
    let moves_at = track.partition_point(|p| p.sample < movement.from.sample);
    let without_a_jump = track[..=moves_at]
        .windows(2)
        .rev()
        .take_while(|w| {
            dist_plates(w[0].center, w[1].center, movement.diameter_px) <= config.max_jump_plates
        })
        .count();
    let seen = &track[moves_at - without_a_jump..];
    let stable = first_stable(seen, config).unwrap_or(0);
    &seen[stable.min(without_a_jump)..]
}

/// The plate at `from`, followed back in time through the circles: the nearest
/// one of its size, as long as it does not jump. The links do not serve here,
/// as two of them may share one plate and each miss a part of its way.
fn followed_back(
    samples: &[(u64, Vec<&PlateCandidate>)],
    from: &Linked,
    config: &SeedProposalConfig,
) -> Track {
    let mut back = vec![*from];
    for (sample, (frame_index, candidates)) in samples[..from.sample].iter().enumerate().rev() {
        let next = back[back.len() - 1];
        if next.sample - sample > config.merge_gap_samples {
            break;
        }
        let elapsed = (next.frame_index - frame_index) as f64;
        let reach = (config.link_gate_plates_per_frame * elapsed).min(config.max_jump_plates);
        let nearest = candidates
            .iter()
            .filter(|c| {
                size_consistent(
                    c.radius_px * 2.0,
                    from.diameter_px,
                    config.merge_size_tolerance,
                )
            })
            .map(|c| (dist_plates(c.center, next.center, from.diameter_px), c))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((distance, c)) = nearest {
            if distance <= reach {
                back.push(linked(sample, *frame_index, c));
            }
        }
    }
    back.reverse();
    back
}

/// Where on `track` to start following the plate: where it came to rest for
/// the last time before `movement`, so that the tracker does not have to
/// follow it out of the rack. Without such a rest, where it is first seen.
fn start_of_rest<'a>(
    track: &'a [Linked],
    movement: &Movement,
    config: &SeedProposalConfig,
) -> &'a Linked {
    let still = config.lift_classifier.deadlift_start_low_tolerance_plates() * movement.diameter_px;
    let at_height = |p: &&Linked| (p.center.y - movement.from.center.y).abs() <= still;
    let from = track.partition_point(|p| p.sample < movement.from.sample);
    let leaves = from + track[from..].iter().take_while(at_height).count();
    let Some(last) = track[..leaves].last() else {
        return &track[0];
    };
    let rest = track[..leaves]
        .iter()
        .rev()
        .take_while(|p| at_height(p) && (p.center.x - last.center.x).abs() <= still)
        .count();
    let first = &track[leaves - rest];
    let seconds = (last.frame_index - first.frame_index) as f64 / config.frames_per_second;
    if seconds >= REST_SECONDS {
        first
    } else {
        &track[0]
    }
}

/// Where to start following the bar that made `rep`: at the rest before the
/// first rep it can be followed back to. That may be an earlier rep than the
/// one it was found by.
fn start_of_set(
    samples: &[(u64, Vec<&PlateCandidate>)],
    track: &[Linked],
    rep: &Movement,
    config: &SeedProposalConfig,
) -> Linked {
    let mut way = followed_back(samples, &rep.from, config);
    let stable = first_stable(&way, config).unwrap_or(0).min(way.len() - 1);
    way.drain(..stable);
    if way[0].sample > track[0].sample {
        way = track.to_vec();
    } else {
        way.extend(track.iter().filter(|p| p.sample > rep.from.sample));
    }
    way.truncate(way.partition_point(|p| p.sample <= rep.to.sample));
    let ways = [way];
    let reps = movements(&ways, config);
    // Of rep size: far enough for a lift to be named by it.
    let first = reps
        .iter()
        .filter(|m| m.travel_px >= config.lift_classifier.squat_min_depth_plates() * m.diameter_px)
        .min_by_key(|m| m.from.sample);
    *start_of_rest(&ways[0], first.unwrap_or(rep), config)
}

/// Propose the seed for tracking: where the moving plate rests before its
/// first rep. The lift is read from the whole track, from its first sight.
///
/// Returns `None` when no track was seen moving far enough, so a static floor
/// plate or rack hardware is never proposed.
pub fn propose_seed(
    detections: &[FrameDetections],
    config: &SeedProposalConfig,
) -> Option<SeedProposal> {
    let config = &config.at_frame_rate();
    let tracks = link_samples(detections, config);
    let found = movements(&tracks, config);
    let rep = first_rep(&found, config)?;
    let rival_travel_px = found
        .iter()
        .filter(|m| !same_place(m, rep))
        .map(|m| m.travel_px)
        .fold(0.0, f64::max);
    // Travel scale: the largest moving diameter.
    let scale = found.iter().map(|m| m.diameter_px).fold(0.0, f64::max);

    // Occlusions are bridged only now: strokes must not contain a bridge.
    let bridged = merge_tracks(tracks, config);
    let whole = bridged.iter().find(|t| t.contains(&rep.from))?;
    let track = from_first_sight(whole, rep, config);
    let sleeve = use_sleeve(track, config);
    let points: Vec<TrackPoint> = track
        .iter()
        .map(|p| TrackPoint {
            frame_index: p.frame_index,
            t_seconds: p.frame_index as f64 / config.frames_per_second,
            position: point_of(p, sleeve),
            plate_diameter_px: p.diameter_px,
        })
        .collect();
    let lift = classify_lift(&points, &config.lift_classifier);

    let length_term = (track.len() as f64 / config.full_confidence_points.max(1) as f64).min(1.0);
    let travel_term = (rep.travel_px / scale / config.full_confidence_travel_plates).min(1.0);
    let mut confidence = 0.4 * length_term + 0.4 * travel_term + 0.2 * persistence(track);
    let ratio = rival_travel_px / rep.travel_px;
    if ratio >= config.ambiguity_ratio {
        confidence *= 1.0 - 0.5 * ratio.min(1.0);
    }

    let seed = start_of_set(&clean_samples(detections), track, rep, config);
    Some(SeedProposal {
        frame_index: seed.frame_index,
        position: point_of(&seed, sleeve),
        plate_diameter_px: rep.diameter_px,
        lift,
        confidence: confidence.clamp(0.0, 1.0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lift::LiftType;

    const R: f64 = 60.0;
    const D: f64 = 120.0;

    fn cand(x: f64, y: f64, radius: f64) -> PlateCandidate {
        PlateCandidate {
            center: Point::new(x, y),
            radius_px: radius,
            sleeve_end: None,
            score: 1.0,
        }
    }

    fn frame(i: u64, candidates: Vec<PlateCandidate>) -> FrameDetections {
        FrameDetections {
            frame_index: i,
            candidates,
        }
    }

    /// Bar y (image coords) at the start of a lift.
    const Y0: f64 = 900.0;

    /// Plate rising `rise` plate diameters over `n` samples, `stride` frames
    /// apart, starting at frame `start`.
    fn rising_strided(
        start: u64,
        n: u64,
        stride: u64,
        rise: f64,
        radius: f64,
    ) -> Vec<(u64, PlateCandidate)> {
        let d = radius * 2.0;
        (0..n)
            .map(|k| {
                let y = Y0 - rise * d * k as f64 / (n - 1) as f64;
                (start + k * stride, cand(300.0, y, radius))
            })
            .collect()
    }

    fn rising(start: u64, n: u64, rise: f64) -> Vec<(u64, PlateCandidate)> {
        rising_strided(start, n, 1, rise, R)
    }

    fn to_frames(v: Vec<(u64, PlateCandidate)>) -> Vec<FrameDetections> {
        v.into_iter().map(|(i, c)| frame(i, vec![c])).collect()
    }

    fn cfg() -> SeedProposalConfig {
        SeedProposalConfig::default_config()
    }

    /// The same clip after the bar rested where it is first seen, which is
    /// what makes a rise a deadlift.
    fn rested(dets: Vec<FrameDetections>) -> Vec<FrameDetections> {
        let stride = dets[1].frame_index - dets[0].frame_index;
        let still = 32 / stride + 1;
        let rest = (0..still).map(|i| frame(i * stride, dets[0].candidates.clone()));
        let later = dets
            .iter()
            .map(|f| frame(f.frame_index + still * stride, f.candidates.clone()));
        rest.chain(later).collect()
    }

    #[test]
    fn static_plate_present_in_every_frame_is_never_proposed() {
        let dets: Vec<_> = (0..60)
            .map(|i| frame(i, vec![cand(500.0, 800.0, R)]))
            .collect();
        assert!(propose_seed(&dets, &cfg()).is_none());
    }

    #[test]
    fn proposal_frame_is_within_a_small_bound_of_the_first_stable_detection() {
        let mut dets: Vec<_> = (0..100).map(|i| frame(i, vec![])).collect();
        dets.extend(to_frames(rising(100, 40, 3.0)));
        let p = propose_seed(&dets, &cfg()).unwrap();
        let window = cfg().stable_window_samples() as u64;
        assert!(p.frame_index >= 100);
        assert!(p.frame_index <= 100 + 2 * window, "got {}", p.frame_index);
    }

    #[test]
    fn no_plates_anywhere_returns_none() {
        let dets: Vec<_> = (0..50).map(|i| frame(i, vec![])).collect();
        assert!(propose_seed(&dets, &cfg()).is_none());
    }

    #[test]
    fn empty_detection_list_returns_none() {
        assert!(propose_seed(&[], &cfg()).is_none());
    }

    #[test]
    fn proposal_carries_lift_classification_from_the_linked_track() {
        let p = propose_seed(&rested(to_frames(rising(0, 40, 3.0))), &cfg()).unwrap();
        assert_eq!(p.lift.lift, LiftType::Deadlift);
        assert!((0.0..=1.0).contains(&p.confidence));
    }

    #[test]
    fn plate_diameter_comes_from_the_detections_not_a_constant() {
        for radius in [40.0, 90.0] {
            let dets = to_frames(rising_strided(0, 40, 1, 3.0, radius));
            let p = propose_seed(&dets, &cfg()).unwrap();
            assert!((p.plate_diameter_px - radius * 2.0).abs() < 1e-9);
        }
    }

    #[test]
    fn moving_bar_wins_over_static_floor_plate() {
        let dets: Vec<_> = rising(0, 40, 3.0)
            .into_iter()
            .map(|(i, c)| frame(i, vec![cand(900.0, 1000.0, 70.0), c]))
            .collect();
        let p = propose_seed(&dets, &cfg()).unwrap();
        assert!((p.position.x - 300.0).abs() < 1e-9);
    }

    #[test]
    fn detection_gap_in_the_middle_keeps_one_full_range_track() {
        // Rise of 1.6 plates: each half alone (0.8) is not a deadlift, the
        // whole track is.
        let dets: Vec<_> = rising(0, 40, 1.6)
            .into_iter()
            .filter(|(i, _)| !(18..22).contains(i))
            .map(|(i, c)| frame(i, vec![c]))
            .collect();
        let p = propose_seed(&rested(dets), &cfg()).unwrap();
        assert_eq!(p.frame_index, 0);
        assert_eq!(p.lift.lift, LiftType::Deadlift);
    }

    #[test]
    fn sleeve_end_is_preferred_as_position() {
        let dets: Vec<_> = rising(0, 40, 3.0)
            .into_iter()
            .map(|(i, mut c)| {
                c.sleeve_end = Some(Point::new(c.center.x + 5.0, c.center.y));
                frame(i, vec![c])
            })
            .collect();
        let p = propose_seed(&dets, &cfg()).unwrap();
        assert!((p.position.x - 305.0).abs() < 1e-9);
    }

    #[test]
    fn candidate_steal_goes_to_the_closest_candidate() {
        // Samples 4 frames apart, bar moves 0.05 plate per sample. At sample 1
        // a wrong candidate X (0.3 plate away, listed first) competes with the
        // true continuation Y. Y must win, so the track starts at frame 0.
        let bar = rising_strided(0, 30, 4, 1.5, R);
        let dets: Vec<_> = bar
            .into_iter()
            .enumerate()
            .map(|(k, (i, c))| {
                let mut cs = vec![];
                if k == 1 {
                    cs.push(cand(c.center.x + 0.3 * D, c.center.y, R));
                }
                cs.push(c);
                frame(i, cs)
            })
            .collect();
        let p = propose_seed(&dets, &cfg()).unwrap();
        assert_eq!(p.frame_index, 0);
        assert!((p.position.x - 300.0).abs() < 1e-9);
    }

    #[test]
    fn head_sized_circle_does_not_link_to_a_plate_track() {
        // From frame 1 on, a head-sized circle sits 0.05 plate above the bar
        // and is listed first.
        let dets: Vec<_> = rising(0, 40, 3.0)
            .into_iter()
            .map(|(i, c)| {
                let mut cs = vec![];
                if i >= 1 {
                    let y = Y0 - 0.3 * (Y0 - c.center.y) - 0.05 * D;
                    cs.push(cand(c.center.x, y, R / 2.0));
                }
                cs.push(c);
                frame(i, cs)
            })
            .collect();
        let p = propose_seed(&dets, &cfg()).unwrap();
        assert!((p.plate_diameter_px - D).abs() < 1e-9);
        assert_eq!(p.frame_index, 0);
    }

    #[test]
    fn deadlift_plate_still_for_many_samples_then_rising_is_proposed_in_the_still_stretch() {
        // Documented behaviour: the proposal is the first stable detection of
        // the CHOSEN moving track. The plate is still for 40 samples and
        // then rises, so the proposal lies in the still stretch (or at the
        // lift start), never on the static floor plate.
        let mut bar: Vec<(u64, PlateCandidate)> =
            (0..40).map(|i| (i, cand(300.0, Y0, R))).collect();
        bar.extend(rising(40, 40, 3.0));
        let dets: Vec<_> = bar
            .into_iter()
            .map(|(i, c)| frame(i, vec![cand(900.0, 1000.0, 70.0), c]))
            .collect();
        let p = propose_seed(&dets, &cfg()).unwrap();
        assert!(p.frame_index <= 40, "got {}", p.frame_index);
        assert!((p.position.x - 300.0).abs() < 1e-9);
        assert_eq!(p.lift.lift, LiftType::Deadlift);
    }

    fn jitter_plate(i: u64, sleeve_every: Option<u64>) -> PlateCandidate {
        let s = if i.is_multiple_of(2) { 1.0 } else { -1.0 };
        let mut c = cand(500.0 + s * 2.0, 800.0 + s * 0.1 * D, R * (1.0 + s * 0.05));
        if let Some(n) = sleeve_every {
            if i.is_multiple_of(n) {
                c.sleeve_end = Some(Point::new(500.0, 800.0 + 0.6 * D));
            }
        }
        c
    }

    #[test]
    fn jittery_static_plate_is_never_proposed() {
        let dets: Vec<_> = (0..80)
            .map(|i| frame(i, vec![jitter_plate(i, None)]))
            .collect();
        assert!(propose_seed(&dets, &cfg()).is_none());
    }

    #[test]
    fn static_plate_with_intermittent_sleeve_end_is_never_proposed() {
        let dets: Vec<_> = (0..80)
            .map(|i| frame(i, vec![jitter_plate(i, Some(2))]))
            .collect();
        assert!(propose_seed(&dets, &cfg()).is_none());
    }

    #[test]
    fn squat_wobble_then_set_includes_the_walkout_in_the_track() {
        // Documented behaviour: unrack/walk-out wobble that links into the
        // same track is included, so the proposal is at the first stable
        // sample of the wobble, not at the start of the set. The lift is
        // still classified from the whole track.
        let mut pts: Vec<(u64, PlateCandidate)> = (0..12u64)
            .map(|i| {
                let w = if i.is_multiple_of(2) { 0.03 } else { -0.03 };
                (i, cand(300.0, Y0 + w * D, R))
            })
            .collect();
        for k in 0..60u64 {
            // Down 1.3 plates over 30 frames, then back up.
            let t = if k < 30 { k } else { 60 - k } as f64 / 30.0;
            pts.push((12 + k, cand(300.0, Y0 + 1.3 * t * D, R)));
        }
        let p = propose_seed(&to_frames(pts), &cfg()).unwrap();
        assert!(p.frame_index < 12, "got {}", p.frame_index);
        assert_eq!(p.lift.lift, LiftType::Squat);
    }

    /// 40-sample rise of 1.8 plates with `gap` empty samples starting at 17.
    fn rise_with_empty_gap(gap: u64) -> Vec<FrameDetections> {
        rising(0, 40, 1.8)
            .into_iter()
            .map(|(i, c)| {
                if (17..17 + gap).contains(&i) {
                    frame(i, vec![])
                } else {
                    frame(i, vec![c])
                }
            })
            .collect()
    }

    #[test]
    fn gap_longer_than_max_gap_is_merged_when_consistent() {
        let p = propose_seed(&rested(rise_with_empty_gap(6)), &cfg()).unwrap();
        assert_eq!(p.frame_index, 0);
        assert_eq!(p.lift.lift, LiftType::Deadlift);
    }

    #[test]
    fn gap_with_inconsistent_motion_is_not_merged() {
        let dets: Vec<_> = rising(0, 40, 1.8)
            .into_iter()
            .map(|(i, mut c)| {
                if (17..23).contains(&i) {
                    return frame(i, vec![]);
                }
                if i >= 23 {
                    c.center.x += 2.0 * D;
                }
                frame(i, vec![c])
            })
            .collect();
        let p = propose_seed(&dets, &cfg()).unwrap();
        assert_ne!(p.lift.lift, LiftType::Deadlift);
    }

    #[test]
    fn stride_of_eight_frames_still_links_a_real_bar() {
        // 0.05 plate per frame, sampled every 8 frames.
        let dets = to_frames(rising_strided(0, 9, 8, 3.2, R));
        let p = propose_seed(&rested(dets), &cfg()).unwrap();
        assert_eq!(p.frame_index, 0);
        assert_eq!(p.lift.lift, LiftType::Deadlift);
    }

    #[test]
    fn confidence_is_lower_for_short_or_ambiguous_tracks_than_for_a_long_clean_one() {
        let clean = propose_seed(&to_frames(rising(0, 60, 3.0)), &cfg()).unwrap();
        let short = propose_seed(&to_frames(rising(0, 8, 0.8)), &cfg()).unwrap();
        let ambiguous_dets: Vec<_> = rising(0, 60, 3.0)
            .into_iter()
            .map(|(i, c)| {
                let other = cand(700.0, c.center.y + 50.0, R);
                frame(i, vec![c, other])
            })
            .collect();
        let ambiguous = propose_seed(&ambiguous_dets, &cfg()).unwrap();
        assert!(short.confidence < clean.confidence);
        assert!(ambiguous.confidence < clean.confidence);
        for p in [&clean, &short, &ambiguous] {
            assert!((0.0..=1.0).contains(&p.confidence));
        }
    }

    #[test]
    fn nan_zero_negative_radius_and_unsorted_or_duplicate_frame_index_do_not_panic() {
        let mut dets = to_frames(rising(0, 30, 3.0));
        dets.reverse();
        dets.push(frame(5, vec![cand(300.0, Y0, R)]));
        dets.push(frame(
            7,
            vec![
                cand(f64::NAN, 100.0, R),
                cand(100.0, f64::NAN, R),
                cand(100.0, 100.0, f64::NAN),
                cand(100.0, 100.0, 0.0),
                cand(100.0, 100.0, -5.0),
                cand(f64::INFINITY, 100.0, R),
            ],
        ));
        let _ = propose_seed(&dets, &cfg());
        let all_bad = vec![frame(0, vec![cand(f64::NAN, f64::NAN, f64::NAN)]); 10];
        assert!(propose_seed(&all_bad, &cfg()).is_none());
    }

    /// Plate (D=120) and a second circle of radius `r2` rising together in
    /// the same frames; the circle moves `px2` pixels, the plate `px1`.
    fn plate_and_circle(px1: f64, r2: f64, px2: f64) -> Vec<FrameDetections> {
        (0..40u64)
            .map(|i| {
                let t = i as f64 / 39.0;
                frame(
                    i,
                    vec![
                        cand(300.0, Y0 - t * px1, R),
                        cand(380.0, Y0 - 200.0 - t * px2, r2),
                    ],
                )
            })
            .collect()
    }

    #[test]
    fn head_circle_moving_with_the_bar_does_not_outrank_the_plate() {
        // Head D=50 moves the same 120 px = 2.4 head diameters.
        let p = propose_seed(&plate_and_circle(D, 25.0, D), &cfg()).unwrap();
        assert!((p.plate_diameter_px - D).abs() < 1e-9);
        assert!((p.position.x - 300.0).abs() < 1e-9);
    }

    #[test]
    fn smaller_moving_circle_never_wins_over_a_larger_moving_one() {
        // Circle D=60 (0.5 of the plate) moves further in pixels.
        let p = propose_seed(&plate_and_circle(100.0, 30.0, 150.0), &cfg()).unwrap();
        assert!((p.plate_diameter_px - D).abs() < 1e-9);
        assert!((p.position.x - 300.0).abs() < 1e-9);
    }

    #[test]
    fn ambiguity_uses_the_shared_scale() {
        // Documented: tracks are ranked by pixel range over one shared scale
        // (the largest moving diameter). A much smaller moving circle is not a
        // competitor, so it must not lower confidence; a comparable-size
        // circle with the same travel is, and does.
        let alone = propose_seed(&to_frames(rising(0, 40, 1.0)), &cfg()).unwrap();
        let with_head = propose_seed(&plate_and_circle(D, 25.0, D), &cfg()).unwrap();
        assert!((with_head.confidence - alone.confidence).abs() < 1e-9);
        let rival = propose_seed(&plate_and_circle(D, 50.0, 0.9 * D), &cfg()).unwrap();
        assert!(rival.confidence < alone.confidence);
        assert!((rival.plate_diameter_px - D).abs() < 1e-9);
    }

    #[test]
    fn zero_stable_window_is_clamped_or_rejected() {
        let c = SeedProposalConfig::builder()
            .stable_window_samples(0)
            .min_stable_samples(0)
            .build();
        assert!(c.stable_window_samples() >= 1);
        assert!(c.min_stable_samples() >= 1);
        assert!(c.min_stable_samples() <= c.stable_window_samples());
        let _ = propose_seed(&to_frames(rising(0, 40, 3.0)), &c);
        let c = SeedProposalConfig::builder()
            .stable_window_samples(2)
            .min_stable_samples(9)
            .build();
        assert!(c.min_stable_samples() <= c.stable_window_samples());
    }

    /// Persistent plate at x=100 plus a sporadic chain of same-size circles at
    /// x=330 hopping vertically (the v7 shape): stride 4 frames, 90 samples.
    fn persistent_plate_and_false_chain(
        plate_rise: f64,
        plate_every: impl Fn(u64) -> bool,
    ) -> Vec<FrameDetections> {
        plate_and_false_chain_of_radius(plate_rise, plate_every, R)
    }

    fn plate_and_false_chain_of_radius(
        plate_rise: f64,
        plate_every: impl Fn(u64) -> bool,
        chain_radius: f64,
    ) -> Vec<FrameDetections> {
        // A short static burst (so a stability window exists), then sparse
        // detections hopping vertically; gaps alternate link / merge sized.
        let hops = [630.0, 460.0, 434.0, 795.0];
        let mut chain_samples: Vec<(u64, f64)> = (0..4).map(|s| (s, 795.0)).collect();
        let mut s = 8u64;
        let mut k = 0usize;
        while s < 90 && chain_samples.len() < 15 {
            chain_samples.push((s, hops[k % hops.len()]));
            s += if k.is_multiple_of(2) { 4 } else { 7 };
            k += 1;
        }
        (0..90u64)
            .map(|s| {
                let mut cands = Vec::new();
                if plate_every(s) {
                    let y = Y0 - plate_rise * D * s as f64 / 89.0;
                    cands.push(cand(100.0, y, R));
                }
                if let Some((_, y)) = chain_samples.iter().find(|(cs, _)| *cs == s) {
                    cands.push(cand(330.0, *y, chain_radius));
                }
                frame(s * 4, cands)
            })
            .collect()
    }

    #[test]
    fn sporadic_false_chain_with_large_vertical_range_never_beats_a_persistent_plate() {
        let dets = persistent_plate_and_false_chain(1.0, |_| true);
        let p = propose_seed(&dets, &cfg()).expect("persistent plate proposed");
        assert!(
            (p.position.x - 100.0).abs() < 1.0,
            "followed x={}",
            p.position.x
        );
        assert!((p.plate_diameter_px - D).abs() < 1e-9);
        let plate_only: Vec<_> = dets
            .iter()
            .map(|f| {
                frame(
                    f.frame_index,
                    f.candidates
                        .iter()
                        .filter(|c| c.center.x < 200.0)
                        .cloned()
                        .collect(),
                )
            })
            .collect();
        let alone = propose_seed(&plate_only, &cfg()).unwrap();
        assert_eq!(p.lift.lift, alone.lift.lift);
        assert_eq!(p.frame_index, alone.frame_index);
    }

    /// Plate rising 1.5 plates over 100 samples (stride 4). Samples whose
    /// index modulo 20 is in `absent` keep their frame but carry NO
    /// candidates, as the production pre-pass emits for no-plate frames.
    fn plate_with_absent_samples(absent: &[u64]) -> Vec<FrameDetections> {
        rising_strided(0, 100, 4, 1.5, R)
            .into_iter()
            .enumerate()
            .map(|(k, (i, c))| {
                if absent.contains(&(k as u64 % 20)) {
                    frame(i, vec![])
                } else {
                    frame(i, vec![c])
                }
            })
            .collect()
    }

    /// 11 of 20 present (persistence 0.55), gaps of at most 3 samples.
    const ABSENT_55: [u64; 9] = [3, 4, 5, 9, 10, 11, 15, 16, 17];
    /// 9 of 20 present (persistence 0.45), gaps of at most 3 samples.
    const ABSENT_45: [u64; 11] = [2, 3, 4, 6, 7, 8, 10, 11, 12, 14, 15];

    #[test]
    fn plate_occluded_thirty_percent_of_samples_is_still_proposed() {
        // Runs of 3 empty samples, 30% of all samples: persistence 0.7.
        let dets = plate_with_absent_samples(&[2, 3, 4, 12, 13, 14]);
        assert_eq!(dets.iter().filter(|f| f.candidates.is_empty()).count(), 30);
        let p = propose_seed(&dets, &cfg()).expect("70% persistent plate survives");
        assert!((p.position.x - 300.0).abs() < 1.0);
        assert!((p.plate_diameter_px - D).abs() < 1e-9);
        assert!(p.frame_index < 100, "got {}", p.frame_index);
    }

    #[test]
    fn plate_occluded_sixty_percent_is_dropped_by_the_persistence_filter() {
        // Boundary of the default 0.5: 0.55 survives, 0.45 is dropped.
        let kept = plate_with_absent_samples(&ABSENT_55);
        assert!(propose_seed(&kept, &cfg()).is_some());
        let dropped = plate_with_absent_samples(&ABSENT_45);
        assert!(propose_seed(&dropped, &cfg()).is_none());
        // The filter, not the gaps, decides: a lower threshold keeps it.
        let lenient = SeedProposalConfig::builder()
            .min_track_persistence(0.4)
            .build();
        assert!(propose_seed(&dropped, &lenient).is_some());
        // And a stricter one drops the 0.55 plate.
        let strict = SeedProposalConfig::builder()
            .min_track_persistence(0.6)
            .build();
        assert!(propose_seed(&kept, &strict).is_none());
    }

    #[test]
    fn min_track_persistence_clamps_and_rejects_nan() {
        assert_eq!(cfg().min_track_persistence(), 0.5);
        let hi = SeedProposalConfig::builder()
            .min_track_persistence(7.0)
            .build();
        assert_eq!(hi.min_track_persistence(), 1.0);
        let lo = SeedProposalConfig::builder()
            .min_track_persistence(-1.0)
            .build();
        assert_eq!(lo.min_track_persistence(), 0.0);
        let nan = SeedProposalConfig::builder()
            .min_track_persistence(f64::NAN)
            .build();
        assert_eq!(nan.min_track_persistence(), 0.5);
    }

    #[test]
    fn persistence_filter_runs_before_ranking_not_after() {
        // Persistent plate barely moves (static test fails); the chain has
        // huge range. The chain must not be proposed either way.
        let dets = persistent_plate_and_false_chain(0.2, |_| true);
        if let Some(p) = propose_seed(&dets, &cfg()) {
            assert!(
                (p.position.x - 100.0).abs() < 1.0,
                "chain proposed at x={}",
                p.position.x
            );
        }
    }

    #[test]
    fn persistence_filter_runs_before_the_shared_scale() {
        // A sparse chain of circles 1.8x the plate's diameter (persistence
        // ~0.2, huge range). If it were allowed to set the shared scale the
        // plate (0.55 of it) would fall under min_relative_diameter.
        let dets = plate_and_false_chain_of_radius(1.0, |_| true, 1.8 * R);
        let p = propose_seed(&dets, &cfg()).expect("plate proposed, chain ignored");
        assert!((p.position.x - 100.0).abs() < 1.0, "x={}", p.position.x);
        assert!((p.plate_diameter_px - D).abs() < 1e-9);
    }

    /// Plate standing on the floor for 30 samples, then a first lift step of
    /// 0.14 plate/frame between two samples (stride 4), then a slow rise of
    /// 1.5 plates. A smaller circle chain (0.72 of the plate) starts beside
    /// the floor position after the break and would take the merge slot.
    fn plate_with_fast_first_step() -> Vec<FrameDetections> {
        let step = 0.14 * 4.0 * D;
        let mut dets = Vec::new();
        for k in 0..70u64 {
            let y = if k < 30 {
                Y0
            } else {
                Y0 - step - 1.5 * D * (k - 30) as f64 / 39.0
            };
            let mut cs = vec![cand(300.0, y, R)];
            if k >= 35 {
                cs.push(cand(300.0 + 0.6 * D, Y0, 0.72 * R));
            }
            dets.push(frame(k * 4, cs));
        }
        dets
    }

    #[test]
    fn plate_step_above_link_gate_at_lift_start_is_still_one_track() {
        let p = propose_seed(&plate_with_fast_first_step(), &cfg()).expect("proposed");
        assert_eq!(p.frame_index, 0, "proposal must start at the first sample");
        assert!((p.position.x - 300.0).abs() < 1e-9);
        assert!((p.plate_diameter_px - D).abs() < 1e-9);
        assert_eq!(p.lift.lift, LiftType::Deadlift);
    }

    fn linked(sample: usize, x: f64, y: f64, d: f64) -> Linked {
        Linked {
            sample,
            frame_index: sample as u64,
            center: Point::new(x, y),
            sleeve: None,
            diameter_px: d,
        }
    }

    #[test]
    fn merge_prefers_the_closest_size_and_speed_successor() {
        let head: Track = (0..5).map(|s| linked(s, 300.0, Y0, D)).collect();
        // Slower but 12% larger: cost 0.05 + 0.8.
        let near_slow: Track = (6..9)
            .map(|s| linked(s, 300.0, Y0 - 1.2, D * 1.12))
            .collect();
        // Faster (0.1 plate/frame) but the exact size: cost 0.5.
        let best: Track = (6..9).map(|s| linked(s, 300.0, Y0 - 24.0, D)).collect();
        let merged = merge_tracks(vec![head, near_slow, best], &cfg());
        let joined = merged.iter().find(|t| t.len() == 8).expect("one join");
        assert!((joined[5].diameter_px - D).abs() < 1e-9, "wrong successor");
        assert_eq!(merged.len(), 2);
    }

    /// Linking and then merging, as `propose_seed` does.
    fn link_tracks(detections: &[FrameDetections], config: &SeedProposalConfig) -> Vec<Track> {
        merge_tracks(link_samples(detections, config), config)
    }

    #[test]
    fn merge_only_gates_do_not_loosen_linking() {
        // Two stretches 0.14 plate/frame apart on consecutive samples.
        let dets: Vec<_> = (0..8u64)
            .map(|k| {
                let y = if k < 4 { Y0 } else { Y0 - 0.14 * 4.0 * D };
                frame(k * 4, vec![cand(300.0, y, R)])
            })
            .collect();
        // Merge disabled: only linking happens, and it must not bridge.
        let link_only = SeedProposalConfig::builder().merge_gap_samples(0).build();
        assert_eq!(link_tracks(&dets, &link_only).len(), 2);
        // Default merge bridges the short gap with its looser gate.
        let merged = link_tracks(&dets, &cfg());
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].len(), 8);
    }

    #[test]
    fn merge_gate_fields_reject_nan_and_non_positive() {
        let d = SeedProposalConfig::default_config();
        assert_eq!(d.merge_speed_gate_plates_per_frame(), 0.2);
        assert_eq!(d.merge_size_tolerance(), 0.15);
        for bad in [f64::NAN, 0.0, -1.0, f64::INFINITY] {
            let c = SeedProposalConfig::builder()
                .merge_speed_gate_plates_per_frame(bad)
                .merge_size_tolerance(bad)
                .build();
            assert_eq!(c.merge_speed_gate_plates_per_frame(), 0.2);
            assert_eq!(c.merge_size_tolerance(), 0.15);
        }
        let ok = SeedProposalConfig::builder()
            .merge_speed_gate_plates_per_frame(0.3)
            .merge_size_tolerance(0.1)
            .build();
        assert_eq!(ok.merge_speed_gate_plates_per_frame(), 0.3);
        assert_eq!(ok.merge_size_tolerance(), 0.1);
    }

    #[test]
    fn only_a_head_sized_circle_moves_while_the_plate_is_static_is_not_proposed_as_the_bar() {
        // A static plate-sized circle in every sample plus a head-sized one
        // (0.4x the plate) moving a lot elsewhere: no moving plate-sized
        // track exists, so nothing should be proposed.
        let head = rising_strided(0, 40, 1, 3.0, 0.4 * R);
        let dets: Vec<_> = head
            .into_iter()
            .map(|(i, h)| frame(i, vec![cand(500.0, 800.0, R), h]))
            .collect();
        assert!(propose_seed(&dets, &cfg()).is_none());
    }

    fn plate_and_static_ring(ring_radius_factor: f64) -> Vec<FrameDetections> {
        let plate = rising_strided(0, 40, 1, 3.0, R);
        plate
            .into_iter()
            .map(|(i, p)| frame(i, vec![cand(500.0, 800.0, R * ring_radius_factor), p]))
            .collect()
    }

    #[test]
    fn a_large_static_ring_does_not_erase_a_real_moving_plate() {
        // Static ring 1.4x the plate, persistent in every sample.
        let p =
            propose_seed(&plate_and_static_ring(1.4), &cfg()).expect("moving plate still proposed");
        assert!((p.plate_diameter_px - 2.0 * R).abs() < 1.0);
    }

    #[test]
    fn static_ring_just_inside_the_relative_diameter_bound_keeps_the_plate() {
        // 1 / 0.6 = 1.667: a ring 1.6x the plate leaves the plate at 0.625.
        assert!(propose_seed(&plate_and_static_ring(1.6), &cfg()).is_some());
    }

    #[test]
    fn static_ring_beyond_the_relative_diameter_bound_hides_the_plate() {
        // Documented limitation: a ring 1.8x the plate (plate = 0.556 < 0.6)
        // makes the plate "too small"; nothing is proposed rather than a
        // wrong bar.
        assert!(propose_seed(&plate_and_static_ring(1.8), &cfg()).is_none());
    }

    #[test]
    fn a_clip_is_read_the_same_at_any_frame_rate() {
        // A rest of 2 s, then a pull of 3 plates in 2 s with the plate not
        // found for 0.8 s of it, sampled every 4th frame.
        let clip = |fps: f64| -> Vec<FrameDetections> {
            (0..(4.0 * fps) as u64)
                .step_by(4)
                .map(|i| {
                    let t = i as f64 / fps;
                    let y = Y0 - 3.0 * D * ((t - 2.0) / 2.0).max(0.0);
                    let hidden = (2.6..3.4).contains(&t);
                    frame(
                        i,
                        if hidden {
                            vec![]
                        } else {
                            vec![cand(300.0, y, R)]
                        },
                    )
                })
                .collect()
        };
        for fps in [24.0, 30.0, 60.0] {
            let config = SeedProposalConfig::builder().frames_per_second(fps).build();
            let p = propose_seed(&clip(fps), &config).unwrap();
            assert_eq!(p.frame_index, 0, "at {fps} fps");
            assert_eq!(
                p.lift.lift,
                LiftType::Deadlift,
                "at {fps} fps: {}",
                p.lift.reason
            );
        }
    }
}
