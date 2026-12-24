//! The settings of `propose_seed`.

use crate::lift::LiftClassifierConfig;

/// Thresholds for `propose_seed`, in plate-diameter units, fractions or
/// sample counts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SeedProposalConfig {
    pub(super) link_gate_plates_per_frame: f64,
    pub(super) size_ratio_tolerance: f64,
    pub(super) merge_speed_gate_plates_per_frame: f64,
    pub(super) merge_size_tolerance: f64,
    pub(super) max_gap_samples: usize,
    pub(super) merge_gap_samples: usize,
    pub(super) min_track_points: usize,
    pub(super) min_track_persistence: f64,
    pub(super) min_stable_samples: usize,
    pub(super) stable_window_samples: usize,
    pub(super) min_relative_diameter: f64,
    pub(super) min_vertical_travel_plates: f64,
    pub(super) stroke_slack_plates: f64,
    pub(super) max_step_fraction: f64,
    pub(super) comparable_stroke_fraction: f64,
    pub(super) max_jump_plates: f64,
    pub(super) sleeve_end_min_fraction: f64,
    pub(super) ambiguity_ratio: f64,
    pub(super) full_confidence_points: usize,
    pub(super) full_confidence_travel_plates: f64,
    pub(super) frames_per_second: f64,
    pub(super) lift_classifier: LiftClassifierConfig,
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
    pub(super) fn at_frame_rate(mut self) -> Self {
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
