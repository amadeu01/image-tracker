//! Closing a Gap, through the tracking worker. The mid-gap score floor
//! (`--reacquire-min-score`) is a ZNCC threshold, so it applies to the
//! Template tracker only.

#[cfg(test)]
mod common;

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
