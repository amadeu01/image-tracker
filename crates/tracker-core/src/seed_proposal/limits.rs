//! The limits of `propose_seed`: plate diameters, fractions and numbers of
//! samples, never pixels. Initial values, to be tuned against labelled clips.

/// Allowed relative diameter deviation when linking (0.3 = +-30%), and from
/// the median inside the stability window.
pub(super) const LINK_SIZE_TOLERANCE: f64 = 0.3;
/// Allowed relative diameter deviation when merging, and when following the
/// plate back in time. Tighter than when linking so a smaller false circle
/// cannot bridge a plate track.
pub(super) const MERGE_SIZE_TOLERANCE: f64 = 0.15;
/// Minimum linked detections for a track to count.
pub(super) const MIN_TRACK_POINTS: usize = 5;
/// Minimum fraction of the samples between a track's first and last point
/// that must carry a detection. Sparse chains of unrelated false circles fall
/// below it.
pub(super) const MIN_PERSISTENCE: f64 = 0.5;
/// Smallest median diameter, as a fraction of the largest persistent circle's,
/// that may still be proposed.
pub(super) const MIN_RELATIVE_DIAMETER: f64 = 0.6;
/// Minimum length of a stroke.
pub(super) const MIN_STROKE_PLATES: f64 = 0.5;
/// How far a circle may come back without ending its stroke: the jitter of the
/// plate finder.
pub(super) const STROKE_SLACK_PLATES: f64 = 0.1;
/// Largest part of a stroke that a single step may make up. Above it the
/// circle was not seen on the way and may have changed objects.
pub(super) const MAX_STEP_FRACTION: f64 = 0.5;
/// Length, as a fraction of the longest stroke, from which a stroke counts as
/// another rep of the same set.
pub(super) const COMPARABLE_STROKE: f64 = 0.75;
/// Step above which a track is taken to have been on another object before.
pub(super) const MAX_JUMP_PLATES: f64 = 0.75;
/// Fraction of a track's samples that must carry a sleeve end for the sleeve
/// end to be used as the track's point.
pub(super) const MIN_SLEEVE_FRACTION: f64 = 0.8;
/// Travel of the longest rival / travel of the proposed bar from which on
/// confidence drops. A rival moves in another place.
pub(super) const RIVAL_TRAVEL: f64 = 0.5;
/// Travel from which on the travel term of confidence is full.
pub(super) const FULL_CONFIDENCE_PLATES: f64 = 2.0;

/// The frame rate for which the numbers in `ClipLimits::at` are written.
const REFERENCE_FPS: f64 = 30.0;

/// The speeds and numbers of samples that stand for the same speeds and times
/// at any frame rate.
pub(super) struct ClipLimits {
    pub frames_per_second: f64,
    /// Max link distance per elapsed frame, in plate diameters.
    pub link_speed: f64,
    /// The same for merging a track's end with a later track's start. Looser:
    /// a fast drop is brief and speed estimates across a gap are the least
    /// reliable.
    pub merge_speed: f64,
    /// Consecutive samples a track may miss and still be continued.
    pub link_gap: usize,
    /// Max samples between two tracks for them to be merged.
    pub merge_gap: usize,
    /// Length, in consecutive samples, of the stability window.
    pub stable_window: usize,
    /// Samples that must be present inside it.
    pub min_stable: usize,
    /// Always `MIN_PERSISTENCE`. A field only so that a test can move it, to show
    /// that this limit, and not the length of the gaps, drops a plate.
    pub min_persistence: f64,
    /// Track length from which on the length term of confidence is full.
    pub full_confidence_points: usize,
}

impl ClipLimits {
    /// The frame rate is what the file says; one that is no positive number is
    /// ignored.
    pub fn at(frames_per_second: f64) -> Self {
        let frames_per_second = if frames_per_second.is_finite() && frames_per_second > 0.0 {
            frames_per_second
        } else {
            REFERENCE_FPS
        };
        let faster = frames_per_second / REFERENCE_FPS;
        let samples = |n: f64| ((n * faster).round() as usize).max(1);
        Self {
            frames_per_second,
            link_speed: 0.12 / faster,
            merge_speed: 0.2 / faster,
            link_gap: samples(3.0),
            merge_gap: samples(10.0),
            stable_window: samples(6.0),
            min_stable: samples(4.0),
            min_persistence: MIN_PERSISTENCE,
            full_confidence_points: samples(30.0),
        }
    }
}
