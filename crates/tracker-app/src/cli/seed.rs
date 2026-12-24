//! The seed a `track` run starts from, the lift it implies, and the
//! `<stem>.run.json` that records both.

use std::path::PathBuf;

use tracker_core::{LiftClassification, LiftHint, LiftType, PathPoint, Point};

use super::CliError;
use crate::frame_cache::FrameDecoder;
use crate::lift_choice::{lift_label, lift_question, plain_reason, BENCH_NOTE};
use crate::run_info::{lift_provenance, RunInfo};
use crate::run_notes::{lost_bar_note, no_reps_note};

/// What the auto pre-pass decided, beyond the seed itself.
#[derive(Debug, Clone, PartialEq)]
pub struct AutoSeedInfo {
    pub lift_reason: String,
    pub detected_plate_px: f64,
    pub confidence: f64,
    /// What an unknown lift can still be narrowed down to.
    pub hint: Option<LiftHint>,
    /// The lift the search named; `--lift` does not change it.
    pub lift: LiftType,
}

/// The seed a run tracks from, plus the lift it implies. `auto` is `Some`
/// only when the pre-pass proposed the seed (such a run is unverified).
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedSeed {
    pub frame_index: u64,
    pub position: Point,
    pub lift: LiftType,
    pub auto: Option<AutoSeedInfo>,
    /// `true` when the lift is the one given with `--lift`.
    pub lift_chosen: bool,
    /// `true` when the lift was named from the tracked path, over what the
    /// search before tracking said.
    pub lift_from_path: bool,
}

impl ResolvedSeed {
    /// A user-supplied seed: lift unknown (today's behaviour), no provenance.
    pub fn manual(frame_index: u64, position: Point) -> Self {
        Self {
            frame_index,
            position,
            lift: LiftType::Unknown,
            auto: None,
            lift_chosen: false,
            lift_from_path: false,
        }
    }

    /// Takes the person's lift, when they gave one, over the app's answer.
    pub fn choose(mut self, lift: Option<LiftType>) -> Self {
        if let Some(lift) = lift {
            self.lift = lift;
            self.lift_chosen = true;
        }
        self
    }

    /// Names the lift again from the whole tracked path, which wins over the
    /// automatic answer and never over `--lift`. A manual seed comes without
    /// a plate size, which the rule needs, so it is left as it is.
    pub fn after_tracking(mut self, path: &[PathPoint]) -> Self {
        let Some(auto) = &mut self.auto else {
            return self;
        };
        if self.lift_chosen {
            return self;
        }
        let before = LiftClassification {
            lift: self.lift,
            hint: auto.hint,
            reason: auto.lift_reason.clone(),
        };
        let plate = auto.detected_plate_px;
        if let Some(after) = crate::prepass::lift_changed_by_path(&before, path, plate) {
            self.lift = after.lift;
            self.lift_from_path = true;
            auto.hint = after.hint;
            auto.lift_reason = plain_reason(&after.reason);
        }
        self
    }
}

/// What an automatic run warns about once it has its reps. A manual run has
/// nothing to add.
pub fn run_warnings(
    seed: &ResolvedSeed,
    path: &[PathPoint],
    reps: usize,
    gaps: u64,
    reseeds: u64,
    gave_up: bool,
) -> Vec<String> {
    let Some(auto) = &seed.auto else {
        return Vec::new();
    };
    let before = LiftClassification {
        lift: auto.lift,
        hint: auto.hint,
        reason: auto.lift_reason.clone(),
    };
    let app = crate::prepass::lift_after_tracking(before, path, auto.detected_plate_px);
    let no_reps = (seed.lift_chosen && reps == 0)
        .then(|| no_reps_note(seed.lift, app.lift))
        .flatten();
    [lost_bar_note(gaps, reseeds, gave_up), no_reps]
        .into_iter()
        .flatten()
        .collect()
}

/// What a run says about the lift. `None` for a manual seed without
/// `--lift`, where nothing was chosen or looked for.
pub fn lift_line(seed: &ResolvedSeed) -> Option<String> {
    let label = lift_label(seed.lift);
    if seed.lift_chosen {
        let note = match seed.lift {
            LiftType::Bench => format!(". {BENCH_NOTE}"),
            _ => String::new(),
        };
        return Some(format!("lift: {label} (chosen with --lift){note}"));
    }
    let auto = seed.auto.as_ref()?;
    if seed.lift_from_path && seed.lift != LiftType::Unknown {
        return Some(format!(
            "lift: {label} (from the tracked path: {}; use --lift to change it)",
            auto.lift_reason
        ));
    }
    let mut line = format!("lift: {label} ({})", auto.lift_reason);
    if seed.lift == LiftType::Unknown {
        let question = lift_question(auto.hint);
        // The reason for "squat or bench press" asks by itself.
        let asked = auto.lift_reason.starts_with(question);
        let ask = if asked {
            "Choose with".to_string()
        } else {
            format!("{question} Use")
        };
        line.push_str(&format!("\n{ask} --lift squat|bench|deadlift"));
    }
    Some(line)
}

/// Resolves the seed for a run. `Some(manual)` is used as-is without
/// touching the decoder; `None` runs the unseeded pre-pass over
/// `frame_count` frames and accepts its proposal. No proposal is a clean
/// error, never a panic.
pub fn resolve_seed<D>(
    manual: Option<(u64, Point)>,
    decoder: &mut D,
    frame_count: u64,
    on_progress: impl FnMut(u64, u64),
) -> Result<ResolvedSeed, CliError>
where
    D: FrameDecoder<Frame = tracker_core::Frame>,
    D::Error: std::fmt::Display,
{
    if let Some((frame_index, position)) = manual {
        return Ok(ResolvedSeed::manual(frame_index, position));
    }
    let proposal = crate::prepass::run_prepass(
        decoder,
        frame_count,
        crate::prepass::DEFAULT_PREPASS_STRIDE,
        &std::sync::atomic::AtomicBool::new(false),
        on_progress,
    )?;
    let Some(p) = proposal else {
        return Err(
            "no bar could be found automatically (no moving plate-like circle); \
             pass --seed-frame and --seed to track manually"
                .into(),
        );
    };
    Ok(ResolvedSeed {
        frame_index: p.frame_index,
        position: p.position,
        lift: p.lift.lift,
        auto: Some(AutoSeedInfo {
            lift_reason: plain_reason(&p.lift.reason),
            lift: p.lift.lift,
            detected_plate_px: p.plate_diameter_px,
            confidence: p.confidence,
            hint: p.lift.hint,
        }),
        lift_chosen: false,
        lift_from_path: false,
    })
}

/// Writes `<stem>.run.json`: the lift, who chose it, the seed, and whether a
/// person placed that seed (an auto-proposed one is unverified).
pub fn write_run_sidecar(
    out_dir: &std::path::Path,
    stem: &str,
    seed: &ResolvedSeed,
) -> Result<PathBuf, CliError> {
    let path = out_dir.join(format!("{stem}.run.json"));
    let (lift_reason, lift_chosen_by) = lift_provenance(
        seed.lift_chosen,
        seed.auto.as_ref().map(|a| a.lift_reason.as_str()),
    );
    crate::run_info::write_run_info(
        &path,
        &RunInfo {
            lift: crate::run_info::lift_name(seed.lift).to_string(),
            lift_reason,
            lift_chosen_by,
            verified: seed.auto.is_none(),
            seed_frame: seed.frame_index,
            seed: [seed.position.x, seed.position.y],
            detected_plate_px: seed.auto.as_ref().map(|a| a.detected_plate_px),
        },
    )
    .map_err(|e| e.to_string())?;
    Ok(path)
}
