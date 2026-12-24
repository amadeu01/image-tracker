//! Carries out what a button on the card asks for, and says why one that
//! cannot be pressed has to wait.

use eframe::egui;

use super::GuidanceAction;
use crate::app::state::{AppState, Mode};
use crate::app::TrackerApp;

impl TrackerApp {
    pub(in crate::app) fn carry_out(&mut self, action: GuidanceAction, ctx: &egui::Context) {
        tracing::info!(?action, "guidance button");
        match action {
            GuidanceAction::OpenVideo => self.prompt_open_video(ctx),
            GuidanceAction::RetryOpening => self.retry_opening(),
            GuidanceAction::ChooseFolder => self.prompt_choose_folder(ctx),
            GuidanceAction::BackToVideo => self.open_error = None,
            GuidanceAction::ConfirmBar => self.confirm_proposal(),
            _ => {}
        }
        let Some(state) = &mut self.state else {
            return;
        };
        match action {
            GuidanceAction::ShowBar => {
                self.viewport.reset();
                state.show_proposal();
            }
            GuidanceAction::ShowFiles => {
                // The one written last: the folder may have been changed.
                if let Some(file) = state.exported_files().last() {
                    (self.show_file)(file);
                }
            }
            _ => carry_out_on(state, action),
        }
    }

    /// Why the button for `action` cannot be pressed now, `None` when it can.
    pub(in crate::app) fn why_it_waits(&self, action: GuidanceAction) -> Option<&'static str> {
        let state = self.state.as_ref()?;
        let ready = match action {
            GuidanceAction::NextPicture
            | GuidanceAction::PreviousPicture
            | GuidanceAction::FirstLostMoment
            | GuidanceAction::PlayRepAgain => state.can_scrub(),
            GuidanceAction::SearchAgain => state.can_search_again(),
            GuidanceAction::ChooseLift(_) => state.can_choose_lift(),
            GuidanceAction::SetScale => state.can_edit_calibration(),
            GuidanceAction::Track => state.can_start_tracking(),
            GuidanceAction::StartAgain | GuidanceAction::StartEarlier | GuidanceAction::MoveBar => {
                state.can_place_seed()
            }
            GuidanceAction::SearchOn => state.can_continue_from_last_position(),
            GuidanceAction::SaveAgain
            | GuidanceAction::ChooseFolder
            | GuidanceAction::ReplaceFiles => state.is_idle(),
            GuidanceAction::UpdateFiles => state.can_rewrite_data_files(),
            GuidanceAction::ExportRepClips => state.can_export_rep_clips(),
            GuidanceAction::ShowFiles => !state.exported_files().is_empty(),
            _ => true,
        };
        let why = match action {
            GuidanceAction::ExportRepClips => "there are no reps to cut now",
            _ => "not available now",
        };
        (!ready).then(|| state.busy_hint().unwrap_or(why))
    }
}

fn carry_out_on(state: &mut AppState, action: GuidanceAction) {
    match action {
        GuidanceAction::NextPicture => state.next_frame(),
        GuidanceAction::PreviousPicture => state.prev_frame(),
        GuidanceAction::CancelSearch => state.cancel_prepass(),
        GuidanceAction::RejectBar => state.reject_proposal(),
        GuidanceAction::MoveBar => state.move_bar(),
        GuidanceAction::KeepBar => state.set_mode(Mode::ViewOnly),
        GuidanceAction::SearchAgain => state.search_again(),
        GuidanceAction::ChooseLift(lift) => state.choose_lift(lift),
        GuidanceAction::SkipScale => state.skip_scale(),
        GuidanceAction::UndoFirstClick => state.undo_first_click(),
        GuidanceAction::PlateSize(meters) => state.set_calibration_length(meters),
        GuidanceAction::SetScale => {
            if !matches!(state.mode(), Mode::Calibrating { .. }) {
                state.toggle_calibrating();
            }
        }
        GuidanceAction::Track => state.start_tracking(),
        GuidanceAction::Pause => state.pause_tracking(),
        GuidanceAction::GoOn => state.unpause_tracking(),
        GuidanceAction::SearchOn => state.continue_tracking_from_last_position(),
        GuidanceAction::Finish => state.stop_tracking(),
        GuidanceAction::ReplaceFiles => state.replace_files(),
        GuidanceAction::LeaveFolder => state.leave_folder(),
        GuidanceAction::SaveAgain => state.save_again(),
        GuidanceAction::UpdateFiles => state.start_data_rewrite(),
        GuidanceAction::KeepLift => state.keep_lift(),
        GuidanceAction::StartAgain => state.start_again(),
        GuidanceAction::StartEarlier => state.start_earlier(),
        GuidanceAction::KeepResults => state.keep_results(),
        GuidanceAction::FirstLostMoment => state.show_first_lost_moment(),
        GuidanceAction::PlayRepAgain => state.play_rep_again(),
        GuidanceAction::ExportRepClips => state.start_rep_clip_export(),
        // Done by the window.
        GuidanceAction::OpenVideo
        | GuidanceAction::RetryOpening
        | GuidanceAction::BackToVideo
        | GuidanceAction::ConfirmBar
        | GuidanceAction::ShowBar
        | GuidanceAction::ShowFiles
        | GuidanceAction::ChooseFolder => {}
    }
}
