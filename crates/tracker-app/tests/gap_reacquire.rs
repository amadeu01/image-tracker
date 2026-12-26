//! Closing a Gap, through the tracking worker. The mid-gap score floor
//! (`--reacquire-min-score`) is a ZNCC threshold, so it applies to the
//! Template tracker only. And what the `track` command says and saves about a
//! loss that is too long to coast over.

#[cfg(test)]
mod common;

use std::process::Command;

use common::{Canvas, Clip, Run};
use tracker_app::tracking::{TrackerSelection, TrackerTuning};
use tracker_core::Point;

const FRAMES: u64 = 20;
const HIDDEN_FRAME: u64 = 8;
const SEED: Point = Point { x: 60.0, y: 40.0 };

/// Tracks a red disc that moves down 3 px per frame and is gone for one frame.
fn track_through_one_hidden_frame(
    name: &str,
    selection: TrackerSelection,
    tuning: TrackerTuning,
) -> Run {
    let clip = Clip::write(name, FRAMES, |i| {
        let mut canvas = Canvas::new(120, 160, [40, 70, 180]);
        if i != HIDDEN_FRAME {
            let centre = Point::new(SEED.x, SEED.y + 3.0 * i as f64);
            canvas.disc(centre, 7, [220, 30, 30]);
        }
        canvas
    });
    clip.track(SEED, selection, tuning)
}

fn assert_resumed_after_one_gap(run: &Run) {
    assert!(!run.needed_reseed);
    assert_eq!(run.bar_path.gaps().len(), 1);
    assert_eq!(run.bar_path.points().len() as u64, FRAMES);
}

#[test]
fn color_run_resumes_after_one_hidden_frame() {
    let run = track_through_one_hidden_frame(
        "color-hidden-frame",
        TrackerSelection::Color,
        TrackerTuning::default(),
    );

    assert_resumed_after_one_gap(&run);
}

/// The Circle tracker looks for a plate rim, so it needs a plate-sized disc.
#[test]
fn circle_run_resumes_after_one_hidden_frame() {
    let seed = Point::new(120.0, 90.0);
    let clip = Clip::write("circle-hidden-frame", FRAMES, |i| {
        let mut canvas = Canvas::new(240, 240, [200, 200, 200]);
        if i != HIDDEN_FRAME {
            let centre = Point::new(seed.x, seed.y + 3.0 * i as f64);
            canvas.disc(centre, 55, [30, 30, 30]);
        }
        canvas
    });

    let run = clip.track(seed, TrackerSelection::Circle, TrackerTuning::default());

    assert_resumed_after_one_gap(&run);
}

#[test]
fn reacquire_floor_applies_to_template_and_not_to_color() {
    // A floor no score can clear.
    let tuning = TrackerTuning {
        reacquire_min_score: Some(1.1),
        ..TrackerTuning::default()
    };

    let template = track_through_one_hidden_frame(
        "template-unreachable-floor",
        TrackerSelection::Template,
        tuning.clone(),
    );
    let color =
        track_through_one_hidden_frame("color-unreachable-floor", TrackerSelection::Color, tuning);

    assert!(template.needed_reseed);
    assert_resumed_after_one_gap(&color);
}

/// Nobody clicks in a run from the terminal. The program looks for the bar by
/// itself, and must not put it where it was last seen in the meantime.
#[test]
fn a_long_loss_is_one_gap_without_points_in_the_terminal_and_in_the_files() {
    let hidden = 10..40;
    let clip = Clip::write("terminal-long-loss", 50, |i| {
        let mut canvas = Canvas::new(120, 160, [40, 70, 180]);
        if !hidden.contains(&i) {
            canvas.disc(SEED, 7, [220, 30, 30]);
        }
        canvas
    });
    let dir = std::env::temp_dir().join(format!("tracker-app-long-loss-{}", std::process::id()));
    let output = Command::new(env!("CARGO_BIN_EXE_tracker-app"))
        .env("HOME", &dir)
        .env("XDG_STATE_HOME", dir.join("state"))
        .arg("track")
        .arg(clip.path())
        .args(["--seed-frame", "0", "--seed", "60,40", "--tracker", "color"])
        .arg("--out")
        .arg(&dir)
        .output()
        .unwrap();

    let said = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{said}");
    let expected = "20 points (20 tracked, 0 interpolated), 1 gap(s), 1 reseed event(s) needed";
    assert!(said.contains(expected), "{said}");

    let stem = clip.path().file_stem().unwrap().to_string_lossy();
    let csv = std::fs::read_to_string(dir.join(format!("{stem}.csv"))).unwrap();
    let rows = csv.lines().skip(1);
    let frames: Vec<u64> = rows
        .map(|row| row.split(',').next().unwrap().parse().unwrap())
        .collect();
    assert_eq!(frames, (0..10).chain(40..50).collect::<Vec<u64>>());
    std::fs::remove_dir_all(&dir).unwrap();
}
