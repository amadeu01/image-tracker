//! Playing a rep's clip, driven as `update` drives it, against real ffmpeg.

use std::path::Path;
use std::time::{Duration, Instant};

use super::*;
use crate::test_clips::{ffmpeg, TempDir};

/// An app on a 60 fps clip with one rep found on a made-up bar path, so that
/// no tracking run is needed.
fn app_with_a_rep(dir: &Path) -> (TrackerApp, u64, u64) {
    let video = dir.join("lift.mp4");
    ffmpeg(
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=464x832:rate=60:duration=5",
            "-c:v",
            "mpeg4",
        ],
        &video,
    );
    let metadata = crate::ffprobe::probe(&video).expect("probe");
    let samples: Vec<tracker_core::Sample> = (0..300u64)
        .map(|frame| tracker_core::Sample {
            frame_index: frame,
            position: tracker_core::Point::new(200.0, (150 - frame.abs_diff(150)) as f64 * 4.0),
            source: tracker_core::Source::Tracked,
            confidence: None,
        })
        .collect();
    let timebase = tracker_core::Timebase::new(60, 1).expect("timebase");
    let path = tracker_core::BarPath::new(&samples, &[], timebase, 0);
    let results = state::SessionResults::build(path.clone(), None, 0);
    let (first, last) = results.rep_frame_bounds(0).expect("a rep");
    let mut app = TrackerApp::empty();
    app.load_video(video, metadata);
    let state = app.state.as_mut().expect("state");
    *state.bar_path_mut() = Some(path);
    *state.results_mut() = Some(results);
    (app, first, last)
}

/// One turn of `update`'s video work.
fn turn(app: &mut TrackerApp, ctx: &egui::Context) {
    let _ = ctx.run(egui::RawInput::default(), |ctx| {
        app.drive_rep_clip(ctx);
        app.poll_decode(ctx);
        app.request_current_frame(ctx);
    });
}

fn current(app: &TrackerApp) -> u64 {
    app.state.as_ref().expect("state").current_frame()
}

fn play(
    app: &mut TrackerApp,
    ctx: &egui::Context,
    seconds: f64,
    mut check: impl FnMut(&TrackerApp),
) {
    let started = Instant::now();
    while started.elapsed().as_secs_f64() < seconds {
        turn(app, ctx);
        check(app);
        std::thread::sleep(Duration::from_millis(8));
    }
}

#[test]
fn the_frame_number_and_the_picture_agree_past_the_probed_frame_count() {
    let dir = TempDir::new("play-past-count");
    let (mut app, first, _) = app_with_a_rep(dir.path());
    let ctx = egui::Context::default();
    let state = app.state.as_mut().expect("state");
    // The probe's count is an estimate, and here well short of the rep's end.
    state.metadata_mut().frame_count = Some(first + 30);
    state.toggle_rep_clip(0);

    let mut furthest = 0;
    play(&mut app, &ctx, 2.0, |app| {
        if let Some(shown) = app.texture_frame.filter(|&f| f >= first) {
            assert_eq!(current(app), shown, "number and picture disagree");
            furthest = furthest.max(shown);
        }
    });
    assert!(furthest > first + 40, "only reached {furthest}");
}

const FAILED: &str = "This rep can't be played";

/// What the card says is wrong once the clip has stopped, a while after, when
/// the still picture has had time to arrive.
fn problems_after_a_failure(app: &mut TrackerApp, ctx: &egui::Context) -> Vec<String> {
    let waiting = Instant::now();
    while app.state.as_ref().expect("state").rep_clip().is_some() {
        turn(app, ctx);
        assert!(waiting.elapsed() < Duration::from_secs(60), "never failed");
        std::thread::sleep(Duration::from_millis(8));
    }
    play(app, ctx, 1.0, |_| {});
    guidance::guidance(app).problems()
}

#[test]
fn a_clip_of_a_video_cut_short_says_that_playback_failed() {
    let dir = TempDir::new("play-broken");
    let (mut app, _, _) = app_with_a_rep(dir.path());
    let ctx = egui::Context::default();
    // Half the file, index first, so ffmpeg reads it until the data runs out.
    let video = dir.path().join("lift.mp4");
    let whole = dir.path().join("whole.mp4");
    std::fs::rename(&video, &whole).expect("rename");
    ffmpeg(
        &[
            "-i",
            whole.to_str().expect("path"),
            "-c",
            "copy",
            "-movflags",
            "+faststart",
        ],
        &video,
    );
    let bytes = std::fs::read(&video).expect("read");
    std::fs::write(&video, &bytes[..bytes.len() / 2]).expect("cut");
    app.state.as_mut().expect("state").toggle_rep_clip(0);

    let problems = problems_after_a_failure(&mut app, &ctx);
    assert!(problems.iter().any(|p| p == FAILED), "{problems:?}");

    app.state.as_mut().expect("state").toggle_rep_clip(0);
    let problems = guidance::guidance(&app).problems();
    assert!(!problems.iter().any(|p| p == FAILED), "{problems:?}");
}

#[test]
fn a_clip_of_a_video_that_is_gone_says_that_playback_failed() {
    let dir = TempDir::new("play-gone");
    let (mut app, _, _) = app_with_a_rep(dir.path());
    let ctx = egui::Context::default();
    std::fs::remove_file(dir.path().join("lift.mp4")).expect("remove");
    app.state.as_mut().expect("state").toggle_rep_clip(0);

    let problems = problems_after_a_failure(&mut app, &ctx);
    assert!(problems.iter().any(|p| p == FAILED), "{problems:?}");
}

/// Frames per second the playhead moves on over two seconds.
fn measured_speed(app: &mut TrackerApp, ctx: &egui::Context, first: u64, last: u64) -> f64 {
    let len = last - first + 1;
    let started = Instant::now();
    let mut at = current(app);
    let mut forward = 0;
    play(app, ctx, 2.0, |app| {
        let now = current(app);
        assert!((first..=last).contains(&now), "frame {now} left the rep");
        forward += (now + len - at) % len;
        at = now;
    });
    forward as f64 / started.elapsed().as_secs_f64()
}

/// A computer too busy to decode in time makes the player fall behind and
/// skip ahead, which one reading cannot tell from playing too slowly. So a
/// slow reading is taken again: a player that is too slow never gets there.
#[test]
fn a_rep_clip_plays_at_the_videos_own_speed() {
    let dir = TempDir::new("play-speed");
    let (mut app, first, last) = app_with_a_rep(dir.path());
    assert!(
        last - first >= 150,
        "rep {first}..{last} is too short to measure"
    );
    let ctx = egui::Context::default();
    app.state.as_mut().expect("state").toggle_rep_clip(0);

    let waiting = Instant::now();
    while current(&app) < first + 5 {
        turn(&mut app, &ctx);
        assert!(waiting.elapsed() < Duration::from_secs(60), "never started");
        std::thread::sleep(Duration::from_millis(8));
    }
    let measuring = Instant::now();
    let mut speeds = Vec::new();
    while measuring.elapsed() < Duration::from_secs(20) {
        let speed = measured_speed(&mut app, &ctx, first, last);
        if (50.0..=66.0).contains(&speed) {
            return;
        }
        speeds.push(speed);
    }
    panic!("a 60 fps clip played at {speeds:.1?} frames per second");
}
