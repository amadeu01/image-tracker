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

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use super::super::test_support::state_in_review;
    use super::*;
    use crate::test_clips::{ffmpeg, TempDir};
    use tracker_core::LiftType;

    const EVERY_FILE: [&str; 6] = [
        "lift.csv",
        "lift.json",
        "lift.reps.csv",
        "lift.reps.json",
        "lift.run.json",
        "lift.overlay.mp4",
    ];

    /// A finished run on a real clip in `dir`, with nothing written yet.
    fn finished_run(dir: &Path) -> AppState {
        let clip = dir.join("lift.mp4");
        let source = "testsrc=size=64x64:rate=30:duration=1";
        ffmpeg(&["-f", "lavfi", "-i", source], &clip);
        let mut state = state_in_review();
        state.video_path = clip;
        (state.metadata.width, state.metadata.height) = (64, 64);
        state.note_run_start(state.seed.expect("seeded"));
        state.choose_lift(LiftType::Squat);
        state
    }

    fn finish(state: &mut AppState) {
        let started = Instant::now();
        while state.is_exporting() {
            state.poll_export();
            assert!(started.elapsed() < Duration::from_secs(60), "never ends");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn export(state: &mut AppState) {
        let results = state.results.clone().expect("results");
        state.start_export(&results);
        finish(state);
    }

    fn missing(dir: &Path) -> Vec<&'static str> {
        let there = |name: &&str| dir.join(name).is_file();
        EVERY_FILE.into_iter().filter(|n| !there(n)).collect()
    }

    fn names(files: &[PathBuf]) -> Vec<String> {
        let name = |f: &PathBuf| f.file_name().unwrap().to_string_lossy().into_owned();
        files.iter().map(name).collect()
    }

    #[test]
    fn try_again_writes_every_file_of_the_run() {
        let dir = TempDir::new("save-again");
        let mut state = finished_run(dir.path());
        let blocked = dir.path().join("lift.csv");
        std::fs::create_dir(&blocked).expect("a folder where the CSV goes");
        export(&mut state);
        assert!(state.save_problem().is_some());
        std::fs::remove_dir(&blocked).expect("remove");
        std::fs::remove_file(dir.path().join("lift.json")).expect("written");

        state.save_again();
        finish(&mut state);
        assert!(state.save_problem().is_none(), "{:?}", state.export_errors);
        assert_eq!(missing(dir.path()), [""; 0]);
        let mut listed = names(&state.exported_files);
        listed.sort();
        let mut every = EVERY_FILE;
        every.sort();
        assert_eq!(listed, every, "each once");
    }

    #[test]
    fn try_again_cuts_the_rep_clips_if_it_was_those_that_failed() {
        let dir = TempDir::new("clips-again");
        let mut state = finished_run(dir.path());
        let clip = dir.path().join("lift.rep01.mp4");
        std::fs::create_dir(&clip).expect("a folder where the clip goes");
        state.start_rep_clip_export();
        finish(&mut state);
        assert!(state.save_problem().is_some());
        std::fs::remove_dir(&clip).expect("remove");

        state.save_again();
        finish(&mut state);
        assert!(state.save_problem().is_none(), "{:?}", state.export_errors);
        assert!(clip.is_file());
        assert_eq!(missing(dir.path()), EVERY_FILE, "nothing else is written");
    }
}
