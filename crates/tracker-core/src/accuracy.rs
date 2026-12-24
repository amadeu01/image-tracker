//! Accuracy against hand-labelled ground truth (PLAN 17.1).
//!
//! Every metric this project had before this module — `tracked_pct`, gaps,
//! reseeds, mean match score, mean jitter — measures the tracker's
//! *self-assessment*. A tracker locked onto the wrong object maximises all
//! of them at once: it never misses, never reseeds, and a stationary false
//! lock on rack steel has *lower* jitter and *higher* correlation than
//! correct tracking of a moving barbell. See
//! `docs/design/tracking-audit-2026-07-21.md` §F7.
//!
//! This module measures something none of those can: how far the reported
//! position is from where a human says the bar actually was.
//!
//! Two numbers matter, and they are deliberately kept apart:
//!
//! - **Position error** on frames where the bar is visible — how well it
//!   tracks when tracking is possible at all.
//! - **False confidence** on frames where the bar is *not* visible — how
//!   often it reports a position it cannot possibly know. This is the one
//!   that would have caught the drift-onto-the-rack failure, where the
//!   position error metric is undefined but the tracker was reporting
//!   `Tracked` at ZNCC 0.996.
//!
//! Errors are reported in pixels *and* in plate-diameters. Pixels are not
//! comparable across videos of different resolution or camera distance; a
//! competition plate is 0.450 m, so plate-diameters is a physical unit that
//! is.

use crate::geometry::Point;
use crate::session::{Sample, Source};

/// What a human labeller saw at a given frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LabelStatus {
    /// The bar is visible and its position was marked.
    Visible(Point),
    /// The bar is present but too blurred/ambiguous to localise precisely.
    /// Excluded from the headline error (the label's own uncertainty would
    /// pollute it) but still counted as "a position was legitimately
    /// reportable here".
    Blurred(Point),
    /// The bar cannot be seen — occluded by the lifter, or gone from the
    /// frame entirely. Any confident position report here is wrong by
    /// definition.
    Occluded,
    /// The bar has left the frame (or sits on its boundary). Same
    /// treatment as `Occluded` for scoring; kept distinct because it is a
    /// different physical situation and worth reporting separately.
    OutOfFrame,
}

impl LabelStatus {
    /// The marked position, if the labeller could give one.
    pub fn position(&self) -> Option<Point> {
        match self {
            LabelStatus::Visible(p) | LabelStatus::Blurred(p) => Some(*p),
            LabelStatus::Occluded | LabelStatus::OutOfFrame => None,
        }
    }

    /// Whether a tracker could legitimately report *any* position here.
    pub fn is_reportable(&self) -> bool {
        self.position().is_some()
    }
}

/// One hand-labelled frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GroundTruthLabel {
    pub frame_index: u64,
    pub status: LabelStatus,
}

/// Accuracy of a tracked run against ground-truth labels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AccuracyReport {
    /// Labels that had a matching sample and a markable position.
    pub scored_frames: usize,
    /// Labels with no matching sample at all (e.g. before the seed frame,
    /// or after the session gave up). Not errors — just unmeasured.
    pub unmatched_frames: usize,
    /// The subset of `unmatched_frames` whose label was `Visible` (not
    /// `Blurred`): bar-visible frames the run never covered. These are the
    /// misses a late-seeded forward-only run hides in `within_tolerance`.
    pub unmatched_visible: usize,
    /// How many `Visible` labels were tracked within tolerance (the
    /// numerator of `within_tolerance`).
    pub within_count: usize,
    /// Mean Euclidean error over `Visible` labels, in pixels.
    pub mean_error_px: Option<f64>,
    /// 95th-percentile error (nearest-rank), in pixels.
    pub p95_error_px: Option<f64>,
    /// Worst single error, in pixels.
    pub max_error_px: Option<f64>,
    /// Fraction of `Visible` labels tracked within `tolerance_px`.
    pub within_tolerance: Option<f64>,
    /// Frames where the bar was NOT visible but the tracker reported a
    /// directly-tracked position *with high identity confidence* (or no
    /// confidence data). The headline honesty failure: confidently wrong.
    pub false_confidence: usize,
    /// Frames where the bar was not visible and the tracker reported a
    /// tracked position but flagged it low-confidence (17.4). Honest doubt,
    /// not a confident lie — the downstream can exclude these the way it
    /// already excludes interpolated samples.
    pub suspect_while_absent: usize,
    /// Frames where the bar was not visible and the tracker reported an
    /// interpolated (coasted) position. Less severe — the pipeline already
    /// flags these as uncertain — but still counted.
    pub coasted_while_absent: usize,
    /// Frames where the bar was not visible and the tracker correctly
    /// reported nothing.
    pub correctly_absent: usize,
}

/// The design's pass bar: at least this fraction of labelled visible frames
/// tracked within tolerance, counting frames the run never covered as misses.
pub const PASS_FRACTION: f64 = 0.9;

impl AccuracyReport {
    /// Number of `Visible` labels: scored plus never-covered.
    pub fn visible_labels(&self) -> usize {
        self.scored_frames + self.unmatched_visible
    }

    /// Fraction of ALL `Visible` labels tracked within tolerance. Unlike
    /// `within_tolerance` (scored frames only), a visible label with no
    /// sample counts as a miss. `None` when there are no visible labels.
    pub fn coverage_adjusted_within(&self) -> Option<f64> {
        let total = self.visible_labels();
        (total > 0).then_some(self.within_count as f64 / total as f64)
    }

    /// Whether the coverage-adjusted fraction reaches [`PASS_FRACTION`];
    /// `None` when there is nothing to judge.
    pub fn meets_pass_bar(&self) -> Option<bool> {
        self.coverage_adjusted_within().map(|f| f >= PASS_FRACTION)
    }

    /// Mean error expressed in plate-diameters, given the plate's apparent
    /// diameter in pixels. `None` when there is no error to report or the
    /// diameter is not a usable positive number.
    pub fn mean_error_plate_diameters(&self, plate_diameter_px: f64) -> Option<f64> {
        // Only a finite, strictly-positive diameter is a usable scale;
        // zero, negative, and NaN all yield None.
        if plate_diameter_px.is_finite() && plate_diameter_px > 0.0 {
            self.mean_error_px.map(|e| e / plate_diameter_px)
        } else {
            None
        }
    }
}

/// Scores `samples` against `labels`.
///
/// Samples are matched to labels by exact `frame_index`. A label with no
/// matching sample counts as `unmatched_frames` rather than as an error:
/// not reporting a position is a different thing from reporting a wrong
/// one, and only the latter is a tracking failure.
///
/// `tolerance_px` sets the "close enough to be on the bar" bar for
/// `within_tolerance`; callers should derive it from the plate diameter
/// (e.g. 0.1 plate-diameters) rather than hardcoding pixels, so the
/// threshold means the same thing across videos.
pub fn grade(samples: &[Sample], labels: &[GroundTruthLabel], tolerance_px: f64) -> AccuracyReport {
    grade_with_confidence(samples, labels, tolerance_px, DEFAULT_TRUSTED_CONFIDENCE)
}

/// Identity confidence at or above which a tracked sample is treated as a
/// confident claim (17.4). A sample below this on an absent frame is
/// `suspect_while_absent` (honest doubt) rather than `false_confidence`.
/// Chosen from the measured gap: real tracking sits at ~0.99 anchor score,
/// background false locks at ~0.4–0.5 (audit F5).
pub const DEFAULT_TRUSTED_CONFIDENCE: f64 = 0.7;

/// As [`grade`], with an explicit trusted-confidence threshold.
pub fn grade_with_confidence(
    samples: &[Sample],
    labels: &[GroundTruthLabel],
    tolerance_px: f64,
    trusted_confidence: f64,
) -> AccuracyReport {
    let mut errors: Vec<f64> = Vec::new();
    let mut unmatched = 0usize;
    let mut unmatched_visible = 0usize;
    let mut false_confidence = 0usize;
    let mut suspect_while_absent = 0usize;
    let mut coasted_while_absent = 0usize;
    let mut correctly_absent = 0usize;

    for label in labels {
        let sample = samples.iter().find(|s| s.frame_index == label.frame_index);

        match (label.status, sample) {
            // Bar visible, tracker reported something: score the distance.
            (LabelStatus::Visible(truth), Some(s)) => {
                errors.push(distance(truth, s.position));
            }
            // Blurred labels are reportable but not scored (see LabelStatus).
            (LabelStatus::Blurred(_), Some(_)) => {}
            (LabelStatus::Visible(_), None) => {
                unmatched += 1;
                unmatched_visible += 1;
            }
            (LabelStatus::Blurred(_), None) => unmatched += 1,

            // Bar absent: a tracked report is false confidence only if the
            // tracker was *confident* about it. A low-confidence tracked
            // sample (17.4) is honest doubt, counted separately; a sample
            // with no confidence data is treated as a confident claim (can't
            // prove doubt, so don't excuse it).
            (LabelStatus::Occluded | LabelStatus::OutOfFrame, Some(s)) => match s.source {
                Source::Tracked => {
                    if s.confidence.is_some_and(|c| c < trusted_confidence) {
                        suspect_while_absent += 1;
                    } else {
                        false_confidence += 1;
                    }
                }
                Source::Interpolated => coasted_while_absent += 1,
            },
            (LabelStatus::Occluded | LabelStatus::OutOfFrame, None) => correctly_absent += 1,
        }
    }

    let scored_frames = errors.len();
    let within_count = errors.iter().filter(|e| **e <= tolerance_px).count();
    let (mean, p95, max, within) = if errors.is_empty() {
        (None, None, None, None)
    } else {
        let mut sorted = errors.clone();
        sorted.sort_by(f64::total_cmp);
        let mean = errors.iter().sum::<f64>() / errors.len() as f64;
        // Nearest-rank p95: smallest value at or above the 95th percentile.
        let rank = ((0.95 * sorted.len() as f64).ceil() as usize).max(1) - 1;
        let p95 = sorted[rank];
        let within = within_count as f64 / errors.len() as f64;
        (Some(mean), Some(p95), sorted.last().copied(), Some(within))
    };

    AccuracyReport {
        scored_frames,
        unmatched_frames: unmatched,
        unmatched_visible,
        within_count,
        mean_error_px: mean,
        p95_error_px: p95,
        max_error_px: max,
        within_tolerance: within,
        false_confidence,
        suspect_while_absent,
        coasted_while_absent,
        correctly_absent,
    }
}

fn distance(a: Point, b: Point) -> f64 {
    ((a.x - b.x).powi(2) + (a.y - b.y).powi(2)).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tracked(frame_index: u64, x: f64, y: f64) -> Sample {
        // High confidence by default (a confident claim).
        tracked_conf(frame_index, x, y, Some(0.95))
    }

    fn tracked_conf(frame_index: u64, x: f64, y: f64, confidence: Option<f64>) -> Sample {
        Sample {
            frame_index,
            position: Point::new(x, y),
            source: Source::Tracked,
            confidence,
        }
    }

    fn interpolated(frame_index: u64, x: f64, y: f64) -> Sample {
        Sample {
            frame_index,
            position: Point::new(x, y),
            source: Source::Interpolated,
            confidence: None,
        }
    }

    fn visible(frame_index: u64, x: f64, y: f64) -> GroundTruthLabel {
        GroundTruthLabel {
            frame_index,
            status: LabelStatus::Visible(Point::new(x, y)),
        }
    }

    fn occluded(frame_index: u64) -> GroundTruthLabel {
        GroundTruthLabel {
            frame_index,
            status: LabelStatus::Occluded,
        }
    }

    #[test]
    fn perfect_tracking_scores_zero_error() {
        let samples = vec![tracked(10, 100.0, 200.0), tracked(20, 110.0, 210.0)];
        let labels = vec![visible(10, 100.0, 200.0), visible(20, 110.0, 210.0)];
        let r = grade(&samples, &labels, 5.0);
        assert_eq!(r.scored_frames, 2);
        assert_eq!(r.mean_error_px, Some(0.0));
        assert_eq!(r.within_tolerance, Some(1.0));
        assert_eq!(r.false_confidence, 0);
    }

    #[test]
    fn error_is_euclidean_distance() {
        let samples = vec![tracked(1, 3.0, 4.0)];
        let labels = vec![visible(1, 0.0, 0.0)];
        let r = grade(&samples, &labels, 1.0);
        assert_eq!(r.mean_error_px, Some(5.0));
        assert_eq!(r.max_error_px, Some(5.0));
        assert_eq!(r.within_tolerance, Some(0.0));
    }

    /// The regression this whole module exists for: a tracker that never
    /// misses and reports a confident position on every frame scores
    /// perfectly on `tracked_pct`, yet is nowhere near the bar.
    #[test]
    fn confident_false_lock_scores_badly_despite_never_missing() {
        // Tracker parked on a rack upright for the whole run.
        let samples: Vec<Sample> = (0..5).map(|i| tracked(i, 210.0, 120.0)).collect();
        // Bar was actually moving through a rep.
        let labels: Vec<GroundTruthLabel> = (0..5)
            .map(|i| visible(i, 285.0, 100.0 + 20.0 * i as f64))
            .collect();
        let r = grade(&samples, &labels, 13.0);
        assert_eq!(r.scored_frames, 5);
        assert!(r.mean_error_px.expect("errors") > 70.0);
        assert_eq!(r.within_tolerance, Some(0.0));
    }

    #[test]
    fn reporting_a_position_while_the_bar_is_absent_is_false_confidence() {
        let samples = vec![tracked(7, 400.0, 100.0)];
        let labels = vec![occluded(7)];
        let r = grade(&samples, &labels, 5.0);
        assert_eq!(r.false_confidence, 1);
        assert_eq!(r.correctly_absent, 0);
        assert_eq!(r.scored_frames, 0);
    }

    /// 17.4: a low-confidence tracked sample on an absent frame is honest
    /// doubt, not a confident lie.
    #[test]
    fn low_confidence_tracked_sample_while_absent_is_suspect_not_false_confidence() {
        let samples = vec![tracked_conf(7, 400.0, 100.0, Some(0.45))];
        let labels = vec![occluded(7)];
        let r = grade(&samples, &labels, 5.0);
        assert_eq!(r.false_confidence, 0);
        assert_eq!(r.suspect_while_absent, 1);
    }

    /// 17.4: a *high*-confidence tracked sample on an absent frame is still
    /// the headline failure — the tracker was confidently wrong.
    #[test]
    fn high_confidence_tracked_sample_while_absent_is_false_confidence() {
        let samples = vec![tracked_conf(7, 400.0, 100.0, Some(0.95))];
        let labels = vec![occluded(7)];
        let r = grade(&samples, &labels, 5.0);
        assert_eq!(r.false_confidence, 1);
        assert_eq!(r.suspect_while_absent, 0);
    }

    /// A sample with no confidence data can't prove doubt, so it is treated
    /// as a confident claim rather than excused.
    #[test]
    fn missing_confidence_while_absent_counts_as_false_confidence() {
        let samples = vec![tracked_conf(7, 400.0, 100.0, None)];
        let labels = vec![occluded(7)];
        let r = grade(&samples, &labels, 5.0);
        assert_eq!(r.false_confidence, 1);
        assert_eq!(r.suspect_while_absent, 0);
    }

    #[test]
    fn coasting_while_absent_is_counted_separately_from_false_confidence() {
        let samples = vec![interpolated(7, 400.0, 100.0)];
        let labels = vec![occluded(7)];
        let r = grade(&samples, &labels, 5.0);
        assert_eq!(r.false_confidence, 0);
        assert_eq!(r.coasted_while_absent, 1);
    }

    #[test]
    fn reporting_nothing_while_the_bar_is_absent_is_correct() {
        let samples = vec![tracked(1, 10.0, 10.0)];
        let labels = vec![occluded(7)];
        let r = grade(&samples, &labels, 5.0);
        assert_eq!(r.correctly_absent, 1);
        assert_eq!(r.false_confidence, 0);
    }

    #[test]
    fn missing_samples_are_unmatched_not_errors() {
        let samples = vec![tracked(1, 10.0, 10.0)];
        let labels = vec![visible(999, 10.0, 10.0)];
        let r = grade(&samples, &labels, 5.0);
        assert_eq!(r.unmatched_frames, 1);
        assert_eq!(r.scored_frames, 0);
        assert_eq!(r.mean_error_px, None);
    }

    #[test]
    fn blurred_labels_are_reportable_but_not_scored() {
        let samples = vec![tracked(1, 50.0, 50.0)];
        let labels = vec![GroundTruthLabel {
            frame_index: 1,
            status: LabelStatus::Blurred(Point::new(0.0, 0.0)),
        }];
        let r = grade(&samples, &labels, 5.0);
        assert_eq!(r.scored_frames, 0);
        assert_eq!(r.false_confidence, 0);
        assert_eq!(r.unmatched_frames, 0);
    }

    #[test]
    fn p95_uses_nearest_rank_and_max_is_the_worst() {
        let samples: Vec<Sample> = (0..20).map(|i| tracked(i, i as f64, 0.0)).collect();
        let labels: Vec<GroundTruthLabel> = (0..20).map(|i| visible(i, 0.0, 0.0)).collect();
        let r = grade(&samples, &labels, 100.0);
        assert_eq!(r.max_error_px, Some(19.0));
        assert_eq!(r.p95_error_px, Some(18.0));
    }

    #[test]
    fn mean_error_is_the_average_over_the_scored_frames() {
        let samples = vec![tracked(1, 2.0, 0.0), tracked(2, 4.0, 0.0)];
        let labels = vec![visible(1, 0.0, 0.0), visible(2, 0.0, 0.0)];
        assert_eq!(grade(&samples, &labels, 5.0).mean_error_px, Some(3.0));
    }

    #[test]
    fn a_claim_at_exactly_the_trusted_confidence_is_false_confidence() {
        let samples = vec![tracked_conf(1, 0.0, 0.0, Some(0.5))];
        let r = grade_with_confidence(&samples, &[occluded(1)], 5.0, 0.5);
        assert_eq!(r.false_confidence, 1);
        assert_eq!(r.suspect_while_absent, 0);
    }

    #[test]
    fn a_position_is_reportable_only_where_the_bar_can_be_seen() {
        let at = Point::new(3.0, 4.0);
        for status in [LabelStatus::Visible(at), LabelStatus::Blurred(at)] {
            assert_eq!(status.position(), Some(at));
            assert!(status.is_reportable());
        }
        for status in [LabelStatus::Occluded, LabelStatus::OutOfFrame] {
            assert_eq!(status.position(), None);
            assert!(!status.is_reportable());
        }
    }

    #[test]
    fn plate_diameters_convert_from_pixels() {
        let samples = vec![tracked(1, 13.4, 0.0)];
        let labels = vec![visible(1, 0.0, 0.0)];
        let r = grade(&samples, &labels, 5.0);
        let d = r.mean_error_plate_diameters(134.0).expect("converted");
        assert!((d - 0.1).abs() < 1e-9);
        assert_eq!(r.mean_error_plate_diameters(0.0), None);
    }

    #[test]
    fn out_of_frame_is_treated_like_occluded_for_confidence() {
        let samples = vec![tracked(3, 463.0, 102.0)];
        let labels = vec![GroundTruthLabel {
            frame_index: 3,
            status: LabelStatus::OutOfFrame,
        }];
        let r = grade(&samples, &labels, 5.0);
        assert_eq!(r.false_confidence, 1);
    }

    #[test]
    fn late_seed_with_unmatched_visible_labels_fails_the_pass_bar() {
        // Tracking started at frame 5: the first five visible labels have no
        // sample, the last five are tracked perfectly.
        let samples: Vec<Sample> = (5..10).map(|i| tracked(i, 0.0, 0.0)).collect();
        let labels: Vec<GroundTruthLabel> = (0..10).map(|i| visible(i, 0.0, 0.0)).collect();
        let r = grade(&samples, &labels, 5.0);
        assert_eq!(
            r.within_tolerance,
            Some(1.0),
            "legacy fraction ignores coverage"
        );
        assert_eq!(r.coverage_adjusted_within(), Some(0.5));
        assert_eq!((r.scored_frames, r.unmatched_visible), (5, 5));
        assert_eq!(r.meets_pass_bar(), Some(false));
    }

    #[test]
    fn pass_bar_boundary_is_inclusive_at_exactly_ninety_percent() {
        // 10 visible labels, 9 within tolerance: exactly 0.9 -> pass.
        let labels: Vec<GroundTruthLabel> = (0..10).map(|i| visible(i, 0.0, 0.0)).collect();
        let samples: Vec<Sample> = (0..10)
            .map(|i| tracked(i, if i < 9 { 0.0 } else { 100.0 }, 0.0))
            .collect();
        assert_eq!(grade(&samples, &labels, 5.0).meets_pass_bar(), Some(true));
        // 9 visible labels, 8 within tolerance: 0.888... -> miss.
        let labels: Vec<GroundTruthLabel> = (0..9).map(|i| visible(i, 0.0, 0.0)).collect();
        let samples: Vec<Sample> = (0..9)
            .map(|i| tracked(i, if i < 8 { 0.0 } else { 100.0 }, 0.0))
            .collect();
        assert_eq!(grade(&samples, &labels, 5.0).meets_pass_bar(), Some(false));
    }

    #[test]
    fn full_coverage_all_within_tolerance_passes() {
        let samples: Vec<Sample> = (0..10).map(|i| tracked(i, 0.0, 0.0)).collect();
        let labels: Vec<GroundTruthLabel> = (0..10).map(|i| visible(i, 0.0, 0.0)).collect();
        let r = grade(&samples, &labels, 5.0);
        assert_eq!(r.coverage_adjusted_within(), Some(1.0));
        assert_eq!(r.meets_pass_bar(), Some(true));
    }

    #[test]
    fn unmatched_occluded_labels_do_not_count_against_coverage() {
        let samples = vec![tracked(0, 0.0, 0.0)];
        let labels = vec![visible(0, 0.0, 0.0), occluded(1), occluded(2)];
        let r = grade(&samples, &labels, 5.0);
        assert_eq!(r.unmatched_visible, 0);
        assert_eq!(r.coverage_adjusted_within(), Some(1.0));
    }

    #[test]
    fn unmatched_blurred_labels_do_not_count_against_coverage() {
        let labels = vec![
            visible(0, 0.0, 0.0),
            GroundTruthLabel {
                frame_index: 1,
                status: LabelStatus::Blurred(Point::new(0.0, 0.0)),
            },
        ];
        let r = grade(&[tracked(0, 0.0, 0.0)], &labels, 5.0);
        assert_eq!(r.unmatched_frames, 1);
        assert_eq!(r.unmatched_visible, 0);
    }

    #[test]
    fn no_visible_labels_yields_none_not_a_pass() {
        let r = grade(&[tracked(0, 0.0, 0.0)], &[occluded(0)], 5.0);
        assert_eq!(r.coverage_adjusted_within(), None);
        assert_eq!(r.meets_pass_bar(), None);
        let all_unmatched = grade(&[], &[visible(3, 0.0, 0.0)], 5.0);
        assert_eq!(all_unmatched.coverage_adjusted_within(), Some(0.0));
        assert_eq!(all_unmatched.meets_pass_bar(), Some(false));
    }
}
