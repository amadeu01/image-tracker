//! Writing a finished run's files in the background, and once more when that
//! failed.

use super::{AppState, EventLevel, ExportKind, Job, SessionResults};
use crate::export_job::{self, ExportMessage};
use crate::save_error::SaveError;

impl AppState {
    /// Kicks off the background auto-export job for a just-finished run
    /// (task 10.3): overlay MP4 + CSV/JSON/reps exports, written next to
    /// the source video. Fire-and-forget from the caller's perspective —
    /// progress/errors surface as events via `poll_export`.
    pub(super) fn start_export(&mut self, results: &SessionResults) {
        self.exported_files.clear();
        self.clips_of_earlier_run |= self.clips_basis.take().is_some();
        self.write_every_file(results);
    }

    /// Writes the files of the results on screen again: the rep clips if it
    /// was those that failed, else all that a finished run writes.
    pub fn save_again(&mut self) {
        if !self.is_idle() {
            return;
        }
        if self.rep_clips_failed && !self.export_errors.is_empty() {
            self.start_rep_clip_export();
        } else if let Some(results) = self.results.clone() {
            self.write_every_file(&results);
        }
    }

    fn write_every_file(&mut self, results: &SessionResults) {
        let job = self.export_job_for(results);
        self.export_errors.clear();
        self.data_basis = self.file_basis(results.lift);
        self.overlay_basis = self.data_basis;
        self.data_files_unsettled = false;
        self.push_event(EventLevel::Info, "auto-export started".to_string());
        self.job = Job::Exporting {
            handle: export_job::spawn_export(job),
            kind: ExportKind::Auto,
        };
    }

    /// What the exports of `results` are written from.
    pub(super) fn export_job_for(&self, results: &SessionResults) -> export_job::ExportJob {
        export_job::ExportJob {
            video_path: self.video_path.clone(),
            width: self.metadata.display_width(),
            height: self.metadata.display_height(),
            fps_num: self.metadata.fps_num,
            fps_den: self.metadata.fps_den,
            bar_path: results.bar_path.clone(),
            calibration: self.calibration,
            velocity: results.velocity.as_ref().ok().cloned(),
            metrics: results.metrics.clone(),
            reps: results.reps.clone(),
            run_info: self.run_info(results.lift),
        }
    }

    /// Drains any pending messages from the active export job, applying
    /// each as an event. Returns `true` if at least one message was
    /// processed (the caller should request a repaint). Mirrors
    /// `poll_tracking`'s drain-then-react shape.
    pub fn poll_export(&mut self) -> bool {
        let Job::Exporting { handle, .. } = &self.job else {
            return false;
        };
        let mut any = false;
        let mut done = false;
        let (messages, worker_gone) = handle.drain();
        for msg in messages {
            any = true;
            match msg {
                ExportMessage::Written(path) => {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| path.display().to_string());
                    self.push_event(EventLevel::Info, format!("exported: {name}"));
                    // A rewrite writes files that are listed already.
                    if !self.exported_files.contains(&path) {
                        self.exported_files.push(path);
                    }
                }
                ExportMessage::Error(e) => {
                    self.export_errors.push(e.clone());
                    self.push_event(EventLevel::Error, format!("export failed: {e}"));
                }
                ExportMessage::Done => done = true,
            }
        }
        if worker_gone && !done {
            let e = SaveError::other("the export stopped unexpectedly");
            self.push_event(EventLevel::Error, format!("export failed: {e}"));
            self.export_errors.push(e);
            (any, done) = (true, true);
        }
        if done {
            self.rep_clips_failed = self.exporting_kind() == Some(ExportKind::RepClips)
                && !self.export_errors.is_empty();
            self.finish_data_rewrite();
            self.job = Job::Idle;
            if self.export_errors.is_empty() {
                self.push_event(EventLevel::Info, "exports written".to_string());
            } else {
                self.push_event(
                    EventLevel::Warn,
                    format!("export finished with {} error(s)", self.export_errors.len()),
                );
            }
        }
        any
    }
}
