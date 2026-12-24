//! Closing the window must leave no unfinished file and no ffmpeg behind.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::App;

use super::*;
use crate::test_clips::{ffmpeg, TempDir};

/// A static `size` clip of `seconds` at 30 fps: colour bars, whose corners a
/// template tracker holds on to.
fn clip(dir: &Path, name: &str, size: &str, seconds: u32) -> PathBuf {
    let source = format!("smptebars=size={size}:rate=30:duration={seconds}");
    let out = dir.join(name);
    ffmpeg(&["-f", "lavfi", "-i", &source, "-c:v", "mpeg4"], &out);
    out
}

fn app_on(video: &Path) -> TrackerApp {
    let metadata = crate::ffprobe::probe(video).expect("probe");
    let mut app = TrackerApp::empty();
    app.state = Some(AppState::new(video.to_owned(), metadata));
    app
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(
            started.elapsed() < Duration::from_secs(180),
            "no {what} after 180 s"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn unfinished_files(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .expect("read dir")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".partial"))
        .collect()
}

/// Whether any process has `dir` among its arguments, as our ffmpegs do.
fn ffmpeg_running_on(dir: &Path) -> bool {
    std::process::Command::new("pgrep")
        .arg("-f")
        .arg(dir)
        .status()
        .expect("run pgrep")
        .success()
}

fn close(app: &mut TrackerApp) {
    let started = Instant::now();
    app.on_exit(None);
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "closing hung the window for {:?}",
        started.elapsed()
    );
}

/// Tracks the clip to the end and returns once its overlay is being encoded.
fn track_until_the_overlay_is_being_written(app: &mut TrackerApp, dir: &Path) {
    let state = app.state.as_mut().expect("state");
    state.toggle_placing_seed();
    state.place_seed(tracker_core::Point::new(182.0, 240.0));
    state.start_tracking();
    wait_for("export", || {
        state.poll_tracking();
        state.is_exporting()
    });
    wait_for("unfinished overlay", || {
        unfinished_files(dir).iter().any(|n| n.ends_with(".mp4"))
    });
}

#[test]
fn closing_during_the_overlay_export_removes_the_unfinished_file() {
    let dir = TempDir::new("close-export");
    let video = clip(dir.path(), "lift.mp4", "1280x720", 10);
    let previous = dir.path().join("lift.overlay.mp4");
    std::fs::write(&previous, b"a good earlier export").expect("write");
    let mut app = app_on(&video);
    track_until_the_overlay_is_being_written(&mut app, dir.path());

    close(&mut app);

    assert_eq!(unfinished_files(dir.path()), Vec::<String>::new());
    assert!(!ffmpeg_running_on(dir.path()), "ffmpeg outlived the window");
    assert_eq!(
        std::fs::read(previous).expect("read"),
        b"a good earlier export"
    );
}

#[test]
fn closing_also_stops_the_export_of_a_video_that_was_replaced() {
    let dir = TempDir::new("close-replaced");
    let video = clip(dir.path(), "lift.mp4", "1280x720", 10);
    let other = clip(dir.path(), "other.mp4", "64x48", 1);
    let mut app = app_on(&video);
    track_until_the_overlay_is_being_written(&mut app, dir.path());
    app.load_video(other.clone(), crate::ffprobe::probe(&other).expect("probe"));

    close(&mut app);

    assert_eq!(unfinished_files(dir.path()), Vec::<String>::new());
}

#[test]
fn closing_during_a_rep_clip_export_removes_the_unfinished_clip() {
    let dir = TempDir::new("close-rep-clip");
    let video = clip(dir.path(), "lift.mp4", "1280x720", 10);
    let mut app = app_on(&video);
    let samples: Vec<tracker_core::Sample> = (0..300u64)
        .map(|frame| tracker_core::Sample {
            frame_index: frame,
            position: tracker_core::Point::new(200.0, (150 - frame.abs_diff(150)) as f64 * 4.0),
            source: tracker_core::Source::Tracked,
            confidence: None,
        })
        .collect();
    let timebase = tracker_core::Timebase::new(30, 1).expect("timebase");
    let path = tracker_core::BarPath::new(&samples, &[], timebase, 0);
    let state = app.state.as_mut().expect("state");
    state.settings_mut().burn_overlay_in_rep_clips = true;
    *state.bar_path_mut() = Some(path.clone());
    *state.results_mut() = Some(state::SessionResults::build(path, None, 0));
    state.start_rep_clip_export();
    assert!(state.is_exporting(), "the synthetic path has no rep");
    wait_for("unfinished clip", || {
        !unfinished_files(dir.path()).is_empty()
    });

    close(&mut app);

    assert_eq!(unfinished_files(dir.path()), Vec::<String>::new());
    assert!(!ffmpeg_running_on(dir.path()), "ffmpeg outlived the window");
}

#[test]
fn closing_while_tracking_still_seeks_the_seed_stops_its_ffmpeg() {
    let dir = TempDir::new("close-tracking");
    let video = clip(dir.path(), "lift.mp4", "1280x720", 60);
    let mut app = app_on(&video);
    let state = app.state.as_mut().expect("state");
    state.set_frame(1799);
    state.toggle_placing_seed();
    state.place_seed(tracker_core::Point::new(182.0, 240.0));
    state.start_tracking();
    wait_for("tracking ffmpeg", || ffmpeg_running_on(dir.path()));

    close(&mut app);

    assert!(!ffmpeg_running_on(dir.path()), "ffmpeg outlived the window");
}
