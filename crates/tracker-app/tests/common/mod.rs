//! Synthetic lossless clips, and a headless tracking run over one.

#![allow(
    dead_code,
    reason = "each test binary uses its own part of this module"
)]
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use tracker_app::tracking::{
    color_tracker_config, session_config, spawn_tracking, tracker_config, TrackerSelection,
    TrackerTuning, TrackingJob, TrackingMessage,
};
use tracker_core::{BarPath, Point, SessionState};

/// An RGB picture to draw one frame of a clip on.
pub struct Canvas {
    width: u32,
    height: u32,
    rgb: Vec<u8>,
}

impl Canvas {
    pub fn new(width: u32, height: u32, background: [u8; 3]) -> Self {
        Self {
            width,
            height,
            rgb: background.repeat(width as usize * height as usize),
        }
    }

    pub fn set(&mut self, x: u32, y: u32, color: [u8; 3]) {
        let i = (y as usize * self.width as usize + x as usize) * 3;
        self.rgb[i..i + 3].copy_from_slice(&color);
    }

    pub fn disc(&mut self, centre: Point, radius: u32, color: [u8; 3]) {
        for y in 0..self.height {
            for x in 0..self.width {
                let distance = (x as f64 - centre.x).hypot(y as f64 - centre.y);
                if distance <= radius as f64 {
                    self.set(x, y, color);
                }
            }
        }
    }
}

/// A 30 fps lossless video in the temp directory, removed on drop.
pub struct Clip {
    path: PathBuf,
    width: u32,
    height: u32,
}

impl Clip {
    pub fn write(name: &str, frames: u64, draw: impl Fn(u64) -> Canvas) -> Self {
        let first = draw(0);
        let (width, height) = (first.width, first.height);
        let path = std::env::temp_dir().join(format!("{name}-{}.mkv", std::process::id()));
        let mut child = Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgb24"])
            .args(["-s", &format!("{width}x{height}"), "-r", "30", "-i", "-"])
            .args(["-c:v", "ffv1", "-pix_fmt", "bgr0"])
            .arg(&path)
            .stdin(Stdio::piped())
            .spawn()
            .expect("ffmpeg must be on PATH");
        let mut stdin = child.stdin.take().expect("piped stdin");
        for i in 0..frames {
            stdin.write_all(&draw(i).rgb).expect("write frame");
        }
        drop(stdin);
        assert!(child.wait().expect("ffmpeg exits").success());
        Self {
            path,
            width,
            height,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// Runs the tracking worker from `seed` on frame 0 to the end, stopping
    /// at the first `NeedsReseed` since nobody is there to answer it.
    pub fn track(&self, seed: Point, selection: TrackerSelection, tuning: TrackerTuning) -> Run {
        let handle = spawn_tracking(TrackingJob {
            video_path: self.path.clone(),
            width: self.width,
            height: self.height,
            fps_num: 30,
            fps_den: 1,
            seed_frame_index: 0,
            seed_position: seed,
            tracker_config: tracker_config(tuning.clone()),
            session_config: session_config(tuning.clone()),
            tracker_selection: selection,
            color_tracker_config: color_tracker_config(tuning),
        });
        let mut needed_reseed = false;
        let mut tracker = None;
        loop {
            let message = handle
                .messages
                .recv_timeout(Duration::from_secs(60))
                .expect("tracking run finishes");
            match message {
                TrackingMessage::TrackerChosen(chosen) => tracker = Some(chosen),
                TrackingMessage::Progress { state, .. } => {
                    if state == SessionState::NeedsReseed {
                        needed_reseed = true;
                        handle.stop();
                    }
                }
                TrackingMessage::Done(bar_path) => {
                    return Run {
                        bar_path,
                        needed_reseed,
                        tracker,
                    }
                }
                TrackingMessage::Error(e) => panic!("tracking failed: {e}"),
            }
        }
    }
}

impl Drop for Clip {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// What a headless tracking run produced.
pub struct Run {
    pub bar_path: BarPath,
    pub needed_reseed: bool,
    /// The tracker the worker said it uses.
    pub tracker: Option<TrackerSelection>,
}
