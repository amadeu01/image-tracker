//! Shared test fixtures for the `state` submodules (task 20.1 split): pulled
//! out of the former single `state.rs` `mod tests` so `jobs.rs`/`review.rs`/
//! `session.rs`/`mod.rs` can each build the same synthetic `AppState`/
//! `BarPath` shapes without duplicating them. `pub(super)` (rooted at
//! `state`) so every descendant test module can see these, per Rust's
//! module-tree visibility rules.
#![cfg(test)]

use std::path::PathBuf;
use std::sync::mpsc::Sender;

use eframe::egui;

use super::{AppState, ExportKind, Job};
use crate::app::guidance::{guidance, Guidance};
use crate::app::TrackerApp;
use crate::bench::{BenchmarkHandle, BenchmarkMessage};
use crate::export_job::{ExportHandle, ExportMessage};
use crate::ffprobe::VideoMetadata;
use crate::tracking::{self, TrackingHandle, TrackingMessage, TrackingRunState};

/// A video path inside a unique temp dir, removed on drop. Tests whose flow
/// starts the auto-export job use it so the exports (`<stem>.csv`, ...) land in
/// the temp dir instead of the crate directory.
pub(super) struct TempVideo {
    dir: PathBuf,
    pub(super) path: PathBuf,
}

impl TempVideo {
    pub(super) fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("image-tracker-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let path = dir.join("x.mp4");
        Self { dir, path }
    }
}

impl Drop for TempVideo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub(in crate::app) fn meta(frame_count: Option<u64>) -> VideoMetadata {
    VideoMetadata {
        width: 160,
        height: 160,
        fps_num: 30,
        fps_den: 1,
        frame_count,
        rotation: None,
    }
}

pub(in crate::app) fn sample(
    frame_index: u64,
    x: f64,
    y: f64,
    source: tracker_core::Source,
) -> tracker_core::Sample {
    tracker_core::Sample {
        frame_index,
        position: tracker_core::Point::new(x, y),
        source,
        confidence: None,
    }
}

/// A synthetic bar path with a clean single rep: descent (y 0->10) then
/// ascent (y 10->0) across 20 tracked, evenly-spaced frames at 30fps —
/// enough for `velocity_series`/`segment_reps` to detect exactly one
/// rep without tripping any of `rep.rs`'s noise-robustness dead-bands.
pub(in crate::app) fn one_rep_bar_path() -> tracker_core::BarPath {
    let tb = tracker_core::Timebase::new(30, 1).unwrap();
    let mut samples = Vec::new();
    for i in 0..=10u64 {
        samples.push(sample(
            i,
            0.0,
            i as f64 * 10.0,
            tracker_core::Source::Tracked,
        ));
    }
    for i in 11..=20u64 {
        samples.push(sample(
            i,
            0.0,
            (20 - i) as f64 * 10.0,
            tracker_core::Source::Tracked,
        ));
    }
    tracker_core::BarPath::new(&samples, &[], tb, 0)
}

/// Two clean reps (each a descent/ascent like `one_rep_bar_path`)
/// separated by a short flat/idle rest — `segment_reps` needs a real
/// rest between reps' concentric-end and the next rep's
/// eccentric-start (`rep.rs`'s "Idle is free-form" gate) to avoid
/// folding an immediate re-descent into one continuous phase — enough
/// for two distinct reps to be detected, for the 19.1 path-filtering
/// tests.
pub(in crate::app) fn two_rep_bar_path() -> tracker_core::BarPath {
    let tb = tracker_core::Timebase::new(30, 1).unwrap();
    let mut samples = Vec::new();
    let mut frame = 0u64;
    for _ in 0..2 {
        for i in 0..=10u64 {
            samples.push(sample(
                frame,
                0.0,
                i as f64 * 10.0,
                tracker_core::Source::Tracked,
            ));
            frame += 1;
        }
        for i in 11..=20u64 {
            samples.push(sample(
                frame,
                0.0,
                (20 - i) as f64 * 10.0,
                tracker_core::Source::Tracked,
            ));
            frame += 1;
        }
        // Rest at the top (y=0) for a few frames so segment_reps sees
        // a genuine Idle gap between reps rather than one continuous
        // descent/ascent alternation.
        for _ in 0..10u64 {
            samples.push(sample(frame, 0.0, 0.0, tracker_core::Source::Tracked));
            frame += 1;
        }
    }
    tracker_core::BarPath::new(&samples, &[], tb, 0)
}

/// A single deadlift rep: pull up from the floor (y 100 -> 0), then lower
/// back (y 0 -> 100) and rest on the floor (concentric first).
pub(in crate::app) fn deadlift_bar_path() -> tracker_core::BarPath {
    let tb = tracker_core::Timebase::new(30, 1).unwrap();
    let mut samples = Vec::new();
    let mut frame = 0u64;
    let mut push = |y: f64, frame: &mut u64| {
        samples.push(sample(*frame, 0.0, y, tracker_core::Source::Tracked));
        *frame += 1;
    };
    for _ in 0..5 {
        push(100.0, &mut frame);
    }
    for i in 0..=10u64 {
        push(100.0 - i as f64 * 10.0, &mut frame);
    }
    for i in 1..=10u64 {
        push(i as f64 * 10.0, &mut frame);
    }
    for _ in 0..10 {
        push(100.0, &mut frame);
    }
    tracker_core::BarPath::new(&samples, &[], tb, 0)
}

pub(in crate::app) fn state_in_review() -> AppState {
    let mut state = AppState::new(
        PathBuf::from("/nonexistent-tracker-test/x.mp4"),
        meta(Some(30)),
    );
    state.toggle_placing_seed();
    state.place_seed(tracker_core::Point::new(1.0, 1.0));
    state.calibration = tracker_core::Calibration::new(
        tracker_core::Point::new(0.0, 0.0),
        tracker_core::Point::new(100.0, 0.0),
        1.0,
    )
    .ok();
    let bar_path = one_rep_bar_path();
    state.bar_path = Some(bar_path.clone());
    state.results = Some(super::SessionResults::build(bar_path, state.calibration, 0));
    assert_eq!(state.current_step(), super::WorkflowStep::Review);
    // As a run leaves it.
    state.mode = super::Mode::ViewOnly;
    state
}

/// Results on screen after an export that failed with `error`.
pub(in crate::app) fn state_with_failed_export(error: &str) -> AppState {
    let mut state = state_in_review();
    state.note_run_start(state.seed.expect("seeded"));
    state
        .export_errors
        .push(crate::save_error::SaveError::other(error));
    state
}

/// A run from the Seed of `state` that reports what the test sends.
pub(in crate::app) fn start_run(state: &mut AppState) -> Sender<TrackingMessage> {
    let (handle, tx) = TrackingHandle::for_test();
    state.mode = super::Mode::ViewOnly;
    state.job = Job::Tracking {
        handle,
        paused: false,
    };
    state.clear_run_outputs();
    state.tracking_run = TrackingRunState::started();
    state.note_run_start(state.seed.expect("seeded"));
    tx
}

/// Results on screen of a run over `path`, with all of its files saved.
pub(in crate::app) fn finish_run(state: &mut AppState, path: tracker_core::BarPath) {
    drop(start_run(state));
    state.job = Job::Idle;
    state.tracking_run.running = false;
    state.bar_path = Some(path.clone());
    let results = state.build_results(path);
    state.data_basis = state.file_basis(results.lift);
    state.overlay_basis = state.data_basis;
    state.set_results(results);
    let written = [
        "csv",
        "json",
        "reps.csv",
        "reps.json",
        "run.json",
        "overlay.mp4",
    ];
    state.exported_files = written
        .iter()
        .map(|extension| state.video_path.with_extension(extension))
        .collect();
}

/// The same results as if the scale had never been set.
pub(in crate::app) fn remove_scale(state: &mut AppState) {
    state.calibration = None;
}

/// An export that reports what the test sends.
pub(in crate::app) fn start_export(
    state: &mut AppState,
    kind: ExportKind,
) -> Sender<ExportMessage> {
    let (tx, rx) = std::sync::mpsc::channel();
    if let Some(results) = &state.results {
        state.rewriting_basis = state.file_basis(results.lift);
    }
    state.job = Job::Exporting {
        handle: ExportHandle::from_receiver(rx),
        kind,
    };
    tx
}

/// A strategy test that never answers while the sender lives.
pub(in crate::app) fn start_strategy_test(state: &mut AppState) -> Sender<BenchmarkMessage> {
    let (tx, rx) = std::sync::mpsc::channel();
    state.job = Job::Benchmarking {
        handle: BenchmarkHandle::from_receiver(rx),
        progress: Some((1, 4)),
    };
    tx
}

/// A `TrackingHandle` for gating/reset tests: `TrackingHandle`'s fields
/// are private outside `tracking.rs`, so the only way to get one here is
/// `spawn_tracking` itself. The job points at a nonexistent path — the
/// worker thread fails fast (`FfmpegFrameSource::spawn` errors) and
/// sends a `TrackingMessage::Error`, which is fine: these tests only
/// exercise `AppState`'s synchronous reducer logic (gating predicates,
/// field resets) around `Some(handle)`/`None`, never the message
/// contents.
pub(super) fn dummy_tracking_handle() -> TrackingHandle {
    tracking::spawn_tracking(tracking::TrackingJob {
        video_path: PathBuf::from("/definitely/does/not/exist-10-4.mp4"),
        width: 4,
        height: 4,
        fps_num: 30,
        fps_den: 1,
        seed_frame_index: 0,
        seed_position: tracker_core::Point::new(0.0, 0.0),
        tracker_config: tracking::default_tracker_config(),
        session_config: tracking::default_session_config(),
        tracker_selection: tracking::TrackerSelection::Auto,
        color_tracker_config: tracking::default_color_tracker_config(),
    })
}

pub(super) fn state_with_active_run() -> AppState {
    let mut state = AppState::new(
        PathBuf::from("/nonexistent-tracker-test/x.mp4"),
        meta(Some(10)),
    );
    state.toggle_placing_seed();
    state.set_frame(3);
    state.place_seed(tracker_core::Point::new(5.0, 5.0));
    state.job = Job::Tracking {
        handle: dummy_tracking_handle(),
        paused: false,
    };
    state.tracking_run = TrackingRunState::started();
    state
}

/// A real `BenchmarkHandle` for gating tests; points at a nonexistent video
/// so the worker fails fast (same trick as `dummy_tracking_handle`).
pub(super) fn dummy_benchmark_handle(state: &AppState) -> crate::bench::BenchmarkHandle {
    crate::bench::spawn_benchmark(
        PathBuf::from("/definitely/does/not/exist-9c.mp4"),
        4,
        4,
        0,
        tracker_core::Point::new(0.0, 0.0),
        1,
        30,
        1,
        1.0 / 30.0,
        10,
        state.settings.tuning(),
    )
}

/// A real `ExportHandle` for gating tests. The output dir does not exist and
/// the export never creates directories, so nothing is written.
pub(super) fn dummy_export_handle() -> crate::export_job::ExportHandle {
    crate::export_job::spawn_export(crate::export_job::ExportJob {
        video_path: PathBuf::from("/definitely/does/not/exist-9c/x.mp4"),
        save_as: PathBuf::from("/definitely/does/not/exist-9c/x.mp4"),
        width: 4,
        height: 4,
        fps_num: 30,
        fps_den: 1,
        bar_path: one_rep_bar_path(),
        calibration: None,
        velocity: None,
        metrics: Vec::new(),
        reps: Vec::new(),
        run_info: None,
    })
}

/// Shows `state` in a window for the time of `act`.
pub(in crate::app) fn in_window<R>(
    state: &mut AppState,
    act: impl FnOnce(&mut TrackerApp) -> R,
) -> R {
    let mut app = TrackerApp::empty();
    app.texture_frame = Some(state.current_frame());
    let stand_in = AppState::new(PathBuf::new(), meta(None));
    app.state = Some(std::mem::replace(state, stand_in));
    let result = act(&mut app);
    *state = app.state.take().expect("still open");
    result
}

/// The card a window on `state` shows.
pub(in crate::app) fn card(state: &mut AppState) -> Guidance {
    in_window(state, |app| guidance(app))
}

/// Presses `label` on the card of a window on `state`, which must be possible.
#[track_caller]
pub(in crate::app) fn press(state: &mut AppState, label: &str) {
    in_window(state, |app| {
        let card = guidance(app);
        let also = card.also.iter().filter_map(|check| check.button.as_ref());
        let mut buttons = card.buttons.iter().chain(also);
        let Some((_, action)) = buttons.find(|(text, _)| text == label) else {
            panic!("no {label} on {card:?}")
        };
        assert_eq!(app.why_it_waits(*action), None, "{label}");
        app.carry_out(*action, &egui::Context::default());
    });
}

/// Every string the side panel paints for `state`, the card at its top among
/// them, on a window tall enough that nothing is scrolled out of sight.
pub(super) fn rendered_text(state: &mut AppState) -> Vec<String> {
    fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) => out.push(t.galley.text().to_string()),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, out)),
            _ => {}
        }
    }
    let ctx = egui::Context::default();
    let input = || egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 3000.0),
        )),
        ..Default::default()
    };
    let mut texts = Vec::new();
    in_window(state, |app| {
        // Panels settle their size over the first frames; keep only the last.
        for _ in 0..3 {
            let out = ctx.run(input(), |ctx| {
                let card = guidance(app);
                crate::app::side_panel::show(ctx, app, &card);
            });
            texts.clear();
            out.shapes.iter().for_each(|s| walk(&s.shape, &mut texts));
        }
    });
    texts
}

/// One frame of whatever `draw` shows: each painted string and where its
/// middle is.
pub(in crate::app) fn paint(
    ctx: &egui::Context,
    draw: &mut impl FnMut(&egui::Context),
    events: Vec<egui::Event>,
) -> Vec<(String, egui::Pos2)> {
    fn walk(shape: &egui::Shape, out: &mut Vec<(String, egui::Pos2)>) {
        match shape {
            egui::Shape::Text(t) => out.push((
                t.galley.text().to_string(),
                shape.visual_bounding_rect().center(),
            )),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, out)),
            _ => {}
        }
    }
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1600.0, 900.0),
        )),
        events,
        ..Default::default()
    };
    let out = ctx.run(input, |ctx| draw(ctx));
    let mut painted = Vec::new();
    out.shapes.iter().for_each(|s| walk(&s.shape, &mut painted));
    painted
}

/// Hands `found` to `state` as the bar search would.
pub(in crate::app) fn deliver_proposal(state: &mut AppState, found: tracker_core::SeedProposal) {
    let (tx, rx) = std::sync::mpsc::channel();
    state.attach_prepass(crate::prepass_job::PrepassHandle::new(
        rx,
        Default::default(),
    ));
    tx.send(crate::prepass_job::PrepassMessage::Done(Ok(Some(found))))
        .expect("send");
    assert!(state.poll_prepass());
}
