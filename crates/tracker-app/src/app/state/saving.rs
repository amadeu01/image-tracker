//! Writing a finished run's files in the background, and once more when that
//! failed.

use std::path::{Path, PathBuf};

use super::{AppState, EventLevel, ExportKind, Job, SessionResults};
use crate::export_job::{self, ExportMessage};
use crate::save_error::SaveError;

/// Why the files do not go to the folder that was chosen last.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnusedFolder {
    /// A job was running when it was chosen.
    Busy,
    /// It already has files with these names, which were not written for this
    /// video since it was opened.
    HasFiles { folder: PathBuf, names: Vec<String> },
}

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

    /// Writes all files that a finished run writes once more, from the results
    /// on screen.
    pub fn save_again(&mut self) {
        if !self.is_idle() {
            return;
        }
        if let Some(results) = self.results.clone() {
            self.write_every_file(&results);
        }
    }

    /// The names to look for in `folder` before it is used: of every file that
    /// may be written there, except those that already were, for this video.
    pub fn names_to_look_for(&self, folder: &Path) -> Vec<String> {
        let paths = export_job::every_path(&self.save_in(folder)).into_iter();
        let unknown = paths.filter(|path| !self.written_files.contains(path));
        let name = |path: PathBuf| Some(path.file_name()?.to_string_lossy().into_owned());
        unknown.filter_map(name).collect()
    }

    /// The person chose `folder`, which has files with the names `taken`. It
    /// is used at once unless writing there would replace them or a job runs.
    pub fn choose_export_folder(&mut self, folder: PathBuf, taken: Vec<String>) {
        let unused = if !self.is_idle() {
            UnusedFolder::Busy
        } else if !taken.is_empty() {
            UnusedFolder::HasFiles {
                folder,
                names: taken,
            }
        } else {
            return self.use_folder(folder);
        };
        tracing::info!(?unused, "export folder not used");
        self.unused_folder = Some(unused);
    }

    /// Uses the folder that has files of the same names, which replaces them.
    pub fn replace_files(&mut self) {
        let Some(UnusedFolder::HasFiles { folder, .. }) = &self.unused_folder else {
            return;
        };
        if self.is_idle() {
            self.use_folder(folder.clone());
        }
    }

    /// Writes this video's files to `folder` from now on, and all there are at
    /// once: they belong together. What was left elsewhere stays there and is
    /// no longer listed.
    fn use_folder(&mut self, folder: PathBuf) {
        tracing::info!(folder = %folder.display(), "export folder chosen");
        self.unused_folder = None;
        self.export_folder = Some(folder);
        self.exported_files.clear();
        if self.can_export_rep_clips() && !self.clip_errors.is_empty() {
            self.clip_errors.clear();
            self.clips_follow = true;
        }
        self.save_again();
    }

    /// The folder chosen last, if the files do not go there.
    pub fn unused_folder(&self) -> Option<&UnusedFolder> {
        self.unused_folder.as_ref()
    }

    /// The person does without the folder chosen last.
    pub fn leave_folder(&mut self) {
        self.unused_folder = None;
    }

    /// Where the person wants the files, `None` for next to the video.
    pub fn export_folder(&self) -> Option<&Path> {
        self.export_folder.as_deref()
    }

    /// The video's path, or its name in the folder chosen for the files, which
    /// are named after it.
    pub(super) fn save_as(&self) -> PathBuf {
        match &self.export_folder {
            Some(folder) => self.save_in(folder),
            None => self.video_path.clone(),
        }
    }

    fn save_in(&self, folder: &Path) -> PathBuf {
        folder.join(self.video_path.file_name().unwrap_or_default())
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
            save_as: self.save_as(),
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
                    self.written_files.insert(path.clone());
                    // A rewrite writes files that are listed already.
                    if !self.exported_files.contains(&path) {
                        self.exported_files.push(path);
                    }
                }
                ExportMessage::Error(e) => {
                    self.push_event(EventLevel::Error, format!("export failed: {e}"));
                    self.errors_of_this_export().push(e);
                }
                ExportMessage::Done => done = true,
            }
        }
        if worker_gone && !done {
            let e = SaveError::other("the export stopped unexpectedly");
            self.push_event(EventLevel::Error, format!("export failed: {e}"));
            self.errors_of_this_export().push(e);
            (any, done) = (true, true);
        }
        if done {
            self.finish_data_rewrite();
            let errors = self.errors_of_this_export().len();
            self.job = Job::Idle;
            if errors == 0 {
                self.push_event(EventLevel::Info, "exports written".to_string());
                // The files have their place, so the folder is not needed.
                if matches!(self.unused_folder, Some(UnusedFolder::HasFiles { .. })) {
                    self.unused_folder = None;
                }
            } else {
                self.push_event(
                    EventLevel::Warn,
                    format!("export finished with {errors} error(s)"),
                );
            }
            if std::mem::take(&mut self.clips_follow) {
                self.start_rep_clip_export();
            }
        }
        any
    }

    /// Where the errors of the running export are kept.
    fn errors_of_this_export(&mut self) -> &mut Vec<SaveError> {
        match self.exporting_kind() {
            Some(ExportKind::RepClips) => &mut self.clip_errors,
            _ => &mut self.export_errors,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::super::test_support::{card, in_window, press, state_in_review};
    use super::*;
    use crate::app::guidance::guidance;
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
        assert!(!state.export_errors.is_empty());
        std::fs::remove_dir(&blocked).expect("remove");
        std::fs::remove_file(dir.path().join("lift.json")).expect("written");

        state.save_again();
        finish(&mut state);
        assert!(state.export_errors.is_empty(), "{:?}", state.export_errors);
        assert_eq!(missing(dir.path()), [""; 0]);
        let mut listed = names(&state.exported_files);
        listed.sort();
        let mut every = EVERY_FILE;
        every.sort();
        assert_eq!(listed, every, "each once");
    }

    const NOT_SAVED: &str = "The files were not saved";
    const CLIPS_NOT_SAVED: &str = "The rep clips were not saved";

    /// A run whose file `name` cannot be written: a folder has its name.
    fn blocked_by(dir: &Path, name: &str) -> (AppState, PathBuf) {
        let state = finished_run(dir);
        let blocked = dir.join(name);
        std::fs::create_dir(&blocked).expect("a folder where the file goes");
        (state, blocked)
    }

    fn cut_rep_clips(state: &mut AppState) {
        state.start_rep_clip_export();
        assert_eq!(state.exporting_kind(), Some(ExportKind::RepClips));
        finish(state);
    }

    #[test]
    fn try_again_cuts_the_rep_clips_if_it_was_those_that_failed() {
        let dir = TempDir::new("clips-again");
        let (mut state, clip) = blocked_by(dir.path(), "lift.rep01.mp4");
        cut_rep_clips(&mut state);
        assert_eq!(card(&mut state).title, CLIPS_NOT_SAVED);
        std::fs::remove_dir(&clip).expect("remove");

        press(&mut state, "Try again");
        finish(&mut state);
        assert_ne!(card(&mut state).title, CLIPS_NOT_SAVED);
        assert!(clip.is_file());
        assert_eq!(missing(dir.path()), EVERY_FILE, "nothing else is written");
    }

    #[test]
    fn rep_clips_that_are_saved_do_not_hide_a_file_that_is_not() {
        for name in ["lift.csv", "lift.json", "lift.overlay.mp4"] {
            let dir = TempDir::new("clips-after-a-failure");
            let (mut state, blocked) = blocked_by(dir.path(), name);
            export(&mut state);
            assert_eq!(card(&mut state).title, NOT_SAVED);

            cut_rep_clips(&mut state);
            assert!(dir.path().join("lift.rep01.mp4").is_file());
            let told = card(&mut state);
            assert_eq!(told.title, NOT_SAVED, "{name}");
            let raw = told.technical.expect("the raw error");
            assert!(raw.contains(name), "{raw}");

            std::fs::remove_dir(&blocked).expect("remove");
            press(&mut state, "Try again");
            finish(&mut state);
            assert_eq!(missing(dir.path()), [""; 0]);
            assert!(card(&mut state).title.starts_with("1 rep in"));
        }
    }

    #[test]
    fn files_that_are_saved_do_not_hide_rep_clips_that_are_not() {
        let dir = TempDir::new("both-failed");
        let (mut state, csv) = blocked_by(dir.path(), "lift.csv");
        let clip = dir.path().join("lift.rep01.mp4");
        std::fs::create_dir(&clip).expect("a folder where the clip goes");
        export(&mut state);
        cut_rep_clips(&mut state);
        assert_eq!(
            card(&mut state).problems()[..2],
            [NOT_SAVED, CLIPS_NOT_SAVED]
        );

        std::fs::remove_dir(&csv).expect("remove");
        press(&mut state, "Try again");
        assert_eq!(state.exporting_kind(), Some(ExportKind::Auto));
        finish(&mut state);
        assert_eq!(card(&mut state).title, CLIPS_NOT_SAVED);
    }

    #[test]
    fn rep_clips_that_failed_are_said_only_while_there_are_reps_to_cut() {
        let dir = TempDir::new("no-clips-any-more");
        let (mut state, _) = blocked_by(dir.path(), "lift.rep01.mp4");
        export(&mut state);
        cut_rep_clips(&mut state);
        assert_eq!(card(&mut state).title, CLIPS_NOT_SAVED);

        state.choose_lift(LiftType::Deadlift);
        state.results.as_mut().expect("results").reps.clear();
        press(&mut state, "Update the files");
        finish(&mut state);
        in_window(&mut state, |app| {
            let card = guidance(app);
            let about_clips = |title: &String| title.contains("rep clips");
            assert!(!card.problems().iter().any(about_clips), "{card:?}");
            let first = &card.buttons[0];
            assert_eq!(app.why_it_waits(first.1), None, "{}", first.0);
        });

        state.choose_lift(LiftType::Squat);
        assert!(card(&mut state)
            .problems()
            .contains(&CLIPS_NOT_SAVED.to_string()));
    }

    #[test]
    fn rep_clips_that_failed_are_not_said_of_the_next_run() {
        let dir = TempDir::new("clips-of-the-last-run");
        let (mut state, _) = blocked_by(dir.path(), "lift.rep01.mp4");
        export(&mut state);
        cut_rep_clips(&mut state);
        let results = state.results.clone();
        state.start_tracking();
        assert!(state.is_tracking());
        assert!(!card(&mut state)
            .problems()
            .contains(&CLIPS_NOT_SAVED.into()));
        state.job = Job::Idle;
        state.results = results;
        assert!(!card(&mut state)
            .problems()
            .contains(&CLIPS_NOT_SAVED.into()));
    }

    #[test]
    fn making_the_overlay_again_does_not_cut_rep_clips() {
        let dir = TempDir::new("overlay-again");
        let (mut state, clip) = blocked_by(dir.path(), "lift.rep01.mp4");
        export(&mut state);
        cut_rep_clips(&mut state);
        state.choose_lift(LiftType::Bench);
        press(&mut state, "Update the files");
        finish(&mut state);
        std::fs::remove_dir(&clip).expect("remove");
        let overlay = dir.path().join("lift.overlay.mp4");
        std::fs::write(&overlay, "old").expect("write");

        press(&mut state, "Make it again");
        assert_eq!(state.exporting_kind(), Some(ExportKind::Auto));
        finish(&mut state);
        assert_ne!(std::fs::read(&overlay).expect("read"), b"old");
        assert!(!clip.exists());
        assert_eq!(card(&mut state).title, CLIPS_NOT_SAVED, "still true");
    }

    #[test]
    fn only_writing_every_file_ends_a_failure_of_the_overlay() {
        let dir = TempDir::new("overlay-failed");
        let (mut state, overlay) = blocked_by(dir.path(), "lift.overlay.mp4");
        export(&mut state);
        state.choose_lift(LiftType::Bench);
        state.start_data_rewrite();
        assert!(!state.is_exporting(), "Try again writes them all");
        assert_eq!(card(&mut state).title, NOT_SAVED);
        std::fs::remove_dir(&overlay).expect("remove");
        press(&mut state, "Try again");
        finish(&mut state);
        assert!(overlay.is_file());
        assert!(!state.exports_are_stale());
    }

    #[test]
    fn a_chosen_folder_gets_all_files_and_the_rep_clips() {
        let (dir, other) = (TempDir::new("by-the-video"), TempDir::new("chosen"));
        let mut state = finished_run(dir.path());
        let blocked = dir.path().join("lift.csv");
        std::fs::create_dir(&blocked).expect("a folder where the CSV goes");
        export(&mut state);
        std::fs::remove_dir(&blocked).expect("remove");
        let by_the_video = missing(dir.path());

        state.choose_export_folder(other.path().to_path_buf(), vec![]);
        finish(&mut state);
        assert!(state.export_errors.is_empty(), "{:?}", state.export_errors);
        assert_eq!(missing(other.path()), [""; 0]);
        let folder = other.path().file_name().unwrap().to_string_lossy();
        let told = card(&mut state).text;
        assert!(told.ends_with(&format!("saved in {folder}.")), "{told}");
        // Only what "Show the files" shows is listed.
        let all_there = |s: &AppState| s.exported_files.iter().all(|f| f.starts_with(other.path()));
        assert!(all_there(&state), "{:?}", state.exported_files);

        state.start_rep_clip_export();
        finish(&mut state);
        assert!(other.path().join("lift.rep01.mp4").is_file());
        assert!(all_there(&state), "{:?}", state.exported_files);

        // Files changed later go there too, and nothing beside the video.
        let csv = other.path().join("lift.csv");
        std::fs::write(&csv, "old").expect("write");
        state.choose_lift(LiftType::Bench);
        state.start_data_rewrite();
        finish(&mut state);
        assert_ne!(std::fs::read_to_string(&csv).expect("read"), "old");
        assert!(state.overlay_change().is_some(), "of the lift before");
        assert_eq!(missing(dir.path()), by_the_video);
    }

    #[test]
    fn a_folder_chosen_for_rep_clips_gets_all_files_and_the_clips() {
        let (dir, other) = (TempDir::new("clips-blocked"), TempDir::new("clips-chosen"));
        let (mut state, _) = blocked_by(dir.path(), "lift.rep01.mp4");
        export(&mut state);
        cut_rep_clips(&mut state);
        assert_eq!(card(&mut state).title, CLIPS_NOT_SAVED);

        state.choose_export_folder(other.path().to_path_buf(), vec![]);
        assert_eq!(card(&mut state).title, "Saving your files");
        finish(&mut state);
        assert_eq!(missing(other.path()), [""; 0]);
        assert!(other.path().join("lift.rep01.mp4").is_file());
        assert!(state
            .exported_files
            .iter()
            .all(|f| f.starts_with(other.path())));
        let told = card(&mut state);
        assert!(told.title.starts_with("1 rep in"), "{told:?}");
        let folder = other.path().file_name().unwrap().to_string_lossy();
        assert!(told.text.ends_with(&format!("saved in {folder}.")));

        // Files written later do not bring the clips along.
        let clip = other.path().join("lift.rep01.mp4");
        std::fs::write(&clip, "old").expect("write");
        state.save_again();
        finish(&mut state);
        assert_eq!(std::fs::read(&clip).expect("read"), b"old");
    }

    #[test]
    fn files_in_a_chosen_folder_are_replaced_only_when_the_person_says_so() {
        let (dir, other) = (TempDir::new("asks"), TempDir::new("asks-chosen"));
        let (mut state, _) = blocked_by(dir.path(), "lift.csv");
        export(&mut state);
        let theirs = other.path().join("lift.json");
        std::fs::write(&theirs, "theirs").expect("write");
        let taken = vec!["lift.json".to_string()];
        state.choose_export_folder(other.path().to_path_buf(), taken.clone());
        assert_eq!((state.export_folder(), state.is_exporting()), (None, false));
        assert_eq!(std::fs::read(&theirs).expect("read"), b"theirs");

        // The answer can come while a job runs too.
        let results = state.results.clone().expect("results");
        state.write_every_file(&results);
        state.replace_files();
        assert_eq!(state.export_folder(), None);
        finish(&mut state);

        press(&mut state, "Replace them");
        finish(&mut state);
        assert_eq!(state.export_folder(), Some(other.path()));
        assert_eq!(missing(other.path()), [""; 0]);
        assert_ne!(std::fs::read(&theirs).expect("read"), b"theirs");
        assert!(card(&mut state).title.starts_with("1 rep in"));

        // Forgotten with the run it was about.
        state.choose_export_folder(dir.path().to_path_buf(), taken);
        state.retrack();
        assert_eq!(state.unused_folder(), None);
    }

    #[test]
    fn a_save_that_succeeds_ends_the_question_about_the_folder() {
        let dir = TempDir::new("answered");
        let (mut state, csv) = blocked_by(dir.path(), "lift.csv");
        let ask = |state: &mut AppState| {
            let taken = vec!["lift.json".to_string()];
            state.choose_export_folder(dir.path().join("theirs"), taken);
            assert!(state.unused_folder().is_some());
        };
        ask(&mut state);
        export(&mut state);
        assert!(state.unused_folder().is_some(), "that one failed");
        std::fs::remove_dir(&csv).expect("remove");
        state.save_again();
        finish(&mut state);
        assert!(card(&mut state).title.starts_with("1 rep in"));

        ask(&mut state);
        cut_rep_clips(&mut state);
        assert!(card(&mut state).title.starts_with("1 rep in"));
        assert_eq!(state.export_folder(), None);
    }

    #[test]
    fn files_written_for_this_video_are_no_reason_to_ask() {
        let (dir, other) = (TempDir::new("mine"), TempDir::new("mine-chosen"));
        let mut state = finished_run(dir.path());
        let names = state.names_to_look_for(dir.path());
        assert_eq!(names[..6], EVERY_FILE);
        assert!(names.contains(&"lift.rep01.mp4".to_string()));
        export(&mut state);
        cut_rep_clips(&mut state);
        state.choose_export_folder(other.path().to_path_buf(), vec![]);
        finish(&mut state);

        let back = state.names_to_look_for(dir.path());
        assert!(!back.iter().any(|n| names[..7].contains(n)), "{back:?}");
        assert_eq!(back.len(), names.len() - 7, "the others are not mine");
    }

    #[test]
    fn a_folder_chosen_while_a_job_runs_changes_nothing_and_the_card_says_so() {
        let (dir, other) = (TempDir::new("busy"), TempDir::new("busy-chosen"));
        let (mut state, csv) = blocked_by(dir.path(), "lift.csv");
        export(&mut state);
        std::fs::remove_dir(&csv).expect("remove");
        press(&mut state, "Try again");
        state.choose_export_folder(other.path().to_path_buf(), vec![]);
        assert_eq!(state.export_folder(), None);
        assert_eq!(card(&mut state).title, "Your folder was not used");
        finish(&mut state);

        assert_eq!(missing(dir.path()), [""; 0]);
        assert_eq!(missing(other.path()), EVERY_FILE);
        assert!(state
            .exported_files
            .iter()
            .all(|f| f.starts_with(dir.path())));
        assert_eq!(card(&mut state).title, "Your folder was not used");
        press(&mut state, "Leave it");
        assert!(card(&mut state).title.starts_with("1 rep in"));

        state.unused_folder = Some(UnusedFolder::Busy);
        state.choose_export_folder(other.path().to_path_buf(), vec![]);
        assert_eq!(card(&mut state).title, "Saving your files", "used now");
        finish(&mut state);
        assert_eq!(missing(other.path()), [""; 0]);
    }

    #[test]
    fn a_folder_that_cannot_be_written_is_said_of_files_and_rep_clips() {
        let dir = TempDir::new("clips-no-folder");
        let (mut state, _) = blocked_by(dir.path(), "lift.rep01.mp4");
        export(&mut state);
        cut_rep_clips(&mut state);
        state.choose_export_folder(dir.path().join("gone"), vec![]);
        finish(&mut state);
        assert_eq!(card(&mut state).problems(), [NOT_SAVED, CLIPS_NOT_SAVED]);
    }

    #[test]
    fn a_chosen_folder_that_cannot_be_written_either_says_so() {
        let dir = TempDir::new("no-folder");
        let mut state = finished_run(dir.path());
        std::fs::create_dir(dir.path().join("lift.csv")).expect("a folder");
        export(&mut state);

        state.choose_export_folder(dir.path().join("gone"), vec![]);
        assert!(state.export_errors.is_empty(), "of the folder before");
        finish(&mut state);
        assert!(!state.export_errors.is_empty());
        let told = state.export_errors[0].message.clone();
        assert!(told.contains("gone"), "{told}");
    }
}
