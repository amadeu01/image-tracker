//! tracker-app entry point.
//!
//! No subcommand (or an unrecognized first argument that isn't a
//! subcommand): opens the egui app shell (2.3) on the given video path, if
//! one was given. With no video path either (task 10.5), opens the GUI in
//! the empty state — "Open video…" (button, Ctrl+O, or a launcher double-
//! click with no arg at all) loads a video from inside the running app.
//!
//! `track` subcommand (task 3.4): headless CLI mode — runs the same
//! tracking pipeline the GUI drives, without a window, then writes overlay
//! MP4 + CSV/JSON exports. Lets the pipeline be exercised end-to-end against
//! every `test_videos/` clip from a script.
//!
//! Failures leave through `main`'s return value, never `process::exit`, which
//! would skip the telemetry guard's drop and lose buffered log lines.

use std::path::PathBuf;
use std::process::ExitCode;

use tracker_app::{app, bench, cli, ffprobe, grade, telemetry};

#[expect(
    clippy::too_many_lines,
    reason = "longer than the limit when the rule arrived; split in a later change"
)]
fn main() -> ExitCode {
    let (_telemetry_guard, log_path) = telemetry::init();
    telemetry::install_panic_hook();

    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    let ffmpeg_version = telemetry::ffmpeg_version_summary();
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        os,
        arch,
        ffmpeg_version = %ffmpeg_version,
        log_path = ?log_path,
        "tracker-app starting"
    );
    let banner = format!(
        "tracker-app {} ({os}/{arch}); ffmpeg: {ffmpeg_version}",
        env!("CARGO_PKG_VERSION")
    );
    // Captured once here (task 12.2) so a later panic hook can include it in
    // the crash bundle without re-spawning `ffmpeg -version`.
    telemetry::set_startup_banner(banner.clone());
    println!("{banner}");
    match &log_path {
        Some(p) => println!("logging to {}", p.display()),
        None => println!("file logging unavailable; console-only"),
    }

    let mut args: Vec<String> = std::env::args().skip(1).collect();

    if args.first().is_some_and(|a| a == "--help" || a == "-h") {
        println!("usage: tracker-app [<video>]        open the window");
        println!("       tracker-app track|compare|grade|advise ...");
        println!("       tracker-app track --help      how to track from the command line");
        return ExitCode::SUCCESS;
    }

    if !args.is_empty() && args[0] == "track" {
        if cli::wants_help(&args[1..]) {
            print!("{}", cli::TRACK_HELP);
            return ExitCode::SUCCESS;
        }
        let track_args = match cli::parse_track_args(&args[1..]) {
            Ok(a) => a,
            Err(e) => {
                eprintln!("usage: tracker-app track <video> [--seed-frame N --seed X,Y] [--lift squat|bench|deadlift] --out <dir>   (omit the seed to auto-detect the bar; --help says more)");
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        if let Err(e) = cli::run_track(track_args) {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
        return ExitCode::SUCCESS;
    }

    if !args.is_empty() && args[0] == "advise" {
        let advise_args = match cli::parse_advise_args(&args[1..]) {
            Ok(a) => a,
            Err(e) => {
                eprintln!("usage: tracker-app advise <video> [--top-n N]");
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        if let Err(e) = cli::run_advise(advise_args) {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
        return ExitCode::SUCCESS;
    }

    if !args.is_empty() && args[0] == "grade" {
        let grade_args = match grade::parse_grade_args(&args[1..]) {
            Ok(a) => a,
            Err(e) => {
                eprintln!(
                    "usage: tracker-app grade <points.csv> [<truth.csv>] [--plate-px N] [--tolerance-dia F] [--manifest M --clip ID]"
                );
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        if let Err(e) = grade::run_grade(grade_args) {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
        return ExitCode::SUCCESS;
    }

    if !args.is_empty() && args[0] == "compare" {
        let compare_args = match bench::parse_compare_args(&args[1..]) {
            Ok(a) => a,
            Err(e) => {
                eprintln!(
                    "usage: tracker-app compare <video> --seed-frame N --seed X,Y [--frames N] [--full] [--out path.json] [--export-overlays] [--out-dir dir]"
                );
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        if let Err(e) = bench::run_compare(compare_args) {
            eprintln!("error: {e}");
            return ExitCode::from(1);
        }
        return ExitCode::SUCCESS;
    }

    // No CLI arg (task 10.5): open the GUI in the empty state ("Open a
    // video to begin") rather than refusing to start. Previously this was
    // a hard usage error — the app was unreachable from a plain launcher
    // click, which is exactly why it showed up as "unknown" there.
    let video = if args.is_empty() {
        None
    } else {
        let video_path = PathBuf::from(args.remove(0));
        let metadata = match ffprobe::probe(&video_path) {
            Ok(m) => m,
            Err(e) => {
                eprintln!("failed to probe {}: {e}", video_path.display());
                return ExitCode::from(1);
            }
        };
        Some((video_path, metadata))
    };

    if let Err(e) = app::run(video) {
        eprintln!("app error: {e}");
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}
