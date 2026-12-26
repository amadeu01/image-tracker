//! Headless CLI mode (task 3.4): `tracker-app track <video> --seed-frame N
//! --seed X,Y --out <dir>` runs the same tracking pipeline the GUI drives
//! (2.6's `TemplateTracker`/`TrackingSession`, sequential `FfmpegFrameSource`)
//! without an egui window, then writes the overlay MP4 (3.1 `render_overlay`
//! + 3.2 `FfmpegVideoSink`) and CSV/JSON exports (3.3) to `--out`.
//!
//! This exists so the pipeline can be exercised end-to-end against every
//! `test_videos/` clip from a script, without a human driving the GUI for
//! each one.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use tracker_core::{
    all_rep_metrics, export_csv, export_json, export_reps_csv, export_reps_json, hue_histogram,
    recommend_marker_hues, segment_reps_for_lift, velocity_series, Calibration, HueHistogramConfig,
    LiftType, Point, Preprocessor, Source,
};

use crate::counting_start::counting_start_note;
use crate::ffprobe;
use crate::frame_cache::FrameDecoder;
use crate::overlay_export::render_overlay_video;
use crate::partial_file;
use crate::seek_source::SeekingFrameDecoder;
use crate::tracking;

mod seed;
use seed::run_warnings;
pub use seed::{lift_line, resolve_seed, write_run_sidecar, AutoSeedInfo, ResolvedSeed};

/// Parsed `track` subcommand arguments.
#[derive(Debug)]
pub struct TrackArgs {
    pub video_path: PathBuf,
    /// `--seed-frame`/`--seed` are given together (manual) or not at all
    /// (auto: the pre-pass proposes the seed and the lift type).
    pub seed_frame: Option<u64>,
    pub seed: Option<Point>,
    pub out_dir: PathBuf,
    /// Optional tracker tuning overrides (task 3.6): `--patch-radius`,
    /// `--search-radius`, `--min-score`, `--update-threshold`,
    /// `--coast-limit`, `--reacquire-min-score`, and (11.3) a repeatable
    /// `--filter gaussian:<sigma>`/`--filter median:<k>` chain, applied in
    /// flag order to both the template and color tracker paths. Unset
    /// fields fall back to `tracking`'s defaults; an absent `--filter`
    /// leaves the chain empty (no filtering, unchanged from before 11.3).
    pub tuning: tracking::TrackerTuning,
    /// `--tracker auto|template|color|circle` (task 4.3, 17.5): which
    /// tracker to run. Defaults to `Auto` (suggest from the seed patch);
    /// `circle` (the plate-circle tracker, audit F6) is never chosen by
    /// `Auto` and must be selected explicitly.
    pub tracker_selection: tracking::TrackerSelection,
    /// Optional calibration (task 5.4): `--cal x1,y1,x2,y2` (two points)
    /// plus `--cal-length-m <meters>`, the known real-world distance
    /// between them. When both are given, velocity/rep metrics are
    /// computed in m/s/meters instead of px/s/px.
    pub cal_points: Option<(Point, Point)>,
    pub cal_length_m: Option<f64>,
    /// `--lift squat|bench|deadlift`: the lift the person says it is. Wins
    /// over the automatic answer.
    pub lift: Option<LiftType>,
}

/// What `track --help` prints.
pub const TRACK_HELP: &str = "\
Follow the bar in a video and count the reps.

usage: tracker-app track <video> [--seed-frame N --seed X,Y] [--lift squat|bench|deadlift] --out <dir>

  --out <dir>        where the results are written
  --seed-frame N     frame on which you mark the bar, together with --seed
  --seed X,Y         where the bar is on that frame, in pixels
                     (leave both out to let the app look for the bar)
  --lift squat|bench|deadlift
                     say which lift it is: Squat, Bench press or Deadlift.
                     Reps are counted for that lift, and your choice wins over
                     the app's own answer. Bench press was tried on only two
                     videos so far.
  --cal x1,y1,x2,y2  two points a known distance apart, with --cal-length-m,
  --cal-length-m M   to get meters instead of pixels

more: --tracker auto|template|color|circle, --filter gaussian:S|median:K,
--patch-radius, --search-radius, --min-score, --update-threshold,
--anchor-floor, --coast-limit, --reacquire-min-score
";

/// Whether the person asked for help rather than a run.
pub fn wants_help(args: &[String]) -> bool {
    args.iter().any(|a| a == "--help" || a == "-h")
}

/// Everything that can go wrong parsing CLI args, probing, tracking, or
/// writing outputs — collapsed to a single string for `main`'s exit path.
pub type CliError = String;

/// Parses one `--filter` argument's value (11.3): `gaussian:<sigma>` or
/// `median:<k>`. Repeatable on the command line; `parse_track_args` collects
/// each occurrence in order into a `PreprocessorChain`, so `--filter
/// median:3 --filter gaussian:1.5` filters median-then-gaussian, matching
/// flag order exactly (this is also the shared parser 11.4's `compare`
/// subcommand will reuse for its own `--filter` flags).
pub fn parse_filter_spec(spec: &str) -> Result<Preprocessor, CliError> {
    let (kind, param) = spec.split_once(':').ok_or_else(|| {
        format!("bad --filter: expected gaussian:<sigma> or median:<k>, got {spec}")
    })?;
    match kind {
        "gaussian" => {
            let sigma: f64 = param
                .trim()
                .parse()
                .map_err(|_| format!("bad --filter: expected gaussian:<sigma>, got {spec}"))?;
            Ok(Preprocessor::GaussianBlur { sigma })
        }
        "median" => {
            let k: u32 = param
                .trim()
                .parse()
                .map_err(|_| format!("bad --filter: expected median:<k>, got {spec}"))?;
            Ok(Preprocessor::Median { k })
        }
        _ => Err(format!(
            "bad --filter: expected gaussian:<sigma> or median:<k>, got {spec}"
        )),
    }
}

/// Parses `track <video> --seed-frame N --seed X,Y --out <dir>` from the
/// args following the subcommand name itself.
#[expect(
    clippy::too_many_lines,
    reason = "longer than the limit when the rule arrived; split in a later change"
)]
pub fn parse_track_args(args: &[String]) -> Result<TrackArgs, CliError> {
    let mut video_path: Option<PathBuf> = None;
    let mut seed_frame: Option<u64> = None;
    let mut seed: Option<Point> = None;
    let mut out_dir: Option<PathBuf> = None;
    let mut tuning = tracking::TrackerTuning::default();
    let mut tracker_selection = tracking::TrackerSelection::default();
    let mut cal_points: Option<(Point, Point)> = None;
    let mut cal_length_m: Option<f64> = None;
    let mut lift: Option<LiftType> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--seed-frame" => {
                let v = args.get(i + 1).ok_or("--seed-frame needs a value")?;
                seed_frame = Some(v.parse().map_err(|_| format!("bad --seed-frame: {v}"))?);
                i += 2;
            }
            "--seed" => {
                let v = args.get(i + 1).ok_or("--seed needs a value (X,Y)")?;
                let (x, y) = v
                    .split_once(',')
                    .ok_or_else(|| format!("bad --seed (expected X,Y): {v}"))?;
                let x: f64 = x.trim().parse().map_err(|_| format!("bad --seed x: {v}"))?;
                let y: f64 = y.trim().parse().map_err(|_| format!("bad --seed y: {v}"))?;
                seed = Some(Point::new(x, y));
                i += 2;
            }
            "--lift" => {
                let v = args
                    .get(i + 1)
                    .ok_or("--lift needs a value: squat, bench or deadlift")?;
                lift = Some(crate::lift_choice::parse_lift(v)?);
                i += 2;
            }
            "--out" => {
                let v = args.get(i + 1).ok_or("--out needs a value")?;
                out_dir = Some(PathBuf::from(v));
                i += 2;
            }
            "--patch-radius" => {
                let v = args.get(i + 1).ok_or("--patch-radius needs a value")?;
                tuning.patch_radius =
                    Some(v.parse().map_err(|_| format!("bad --patch-radius: {v}"))?);
                i += 2;
            }
            "--search-radius" => {
                let v = args.get(i + 1).ok_or("--search-radius needs a value")?;
                tuning.search_radius =
                    Some(v.parse().map_err(|_| format!("bad --search-radius: {v}"))?);
                i += 2;
            }
            "--min-score" => {
                let v = args.get(i + 1).ok_or("--min-score needs a value")?;
                tuning.min_score = Some(v.parse().map_err(|_| format!("bad --min-score: {v}"))?);
                i += 2;
            }
            "--update-threshold" => {
                let v = args.get(i + 1).ok_or("--update-threshold needs a value")?;
                tuning.update_threshold = Some(
                    v.parse()
                        .map_err(|_| format!("bad --update-threshold: {v}"))?,
                );
                i += 2;
            }
            "--anchor-floor" => {
                let v = args.get(i + 1).ok_or("--anchor-floor needs a value")?;
                tuning.anchor_floor =
                    Some(v.parse().map_err(|_| format!("bad --anchor-floor: {v}"))?);
                i += 2;
            }
            "--coast-limit" => {
                let v = args.get(i + 1).ok_or("--coast-limit needs a value")?;
                tuning.coast_limit =
                    Some(v.parse().map_err(|_| format!("bad --coast-limit: {v}"))?);
                i += 2;
            }
            "--reacquire-min-score" => {
                let v = args
                    .get(i + 1)
                    .ok_or("--reacquire-min-score needs a value")?;
                tuning.reacquire_min_score = Some(
                    v.parse()
                        .map_err(|_| format!("bad --reacquire-min-score: {v}"))?,
                );
                i += 2;
            }
            "--tracker" => {
                let v = args.get(i + 1).ok_or("--tracker needs a value")?;
                tracker_selection = v.parse()?;
                i += 2;
            }
            "--filter" => {
                let v = args.get(i + 1).ok_or("--filter needs a value")?;
                tuning.preprocessor.push(parse_filter_spec(v)?);
                i += 2;
            }
            "--cal" => {
                let v = args.get(i + 1).ok_or("--cal needs a value (x1,y1,x2,y2)")?;
                let parts: Vec<&str> = v.split(',').collect();
                if parts.len() != 4 {
                    return Err(format!("bad --cal (expected x1,y1,x2,y2): {v}"));
                }
                let nums: Result<Vec<f64>, _> = parts.iter().map(|p| p.trim().parse()).collect();
                let nums: Vec<f64> = nums.map_err(|_| format!("bad --cal (non-numeric): {v}"))?;
                cal_points = Some((Point::new(nums[0], nums[1]), Point::new(nums[2], nums[3])));
                i += 2;
            }
            "--cal-length-m" => {
                let v = args.get(i + 1).ok_or("--cal-length-m needs a value")?;
                cal_length_m = Some(v.parse().map_err(|_| format!("bad --cal-length-m: {v}"))?);
                i += 2;
            }
            other if video_path.is_none() && !other.starts_with("--") => {
                video_path = Some(PathBuf::from(other));
                i += 1;
            }
            other => return Err(format!("unrecognized argument: {other}")),
        }
    }

    if seed_frame.is_some() != seed.is_some() {
        return Err(
            "--seed-frame and --seed must be given together (or neither, to auto-detect the bar)"
                .into(),
        );
    }

    Ok(TrackArgs {
        video_path: video_path.ok_or("missing <video> argument")?,
        seed_frame,
        seed,
        out_dir: out_dir.ok_or("missing --out")?,
        tuning,
        tracker_selection,
        cal_points,
        cal_length_m,
        lift,
    })
}

/// Rep segmentation honouring the lift's phase order (a deadlift is
/// concentric-first); `Unknown` keeps the eccentric-first default.
fn segment_run_reps(
    lift: LiftType,
    velocity: &[tracker_core::VelocitySample],
    calibration: Option<&Calibration>,
    plate_px: Option<f64>,
) -> Vec<tracker_core::Rep> {
    segment_reps_for_lift(lift, velocity, tracking::rep_config(calibration, plate_px))
}

/// Runs the `track` subcommand: probe -> track (blocking, on this thread) ->
/// render overlay MP4 -> write CSV/JSON, all under `args.out_dir`.
#[tracing::instrument(skip_all, fields(video = %args.video_path.display(), out_dir = %args.out_dir.display()))]
#[expect(
    clippy::too_many_lines,
    reason = "longer than the limit when the rule arrived; split in a later change"
)]
pub fn run_track(args: TrackArgs) -> Result<(), CliError> {
    let metadata = ffprobe::probe(&args.video_path)
        .map_err(|e| format!("failed to probe {}: {e}", args.video_path.display()))?;

    std::fs::create_dir_all(&args.out_dir)
        .map_err(|e| format!("failed to create out dir {}: {e}", args.out_dir.display()))?;

    let manual = args.seed_frame.zip(args.seed);
    let seed = if let Some((frame_index, position)) = manual {
        ResolvedSeed::manual(frame_index, position)
    } else {
        let frame_count = metadata.frame_count.ok_or_else(|| {
            "could not determine the video's frame count for auto-detection; \
             pass --seed-frame and --seed manually"
                .to_string()
        })?;
        let mut decoder = SeekingFrameDecoder::new(
            args.video_path.clone(),
            metadata.display_width(),
            metadata.display_height(),
            metadata.fps_num,
            metadata.fps_den,
        );
        let mut last_decile = 0;
        let seed = resolve_seed(None, &mut decoder, frame_count, |done, total| {
            let decile = done * 10 / total.max(1);
            if decile > last_decile {
                last_decile = decile;
                eprintln!("pre-pass: {}% ({done}/{total} samples)", decile * 10);
            }
        })?;
        if let Some(auto) = &seed.auto {
            println!(
                "seed proposal: frame {} at ({:.1}, {:.1}), plate {:.1} px, confidence {:.2}",
                seed.frame_index,
                seed.position.x,
                seed.position.y,
                auto.detected_plate_px,
                auto.confidence
            );
            println!("UNVERIFIED: seed was auto-proposed; confirm or pass --seed-frame/--seed");
            if let Some(note) =
                counting_start_note(seed.frame_index, metadata.fps_num, metadata.fps_den)
            {
                println!("{note}");
            }
        }
        seed
    };
    let seed = seed.choose(args.lift);

    let handle = tracking::spawn_tracking(tracking::TrackingJob {
        video_path: args.video_path.clone(),
        width: metadata.display_width(),
        height: metadata.display_height(),
        fps_num: metadata.fps_num,
        fps_den: metadata.fps_den,
        seed_frame_index: seed.frame_index,
        seed_position: seed.position,
        tracker_config: tracking::tracker_config(args.tuning.clone()),
        session_config: tracking::session_config(args.tuning.clone()),
        tracker_selection: args.tracker_selection,
        color_tracker_config: tracking::color_tracker_config(args.tuning.clone()),
    });

    // Headless: no UI to place a new seed on NeedsReseed. Best-effort
    // auto-recovery instead of giving up: resume from the last known
    // position at the frame the session paused on. This is a worse seed
    // than a human would pick (no re-examination of the frame), but it lets
    // a single CLI run produce a full path + honest reseed-event count for
    // judging tracker quality end-to-end, rather than truncating the run at
    // the first loss.
    let mut run_state = tracking::TrackingRunState::started();
    let mut reseed_events: u64 = 0;
    // recv() Err means the worker thread exited without sending Done/Error.
    while let Ok(msg) = handle.messages.recv() {
        let needs_reseed = matches!(
            &msg,
            tracking::TrackingMessage::Progress {
                state: tracker_core::SessionState::NeedsReseed,
                ..
            }
        );
        let done = run_state.apply(msg);
        if done {
            break;
        }
        if needs_reseed {
            // 10.9: resume at the *current* paused frame
            // (`last_frame_index`, now sourced from
            // `TrackingSession::frame_index()` rather than the last
            // recorded sample) using the last *tracked* (not
            // coasted/interpolated) position -- `last_tracked_position`
            // (10.2) -- rather than `last_position`, which during a gap is
            // wherever the linear interpolation toward coasted-garbage last
            // landed (e.g. the rack, y=12). Reseeding onto interpolated
            // garbage was silently producing a worse-than-nothing new seed;
            // reseeding at a stale frame index was worse still: it fed the
            // same already-recorded frame back into `reseed` on every
            // iteration, which (before the `TrackingSession::reseed`
            // monotonic-samples fix) minted duplicate/regressing samples
            // and effectively never advanced past that frame.
            let (Some(idx), Some(pos)) =
                (run_state.last_frame_index, run_state.last_tracked_position)
            else {
                break; // shouldn't happen: Progress always sets both once tracking has started
            };
            reseed_events += 1;
            tracing::warn!(
                video_frame_index = idx,
                x = pos.x,
                y = pos.y,
                reseed_events,
                "headless auto-resume: reseeding from last *tracked* position"
            );
            handle.resume(idx, pos);
        }
    }

    // 17.4b: `Lost` is terminal — the worker ends the run itself (see
    // `tracking::run_tracking_loop`) rather than pausing for a reseed, so
    // by the time we get here the loop above has already fallen through to
    // `Done` with whatever partial path it collected. Report that
    // distinctly from a normal reseed-recovery completion: this is the
    // honest "the run gave up, here's what it saw before that" case the
    // audit asked for (F4/F5), not "tracked cleanly to the end".
    if run_state.session_state == Some(tracker_core::SessionState::Lost) {
        eprintln!(
            "warning: tracking lost the object at frame {} (sustained low identity confidence) \
             and stopped rather than auto-resuming from an untrustworthy position; \
             exporting the partial path collected up to that frame ({reseed_events} reseed \
             event(s) before that)",
            run_state.last_frame_index.unwrap_or_default()
        );
        tracing::warn!(
            video_frame_index = run_state.last_frame_index,
            reseed_events,
            "run ended: tracking lost, not auto-resumed"
        );
    }

    if let Some(err) = &run_state.error {
        return Err(format!("tracking error: {err}"));
    }
    let Some(bar_path) = run_state.bar_path.clone() else {
        return Err(format!(
            "tracking worker exited without completing (after {} frame(s) processed, {reseed_events} reseed event(s))",
            run_state.frames_processed
        ));
    };

    let stem = args
        .video_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("out");

    // Optional calibration (task 5.4): both `--cal` and `--cal-length-m`
    // must be given; a mismatched pair (one but not the other) is treated
    // as "no calibration" rather than an error, since the CLI's job is to
    // produce best-effort output, not fail a whole run over one flag.
    let cal = match (args.cal_points, args.cal_length_m) {
        (Some((a, b)), Some(len)) => match Calibration::new(a, b, len) {
            Ok(c) => Some(c),
            Err(e) => {
                tracing::warn!("ignoring --cal: {e}");
                None
            }
        },
        _ => None,
    };

    let seed = seed.after_tracking(bar_path.points());
    if let Some(line) = lift_line(&seed) {
        println!("{line}");
    }

    // Velocity/rep metrics (task 5.2-5.4): best-effort -- a bar path too
    // short to differentiate (e.g. a single point) just yields no
    // velocity/reps rather than failing the whole run. But a failure here
    // must never be *silent* (10.9): before this fix, `.ok()` swallowed
    // `VelocityError` outright, so a reseed-produced duplicate/regressing
    // frame index (see `TrackingSession::reseed`) tripped
    // `NonMonotonicTime` and the run finished "successfully" with a
    // header-only reps.csv and no indication anything had gone wrong.
    let velocity = match velocity_series(bar_path.points(), 5, cal.as_ref()) {
        Ok(v) => Some(v),
        Err(e) => {
            eprintln!(
                "warning: could not compute velocity/reps for {}: {e} \
                 (positions are still exported; velocity columns and reps.csv will be empty)",
                args.video_path.display()
            );
            tracing::error!(
                error = %e,
                points = bar_path.points().len(),
                "velocity_series failed; exporting positions only, no velocity/reps"
            );
            None
        }
    };
    // `RepSegmentationConfig`'s default `min_velocity` (5.0) is tuned for
    // uncalibrated px/s data; m/s bar speeds are typically well under 1-2
    // m/s, so with a `Calibration` the dead-band must be overridden much
    // smaller (per `rep.rs`'s own doc comment) or every sample stays
    // `Idle` and zero reps are ever detected.
    let reps = velocity
        .as_ref()
        .map(|v| {
            let plate_px = seed.auto.as_ref().map(|a| a.detected_plate_px);
            segment_run_reps(seed.lift, v, cal.as_ref(), plate_px)
        })
        .unwrap_or_default();
    let metrics = velocity
        .as_ref()
        .map(|v| all_rep_metrics(&reps, v, bar_path.points(), cal.as_ref()))
        .unwrap_or_default();

    let csv_path = args.out_dir.join(format!("{stem}.csv"));
    let json_path = args.out_dir.join(format!("{stem}.json"));
    let reps_csv_path = args.out_dir.join(format!("{stem}.reps.csv"));
    let reps_json_path = args.out_dir.join(format!("{stem}.reps.json"));
    let overlay_path = args.out_dir.join(format!("{stem}.overlay.mp4"));

    write_export(
        &csv_path,
        &export_csv(&bar_path, cal.as_ref(), velocity.as_deref()),
    )?;
    write_export(
        &json_path,
        &export_json(&bar_path, cal.as_ref(), velocity.as_deref()),
    )?;
    write_export(&reps_csv_path, &export_reps_csv(&metrics))?;
    write_export(&reps_json_path, &export_reps_json(&metrics))?;
    let run_info = write_run_sidecar(&args.out_dir, stem, &seed)?;
    let unverified = if seed.auto.is_some() {
        " (UNVERIFIED)"
    } else {
        ""
    };
    println!("run info{unverified} -> {}", run_info.display());
    tracing::info!(
        csv_path = %csv_path.display(),
        json_path = %json_path.display(),
        reps_csv_path = %reps_csv_path.display(),
        reps_json_path = %reps_json_path.display(),
        overlay_path = %overlay_path.display(),
        "wrote track exports"
    );

    render_overlay_video(
        &args.video_path,
        &overlay_path,
        metadata.display_width(),
        metadata.display_height(),
        metadata.fps_num,
        metadata.fps_den,
        &bar_path,
        &reps,
        &AtomicBool::new(false),
    )
    .map_err(|e| e.to_string())?;

    let found = bar_path
        .points()
        .iter()
        .filter(|p| p.source == Source::Tracked)
        .count();
    let interpolated = bar_path.points().len() - found;
    println!(
        "{}: {} points ({found} tracked, {interpolated} interpolated), {} gap(s), {reseed_events} reseed event(s) needed -> {} / {} / {}",
        args.video_path.display(),
        bar_path.points().len(),
        bar_path.gaps().len(),
        csv_path.display(),
        json_path.display(),
        overlay_path.display(),
    );

    let gave_up = run_state.session_state == Some(tracker_core::SessionState::Lost);
    let gaps = bar_path.gaps().len() as u64;
    let path = bar_path.points();
    let found_reps = metrics.len();
    for warning in run_warnings(&seed, path, found_reps, gaps, reseed_events, gave_up) {
        println!("{warning}");
    }

    for (i, m) in metrics.iter().enumerate() {
        let unit = match m.unit {
            tracker_core::VelocityUnit::PixelsPerSecond => "px/s",
            tracker_core::VelocityUnit::MetersPerSecond => "m/s",
        };
        let depth_unit = if cal.is_some() { "m" } else { "px" };
        println!(
            "rep {i}: depth={:.3}{depth_unit} peak={:.3}{unit} mean={:.3}{unit} ({} interpolated sample(s) excluded)",
            m.depth, m.peak_concentric_speed, m.mean_concentric_velocity, m.excluded_interpolated_samples
        );
    }
    if metrics.is_empty() {
        if velocity.is_none() {
            println!("(no reps: velocity could not be computed -- see warning above)");
        } else {
            println!("(no reps detected)");
        }
    }
    println!(
        "reps -> {} / {}",
        reps_csv_path.display(),
        reps_json_path.display()
    );

    Ok(())
}

fn write_export(path: &Path, contents: &str) -> Result<(), String> {
    partial_file::write_whole(path, contents)
        .map_err(|e| format!("failed to write {}: {e}", path.display()))
}

// --- `advise` subcommand (task 6.2) ---

/// Parsed `advise` subcommand arguments.
pub struct AdviseArgs {
    pub video_path: PathBuf,
    /// How many recommendations to print. Defaults to 3.
    pub top_n: usize,
}

/// Parses `advise <video> [--top-n N]` from the args following the
/// subcommand name itself.
pub fn parse_advise_args(args: &[String]) -> Result<AdviseArgs, CliError> {
    let mut video_path: Option<PathBuf> = None;
    let mut top_n: usize = 3;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--top-n" => {
                let v = args.get(i + 1).ok_or("--top-n needs a value")?;
                top_n = v.parse().map_err(|_| format!("bad --top-n: {v}"))?;
                i += 2;
            }
            other if video_path.is_none() && !other.starts_with("--") => {
                video_path = Some(PathBuf::from(other));
                i += 1;
            }
            other => return Err(format!("unrecognized argument: {other}")),
        }
    }

    Ok(AdviseArgs {
        video_path: video_path.ok_or("missing <video> argument")?,
        top_n,
    })
}

/// Number of frames sampled across the video's duration for the hue
/// histogram (task 6.2): spread out rather than clustered near the start,
/// so a quick-cut intro/outro doesn't dominate the recommendation.
const ADVISE_SAMPLE_COUNT: u64 = 10;

/// Runs the `advise` subcommand (task 6.2, "Marker Color Advisor",
/// CONTEXT.md): probes the video, seeks to `ADVISE_SAMPLE_COUNT` frames
/// spread evenly across its duration, builds a hue histogram (6.1) over
/// them, and prints ranked marker-hue recommendations.
pub fn run_advise(args: AdviseArgs) -> Result<(), CliError> {
    let metadata = ffprobe::probe(&args.video_path)
        .map_err(|e| format!("failed to probe {}: {e}", args.video_path.display()))?;

    // ffprobe's `nb_frames` is absent for some containers; fall back to a
    // conservative guess (a few hundred frames) rather than failing the
    // whole command over a purely cosmetic sampling-spread concern.
    let frame_count = metadata.frame_count.unwrap_or(300).max(1);

    let mut decoder = SeekingFrameDecoder::new(
        args.video_path.clone(),
        metadata.display_width(),
        metadata.display_height(),
        metadata.fps_num,
        metadata.fps_den,
    );

    let mut frames = Vec::new();
    for i in 0..ADVISE_SAMPLE_COUNT {
        // Evenly spread sample indices across [0, frame_count), inclusive
        // of neither the very first partial second nor the very last
        // (which is sometimes truncated), by sampling the frame_count/N
        // midpoints rather than the endpoints.
        let index = (i * frame_count) / ADVISE_SAMPLE_COUNT;
        match decoder.decode_frame(index) {
            Ok(frame) => frames.push(frame),
            Err(e) => {
                tracing::warn!(video_frame_index = index, "advise: skipping frame: {e}");
            }
        }
    }

    if frames.is_empty() {
        return Err(format!(
            "could not decode any sample frames from {}",
            args.video_path.display()
        ));
    }

    let frame_refs: Vec<&tracker_core::Frame> = frames.iter().collect();
    let hist = hue_histogram(&frame_refs, HueHistogramConfig::default());
    let recommendations = recommend_marker_hues(&hist, args.top_n);

    println!(
        "{}: sampled {} frame(s), {} scene pixel(s) counted",
        args.video_path.display(),
        frames.len(),
        hist.total_counted()
    );
    if recommendations.is_empty() {
        println!("(no recommendations)");
    }
    for (rank, rec) in recommendations.iter().enumerate() {
        println!(
            "{}. {} ({:.0}\u{b0}) -- scene presence {:.1}%",
            rank + 1,
            rec.name,
            rec.hue_degrees,
            rec.scene_presence * 100.0
        );
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_full_track_args() {
        let args: Vec<String> = vec![
            "video.mp4",
            "--seed-frame",
            "42",
            "--seed",
            "10.5,20.25",
            "--out",
            "out/dir",
        ]
        .into_iter()
        .map(String::from)
        .collect();

        let parsed = parse_track_args(&args).unwrap();
        assert_eq!(parsed.video_path, PathBuf::from("video.mp4"));
        assert_eq!(parsed.seed_frame, Some(42));
        assert_eq!(parsed.seed, Some(Point::new(10.5, 20.25)));
        assert_eq!(parsed.out_dir, PathBuf::from("out/dir"));
        assert_eq!(parsed.tuning.patch_radius, None);
        assert_eq!(parsed.tuning.search_radius, None);
        assert_eq!(parsed.tuning.min_score, None);
        assert_eq!(parsed.tuning.update_threshold, None);
        assert_eq!(parsed.tuning.coast_limit, None);
        assert_eq!(parsed.tracker_selection, tracking::TrackerSelection::Auto);
        assert_eq!(parsed.cal_points, None);
        assert_eq!(parsed.cal_length_m, None);
    }

    #[test]
    fn parses_cal_flags() {
        let args: Vec<String> = vec![
            "video.mp4",
            "--seed-frame",
            "0",
            "--seed",
            "1,2",
            "--out",
            "out",
            "--cal",
            "200,120,320,120",
            "--cal-length-m",
            "0.45",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let parsed = parse_track_args(&args).unwrap();
        assert_eq!(
            parsed.cal_points,
            Some((Point::new(200.0, 120.0), Point::new(320.0, 120.0)))
        );
        assert_eq!(parsed.cal_length_m, Some(0.45));
    }

    #[test]
    fn bad_cal_format_is_an_error() {
        let args: Vec<String> = vec![
            "video.mp4",
            "--seed-frame",
            "0",
            "--seed",
            "1,2",
            "--out",
            "out",
            "--cal",
            "200,120",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert!(parse_track_args(&args).is_err());
    }

    #[test]
    fn parses_tracker_selection_flag() {
        for (flag, expected) in [
            ("auto", tracking::TrackerSelection::Auto),
            ("template", tracking::TrackerSelection::Template),
            ("color", tracking::TrackerSelection::Color),
        ] {
            let args: Vec<String> = vec![
                "video.mp4",
                "--seed-frame",
                "0",
                "--seed",
                "1,2",
                "--out",
                "out",
                "--tracker",
                flag,
            ]
            .into_iter()
            .map(String::from)
            .collect();
            let parsed = parse_track_args(&args).unwrap();
            assert_eq!(parsed.tracker_selection, expected);
        }
    }

    #[test]
    fn bad_tracker_selection_flag_is_an_error() {
        let args: Vec<String> = vec![
            "video.mp4",
            "--seed-frame",
            "0",
            "--seed",
            "1,2",
            "--out",
            "out",
            "--tracker",
            "bogus",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert!(parse_track_args(&args).is_err());
    }

    #[test]
    fn parses_optional_tuning_flags() {
        let args: Vec<String> = vec![
            "video.mp4",
            "--seed-frame",
            "42",
            "--seed",
            "10.5,20.25",
            "--out",
            "out/dir",
            "--patch-radius",
            "20",
            "--search-radius",
            "45",
            "--min-score",
            "0.55",
            "--update-threshold",
            "0.75",
            "--coast-limit",
            "8",
        ]
        .into_iter()
        .map(String::from)
        .collect();

        let parsed = parse_track_args(&args).unwrap();
        assert_eq!(parsed.tuning.patch_radius, Some(20));
        assert_eq!(parsed.tuning.search_radius, Some(45));
        assert_eq!(parsed.tuning.min_score, Some(0.55));
        assert_eq!(parsed.tuning.update_threshold, Some(0.75));
        assert_eq!(parsed.tuning.coast_limit, Some(8));
    }

    // --- Task 11.3: --filter ---

    #[test]
    fn parse_filter_spec_parses_gaussian() {
        let f = parse_filter_spec("gaussian:1.5").unwrap();
        assert_eq!(f, tracker_core::Preprocessor::GaussianBlur { sigma: 1.5 });
    }

    #[test]
    fn parse_filter_spec_parses_median() {
        let f = parse_filter_spec("median:3").unwrap();
        assert_eq!(f, tracker_core::Preprocessor::Median { k: 3 });
    }

    #[test]
    fn parse_filter_spec_rejects_unknown_kind() {
        let err = parse_filter_spec("sharpen:2").unwrap_err();
        assert!(err.contains("bad --filter"), "unexpected error: {err}");
    }

    #[test]
    fn parse_filter_spec_rejects_missing_colon() {
        let err = parse_filter_spec("gaussian1.5").unwrap_err();
        assert!(err.contains("bad --filter"), "unexpected error: {err}");
    }

    #[test]
    fn parse_filter_spec_rejects_non_numeric_param() {
        assert!(parse_filter_spec("gaussian:abc").is_err());
        assert!(parse_filter_spec("median:abc").is_err());
    }

    #[test]
    fn single_filter_flag_is_wired_into_tuning_chain() {
        let args: Vec<String> = vec![
            "video.mp4",
            "--seed-frame",
            "0",
            "--seed",
            "1,2",
            "--out",
            "out",
            "--filter",
            "gaussian:1.5",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let parsed = parse_track_args(&args).unwrap();
        assert_eq!(
            parsed.tuning.preprocessor.steps(),
            &[tracker_core::Preprocessor::GaussianBlur { sigma: 1.5 }]
        );
    }

    #[test]
    fn repeated_filter_flags_preserve_order_in_the_chain() {
        let args: Vec<String> = vec![
            "video.mp4",
            "--seed-frame",
            "0",
            "--seed",
            "1,2",
            "--out",
            "out",
            "--filter",
            "median:3",
            "--filter",
            "gaussian:1.5",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let parsed = parse_track_args(&args).unwrap();
        assert_eq!(
            parsed.tuning.preprocessor.steps(),
            &[
                tracker_core::Preprocessor::Median { k: 3 },
                tracker_core::Preprocessor::GaussianBlur { sigma: 1.5 },
            ]
        );

        // Reversed flag order produces the reversed chain order.
        let args_rev: Vec<String> = vec![
            "video.mp4",
            "--seed-frame",
            "0",
            "--seed",
            "1,2",
            "--out",
            "out",
            "--filter",
            "gaussian:1.5",
            "--filter",
            "median:3",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let parsed_rev = parse_track_args(&args_rev).unwrap();
        assert_eq!(
            parsed_rev.tuning.preprocessor.steps(),
            &[
                tracker_core::Preprocessor::GaussianBlur { sigma: 1.5 },
                tracker_core::Preprocessor::Median { k: 3 },
            ]
        );
    }

    #[test]
    fn no_filter_flag_leaves_chain_empty() {
        let args: Vec<String> = vec![
            "video.mp4",
            "--seed-frame",
            "0",
            "--seed",
            "1,2",
            "--out",
            "out",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let parsed = parse_track_args(&args).unwrap();
        assert!(parsed.tuning.preprocessor.is_empty());
    }

    #[test]
    fn bad_filter_flag_value_is_an_error() {
        let args: Vec<String> = vec![
            "video.mp4",
            "--seed-frame",
            "0",
            "--seed",
            "1,2",
            "--out",
            "out",
            "--filter",
            "bogus:1",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let err = parse_track_args(&args).unwrap_err();
        assert!(err.contains("bad --filter"), "unexpected error: {err}");
    }

    #[test]
    fn bad_tuning_flag_value_is_an_error() {
        let args: Vec<String> = vec![
            "video.mp4",
            "--seed-frame",
            "0",
            "--seed",
            "1,2",
            "--out",
            "out",
            "--min-score",
            "not-a-number",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert!(parse_track_args(&args).is_err());
    }

    #[test]
    fn missing_required_flag_is_an_error() {
        let args: Vec<String> = vec!["video.mp4", "--seed-frame", "42"]
            .into_iter()
            .map(String::from)
            .collect();
        assert!(parse_track_args(&args).is_err());
    }

    #[test]
    fn bad_seed_format_is_an_error() {
        let args: Vec<String> = vec![
            "video.mp4",
            "--seed-frame",
            "0",
            "--seed",
            "not-a-point",
            "--out",
            "out",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert!(parse_track_args(&args).is_err());
    }

    // --- parse_advise_args ---

    #[test]
    fn parses_advise_args_with_default_top_n() {
        let args: Vec<String> = vec!["video.mp4"].into_iter().map(String::from).collect();
        let parsed = parse_advise_args(&args).unwrap();
        assert_eq!(parsed.video_path, PathBuf::from("video.mp4"));
        assert_eq!(parsed.top_n, 3);
    }

    #[test]
    fn parses_advise_args_with_top_n_override() {
        let args: Vec<String> = vec!["video.mp4", "--top-n", "5"]
            .into_iter()
            .map(String::from)
            .collect();
        let parsed = parse_advise_args(&args).unwrap();
        assert_eq!(parsed.top_n, 5);
    }

    #[test]
    fn advise_missing_video_is_an_error() {
        let args: Vec<String> = vec!["--top-n", "5"].into_iter().map(String::from).collect();
        assert!(parse_advise_args(&args).is_err());
    }

    #[test]
    fn advise_bad_top_n_is_an_error() {
        let args: Vec<String> = vec!["video.mp4", "--top-n", "not-a-number"]
            .into_iter()
            .map(String::from)
            .collect();
        assert!(parse_advise_args(&args).is_err());
    }

    // --- auto mode (no seed) ---

    fn sv(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn track_args_without_seed_means_auto() {
        let a = parse_track_args(&sv(&["v.mp4", "--out", "o"])).unwrap();
        assert_eq!(a.seed_frame, None);
        assert_eq!(a.seed, None);
    }

    #[test]
    fn track_args_with_only_one_of_seed_and_seed_frame_is_a_usage_error() {
        let e = parse_track_args(&sv(&["v.mp4", "--seed-frame", "3", "--out", "o"])).unwrap_err();
        assert!(e.contains("--seed-frame") && e.contains("--seed"), "{e}");
        let e = parse_track_args(&sv(&["v.mp4", "--seed", "1,2", "--out", "o"])).unwrap_err();
        assert!(e.contains("--seed-frame") && e.contains("--seed"), "{e}");
    }

    #[test]
    fn track_args_with_seed_is_unchanged() {
        let a = parse_track_args(&sv(&[
            "v.mp4",
            "--seed-frame",
            "3",
            "--seed",
            "1.5,2",
            "--out",
            "o",
        ]))
        .unwrap();
        assert_eq!(
            (a.seed_frame, a.seed),
            (Some(3), Some(Point::new(1.5, 2.0)))
        );
    }

    struct NoPlate;
    impl FrameDecoder for NoPlate {
        type Error = String;
        type Frame = tracker_core::Frame;
        fn decode_frame(&mut self, _i: u64) -> Result<Self::Frame, String> {
            Ok(tracker_core::Frame::new(120, 160, vec![90; 120 * 160 * 3]).unwrap())
        }
    }

    #[test]
    fn auto_run_with_no_proposal_returns_clear_error_not_panic() {
        let err = resolve_seed(None, &mut NoPlate, 40, |_, _| {}).unwrap_err();
        assert!(
            err.contains("no bar") && err.contains("--seed-frame"),
            "{err}"
        );
    }

    fn lift_args(extra: &[&str]) -> Result<TrackArgs, CliError> {
        let mut args = vec!["v.mp4", "--out", "o"];
        args.extend_from_slice(extra);
        parse_track_args(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn the_lift_can_be_chosen_with_and_without_a_seed() {
        assert_eq!(lift_args(&[]).unwrap().lift, None);
        assert_eq!(
            lift_args(&["--lift", "bench"]).unwrap().lift,
            Some(tracker_core::LiftType::Bench)
        );
        let seeded = lift_args(&["--seed-frame", "3", "--seed", "1,2", "--lift", "deadlift"]);
        assert_eq!(seeded.unwrap().lift, Some(tracker_core::LiftType::Deadlift));
    }

    #[test]
    fn a_wrong_or_missing_lift_word_is_refused() {
        let e = lift_args(&["--lift", "press"]).unwrap_err();
        assert!(e.contains("squat, bench or deadlift"), "{e}");
        assert!(lift_args(&["--lift"]).unwrap_err().contains("squat"));
    }

    #[test]
    fn a_chosen_lift_wins_over_the_automatic_answer() {
        let auto = auto_seed().choose(Some(tracker_core::LiftType::Bench));
        assert_eq!(auto.lift, tracker_core::LiftType::Bench);
        let kept = auto_seed().choose(None);
        assert_eq!(kept.lift, tracker_core::LiftType::Deadlift);
        assert_eq!(
            lift_line(&auto).unwrap(),
            "lift: Bench press (chosen with --lift). Tried on only two videos so far"
        );
        assert_eq!(
            lift_line(&kept).unwrap(),
            "lift: Deadlift (rises from floor)"
        );
    }

    #[test]
    fn an_unknown_lift_asks_the_person_to_choose() {
        let mut seed = auto_seed();
        seed.lift = tracker_core::LiftType::Unknown;
        assert_eq!(
            lift_line(&seed).unwrap(),
            "lift: Not chosen (rises from floor)\nWhich lift is this? Please choose. \
             Use --lift squat|bench|deadlift"
        );
        let auto = seed.auto.as_mut().unwrap();
        auto.hint = Some(tracker_core::LiftHint::SquatOrBench);
        auto.lift_reason = "Squat or bench press: please choose (down and up 1 plates)".into();
        let line = lift_line(&seed).unwrap();
        assert_eq!(line.matches("please choose").count(), 1, "{line}");
        assert!(
            line.ends_with("Choose with --lift squat|bench|deadlift"),
            "{line}"
        );
        // A manual seed without --lift says nothing, as before.
        assert_eq!(lift_line(&manual_seed()), None);
    }

    #[test]
    fn the_tracked_path_names_a_cut_off_squat_over_the_search_but_not_over_the_person() {
        use tracker_core::LiftType;
        let (plate, path) = crate::recorded_paths::recorded("SQUAT_A");
        // Unknown, and a wrong automatic answer alike.
        for searched in [LiftType::Unknown, LiftType::Deadlift] {
            let mut seed = auto_seed();
            seed.lift = searched;
            seed.auto.as_mut().unwrap().detected_plate_px = plate;
            let named = seed.clone().after_tracking(&path);
            assert_eq!(named.lift, LiftType::Squat);
            let line = lift_line(&named).unwrap();
            assert!(
                line.starts_with("lift: Squat (from the tracked path"),
                "{line}"
            );
            assert!(line.ends_with("use --lift to change it)"), "{line}");
            let info = sidecar(&fresh_dir("from-path"), "clip", &named);
            assert_eq!(info.lift, "squat");
            assert_eq!(info.lift_chosen_by, crate::run_info::ChosenBy::App);

            let chosen = seed.choose(Some(LiftType::Bench)).after_tracking(&path);
            assert_eq!(chosen.lift, LiftType::Bench);
        }
        // No plate size with a manual seed: nothing is named.
        assert_eq!(manual_seed().after_tracking(&path).lift, LiftType::Unknown);
    }

    #[test]
    fn a_tracked_path_that_is_no_cut_off_squat_keeps_the_answer() {
        for name in ["DEADLIFT_PHONE_A", "DEADLIFT_PHONE_B"] {
            let (plate, path) = crate::recorded_paths::recorded(name);
            let mut seed = auto_seed();
            seed.auto.as_mut().unwrap().detected_plate_px = plate;
            assert_eq!(seed.clone().after_tracking(&path), seed, "{name}");
        }
    }

    #[test]
    fn the_help_explains_the_lift_option() {
        for wanted in ["--lift squat|bench|deadlift", "Bench press", "count"] {
            assert!(TRACK_HELP.contains(wanted), "{wanted}");
        }
        assert!(wants_help(&["v.mp4".to_string(), "--help".to_string()]));
        assert!(wants_help(&["-h".to_string()]));
        assert!(!wants_help(&["v.mp4".to_string()]));
    }

    #[test]
    fn manual_seed_resolves_without_touching_the_decoder() {
        struct Panics;
        impl FrameDecoder for Panics {
            type Error = String;
            type Frame = tracker_core::Frame;
            fn decode_frame(&mut self, _i: u64) -> Result<Self::Frame, String> {
                panic!("manual seed must not run the pre-pass");
            }
        }
        let r = resolve_seed(Some((7, Point::new(1.0, 2.0))), &mut Panics, 40, |_, _| {}).unwrap();
        assert_eq!((r.frame_index, r.position), (7, Point::new(1.0, 2.0)));
        assert!(r.auto.is_none());
        assert_eq!(r.lift, tracker_core::LiftType::Unknown);
    }

    fn sidecar(dir: &Path, stem: &str, seed: &ResolvedSeed) -> crate::run_info::RunInfo {
        let path = write_run_sidecar(dir, stem, seed).unwrap();
        crate::run_info::read_run_info(&path).unwrap().unwrap()
    }

    #[test]
    fn manual_run_records_that_no_lift_was_looked_for() {
        let info = sidecar(&fresh_dir("nolift"), "clip", &manual_seed());
        assert_eq!(info.lift, "unknown");
        assert_eq!(info.lift_reason, crate::run_info::NOT_LOOKED_FOR);
        assert_eq!(info.lift_chosen_by, crate::run_info::ChosenBy::App);
        assert!(info.verified);
        assert_eq!(info.detected_plate_px, None);
    }

    #[test]
    fn a_chosen_lift_is_recorded_as_the_persons() {
        for seed in [manual_seed(), auto_seed()] {
            let seed = seed.choose(Some(tracker_core::LiftType::Bench));
            let info = sidecar(&fresh_dir("person"), "clip", &seed);
            assert_eq!(info.lift, "bench");
            assert_eq!(info.lift_reason, crate::run_info::CHOSEN_BY_HAND);
            assert_eq!(info.lift_chosen_by, crate::run_info::ChosenBy::Person);
        }
    }

    fn manual_seed() -> ResolvedSeed {
        ResolvedSeed {
            frame_index: 0,
            position: Point::new(0.0, 0.0),
            lift: tracker_core::LiftType::Unknown,
            auto: None,
            lift_chosen: false,
            lift_from_path: false,
        }
    }

    fn auto_seed() -> ResolvedSeed {
        ResolvedSeed {
            frame_index: 12,
            position: Point::new(3.0, 4.0),
            lift: tracker_core::LiftType::Deadlift,
            auto: Some(AutoSeedInfo {
                lift_reason: "rises from floor".into(),
                detected_plate_px: 88.0,
                lift: LiftType::Squat,
                confidence: 0.9,
                hint: None,
            }),
            lift_chosen: false,
            lift_from_path: false,
        }
    }

    fn fresh_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cli-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn manual_run_replaces_a_stale_sidecar_for_its_stem() {
        let dir = fresh_dir("stale");
        sidecar(&dir, "clip", &auto_seed());
        assert_eq!(sidecar(&dir, "clip", &manual_seed()).lift, "unknown");
    }

    #[test]
    fn manual_run_leaves_other_stems_sidecars_alone() {
        let dir = fresh_dir("others");
        sidecar(&dir, "other", &auto_seed());
        sidecar(&dir, "clip", &manual_seed());
        let other = crate::run_info::read_run_info(&dir.join("other.run.json"));
        assert_eq!(other.unwrap().unwrap().lift, "deadlift");
    }

    #[test]
    fn only_an_automatic_run_warns_that_the_bar_was_lost() {
        assert_eq!(
            run_warnings(&auto_seed(), &[], 0, 1, 3, false),
            ["The bar was lost 3 times. Check the path against the video."]
        );
        let manual = ResolvedSeed::manual(0, Point::new(1.0, 1.0));
        assert!(run_warnings(&manual, &[], 0, 1, 3, false).is_empty());
    }

    #[test]
    fn auto_run_overwrites_an_existing_sidecar() {
        let dir = fresh_dir("overwrite");
        std::fs::write(dir.join("clip.run.json"), "stale").unwrap();
        let p = write_run_sidecar(&dir, "clip", &auto_seed()).unwrap();
        let info = crate::run_info::read_run_info(&p).unwrap().unwrap();
        assert_eq!(info.seed_frame, 12);
    }

    #[test]
    fn auto_run_writes_unverified_sidecar() {
        let dir = std::env::temp_dir().join(format!("cli-sidecar-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let r = ResolvedSeed {
            frame_index: 12,
            position: Point::new(3.0, 4.0),
            lift: tracker_core::LiftType::Deadlift,
            auto: Some(AutoSeedInfo {
                lift_reason: "rises from floor".into(),
                detected_plate_px: 88.0,
                lift: LiftType::Squat,
                confidence: 0.9,
                hint: None,
            }),
            lift_chosen: false,
            lift_from_path: false,
        };
        let p = write_run_sidecar(&dir, "clip", &r).unwrap();
        let info = crate::run_info::read_run_info(&p).unwrap().unwrap();
        assert_eq!(info.lift, "deadlift");
        assert!(!info.verified);
        assert_eq!(info.seed_frame, 12);
        assert_eq!(info.detected_plate_px, Some(88.0));
        assert_eq!(info.lift_chosen_by, crate::run_info::ChosenBy::App);
        assert_eq!(info.seed, [3.0, 4.0]);
        assert_eq!(info.lift_reason, "rises from floor");
    }

    #[test]
    fn deadlift_lift_threads_concentric_first_reps_through_segmentation() {
        use tracker_core::{LiftType, PhaseOrder, VelocitySample, VelocityUnit};
        let mut vys = vec![0.0; 10];
        vys.extend(vec![-200.0; 30]); // pull
        vys.extend(vec![200.0; 30]); // lower
        vys.extend(vec![0.0; 10]);
        let velocity: Vec<VelocitySample> = vys
            .iter()
            .enumerate()
            .map(|(i, &vy)| VelocitySample {
                frame_index: i as u64,
                t_seconds: i as f64 / 30.0,
                vx: 0.0,
                vy,
                speed: vy.abs(),
                unit: VelocityUnit::PixelsPerSecond,
                from_interpolated: false,
            })
            .collect();
        let dl = segment_run_reps(LiftType::Deadlift, &velocity, None, None);
        assert_eq!(dl.len(), 1);
        assert_eq!(dl[0].order, PhaseOrder::ConcentricFirst);
        assert_eq!(dl[0].bottom_index(), 10);
        assert_eq!(*dl[0].concentric_span().start(), 10);
        // Unknown keeps today's eccentric-first behaviour.
        for r in segment_run_reps(LiftType::Unknown, &velocity, None, None) {
            assert_eq!(r.order, PhaseOrder::EccentricFirst);
        }
    }
}
