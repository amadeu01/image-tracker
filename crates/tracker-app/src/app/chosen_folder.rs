//! Choosing another folder for the files: the dialog, and a look into the
//! folder before anything is written there. Neither is waited for on the UI
//! thread (`docs/gui-threading.md`).

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};

use eframe::egui;

use super::opening::Dialog;
use super::TrackerApp;

/// A folder that is being looked into on a thread of its own.
pub(super) struct FolderCheck {
    /// Whose files go there.
    video: PathBuf,
    folder: PathBuf,
    /// Which of the names it was asked for are there already.
    taken: Receiver<Vec<String>>,
}

impl TrackerApp {
    /// Asks for another folder for the open video's files.
    pub(super) fn prompt_choose_folder(&mut self, ctx: &egui::Context) {
        let Some(state) = &self.state else {
            return;
        };
        if self.pending_file_dialog.is_some() {
            return;
        }
        tracing::info!("folder dialog opened");
        let fut = rfd::AsyncFileDialog::new()
            .set_title("Choose a folder for the files")
            .pick_folder();
        let video = state.video_path().to_path_buf();
        self.show_dialog(ctx, Dialog::Folder(video, Box::pin(fut)));
    }

    /// Starts to look for files in `folder` that writing those of `video`
    /// would replace.
    pub(super) fn look_into(&mut self, video: PathBuf, folder: PathBuf, ctx: &egui::Context) {
        let Some(state) = self.state_of(&video) else {
            return;
        };
        let names = state.names_to_look_for(&folder);
        let (tx, taken) = mpsc::channel();
        let (place, ctx) = (folder.clone(), ctx.clone());
        std::thread::spawn(move || {
            // Whatever has the name, a link that leads nowhere too.
            let there = |name: &String| place.join(name).symlink_metadata().is_ok();
            let _ = tx.send(names.into_iter().filter(there).collect());
            ctx.request_repaint();
        });
        self.folder_check = Some(FolderCheck {
            video,
            folder,
            taken,
        });
    }

    /// Takes the answer about the folder without waiting for it.
    pub(super) fn poll_folder_check(&mut self) -> bool {
        let Some(taken) = self
            .folder_check
            .as_ref()
            .and_then(|check| check.taken.try_recv().ok())
        else {
            return false;
        };
        if let Some(check) = self.folder_check.take() {
            if let Some(state) = self.state_of(&check.video) {
                state.choose_export_folder(check.folder, taken);
            }
        }
        true
    }

    /// The session of `video`, unless another one was opened meanwhile.
    fn state_of(&mut self, video: &std::path::Path) -> Option<&mut super::AppState> {
        self.state.as_mut().filter(|s| s.video_path() == video)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::{Duration, Instant};

    use super::super::opening::Picked;
    use super::super::state::test_support::{
        card, meta, state_in_review, state_with_failed_export,
    };
    use super::super::AppState;
    use super::*;
    use crate::test_clips::TempDir;

    const VIDEO: &str = "/nonexistent-tracker-test/x.mp4";

    /// The folder dialog that was opened for `VIDEO` ends with `folder`.
    fn pick(app: &mut TrackerApp, folder: Option<&Path>) {
        let handle = folder.map(|f| rfd::FileHandle::from(f.to_path_buf()));
        let picked: Picked = Box::pin(std::future::ready(handle));
        app.pending_file_dialog = Some(Dialog::Folder(PathBuf::from(VIDEO), picked));
        assert!(app.poll_file_dialog(&egui::Context::default()));
        assert!(app.pending_file_dialog.is_none());
        assert!(app.probe.is_none(), "no video was picked");
    }

    fn wait_for_the_look(app: &mut TrackerApp) {
        let started = Instant::now();
        while app.folder_check.is_some() {
            app.poll_folder_check();
            assert!(started.elapsed() < Duration::from_secs(60), "no answer");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn state(app: &mut TrackerApp) -> &mut AppState {
        app.state.as_mut().expect("open")
    }

    #[test]
    fn a_chosen_folder_is_for_the_video_it_was_asked_for_only() {
        let folder = TempDir::new("folder-for-one");
        let mut app = TrackerApp::empty();
        app.state = Some(state_in_review());
        pick(&mut app, None);
        assert!(app.folder_check.is_none(), "cancelled");

        pick(&mut app, Some(folder.path()));
        assert_eq!(state(&mut app).export_folder(), None, "not before the look");
        wait_for_the_look(&mut app);
        assert_eq!(state(&mut app).export_folder(), Some(folder.path()));

        let other = || AppState::new(PathBuf::from("/v/other.mp4"), meta(Some(9)));
        app.state = Some(other());
        pick(&mut app, Some(folder.path()));
        assert!(app.folder_check.is_none(), "another video was opened");
        app.state = Some(state_in_review());
        pick(&mut app, Some(folder.path()));
        app.state = Some(other());
        wait_for_the_look(&mut app);
        assert_eq!(state(&mut app).export_folder(), None, "opened meanwhile");
    }

    #[test]
    fn a_folder_with_such_files_is_asked_about_and_left_alone() {
        let folder = TempDir::new("folder-with-files");
        let theirs = ["x.csv", "x.overlay.mp4", "x.rep12.mp4"];
        for name in theirs.iter().chain(&["y.csv", "x.mp4", "x.txt"]) {
            std::fs::write(folder.path().join(name), "theirs").expect("write");
        }
        let mut app = TrackerApp::empty();
        app.state = Some(state_with_failed_export("disk full"));
        pick(&mut app, Some(folder.path()));
        wait_for_the_look(&mut app);
        let state = state(&mut app);
        assert_eq!(state.export_folder(), None);
        assert!(!state.is_exporting());
        let told = card(state);
        assert_eq!(told.title, "This folder already has files with these names");
        assert_eq!(told.text, theirs.join("\n"));
        assert_eq!(told.also[0].title, "The files were not saved");
    }
}
