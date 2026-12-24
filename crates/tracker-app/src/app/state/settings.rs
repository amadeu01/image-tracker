//! What a tracking run is configured with: tracker, filters and thresholds.

use crate::tracking;

/// User-editable tracking configuration (task 11.3): tracker kind, filter
/// chain, and the advanced `TrackerTuning` knobs, gathered on `AppState` so
/// the side panel's "Tracking settings" section can edit them before Track
/// and, in Review, before Re-track. Read fresh by `start_tracking` on every
/// run — there is no separate "apply" step, so changing a value between
/// runs simply takes effect the next time Track/Re-track is clicked; while
/// a run is active the panel renders these fields read-only (gated in
/// `side_panel.rs` on `!state.is_tracking()`), so "locked while running"
/// is a rendering concern, not a state one.
///
/// Filter chain order is fixed for v1 (documented here and in the panel):
/// Gaussian is always applied before Median when both are enabled — no
/// reordering UI yet (PLAN 11.3 allows this: "order fixed
/// gaussian-then-median is fine for v1").
#[derive(Debug, Clone, PartialEq)]
pub struct TrackingSettings {
    pub tracker_selection: tracking::TrackerSelection,
    pub gaussian_enabled: bool,
    pub gaussian_sigma: f64,
    pub median_enabled: bool,
    /// Neighborhood size for the median filter: 3 or 5 (side panel offers a
    /// combo box over just these two, per PLAN 11.3).
    pub median_k: u32,
    pub patch_radius: u32,
    /// `None` until the user changes it, so that each tracker keeps its own
    /// default (they differ between Template and Color).
    pub search_radius: Option<u32>,
    pub min_score: f64,
    pub update_threshold: f64,
    pub coast_limit: u32,
    pub reacquire_min_score: f64,
    /// Stop-set velocity-loss threshold (%, task 13.5): the Results
    /// header's "Stop set recommended" banner fires once any rep's loss
    /// (vs rep 1, `tracker_core::velocity_loss_percent`) reaches this
    /// value. Range 5-40 (side panel slider/`DragValue`), default 20 per
    /// the design spec. Persisted across restarts via
    /// `theme::load_stop_threshold`/`save_stop_threshold`, same as the
    /// theme override — it's a user preference, not run output.
    pub stop_threshold_pct: f64,
    /// Whether "Export all rep clips" (13.3) burns the per-rep bar-path
    /// overlay (19.1's scoping) into each rep clip rather than writing plain
    /// stream-copied MP4s (task 19.3). Default off — burning re-encodes via
    /// `render_rep_clip_overlay` (slower than the plain stream copy) rather
    /// than the instant `-c copy` cut, so it's an opt-in, not a surprise
    /// slowdown on the existing "just cut my clips" flow. Remembered across
    /// exports in the session and persisted the same way as the other user
    /// preferences on this struct (`theme::load_burn_overlay_in_rep_clips`/
    /// `save_burn_overlay_in_rep_clips`), not a one-off prompt, per the
    /// task's "remember the choice" requirement.
    pub burn_overlay_in_rep_clips: bool,
    /// Whether to automatically resume from the last tracked position when
    /// tracking hits `NeedsReseed` after a brief blur/occlusion, mirroring
    /// the CLI's recovery loop. Defaults to `true` so a GUI run finishes the
    /// whole video end-to-end; turn off to pause and reseed manually.
    pub auto_resume_on_loss: bool,
}

/// Default stop-set velocity-loss threshold (%, task 13.5's design spec).
pub const DEFAULT_STOP_THRESHOLD_PCT: f64 = 20.0;

/// Valid range for `TrackingSettings::patch_radius` (task 15.3): shared by
/// the Advanced DragValue in `settings_section.rs` and the scroll-to-resize
/// gesture on the video panel, so both writers clamp identically.
pub const PATCH_RADIUS_RANGE: std::ops::RangeInclusive<u32> = 4..=64;

/// The patch radius a run started right now would actually use (task 15.3):
/// the settings value clamped into [`PATCH_RADIUS_RANGE`]. Single source of
/// truth for the drawn seed-region rectangle, so the overlay always matches
/// the square the Template tracker will cut (side `2*r + 1` source pixels).
pub fn effective_patch_radius(settings: &TrackingSettings) -> u32 {
    settings
        .patch_radius
        .clamp(*PATCH_RADIUS_RANGE.start(), *PATCH_RADIUS_RANGE.end())
}

impl Default for TrackingSettings {
    fn default() -> Self {
        Self {
            tracker_selection: tracking::TrackerSelection::Auto,
            gaussian_enabled: false,
            gaussian_sigma: 1.5,
            median_enabled: false,
            median_k: 3,
            patch_radius: tracking::DEFAULT_PATCH_RADIUS,
            search_radius: None,
            min_score: tracking::DEFAULT_MIN_SCORE,
            update_threshold: tracking::DEFAULT_UPDATE_THRESHOLD,
            coast_limit: tracking::DEFAULT_COAST_LIMIT,
            reacquire_min_score: tracking::DEFAULT_REACQUIRE_MIN_SCORE,
            stop_threshold_pct: DEFAULT_STOP_THRESHOLD_PCT,
            burn_overlay_in_rep_clips: false,
            auto_resume_on_loss: true,
        }
    }
}

impl TrackingSettings {
    /// Builds the `PreprocessorChain` these settings describe, in the fixed
    /// gaussian-then-median order (see the struct doc comment).
    pub fn preprocessor_chain(&self) -> tracker_core::PreprocessorChain {
        let mut steps = Vec::new();
        if self.gaussian_enabled {
            steps.push(tracker_core::Preprocessor::GaussianBlur {
                sigma: self.gaussian_sigma,
            });
        }
        if self.median_enabled {
            steps.push(tracker_core::Preprocessor::Median { k: self.median_k });
        }
        tracker_core::PreprocessorChain::from_steps(steps)
    }

    /// Maps these settings onto a `tracking::TrackerTuning`, the shape
    /// `tracking::tracker_config`/`session_config`/`color_tracker_config`
    /// consume — the settings->`TrackingJob` mapping task 11.3 asks for.
    pub fn tuning(&self) -> tracking::TrackerTuning {
        tracking::TrackerTuning {
            patch_radius: Some(self.patch_radius),
            search_radius: self.search_radius,
            min_score: Some(self.min_score),
            update_threshold: Some(self.update_threshold),
            anchor_floor: None,
            coast_limit: Some(self.coast_limit),
            reacquire_min_score: Some(self.reacquire_min_score),
            preprocessor: self.preprocessor_chain(),
        }
    }

    /// Short human-readable summary of the resolved strategy, used for the
    /// "tracking started" event (task 11.3), e.g. `"template, gaussian σ1.5
    /// + median 3"` or `"auto"` when no filters are enabled.
    pub fn describe(&self) -> String {
        let kind = match self.tracker_selection {
            tracking::TrackerSelection::Auto => "auto",
            tracking::TrackerSelection::Template => "template",
            tracking::TrackerSelection::Color => "color",
            tracking::TrackerSelection::Circle => "circle",
        };
        let mut parts = Vec::new();
        if self.gaussian_enabled {
            parts.push(format!("gaussian σ{:.1}", self.gaussian_sigma));
        }
        if self.median_enabled {
            parts.push(format!("median {}", self.median_k));
        }
        if parts.is_empty() {
            kind.to_string()
        } else {
            format!("{kind}, {}", parts.join(" + "))
        }
    }
}
