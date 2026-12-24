use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use tracker_core::{Point, Timebase};

use crate::ffprobe;
use crate::overlay_export::render_overlay_video;
use crate::partial_file;
use crate::tracking::{self, TrackerTuning};

use super::report::{format_table, to_json};
use super::runner::{
    failed_row, outcomes_to_bar_path, overlay_output_path, run_strategy, DEFAULT_COMPARE_FRAMES,
};
use super::strategy::{compute_metrics, recommend_viable, strategy_matrix, BenchmarkRow};
use super::CompareError;

/// Fallback dt (seconds/frame) used when a video's reported fps is
/// degenerate (zero numerator/denominator) -- keeps the benchmark runnable
/// rather than blocking all motion-model reasoning on ffprobe metadata that
/// only overlay rendering strictly needs (see the `Timebase` handling
/// below).
const FALLBACK_DT: f64 = 1.0 / 30.0;

/// Parsed `compare <video> --seed-frame N --seed X,Y [--frames N] [--full]
/// [--out path] [--export-overlays] [--out-dir dir]` arguments.
#[derive(Debug)]
pub struct CompareArgs {
    pub video_path: PathBuf,
    pub seed_frame: u64,
    pub seed: Point,
    pub frames: u64,
    pub out_path: Option<PathBuf>,
    /// 14.1: benchmark over the whole video (from the seed frame to the
    /// end) instead of the default ~200-frame segment. Overrides `--frames`
    /// when both are given.
    pub full: bool,
    /// 14.1: after each strategy's run, render its bar path as an overlay
    /// video (`<stem>.<slug>.overlay.mp4`) via the shared overlay renderer.
    pub export_overlays: bool,
    /// 14.1: where `--export-overlays` writes its videos. Defaults to the
    /// source video's directory when absent.
    pub overlay_dir: Option<PathBuf>,
}

/// Parses `compare` subcommand args, reusing the same `--seed-frame`/`--seed`
/// flag shapes as `track` (`cli::parse_track_args`).
pub fn parse_compare_args(args: &[String]) -> Result<CompareArgs, CompareError> {
    let mut video_path: Option<PathBuf> = None;
    let mut seed_frame: Option<u64> = None;
    let mut seed: Option<Point> = None;
    let mut frames = DEFAULT_COMPARE_FRAMES;
    let mut out_path: Option<PathBuf> = None;
    let mut full = false;
    let mut export_overlays = false;
    let mut overlay_dir: Option<PathBuf> = None;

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
            "--frames" => {
                let v = args.get(i + 1).ok_or("--frames needs a value")?;
                frames = v.parse().map_err(|_| format!("bad --frames: {v}"))?;
                i += 2;
            }
            "--out" => {
                let v = args.get(i + 1).ok_or("--out needs a value")?;
                out_path = Some(PathBuf::from(v));
                i += 2;
            }
            "--full" => {
                full = true;
                i += 1;
            }
            "--export-overlays" => {
                export_overlays = true;
                i += 1;
            }
            "--out-dir" => {
                let v = args.get(i + 1).ok_or("--out-dir needs a value")?;
                overlay_dir = Some(PathBuf::from(v));
                i += 2;
            }
            other if video_path.is_none() && !other.starts_with("--") => {
                video_path = Some(PathBuf::from(other));
                i += 1;
            }
            other => return Err(format!("unrecognized argument: {other}")),
        }
    }

    Ok(CompareArgs {
        video_path: video_path.ok_or("missing <video> argument")?,
        seed_frame: seed_frame.ok_or("missing --seed-frame")?,
        seed: seed.ok_or("missing --seed")?,
        frames,
        out_path,
        full,
        export_overlays,
        overlay_dir,
    })
}

/// Runs the `compare` subcommand: probes the video, runs the full strategy
/// matrix over the `--frames`-length segment starting at `--seed-frame`
/// (or the whole rest of the video with `--full`), prints the aligned table
/// and recommendation to stdout, and (if `--out` was given) writes the
/// machine-readable JSON alongside it. With `--export-overlays`, each
/// strategy's bar path is additionally rendered as its own overlay video
/// (one at a time, streaming, via the shared `render_overlay_video` — never
/// six videos' worth of frames in memory at once).
#[expect(
    clippy::too_many_lines,
    reason = "longer than the limit when the rule arrived; split in a later change"
)]
pub fn run_compare(args: CompareArgs) -> Result<(), CompareError> {
    let metadata = ffprobe::probe(&args.video_path)
        .map_err(|e| format!("failed to probe {}: {e}", args.video_path.display()))?;

    let base_tuning = TrackerTuning::default();
    let coast_limit = tracking::DEFAULT_COAST_LIMIT;

    // --full overrides --frames: decode until the stream ends (`run_strategy`
    // stops there). `metadata.frame_count` is an estimate from the duration,
    // so it cannot say where that is.
    let frames = if args.full { u64::MAX } else { args.frames };

    if let Some(dir) = args.overlay_dir.as_deref().filter(|_| args.export_overlays) {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("failed to create out dir {}: {e}", dir.display()))?;
    }

    // Only overlay rendering needs a timebase — a video with degenerate fps
    // metadata must still be benchmarkable without --export-overlays
    // (review finding on ed48dd1).
    let timebase = if args.export_overlays {
        Some(
            Timebase::new(metadata.fps_num, metadata.fps_den)
                .map_err(|e| format!("bad video fps for {}: {e:?}", args.video_path.display()))?,
        )
    } else {
        None
    };

    // dt (17.2) for the tracker's motion model: derived from fps when
    // available, falling back to `FALLBACK_DT` rather than blocking the
    // whole benchmark on the same degenerate-fps case the timebase above
    // already tolerates when overlays aren't requested.
    let dt = Timebase::new(metadata.fps_num, metadata.fps_den)
        .map(|tb| 1.0 / tb.fps())
        .unwrap_or(FALLBACK_DT);

    tracing::info!(
        video = %args.video_path.display(),
        seed_frame = args.seed_frame,
        frames,
        full = args.full,
        export_overlays = args.export_overlays,
        strategy_count = strategy_matrix().len(),
        "compare benchmark started"
    );

    // Same loop as `run_benchmark`, unrolled here so each strategy's
    // per-frame outcomes are still in hand for the optional overlay render
    // (then dropped before the next strategy decodes -- one strategy's
    // outcomes at a time, never six).
    let matrix = strategy_matrix();
    let total = matrix.len();
    let mut rows = Vec::with_capacity(total);
    for (i, strategy) in matrix.into_iter().enumerate() {
        let run = run_strategy(
            &args.video_path,
            metadata.display_width(),
            metadata.display_height(),
            args.seed_frame,
            args.seed,
            frames,
            metadata.fps_num,
            metadata.fps_den,
            dt,
            strategy,
            &base_tuning,
        );
        let row = match run {
            Ok(run) => {
                let mut note = run.note;
                if let Some(timebase) = timebase.filter(|_| args.export_overlays) {
                    let slug = strategy.slug();
                    let out_path =
                        overlay_output_path(&args.video_path, args.overlay_dir.as_deref(), &slug);
                    tracing::info!(
                        strategy = %strategy.label(),
                        overlay_path = %out_path.display(),
                        "compare overlay render started"
                    );
                    let bar_path =
                        outcomes_to_bar_path(&run.outcomes, args.seed_frame, args.seed, timebase);
                    // One overlay failing must not abort the remaining
                    // strategies' overlays/rows — degrade to a note, same
                    // policy as a failed strategy run (review finding on
                    // ed48dd1).
                    match render_overlay_video(
                        &args.video_path,
                        &out_path,
                        metadata.display_width(),
                        metadata.display_height(),
                        metadata.fps_num,
                        metadata.fps_den,
                        &bar_path,
                        &[],
                        &AtomicBool::new(false),
                    ) {
                        Ok(()) => {
                            tracing::info!(
                                strategy = %strategy.label(),
                                overlay_path = %out_path.display(),
                                "compare overlay render done"
                            );
                            println!(
                                "[{}/{}] {} — overlay written: {}",
                                i + 1,
                                total,
                                strategy.label(),
                                out_path.display()
                            );
                        }
                        Err(e) => {
                            tracing::warn!(
                                strategy = %strategy.label(),
                                overlay_path = %out_path.display(),
                                error = %e,
                                "compare overlay render failed"
                            );
                            println!(
                                "[{}/{}] {} — overlay FAILED: {e}",
                                i + 1,
                                total,
                                strategy.label(),
                            );
                            let msg = format!("overlay render failed: {e}");
                            note = Some(match note {
                                Some(existing) => format!("{existing}; {msg}"),
                                None => msg,
                            });
                        }
                    }
                }
                BenchmarkRow {
                    strategy,
                    metrics: compute_metrics(&run.outcomes, coast_limit),
                    note,
                    gated_reason: run.gated_reason,
                }
            }
            Err(e) => failed_row(strategy, &e, coast_limit),
        };
        rows.push(row);
    }

    let winner_label = recommend_viable(&rows).map(|i| rows[i].strategy.label());
    tracing::info!(
        strategy_count = rows.len(),
        winner = winner_label.as_deref(),
        "compare benchmark done"
    );

    let segment = if args.full {
        "whole video".to_string()
    } else {
        format!("{frames} frame segment")
    };
    println!(
        "{}: strategy benchmark, seed frame {} @ ({:.1},{:.1}), {}",
        args.video_path.display(),
        args.seed_frame,
        args.seed.x,
        args.seed.y,
        segment
    );
    print!("{}", format_table(&rows));

    // Nothing was measured, so there is no result: leave any earlier report
    // alone and exit non-zero.
    if !rows.iter().any(BenchmarkRow::ran) {
        return Err("no strategy tracked any frame after the seed frame".to_string());
    }

    if let Some(out_path) = &args.out_path {
        write_report(out_path, &to_json(&rows))
            .map_err(|e| format!("failed to write {}: {e}", out_path.display()))?;
        println!("wrote {}", out_path.display());
    }

    Ok(())
}

/// Writes the `--out` report so that a failed write leaves the earlier one
/// intact. A pipe, a device or a symlink (`/dev/stdout` is one) is written
/// to directly: renaming a file over it would replace it, not write to it.
fn write_report(destination: &Path, contents: &str) -> std::io::Result<()> {
    let direct = destination.starts_with("/dev")
        || std::fs::symlink_metadata(destination).is_ok_and(|found| !found.is_file());
    if direct {
        std::fs::write(destination, contents)
    } else {
        partial_file::write_whole(destination, contents)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_clips::{ffmpeg, TempDir};

    // --- parse_compare_args ---

    #[test]
    fn parses_compare_args_with_default_frames_and_no_out() {
        let args: Vec<String> = vec!["video.mp4", "--seed-frame", "789", "--seed", "312,430"]
            .into_iter()
            .map(String::from)
            .collect();
        let parsed = parse_compare_args(&args).unwrap();
        assert_eq!(parsed.video_path, PathBuf::from("video.mp4"));
        assert_eq!(parsed.seed_frame, 789);
        assert_eq!(parsed.seed, Point::new(312.0, 430.0));
        assert_eq!(parsed.frames, DEFAULT_COMPARE_FRAMES);
        assert_eq!(parsed.out_path, None);
        assert!(!parsed.full);
        assert!(!parsed.export_overlays);
        assert_eq!(parsed.overlay_dir, None);
    }

    #[test]
    fn parses_full_export_overlays_and_out_dir_flags() {
        let args: Vec<String> = vec![
            "video.mp4",
            "--seed-frame",
            "0",
            "--seed",
            "1,2",
            "--full",
            "--export-overlays",
            "--out-dir",
            "overlays/",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let parsed = parse_compare_args(&args).unwrap();
        assert!(parsed.full);
        assert!(parsed.export_overlays);
        assert_eq!(parsed.overlay_dir, Some(PathBuf::from("overlays/")));
    }

    #[test]
    fn parses_compare_args_with_frames_and_out_overrides() {
        let args: Vec<String> = vec![
            "video.mp4",
            "--seed-frame",
            "0",
            "--seed",
            "1,2",
            "--frames",
            "50",
            "--out",
            "results.json",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let parsed = parse_compare_args(&args).unwrap();
        assert_eq!(parsed.frames, 50);
        assert_eq!(parsed.out_path, Some(PathBuf::from("results.json")));
    }

    #[test]
    fn compare_args_missing_required_flag_is_an_error() {
        let args: Vec<String> = vec!["video.mp4", "--seed-frame", "0"]
            .into_iter()
            .map(String::from)
            .collect();
        assert!(parse_compare_args(&args).is_err());
    }

    #[test]
    fn compare_args_bad_seed_format_is_an_error() {
        let args: Vec<String> = vec!["video.mp4", "--seed-frame", "0", "--seed", "nope"]
            .into_iter()
            .map(String::from)
            .collect();
        assert!(parse_compare_args(&args).is_err());
    }

    /// A `side` x `side`-ish clip of `seconds` seconds at 10 fps.
    fn clip(path: &Path, seconds: u32) {
        let source = format!("testsrc=s=64x48:r=10:d={seconds}");
        ffmpeg(&["-f", "lavfi", "-i", &source, "-c:v", "mpeg2video"], path);
    }

    fn compare_args(video: &Path, seed_frame: u64, out: &Path) -> CompareArgs {
        CompareArgs {
            video_path: video.to_owned(),
            seed_frame,
            seed: Point::new(32.0, 24.0),
            frames: 3,
            out_path: Some(out.to_owned()),
            full: false,
            export_overlays: false,
            overlay_dir: None,
        }
    }

    #[test]
    fn a_run_where_no_strategy_ran_fails_and_keeps_the_earlier_report() {
        let dir = TempDir::new("compare-nothing-ran");
        let video = dir.path().join("clip.ts");
        clip(&video, 1);
        let out = dir.path().join("out.json");
        std::fs::write(&out, "earlier report").expect("write");

        // The clip has 10 frames, so every strategy fails to reach the seed.
        let result = run_compare(compare_args(&video, 99, &out));

        assert!(result.is_err(), "compare reported success");
        assert_eq!(
            std::fs::read_to_string(&out).expect("read"),
            "earlier report"
        );
    }

    #[test]
    fn out_replaces_the_old_report_instead_of_writing_into_it() {
        let dir = TempDir::new("compare-out");
        let video = dir.path().join("clip.ts");
        clip(&video, 1);
        let out = dir.path().join("out.json");
        std::fs::write(&out, "earlier report").expect("write");
        // A second name for the old file sees anything written into it.
        let old = dir.path().join("old.json");
        std::fs::hard_link(&out, &old).expect("link");

        run_compare(compare_args(&video, 0, &out)).expect("compare");

        assert_eq!(
            std::fs::read_to_string(&old).expect("read"),
            "earlier report"
        );
        let report = std::fs::read_to_string(&out).expect("read");
        assert!(report.starts_with("{\"strategies\":["), "{report}");
    }

    #[cfg(unix)]
    #[test]
    fn out_through_a_symlink_keeps_the_link() {
        let dir = TempDir::new("compare-out-link");
        let video = dir.path().join("clip.ts");
        clip(&video, 1);
        let target = dir.path().join("target.json");
        std::fs::write(&target, "earlier report").expect("write");
        let out = dir.path().join("latest.json");
        std::os::unix::fs::symlink(&target, &out).expect("link");

        run_compare(compare_args(&video, 0, &out)).expect("compare");

        assert!(out.is_symlink());
        let report = std::fs::read_to_string(&target).expect("read");
        assert!(report.starts_with("{\"strategies\":["), "{report}");
    }

    #[test]
    fn full_runs_past_an_underestimated_frame_count() {
        let dir = TempDir::new("compare-full");
        let video = dir.path().join("clip.ts");
        clip(&video, 1);
        // Two MPEG-TS streams end to end: ffprobe still reports the duration
        // of one (10 frames), while the decoder yields all 20.
        let one = std::fs::read(&video).expect("read");
        std::fs::write(&video, [one.as_slice(), &one].concat()).expect("write");
        let estimate = ffprobe::probe(&video).expect("probe").frame_count;
        assert_eq!(estimate, Some(10), "the clip no longer fools the estimate");
        let out = dir.path().join("out.json");

        let mut args = compare_args(&video, 0, &out);
        args.full = true;
        run_compare(args).expect("compare");

        let json = std::fs::read_to_string(&out).expect("read");
        let json: serde_json::Value = serde_json::from_str(&json).expect("json");
        assert_eq!(json["strategies"][0]["frames_total"], 19);
    }
}
