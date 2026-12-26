//! Opening a video: the file dialog, the background `ffprobe` and what went
//! wrong. Neither the dialog nor the probe is ever waited for on the UI
//! thread (`docs/gui-threading.md`).

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};

use eframe::egui;

use super::TrackerApp;
use crate::ffprobe::ProbeError;
use crate::probe_worker::{self, ProbeMessage};

const VIDEO_EXTENSIONS: &[&str] = &["mp4", "mov", "mkv", "avi", "webm"];

/// A video that could not be opened, until another one is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenFailure {
    pub path: PathBuf,
    pub error: ProbeError,
}

impl std::fmt::Display for OpenFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "failed to open {}: {}", self.path.display(), self.error)
    }
}

pub(super) type Picked = Pin<Box<dyn Future<Output = Option<rfd::FileHandle>>>>;

/// What a native dialog on screen asks for.
pub(super) enum Dialog {
    Video(Picked),
    /// Where the files of this video go.
    Folder(PathBuf, Picked),
}

/// Minimal `std::task::Wake` implementation that nudges egui to repaint as
/// soon as `rfd::AsyncFileDialog` resolves (no tokio/async-std runtime needed).
struct RepaintWaker(egui::Context);

impl Wake for RepaintWaker {
    fn wake(self: Arc<Self>) {
        self.0.request_repaint();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.0.request_repaint();
    }
}

impl TrackerApp {
    /// Human-readable status string while an off-thread `ffprobe` is running.
    pub fn probing_label(&self) -> Option<String> {
        self.probe.as_ref().map(|p| {
            let name = p
                .path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| p.path.display().to_string());
            format!("probing {name}…")
        })
    }

    /// Starts the non-blocking native file dialog (`rfd::AsyncFileDialog`,
    /// PLAN 18.2 / U4.1) and polls it once immediately so the `RepaintWaker`
    /// is registered on this frame (the dialog opens right away without
    /// waiting for another UI event).
    pub fn prompt_open_video(&mut self, ctx: &egui::Context) {
        if self.pending_file_dialog.is_some() {
            return;
        }
        tracing::info!("file dialog opened");
        let fut = rfd::AsyncFileDialog::new()
            .set_title("Open video")
            .add_filter("Video", VIDEO_EXTENSIONS)
            .pick_file();
        self.show_dialog(ctx, Dialog::Video(Box::pin(fut)));
    }

    pub(super) fn show_dialog(&mut self, ctx: &egui::Context, dialog: Dialog) {
        self.pending_file_dialog = Some(dialog);
        self.poll_file_dialog(ctx);
        ctx.request_repaint();
    }

    /// Polls any in-flight `AsyncFileDialog` future without blocking.
    pub(super) fn poll_file_dialog(&mut self, ctx: &egui::Context) -> bool {
        let Some(dialog) = self.pending_file_dialog.as_mut() else {
            return false;
        };
        let (Dialog::Video(fut) | Dialog::Folder(_, fut)) = dialog;
        let waker = Waker::from(Arc::new(RepaintWaker(ctx.clone())));
        let mut cx = Context::from_waker(&waker);
        let Poll::Ready(picked) = fut.as_mut().poll(&mut cx) else {
            return false;
        };
        let dialog = self.pending_file_dialog.take();
        let Some(path) = picked.map(|handle| handle.path().to_path_buf()) else {
            tracing::info!("dialog cancelled");
            return true;
        };
        tracing::info!(path = %path.display(), "dialog picked path");
        match dialog {
            Some(Dialog::Folder(video, _)) => self.look_into(video, path, ctx),
            _ => self.open_video(path),
        }
        true
    }

    /// Opens the file that could not be opened once more.
    pub(super) fn retry_opening(&mut self) {
        if let Some(failure) = self.open_error.take() {
            self.open_video(failure.path);
        }
    }

    /// Starts an off-thread `ffprobe` for `video_path` (PLAN 18.2 / U4.1).
    pub fn open_video(&mut self, video_path: PathBuf) {
        tracing::info!(video = %video_path.display(), "probing video off-thread");
        self.open_error = None;
        self.probe = Some(probe_worker::spawn_probe(video_path));
    }

    /// Polls any in-flight background `ffprobe` worker without blocking.
    pub(super) fn poll_probe(&mut self) -> bool {
        let Some(handle) = &self.probe else {
            return false;
        };
        let Some(msg) = handle.try_recv() else {
            return false;
        };
        self.probe = None;
        match msg {
            ProbeMessage::Probed { path, metadata } => {
                tracing::info!(video = %path.display(), "opening video");
                let metadata_for_event = metadata;
                self.load_video(path.clone(), metadata);
                self.open_error = None;
                if let Some(state) = &mut self.state {
                    state.note_video_opened(&path, &metadata_for_event);
                }
            }
            ProbeMessage::Error { path, error } => {
                tracing::error!(video = %path.display(), error = %error, "failed to probe video");
                let failure = OpenFailure { path, error };
                if let Some(state) = &mut self.state {
                    state.note_error(failure.to_string());
                }
                self.open_error = Some(failure);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picked_video_is_opened() {
        let mut app = TrackerApp::empty();
        let picked = rfd::FileHandle::from(PathBuf::from("/nonexistent-tracker-test/x.mp4"));
        let picked = std::future::ready(Some(picked));
        app.pending_file_dialog = Some(Dialog::Video(Box::pin(picked)));
        assert!(app.poll_file_dialog(&egui::Context::default()));
        let opening = app.probe.map(|p| p.path);
        let wanted = PathBuf::from("/nonexistent-tracker-test/x.mp4");
        assert_eq!(opening, Some(wanted));
    }
}
