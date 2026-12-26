//! How a Seed becomes a Color tracker, checked through both callers that do
//! it: the tracking worker (CLI `track` and the GUI) and the `compare`
//! benchmark. Each run decodes a small lossless clip with the real ffmpeg.

#[cfg(test)]
mod common;

use common::{Canvas, Clip};
use tracker_app::bench::{run_strategy, FilterKind, FrameOutcome, Strategy};
use tracker_app::tracking::{TrackerSelection, TrackerTuning};
use tracker_core::{Point, Preprocessor, PreprocessorChain, Source};

const BACKGROUND: [u8; 3] = [40, 70, 180];
const MARKER: [u8; 3] = [220, 30, 30];
const FRAMES: u64 = 30;
const SEED: Point = Point { x: 60.0, y: 40.0 };

/// Where the marker's centre is on frame `i`: moving down 3 px per frame.
fn marker_at(i: u64) -> Point {
    Point::new(SEED.x, SEED.y + 3.0 * i as f64)
}

/// A marker far smaller than the Template patch: a red disc of radius 7.
fn small_marker_clip(name: &str) -> Clip {
    Clip::write(name, FRAMES, |i| {
        let mut canvas = Canvas::new(120, 160, BACKGROUND);
        canvas.disc(marker_at(i), 7, MARKER);
        canvas
    })
}

#[test]
fn worker_follows_a_small_marker_on_a_coloured_background() {
    let clip = small_marker_clip("worker-small-marker");
    for selection in [TrackerSelection::Auto, TrackerSelection::Color] {
        let run = clip.track(SEED, selection, TrackerTuning::default());

        assert!(!run.needed_reseed, "{selection:?}");
        assert_eq!(run.bar_path.points().len() as u64, FRAMES, "{selection:?}");
        for point in run.bar_path.points() {
            let truth = marker_at(point.frame_index);
            let error = (point.position.x - truth.x).hypot(point.position.y - truth.y);
            assert!(
                error <= 2.0,
                "{selection:?} frame {}: {error:.1} px off",
                point.frame_index
            );
        }
    }
}

/// Where a click near the edge helps depends on the tracker, and only the worker
/// knows what `Auto` stands for.
#[test]
fn worker_says_which_tracker_follows_the_bar() {
    use TrackerSelection::{Auto, Circle, Color, Template};
    let marker = small_marker_clip("worker-says-marker");
    let seed = Point::new(120.0, 120.0);
    let plate = Clip::write("worker-says-plate", 3, |_| {
        let mut canvas = Canvas::new(240, 240, [200, 200, 200]);
        canvas.disc(seed, 55, [30, 30, 30]);
        canvas
    });
    for (clip, seed, selected, chosen) in [
        (&marker, SEED, Auto, Color),
        (&marker, SEED, Color, Color),
        (&marker, SEED, Template, Template),
        (&plate, seed, Auto, Template),
        (&plate, seed, Circle, Circle),
    ] {
        let run = clip.track(seed, selected, TrackerTuning::default());
        assert_eq!(run.tracker, Some(chosen), "{selected:?}");
    }
}

#[test]
fn compare_follows_a_small_marker_on_a_coloured_background() {
    let clip = small_marker_clip("compare-small-marker");
    let run = run_strategy(
        clip.path(),
        clip.width(),
        clip.height(),
        0,
        SEED,
        FRAMES - 1,
        30,
        1,
        1.0 / 30.0,
        Strategy {
            filter: FilterKind::None,
            tracker: TrackerSelection::Color,
        },
        &TrackerTuning::default(),
    )
    .expect("color strategy runs");

    assert_eq!(run.outcomes.len() as u64, FRAMES - 1);
    for (i, outcome) in (1..).zip(&run.outcomes) {
        let FrameOutcome::Found { position, .. } = outcome else {
            panic!("frame {i}: miss");
        };
        let truth = marker_at(i);
        let error = (position.x - truth.x).hypot(position.y - truth.y);
        assert!(error <= 2.0, "frame {i}: {error:.1} px off");
    }
}

/// CONTEXT.md, "Preprocessor": the Color Model and the windows it is matched
/// against must be filtered alike. Fine stripes make the difference show: the
/// blur washes them into a colour the unfiltered pixels do not have.
#[test]
fn worker_learns_the_color_model_in_the_filtered_space() {
    let clip = Clip::write("worker-filtered-model", 3, |_| {
        let mut canvas = Canvas::new(120, 120, [128, 128, 128]);
        for y in 47..=73 {
            for x in 47..=73 {
                let color = if x % 5 < 3 {
                    [230, 30, 30]
                } else {
                    [250, 250, 250]
                };
                canvas.set(x, y, color);
            }
        }
        canvas
    });
    let tuning = TrackerTuning {
        preprocessor: PreprocessorChain::from_steps(vec![Preprocessor::GaussianBlur {
            sigma: 3.0,
        }]),
        ..TrackerTuning::default()
    };

    let run = clip.track(Point::new(60.0, 60.0), TrackerSelection::Color, tuning);

    // Every frame is the seed frame, so each step is a Found on it.
    let sources: Vec<Source> = run.bar_path.points().iter().map(|p| p.source).collect();
    assert_eq!(sources, [Source::Tracked; 3]);
}
