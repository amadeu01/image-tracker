//! tracker-core: pure domain logic for image-tracker.
//!
//! No UI/IO dependencies. Geometry, trackers, gaps, calibration,
//! kinematics, reps, and color advisor logic will live here.

pub mod accuracy;
pub mod bar_path;
pub mod calibration;
pub mod circle_tracker;
pub mod color;
pub mod color_advisor;
pub mod color_tracker;
mod deadlift;
pub mod export;
pub mod frame_source;
pub mod geometry;
pub mod lift;
pub mod metric;
pub mod motion;
pub mod overlay;
pub mod patch;
pub mod path_lift;
pub mod plate_finder;
pub mod preprocessor;
pub mod rep;
pub mod rep_metrics;
pub mod seed_proposal;
pub mod session;
pub mod smoothing;
mod stroke;
pub mod suggest;
pub mod tracker;
pub mod tuning;
pub mod velocity;
pub mod video_sink;

pub use accuracy::{grade, AccuracyReport, GroundTruthLabel, LabelStatus};
pub use bar_path::{BarPath, PathPoint, Timebase, TimebaseError};
pub use calibration::{Calibration, CalibrationError};
pub use circle_tracker::{
    CircleTracker, CircleTrackerConfig, CircleTrackerConfigBuilder, CircleTrackerError,
};
pub use color::{rgb_to_hsv, ColorModel, ColorModelConfig, ColorModelError};
pub use color_advisor::{
    hue_histogram, recommend_marker_hues, HueHistogram, HueHistogramConfig, HueRecommendation,
};
pub use color_tracker::{ColorTracker, ColorTrackerConfig, ColorTrackerConfigBuilder};
pub use export::{export_csv, export_json, export_reps_csv, export_reps_json};
pub use frame_source::FrameSource;
pub use geometry::{Frame, FrameError, Point};
pub use lift::{
    classify_lift, cut_off_squat, LiftClassification, LiftClassifierConfig, LiftHint, LiftType,
    TrackPoint,
};
pub use metric::{CorrelationMetric, Zncc};
pub use motion::Track;
pub use overlay::{
    render_overlay, render_rep_bottoms, segment_crosses_gap, Color, OverlayStyle,
    OverlayStyleBuilder,
};
pub use patch::{extract_patch, Patch};
pub use path_lift::lift_from_path;
pub use plate_finder::{find_plates, PlateCandidate, PlateFinderConfig, PlateFinderConfigBuilder};
pub use preprocessor::{Preprocessor, PreprocessorChain};
pub use rep::{
    segment_reps, segment_reps_for_lift, PhaseOrder, Rep, RepSegmentationConfig,
    RepSegmentationConfigBuilder,
};
pub use rep_metrics::{
    all_rep_metrics, linear_trend, rep_metrics, set_duration_seconds, stop_set_evaluation,
    velocity_loss_percent, RepMetrics, StopSet,
};
pub use seed_proposal::{
    propose_seed, FrameDetections, SeedProposal, SeedProposalConfig, SeedProposalConfigBuilder,
};
pub use session::{
    Gap, Sample, SessionState, Source, TrackingSession, TrackingSessionConfig,
    TrackingSessionConfigBuilder,
};
pub use smoothing::{smooth_positions, SmoothingError};
pub use suggest::{
    suggest_tracker, TrackerKind, TrackerSuggestionConfig, TrackerSuggestionConfigBuilder,
};
pub use tracker::{
    StepOutcome, TemplateTracker, TemplateTrackerConfig, TemplateTrackerConfigBuilder,
    TemplateTrackerError, Tracker,
};
pub use tuning::{
    color_tracker_config, default_circle_tracker_config, default_color_tracker_config,
    default_session_config, default_tracker_config, rep_segmentation_config, session_config,
    tracker_config, TrackerTuning, DEFAULT_ANCHOR_FLOOR, DEFAULT_COAST_LIMIT, DEFAULT_MIN_SCORE,
    DEFAULT_PATCH_RADIUS, DEFAULT_REACQUIRE_MIN_SCORE, DEFAULT_SEARCH_RADIUS,
    DEFAULT_UPDATE_THRESHOLD,
};
pub use velocity::{velocity_series, VelocityError, VelocitySample, VelocityUnit};
pub use video_sink::VideoSink;
