//! The seed a `track` run starts from, the lift it implies, and the
//! `<stem>.run.json` that records both.

use std::path::PathBuf;

use tracker_core::{LiftType, Point};

use super::CliError;
use crate::frame_cache::FrameDecoder;

/// What the auto pre-pass decided, beyond the seed itself.
#[derive(Debug, Clone, PartialEq)]
pub struct AutoSeedInfo {
    pub lift_reason: String,
    pub detected_plate_px: f64,
    pub confidence: f64,
}

/// The seed a run tracks from, plus the lift it implies. `auto` is `Some`
/// only when the pre-pass proposed the seed (such a run is unverified).
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedSeed {
    pub frame_index: u64,
    pub position: Point,
    pub lift: LiftType,
    pub auto: Option<AutoSeedInfo>,
}

impl ResolvedSeed {
    /// A user-supplied seed: lift unknown (today's behaviour), no provenance.
    pub fn manual(frame_index: u64, position: Point) -> Self {
        Self {
            frame_index,
            position,
            lift: LiftType::Unknown,
            auto: None,
        }
    }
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
            lift_reason: p.lift.reason,
            detected_plate_px: p.plate_diameter_px,
            confidence: p.confidence,
        }),
    })
}

/// Writes `<stem>.run.json` for auto runs. Manual runs write nothing
/// (`Ok(None)`) and remove a stale sidecar of the same stem left by an
/// earlier auto run, so `grade` never reads a lift for a seeded run. A
/// missing sidecar reads back as "verified".
pub fn write_run_sidecar(
    out_dir: &std::path::Path,
    stem: &str,
    seed: &ResolvedSeed,
) -> Result<Option<PathBuf>, CliError> {
    let path = out_dir.join(format!("{stem}.run.json"));
    let Some(auto) = &seed.auto else {
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("failed to remove stale {}: {e}", path.display())),
        }
        return Ok(None);
    };
    crate::run_info::write_run_info(
        &path,
        &crate::run_info::RunInfo {
            lift: crate::run_info::lift_name(seed.lift).to_string(),
            lift_reason: auto.lift_reason.clone(),
            verified: false,
            seed_frame: seed.frame_index,
            seed: [seed.position.x, seed.position.y],
            detected_plate_px: auto.detected_plate_px,
        },
    )?;
    Ok(Some(path))
}
