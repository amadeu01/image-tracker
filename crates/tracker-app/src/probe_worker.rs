//! Off-thread `ffprobe` worker (PLAN 18.2 / UI U4.1): probes a newly picked
//! or dropped video file on a background thread so `eframe::App::update` never
//! blocks on a subprocess (see `docs/gui-threading.md` finding G4).

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::thread;

use crate::ffprobe::{self, VideoMetadata};

/// Result of a background `ffprobe` call for one video path.
#[derive(Debug)]
pub enum ProbeMessage {
    Probed {
        path: PathBuf,
        metadata: VideoMetadata,
    },
    Error {
        path: PathBuf,
        message: String,
    },
}

/// Handle to one in-flight background `ffprobe` call. Dropping the handle
/// simply drops the receiver; the worker's `send` then ignores the disconnect
/// and exits cleanly once `ffprobe` completes.
pub struct ProbeHandle {
    pub path: PathBuf,
    pub result: Receiver<ProbeMessage>,
}

impl ProbeHandle {
    /// Non-blocking poll from `eframe::App::update`.
    pub fn try_recv(&self) -> Option<ProbeMessage> {
        self.result.try_recv().ok()
    }
}

/// Spawns a background thread that runs `ffprobe::probe(&path)` and delivers a
/// single [`ProbeMessage`]. Never blocks the caller.
pub fn spawn_probe(path: PathBuf) -> ProbeHandle {
    spawn_probe_with(path, |p| ffprobe::probe(p).map_err(|e| e.to_string()))
}

fn spawn_probe_with<F>(path: PathBuf, probe_fn: F) -> ProbeHandle
where
    F: FnOnce(&std::path::Path) -> Result<VideoMetadata, String> + Send + 'static,
{
    let (tx, rx) = mpsc::channel();
    let worker_path = path.clone();
    thread::spawn(move || {
        let msg = match probe_fn(&worker_path) {
            Ok(metadata) => ProbeMessage::Probed {
                path: worker_path,
                metadata,
            },
            Err(message) => ProbeMessage::Error {
                path: worker_path,
                message,
            },
        };
        let _ = tx.send(msg);
    });
    ProbeHandle { path, result: rx }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_metadata() -> VideoMetadata {
        VideoMetadata {
            width: 1920,
            height: 1080,
            fps_num: 30,
            fps_den: 1,
            rotation: Some(0),
            frame_count: Some(300),
        }
    }

    #[test]
    fn probe_worker_delivers_probed_metadata_off_thread() {
        let handle = spawn_probe_with(PathBuf::from("clip.mp4"), |_| Ok(dummy_metadata()));
        let msg = handle.result.recv().expect("worker should send result");
        match msg {
            ProbeMessage::Probed { path, metadata } => {
                assert_eq!(path, PathBuf::from("clip.mp4"));
                assert_eq!(metadata.width, 1920);
                assert_eq!(metadata.frame_count, Some(300));
            }
            ProbeMessage::Error { message, .. } => panic!("unexpected error: {message}"),
        }
    }

    #[test]
    fn probe_worker_delivers_error_without_panicking() {
        let handle = spawn_probe_with(PathBuf::from("bad.mp4"), |_| {
            Err("ffprobe failed".to_string())
        });
        let msg = handle.result.recv().expect("worker should send error");
        match msg {
            ProbeMessage::Error { path, message } => {
                assert_eq!(path, PathBuf::from("bad.mp4"));
                assert_eq!(message, "ffprobe failed");
            }
            ProbeMessage::Probed { .. } => panic!("expected error"),
        }
    }
}
