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

mod limits;

use crate::geometry::Point;
use crate::lift::{
    classify_lift, LiftClassification, TrackPoint, REST_SECONDS, SQUAT_MIN_DEPTH_PLATES,
    STILL_PLATES,
};
use crate::plate_finder::PlateCandidate;
use crate::stroke::strokes;
use limits::*;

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

fn linked(sample: usize, frame_index: u64, c: &PlateCandidate) -> Linked {
    Linked {
        sample,
        frame_index,
        center: c.center,
        sleeve: c.sleeve_end,
        diameter_px: c.radius_px * 2.0,
    }
}

/// The samples in the order of the clip, those of one picture joined, without
/// circles that have no place or size and hubs that have no place.
fn clean_samples(detections: &[FrameDetections]) -> Vec<FrameDetections> {
    let finite = |p: &Point| p.x.is_finite() && p.y.is_finite();
    let mut frames = detections.to_vec();
    frames.sort_by_key(|f| f.frame_index);
    let mut out: Vec<FrameDetections> = Vec::new();
    for mut f in frames {
        f.candidates
            .retain(|c| finite(&c.center) && c.radius_px.is_finite() && c.radius_px > 0.0);
        for c in &mut f.candidates {
            c.sleeve_end = c.sleeve_end.filter(finite);
        }
        match out.last_mut() {
            Some(last) if last.frame_index == f.frame_index => last.candidates.extend(f.candidates),
            _ => out.push(f),
        }
    }
    out
}

/// Tracks of circles followed from sample to sample, occlusions not bridged.
fn link_samples(samples: &[FrameDetections], limits: &ClipLimits) -> Vec<Track> {
    let mut tracks: Vec<Track> = Vec::new();
    for (s, sample) in samples.iter().enumerate() {
        let cands = &sample.candidates;
        // All (track, candidate) pairs inside the gates, closest first.
        let mut pairs: Vec<(f64, usize, usize)> = Vec::new();
        for (ti, track) in tracks.iter().enumerate() {
            let last = track[track.len() - 1];
            if s - last.sample > limits.link_gap + 1 {
                continue;
            }
            let elapsed = sample.frame_index.saturating_sub(last.frame_index);
            let reference = recent_diameter(track);
            for (ci, c) in cands.iter().enumerate() {
                if !size_consistent(c.radius_px * 2.0, reference, LINK_SIZE_TOLERANCE) {
                    continue;
                }
                let per_frame =
                    dist_plates(c.center, last.center, last.diameter_px) / elapsed as f64;
                if per_frame <= limits.link_speed {
                    pairs.push((per_frame, ti, ci));
                }
            }
        }
        pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut track_taken = vec![false; tracks.len()];
        let mut cand_taken = vec![false; cands.len()];
        let make = |c: &PlateCandidate| linked(s, sample.frame_index, c);
        for (_, ti, ci) in pairs {
            if track_taken[ti] || cand_taken[ci] {
                continue;
            }
            track_taken[ti] = true;
            cand_taken[ci] = true;
            tracks[ti].push(make(&cands[ci]));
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
fn merge_tracks(tracks: Vec<Track>, limits: &ClipLimits) -> Vec<Track> {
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
            if first.sample - end.sample > limits.merge_gap {
                break;
            }
            let size_off = (first.diameter_px / recent_diameter(&tracks[a]) - 1.0).abs();
            let elapsed = first.frame_index.saturating_sub(end.frame_index);
            let per_frame = dist_plates(first.center, end.center, end.diameter_px) / elapsed as f64;
            if size_off <= MERGE_SIZE_TOLERANCE && per_frame <= limits.merge_speed {
                // Cost normalised by each gate so speed and size weigh equally;
                // the best-fitting successor takes the slot, not the first.
                let cost = per_frame / limits.merge_speed + size_off / MERGE_SIZE_TOLERANCE;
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
fn use_sleeve(track: &[Linked]) -> bool {
    let with = track.iter().filter(|p| p.sleeve.is_some()).count();
    with as f64 >= MIN_SLEEVE_FRACTION * track.len() as f64
}

fn point_of(p: &Linked, sleeve: bool) -> Point {
    if sleeve {
        p.sleeve.unwrap_or(p.center)
    } else {
        p.center
    }
}

/// Index of the first sample starting a stable run, if any.
fn first_stable(track: &[Linked], limits: &ClipLimits) -> Option<usize> {
    for i in 0..track.len() {
        let end = track[i].sample + limits.stable_window;
        let window: Vec<&Linked> = track[i..].iter().take_while(|p| p.sample < end).collect();
        if window.len() < limits.min_stable {
            continue;
        }
        let mut d: Vec<f64> = window.iter().map(|p| p.diameter_px).collect();
        let m = median(&mut d);
        if window
            .iter()
            .all(|p| size_consistent(p.diameter_px, m, LINK_SIZE_TOLERANCE))
        {
            return Some(i);
        }
    }
    None
}

/// Detected points over samples spanned by a track, in `(0, 1]`.
fn persistence(track: &[Linked]) -> f64 {
    let span = track[track.len() - 1].sample - track[0].sample + 1;
    track.len() as f64 / span as f64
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
fn movements(tracks: &[Track], limits: &ClipLimits) -> Vec<Movement> {
    // Largest persistent circle, static ones included, so a head cannot become
    // the reference merely because the real plate sits still. Limitation: a
    // persistent static circle more than 1/MIN_RELATIVE_DIAMETER times the
    // real plate would hide it.
    let mut largest_px = 0.0_f64;
    let mut found = Vec::new();
    for track in tracks {
        // Sporadic false circles chained across gaps are sparse; a real plate
        // is present most of the time.
        let seen = persistence(track);
        if seen < limits.min_persistence {
            continue;
        }
        let Some(start) = first_stable(track, limits) else {
            continue;
        };
        let track = &track[start..];
        if track.len() < MIN_TRACK_POINTS {
            continue;
        }
        let diameter_px = median_diameter(track);
        largest_px = largest_px.max(diameter_px);
        let heights: Vec<f64> = track.iter().map(|p| p.center.y).collect();
        let slack = STROKE_SLACK_PLATES * diameter_px;
        found.extend(
            strokes(&heights, slack, MAX_STEP_FRACTION)
                .into_iter()
                .filter(|s| s.travel >= MIN_STROKE_PLATES * diameter_px)
                .map(|s| Movement {
                    from: track[s.start],
                    to: track[s.end],
                    travel_px: s.travel,
                    diameter_px,
                    seen,
                }),
        );
    }
    found.retain(|m| m.diameter_px >= MIN_RELATIVE_DIAMETER * largest_px);
    found
}

/// The first movement about as long as the longest one, by weight.
fn first_rep(movements: &[Movement]) -> Option<&Movement> {
    let longest = movements.iter().map(Movement::weight).fold(0.0, f64::max);
    movements
        .iter()
        .filter(|m| m.weight() >= COMPARABLE_STROKE * longest)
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

/// `track` from where its object at `moves_at` is first seen: back from there
/// without a jump, and then on to the first stable sample.
fn from_first_sight<'a>(
    track: &'a [Linked],
    moves_at: usize,
    diameter_px: f64,
    limits: &ClipLimits,
) -> &'a [Linked] {
    let without_a_jump = track[..=moves_at]
        .windows(2)
        .rev()
        .take_while(|w| dist_plates(w[0].center, w[1].center, diameter_px) <= MAX_JUMP_PLATES)
        .count();
    let seen = &track[moves_at - without_a_jump..];
    let stable = first_stable(seen, limits).unwrap_or(0);
    &seen[stable.min(without_a_jump)..]
}

/// The plate at `from`, followed back in time through the circles: the nearest
/// one of its size, as long as it does not jump. The links do not serve here,
/// as two of them may share one plate and each miss a part of its way.
fn followed_back(samples: &[FrameDetections], from: &Linked, limits: &ClipLimits) -> Track {
    let mut back = vec![*from];
    for (s, sample) in samples[..from.sample].iter().enumerate().rev() {
        let next = back[back.len() - 1];
        if next.sample - s > limits.merge_gap {
            break;
        }
        let elapsed = next.frame_index.saturating_sub(sample.frame_index) as f64;
        let reach = (limits.link_speed * elapsed).min(MAX_JUMP_PLATES);
        let nearest = sample
            .candidates
            .iter()
            .filter(|c| size_consistent(c.radius_px * 2.0, from.diameter_px, MERGE_SIZE_TOLERANCE))
            .map(|c| (dist_plates(c.center, next.center, from.diameter_px), c))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((distance, c)) = nearest {
            if distance <= reach {
                back.push(linked(s, sample.frame_index, c));
            }
        }
    }
    back.reverse();
    back
}

/// Where on `track` to start following the plate: where it came to rest for
/// the last time before `movement`, so that the tracker does not have to
/// follow it out of the rack. Without such a rest, where it is first seen.
fn start_of_rest<'a>(track: &'a [Linked], movement: &Movement, limits: &ClipLimits) -> &'a Linked {
    let still = STILL_PLATES * movement.diameter_px;
    let at_height = |p: &&Linked| (p.center.y - movement.from.center.y).abs() <= still;
    let from = track.partition_point(|p| p.sample < movement.from.sample);
    let leaves = from + track[from..].iter().take_while(at_height).count();
    let last = &track[leaves - 1];
    let rest = track[..leaves]
        .iter()
        .rev()
        .take_while(|p| at_height(p) && (p.center.x - last.center.x).abs() <= still)
        .count();
    let first = &track[leaves - rest];
    let seconds = (last.frame_index - first.frame_index) as f64 / limits.frames_per_second;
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
    samples: &[FrameDetections],
    track: &[Linked],
    rep: &Movement,
    limits: &ClipLimits,
) -> Linked {
    let mut way = followed_back(samples, &rep.from, limits);
    // Whether the plate is found steadily shows only with what comes after.
    way.extend(track.iter().filter(|p| p.sample > rep.from.sample));
    way.drain(..first_stable(&way, limits).unwrap_or(0));
    if way[0].sample > track[0].sample {
        way = track.to_vec();
    }
    way.truncate(way.partition_point(|p| p.sample <= rep.to.sample));
    let ways = [way];
    let reps = movements(&ways, limits);
    // Of rep size: far enough for a lift to be named by it.
    let first = reps
        .iter()
        .filter(|m| m.travel_px >= SQUAT_MIN_DEPTH_PLATES * m.diameter_px)
        .min_by_key(|m| m.from.sample);
    *start_of_rest(&ways[0], first.unwrap_or(rep), limits)
}

/// Propose the seed for tracking: where the moving plate rests before its
/// first rep. The lift is read from the whole track, from its first sight.
///
/// Returns `None` when no track was seen moving far enough, so a static floor
/// plate or rack hardware is never proposed.
///
/// The clip that `detections` come from has `frames_per_second`.
pub fn propose_seed(
    detections: &[FrameDetections],
    frames_per_second: f64,
) -> Option<SeedProposal> {
    propose_within(detections, &ClipLimits::at(frames_per_second))
}

fn propose_within(detections: &[FrameDetections], limits: &ClipLimits) -> Option<SeedProposal> {
    let samples = &clean_samples(detections);
    let tracks = link_samples(samples, limits);
    let found = movements(&tracks, limits);
    let rep = first_rep(&found)?;
    let rival_travel_px = found
        .iter()
        .filter(|m| !same_place(m, rep))
        .map(|m| m.travel_px)
        .fold(0.0, f64::max);
    // Travel scale: the largest moving diameter.
    let scale = found.iter().map(|m| m.diameter_px).fold(0.0, f64::max);

    // Occlusions are bridged only now: strokes must not contain a bridge.
    let bridged = merge_tracks(tracks, limits);
    let (whole, moves_at) = bridged
        .iter()
        .find_map(|t| Some((t, t.iter().position(|p| *p == rep.from)?)))?;
    let track = from_first_sight(whole, moves_at, rep.diameter_px, limits);
    let sleeve = use_sleeve(track);
    let points: Vec<TrackPoint> = track
        .iter()
        .map(|p| TrackPoint {
            frame_index: p.frame_index,
            t_seconds: p.frame_index as f64 / limits.frames_per_second,
            position: point_of(p, sleeve),
            plate_diameter_px: p.diameter_px,
        })
        .collect();
    let lift = classify_lift(&points);

    let length_term = (track.len() as f64 / limits.full_confidence_points as f64).min(1.0);
    let travel_term = (rep.travel_px / scale / FULL_CONFIDENCE_PLATES).min(1.0);
    let mut confidence = 0.4 * length_term + 0.4 * travel_term + 0.2 * persistence(track);
    let ratio = rival_travel_px / rep.travel_px;
    if ratio >= RIVAL_TRAVEL {
        confidence *= 1.0 - 0.5 * ratio.min(1.0);
    }

    let seed = start_of_set(samples, track, rep, limits);
    Some(SeedProposal {
        frame_index: seed.frame_index,
        position: point_of(&seed, sleeve),
        plate_diameter_px: rep.diameter_px,
        lift,
        confidence,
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

    /// Frames per second of the clips here.
    const FPS: f64 = 30.0;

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
        assert!(propose_seed(&dets, FPS).is_none());
    }

    #[test]
    fn proposal_frame_is_within_a_small_bound_of_the_first_stable_detection() {
        let mut dets: Vec<_> = (0..100).map(|i| frame(i, vec![])).collect();
        dets.extend(to_frames(rising(100, 40, 3.0)));
        let p = propose_seed(&dets, FPS).unwrap();
        let window = ClipLimits::at(FPS).stable_window as u64;
        assert!(p.frame_index >= 100);
        assert!(p.frame_index <= 100 + 2 * window, "got {}", p.frame_index);
    }

    #[test]
    fn a_bar_that_enters_moving_is_proposed_in_its_first_picture() {
        let mut dets: Vec<_> = (0..100).map(|i| frame(i, vec![])).collect();
        dets.extend(to_frames(rising(100, 40, 3.0)));
        let p = propose_seed(&dets, FPS).unwrap();
        assert_eq!(p.frame_index, 100);
    }

    #[test]
    fn no_plates_anywhere_returns_none() {
        let dets: Vec<_> = (0..50).map(|i| frame(i, vec![])).collect();
        assert!(propose_seed(&dets, FPS).is_none());
    }

    #[test]
    fn empty_detection_list_returns_none() {
        assert!(propose_seed(&[], FPS).is_none());
    }

    #[test]
    fn proposal_carries_lift_classification_from_the_linked_track() {
        let p = propose_seed(&rested(to_frames(rising(0, 40, 3.0))), FPS).unwrap();
        assert_eq!(p.lift.lift, LiftType::Deadlift);
        assert!((0.0..=1.0).contains(&p.confidence));
    }

    #[test]
    fn plate_diameter_comes_from_the_detections_not_a_constant() {
        for radius in [40.0, 90.0] {
            let dets = to_frames(rising_strided(0, 40, 1, 3.0, radius));
            let p = propose_seed(&dets, FPS).unwrap();
            assert!((p.plate_diameter_px - radius * 2.0).abs() < 1e-9);
        }
    }

    #[test]
    fn moving_bar_wins_over_static_floor_plate() {
        let dets: Vec<_> = rising(0, 40, 3.0)
            .into_iter()
            .map(|(i, c)| frame(i, vec![cand(900.0, 1000.0, 70.0), c]))
            .collect();
        let p = propose_seed(&dets, FPS).unwrap();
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
        let p = propose_seed(&rested(dets), FPS).unwrap();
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
        let p = propose_seed(&dets, FPS).unwrap();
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
        let p = propose_seed(&dets, FPS).unwrap();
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
        let p = propose_seed(&dets, FPS).unwrap();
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
        let p = propose_seed(&dets, FPS).unwrap();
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
        assert!(propose_seed(&dets, FPS).is_none());
    }

    #[test]
    fn static_plate_with_intermittent_sleeve_end_is_never_proposed() {
        let dets: Vec<_> = (0..80)
            .map(|i| frame(i, vec![jitter_plate(i, Some(2))]))
            .collect();
        assert!(propose_seed(&dets, FPS).is_none());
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
        let p = propose_seed(&to_frames(pts), FPS).unwrap();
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
        let p = propose_seed(&rested(rise_with_empty_gap(6)), FPS).unwrap();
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
        let p = propose_seed(&dets, FPS).unwrap();
        assert_ne!(p.lift.lift, LiftType::Deadlift);
    }

    #[test]
    fn stride_of_eight_frames_still_links_a_real_bar() {
        // 0.05 plate per frame, sampled every 8 frames.
        let dets = to_frames(rising_strided(0, 9, 8, 3.2, R));
        let p = propose_seed(&rested(dets), FPS).unwrap();
        assert_eq!(p.frame_index, 0);
        assert_eq!(p.lift.lift, LiftType::Deadlift);
    }

    #[test]
    fn confidence_is_lower_for_short_or_ambiguous_tracks_than_for_a_long_clean_one() {
        let clean = propose_seed(&to_frames(rising(0, 60, 3.0)), FPS).unwrap();
        let short = propose_seed(&to_frames(rising(0, 8, 0.8)), FPS).unwrap();
        let ambiguous_dets: Vec<_> = rising(0, 60, 3.0)
            .into_iter()
            .map(|(i, c)| {
                let other = cand(700.0, c.center.y + 50.0, R);
                frame(i, vec![c, other])
            })
            .collect();
        let ambiguous = propose_seed(&ambiguous_dets, FPS).unwrap();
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
        let _ = propose_seed(&dets, FPS);
        let all_bad = vec![frame(0, vec![cand(f64::NAN, f64::NAN, f64::NAN)]); 10];
        assert!(propose_seed(&all_bad, FPS).is_none());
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
        let p = propose_seed(&plate_and_circle(D, 25.0, D), FPS).unwrap();
        assert!((p.plate_diameter_px - D).abs() < 1e-9);
        assert!((p.position.x - 300.0).abs() < 1e-9);
    }

    #[test]
    fn smaller_moving_circle_never_wins_over_a_larger_moving_one() {
        // Circle D=60 (0.5 of the plate) moves further in pixels.
        let p = propose_seed(&plate_and_circle(100.0, 30.0, 150.0), FPS).unwrap();
        assert!((p.plate_diameter_px - D).abs() < 1e-9);
        assert!((p.position.x - 300.0).abs() < 1e-9);
    }

    #[test]
    fn ambiguity_uses_the_shared_scale() {
        // Documented: tracks are ranked by pixel range over one shared scale
        // (the largest moving diameter). A much smaller moving circle is not a
        // competitor, so it must not lower confidence; a comparable-size
        // circle with the same travel is, and does.
        let alone = propose_seed(&to_frames(rising(0, 40, 1.0)), FPS).unwrap();
        let with_head = propose_seed(&plate_and_circle(D, 25.0, D), FPS).unwrap();
        assert!((with_head.confidence - alone.confidence).abs() < 1e-9);
        let rival = propose_seed(&plate_and_circle(D, 50.0, 0.9 * D), FPS).unwrap();
        assert!(rival.confidence < alone.confidence);
        assert!((rival.plate_diameter_px - D).abs() < 1e-9);
    }

    #[test]
    fn a_clip_of_a_picture_per_second_is_read_too() {
        // So few pictures that every number of samples would round to none.
        let p = propose_seed(&to_frames(rising(0, 40, 3.0)), 1.0).unwrap();
        assert_eq!(p.frame_index, 0);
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
        let p = propose_seed(&dets, FPS).expect("persistent plate proposed");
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
        let alone = propose_seed(&plate_only, FPS).unwrap();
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
        let p = propose_seed(&dets, FPS).expect("70% persistent plate survives");
        assert!((p.position.x - 300.0).abs() < 1.0);
        assert!((p.plate_diameter_px - D).abs() < 1e-9);
        assert!(p.frame_index < 100, "got {}", p.frame_index);
    }

    #[test]
    fn plate_occluded_sixty_percent_is_dropped_by_the_persistence_filter() {
        // Boundary of the default 0.5: 0.55 survives, 0.45 is dropped.
        let kept = plate_with_absent_samples(&ABSENT_55);
        assert!(propose_seed(&kept, FPS).is_some());
        let dropped = plate_with_absent_samples(&ABSENT_45);
        assert!(propose_seed(&dropped, FPS).is_none());
        // The filter, not the gaps, decides: a lower threshold keeps it.
        let lenient = ClipLimits {
            min_persistence: 0.4,
            ..ClipLimits::at(FPS)
        };
        assert!(propose_within(&dropped, &lenient).is_some());
        // And a stricter one drops the 0.55 plate.
        let strict = ClipLimits {
            min_persistence: 0.6,
            ..ClipLimits::at(FPS)
        };
        assert!(propose_within(&kept, &strict).is_none());
    }

    #[test]
    fn persistence_filter_runs_before_ranking_not_after() {
        // Persistent plate barely moves (static test fails); the chain has
        // huge range. The chain must not be proposed either way.
        let dets = persistent_plate_and_false_chain(0.2, |_| true);
        if let Some(p) = propose_seed(&dets, FPS) {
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
        let p = propose_seed(&dets, FPS).expect("plate proposed, chain ignored");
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
        let p = propose_seed(&plate_with_fast_first_step(), FPS).expect("proposed");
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
        let merged = merge_tracks(vec![head, near_slow, best], &ClipLimits::at(FPS));
        let joined = merged.iter().find(|t| t.len() == 8).expect("one join");
        assert!((joined[5].diameter_px - D).abs() < 1e-9, "wrong successor");
        assert_eq!(merged.len(), 2);
    }

    /// Whether two parts of a track are joined, the second `size` times as
    /// large and reached at `speed` plates per frame.
    fn are_joined(size: f64, speed: f64) -> bool {
        let part = |start: usize, y: f64, d: f64| -> Track {
            (start..start + 5).map(|s| linked(s, 300.0, y, d)).collect()
        };
        let (end, start) = (4, 10);
        let y = Y0 - speed * (start - end) as f64 * D;
        let parts = vec![part(0, Y0, D), part(start, y, D * size)];
        merge_tracks(parts, &ClipLimits::at(FPS)).len() == 1
    }

    #[test]
    fn parts_of_a_track_may_differ_in_size_by_15_percent() {
        for size in [0.855, 1.145] {
            assert!(are_joined(size, 0.0), "{size}");
        }
        for size in [0.845, 1.155] {
            assert!(!are_joined(size, 0.0), "{size}");
        }
    }

    #[test]
    fn a_gap_may_be_crossed_at_a_fifth_of_a_plate_per_frame() {
        for up_or_down in [1.0, -1.0] {
            assert!(are_joined(1.0, 0.195 * up_or_down));
            assert!(!are_joined(1.0, 0.205 * up_or_down));
        }
    }

    /// Linking and then merging, as `propose_seed` does.
    fn link_tracks(dets: &[FrameDetections], limits: &ClipLimits) -> Vec<Track> {
        merge_tracks(link_samples(dets, limits), limits)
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
        let link_only = ClipLimits {
            merge_gap: 0,
            ..ClipLimits::at(FPS)
        };
        assert_eq!(link_tracks(&dets, &link_only).len(), 2);
        // Default merge bridges the short gap with its looser gate.
        let merged = link_tracks(&dets, &ClipLimits::at(FPS));
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].len(), 8);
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
        assert!(propose_seed(&dets, FPS).is_none());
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
            propose_seed(&plate_and_static_ring(1.4), FPS).expect("moving plate still proposed");
        assert!((p.plate_diameter_px - 2.0 * R).abs() < 1.0);
    }

    #[test]
    fn static_ring_just_inside_the_relative_diameter_bound_keeps_the_plate() {
        // 1 / 0.6 = 1.667: a ring 1.6x the plate leaves the plate at 0.625.
        assert!(propose_seed(&plate_and_static_ring(1.6), FPS).is_some());
    }

    #[test]
    fn static_ring_beyond_the_relative_diameter_bound_hides_the_plate() {
        // Documented limitation: a ring 1.8x the plate (plate = 0.556 < 0.6)
        // makes the plate "too small"; nothing is proposed rather than a
        // wrong bar.
        assert!(propose_seed(&plate_and_static_ring(1.8), FPS).is_none());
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
            let p = propose_seed(&clip(fps), fps).unwrap();
            assert_eq!(p.frame_index, 0, "at {fps} fps");
            assert_eq!(
                p.lift.lift,
                LiftType::Deadlift,
                "at {fps} fps: {}",
                p.lift.reason
            );
        }
    }

    /// Heights above the start, one per sample: `moves` are numbers of samples
    /// and the height reached in them.
    fn heights(moves: &[(usize, f64)]) -> Vec<f64> {
        let mut out = vec![0.0];
        for &(n, to) in moves {
            let from = out[out.len() - 1];
            out.extend((1..=n).map(|i| from + (to - from) * i as f64 / n as f64));
        }
        out
    }

    /// A plate at `x`, in plate diameters, going through `heights`.
    fn plate_at(x: f64, heights: &[f64]) -> Vec<Option<PlateCandidate>> {
        let at = |h: &f64| Some(cand(300.0 + x * D, Y0 - h * D, R));
        heights.iter().map(at).collect()
    }

    /// Several circles in one clip, sampled every fourth picture.
    fn clip(circles: &[Vec<Option<PlateCandidate>>]) -> Vec<FrameDetections> {
        let samples = circles.iter().map(Vec::len).max().unwrap_or(0);
        let seen = |k: usize| {
            let in_sample = |c: &Vec<Option<PlateCandidate>>| c.get(k).cloned().flatten();
            circles.iter().filter_map(in_sample).collect()
        };
        (0..samples).map(|k| frame(k as u64 * 4, seen(k))).collect()
    }

    /// The same circle, not found in the samples `at`.
    fn hidden(
        mut circle: Vec<Option<PlateCandidate>>,
        at: impl IntoIterator<Item = usize>,
    ) -> Vec<Option<PlateCandidate>> {
        for k in at {
            circle[k] = None;
        }
        circle
    }

    #[test]
    fn samples_out_of_order_or_in_two_parts_give_the_same_seed() {
        let bar = plate_at(0.0, &heights(&[(10, 0.0), (20, 2.0)]));
        let good = clip(&[bar, plate_at(4.0, &[0.0; 31])]);
        let expected = propose_seed(&good, FPS);
        assert!(expected.is_some());
        let backwards: Vec<_> = good.iter().rev().cloned().collect();
        assert_eq!(propose_seed(&backwards, FPS), expected);
        let parts: Vec<_> = good
            .iter()
            .flat_map(|f| {
                f.candidates
                    .iter()
                    .map(|c| frame(f.frame_index, vec![c.clone()]))
            })
            .collect();
        assert_eq!(propose_seed(&parts, FPS), expected);
    }

    #[test]
    fn a_circle_without_a_size_beside_a_good_plate_changes_nothing() {
        let good = to_frames(rising(0, 30, 3.0));
        let mut spoiled = good.clone();
        for f in &mut spoiled {
            for radius in [f64::NAN, 0.0, -5.0, f64::INFINITY] {
                f.candidates.push(cand(300.0, Y0, radius));
            }
            f.candidates.push(cand(f64::NAN, Y0, R));
        }
        assert_eq!(propose_seed(&spoiled, FPS), propose_seed(&good, FPS));
    }

    #[test]
    fn a_circle_or_hub_that_is_nowhere_changes_nothing() {
        let bar = plate_at(0.0, &heights(&[(10, 0.0), (20, 2.0)]));
        let expected = propose_seed(&clip(std::slice::from_ref(&bar)), FPS);
        assert!(expected.is_some());
        let nowhere = [
            (f64::NAN, Y0, R),
            (300.0, f64::INFINITY, R),
            (300.0, Y0, f64::NAN),
            (300.0, Y0, f64::INFINITY),
            (300.0, Y0, 0.0),
            (300.0, Y0, -R),
        ];
        let mut circles = vec![bar.clone()];
        circles.extend(nowhere.map(|(x, y, r)| vec![Some(cand(x, y, r)); 31]));
        // Before the bar in each sample, and after it.
        assert_eq!(propose_seed(&clip(&circles), FPS), expected);
        circles.reverse();
        assert_eq!(propose_seed(&clip(&circles), FPS), expected);
        for (x, y) in [(f64::NAN, Y0), (300.0, f64::NEG_INFINITY)] {
            let mut hubs = bar.clone();
            for c in hubs.iter_mut().flatten() {
                c.sleeve_end = Some(Point::new(x, y));
            }
            assert_eq!(propose_seed(&clip(&[hubs]), FPS), expected);
        }
    }

    #[test]
    fn a_frame_rate_that_is_none_is_ignored() {
        // Two plates side by side, one of them hidden at times: with no
        // limit on the speed they would be one.
        let bar = heights(&[(10, 0.0), (20, 2.0)]);
        let dets = clip(&[plate_at(0.0, &bar), hidden(plate_at(2.0, &[0.0; 31]), 5..9)]);
        let expected = propose_seed(&dets, FPS);
        assert!(expected.is_some());
        for fps in [f64::NAN, f64::INFINITY, 0.0, -30.0] {
            assert_eq!(propose_seed(&dets, fps), expected, "{fps} fps");
        }
    }

    /// The number on the screen: 40 % for a track of four seconds, 40 % for a
    /// way of two plates and 20 % for a plate found in every sample. Another
    /// thing moving elsewhere takes up to half of it away.
    #[test]
    fn confidence_is_full_for_a_clear_bar_and_low_for_a_doubtful_one() {
        let pull = plate_at(0.0, &heights(&[(10, 0.0), (20, 2.0)]));
        let pull_and_down = plate_at(0.0, &heights(&[(10, 0.0), (20, 2.0), (20, 0.0)]));
        let short = plate_at(0.0, &heights(&[(19, 1.0)]));
        let short = hidden(short, [3, 7, 11, 14, 17]);
        let beside = |x: f64, plates: f64| plate_at(x, &heights(&[(10, 0.0), (20, plates)]));
        let ring = |c: &Option<PlateCandidate>| {
            let c = c.as_ref()?;
            Some(cand(c.center.x + 0.2 * D, c.center.y, 0.8 * R))
        };
        let sparse = plate_at(4.0, &heights(&[(14, 0.0), (16, 3.0)]));
        let sparse = hidden(sparse, (0..30).filter(|k| k % 5 < 2));
        for (what, circles, expected) in [
            ("a clear pull", vec![pull.clone()], 1.0),
            ("a pull and the way down", vec![pull_and_down], 1.0),
            (
                "two rings of one plate",
                vec![pull.clone(), pull.iter().map(ring).collect()],
                1.0,
            ),
            (
                "something moves less than half as far",
                vec![pull.clone(), beside(4.0, 0.9)],
                1.0,
            ),
            (
                "short, one plate, found in 15 of 20 samples",
                vec![short.clone()],
                0.2 + 0.2 + 0.15,
            ),
            (
                "the same, and something else goes 0.8 plates",
                vec![short, plate_at(4.0, &heights(&[(19, 0.8)]))],
                (0.2 + 0.2 + 0.15) * 0.6,
            ),
            (
                "the next plate goes the same way",
                vec![pull.clone(), beside(1.0, 2.0)],
                0.5,
            ),
            (
                "something sparse goes farther",
                vec![pull.clone(), sparse],
                0.5,
            ),
            (
                "something close starts with the bar and stops half way",
                vec![beside(0.0, 2.7), beside(0.5, 1.35)],
                0.75,
            ),
        ] {
            let p = propose_seed(&clip(&circles), FPS).unwrap();
            assert!((p.position.x - 300.0).abs() < 1e-9, "{what}: {p:?}");
            assert!(
                (p.confidence - expected).abs() < 1e-9,
                "{what}: {} instead of {expected}",
                p.confidence
            );
        }
    }

    #[test]
    fn the_plate_is_as_large_as_half_of_its_circles() {
        let mut circle = plate_at(0.0, &heights(&[(10, 0.0), (29, 3.0)]));
        for (k, c) in circle.iter_mut().flatten().enumerate() {
            c.radius_px = if k % 2 == 0 { 57.0 } else { 63.0 };
        }
        let p = propose_seed(&clip(&[circle]), FPS).unwrap();
        assert!((p.plate_diameter_px - D).abs() < 1e-9, "{p:?}");
    }

    #[test]
    fn a_plate_that_only_rocks_is_no_lift() {
        let rocking = |plates: f64| heights(&[(10, 0.0), (8, plates), (8, 0.0), (8, plates)]);
        assert!(propose_seed(&clip(&[plate_at(0.0, &rocking(0.45))]), FPS).is_none());
        assert!(propose_seed(&clip(&[plate_at(0.0, &rocking(0.55))]), FPS).is_some());
    }

    #[test]
    fn a_plate_hidden_for_up_to_1_2_seconds_is_still_the_same_plate() {
        // Neither the way before nor the one after is enough for a deadlift.
        let pull = plate_at(0.0, &heights(&[(10, 0.0), (30, 1.8)]));
        for (samples, lift) in [(9, LiftType::Deadlift), (10, LiftType::Unknown)] {
            let circle = hidden(pull.clone(), 21..21 + samples);
            let p = propose_seed(&clip(&[circle]), FPS).unwrap();
            assert_eq!(p.lift.lift, lift, "{samples} samples: {p:?}");
        }
    }

    #[test]
    fn after_it_was_hidden_the_bar_is_the_circle_that_fits_best() {
        // The pull has begun by then and the plate looks 3 % larger. Another
        // one, of just the size before, is put down three plates away.
        let mut bar = plate_at(0.0, &heights(&[(14, 0.0), (5, 0.4), (16, 2.2)]));
        for circle in bar[19..].iter_mut().flatten() {
            circle.radius_px *= 1.03;
        }
        let other = hidden(plate_at(3.0, &[0.0; 36]), 0..19);
        let p = propose_seed(&clip(&[hidden(bar, 15..19), other]), FPS).unwrap();
        assert_eq!(p.lift.lift, LiftType::Deadlift, "{p:?}");
    }

    #[test]
    fn a_plate_seen_elsewhere_after_the_bar_is_gone_is_not_the_bar() {
        let bar = plate_at(0.0, &heights(&[(14, 0.0), (20, 2.2)]));
        // Farther away than a bar gets in the time between.
        for (fps, x) in [(30.0, 5.0), (60.0, 1.0)] {
            let other = hidden(plate_at(x, &[-1.0; 60]), 0..39);
            let p = propose_seed(&clip(&[bar.clone(), other]), fps).unwrap();
            assert_eq!(p.lift.lift, LiftType::Deadlift, "at {fps} fps: {p:?}");
        }
    }

    #[test]
    fn a_bar_going_up_is_a_deadlift_only_after_a_second_at_rest() {
        // Otherwise it may be a squat seen from its lowest point on.
        for (rest, lift) in [(3, LiftType::Unknown), (8, LiftType::Deadlift)] {
            let bar = plate_at(0.0, &heights(&[(rest, 0.0), (22, 2.2)]));
            let p = propose_seed(&clip(&[bar]), FPS).unwrap();
            assert_eq!(p.lift.lift, lift, "{rest} samples: {p:?}");
        }
    }

    #[test]
    fn a_hub_seen_now_and_then_is_not_the_bar_but_one_seen_nearly_always_is() {
        for (hub_missing_in, dx) in [(2, 0.0), (6, 7.0)] {
            let mut circle = plate_at(0.0, &heights(&[(10, 0.0), (20, 2.0)]));
            for (k, c) in circle.iter_mut().flatten().enumerate() {
                let hub = Point::new(c.center.x + 7.0, c.center.y);
                c.sleeve_end = (k % hub_missing_in != 1).then_some(hub);
            }
            let p = propose_seed(&clip(&[circle]), FPS).unwrap();
            assert!((p.position.x - 300.0 - dx).abs() < 1e-9, "{p:?}");
        }
    }

    #[test]
    fn the_seed_waits_until_the_plate_is_found_steadily() {
        // Every second sample at first, and all of them from the 20th on.
        let circle = plate_at(0.0, &heights(&[(40, 0.0), (20, 2.0)]));
        let circle = hidden(circle, (1..20).step_by(2));
        let p = propose_seed(&clip(&[circle]), FPS).unwrap();
        assert_eq!(p.frame_index, 16 * 4, "four of six samples from there");
    }

    #[test]
    fn a_circle_found_once_before_the_bar_is_no_place_to_start() {
        // One false circle, a second before the bar comes into the picture.
        let bar = plate_at(0.0, &heights(&[(13, 0.0), (20, 2.0)]));
        let once = hidden(plate_at(0.6, &heights(&[(2, 0.0)])), [0, 1]);
        let p = propose_seed(&clip(&[hidden(bar, 0..10), once]), FPS).unwrap();
        assert_eq!((p.frame_index, p.position.x), (10 * 4, 300.0));
    }

    /// A bar carried in from the side, moved as in `before`, and squatted.
    fn walk_and_squat(before: &[(usize, f64)], size_at_first: f64) -> Vec<FrameDetections> {
        let walk = 12;
        let moves = [&[(walk, 0.0)], before, &[(10, -1.5), (10, 0.0)]].concat();
        let mut circle = plate_at(0.0, &heights(&moves));
        for (k, c) in circle.iter_mut().flatten().enumerate() {
            let to_go = 1.0 - (k as f64 / walk as f64).min(1.0);
            c.center.x += 4.0 * D * to_go;
            c.radius_px *= 1.0 - (1.0 - size_at_first) * to_go;
        }
        clip(&[circle])
    }

    #[test]
    fn a_short_halt_is_no_rest_to_start_from() {
        // 0.9 s: the bar is followed from where it came in.
        let p = propose_seed(&walk_and_squat(&[(6, 0.0)], 1.0), FPS).unwrap();
        assert_eq!((p.frame_index, p.position.x), (0, 300.0 + 4.0 * D));
        // 1.5 s: it starts where the bar came to stand.
        let p = propose_seed(&walk_and_squat(&[(10, 0.0)], 1.0), FPS).unwrap();
        assert_eq!((p.frame_index, p.position.x), (12 * 4, 300.0));
    }

    #[test]
    fn a_plate_that_grows_as_it_comes_closer_is_followed_from_its_first_picture() {
        for before in [&[][..], &[(3, -0.6), (3, 0.0)]] {
            let p = propose_seed(&walk_and_squat(before, 0.75), FPS).unwrap();
            assert_eq!((p.frame_index, p.position.x), (0, 300.0 + 4.0 * D));
        }
    }

    #[test]
    fn the_set_starts_with_its_first_whole_rep() {
        // Lifted out of the rack with a dip of 0.6 plates, then one rep of
        // just one plate and one of 1.5.
        let bar = heights(&[
            (8, 0.0),
            (3, -0.6),
            (3, 0.0),
            (10, 0.0),
            (5, -1.0),
            (5, 0.0),
            (10, 0.0),
            (6, -1.5),
            (6, 0.0),
        ]);
        let p = propose_seed(&clip(&[plate_at(0.0, &bar)]), FPS).unwrap();
        assert_eq!(p.frame_index, 13 * 4, "at rest again after the dip");
    }

    #[test]
    fn the_plate_beside_the_bar_is_not_taken_for_it_where_the_bar_is_hidden() {
        // A shorter rep comes before the one that the bar is found by.
        let bar = heights(&[(10, 0.0), (10, 1.4), (10, 0.0), (10, 0.0), (20, 2.0)]);
        // Farther than a bar gets from one sample to the next.
        for (fps, x) in [(30.0, 0.6), (60.0, 0.3)] {
            let beside = plate_at(x, &vec![0.0; bar.len()]);
            let bar = hidden(plate_at(0.0, &bar), [6]);
            let p = propose_seed(&clip(&[bar, beside]), fps).unwrap();
            assert_eq!((p.frame_index, p.position.x), (0, 300.0), "at {fps} fps");
        }
    }

    #[test]
    fn a_fast_pull_and_a_drop_are_one_lift_at_any_frame_rate() {
        // In plates and seconds: up at 3.3 a second, then dropped, which ends
        // at nearly 6.
        let height = |t: f64| {
            let up = (3.3 * (t - 1.5)).clamp(0.0, 2.5);
            (up - 3.5 * (t - 2.9).max(0.0).powi(2)).max(0.0)
        };
        for fps in [24.0, 30.0, 60.0] {
            let until = |seconds: f64| {
                let times = (0..).map(|k| k as f64 * 4.0 / fps);
                let bar: Vec<f64> = times.take_while(|t| *t < seconds).map(height).collect();
                propose_seed(&clip(&[plate_at(0.0, &bar)]), fps).unwrap()
            };
            let whole = until(6.0);
            assert_eq!(whole.lift.lift, LiftType::Deadlift, "at {fps} fps");
            assert_eq!(whole.confidence, 1.0, "at {fps} fps");
            // Two of the four seconds that a track needs.
            let half = until(2.0);
            let expected = 0.2 + 0.4 * height(2.0) / 2.0 + 0.2;
            assert!((half.confidence - expected).abs() < 0.12, "{half:?}");
        }
    }
}
