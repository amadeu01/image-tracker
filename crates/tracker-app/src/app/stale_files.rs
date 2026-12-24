//! The notes in Results about files that were written under an earlier
//! calibration or lift, with "Rewrite CSV/JSON".

use eframe::egui;

use super::palette::{self, StatusKind};
use super::state::AppState;
use super::toolbar::say_why_it_waits;

pub(super) fn show(ui: &mut egui::Ui, state: &mut AppState) {
    let color = palette::status_color(ui.visuals().dark_mode, StatusKind::Warn);
    if state.exports_are_stale() {
        let note = match state.data_change() {
            Some(changed) if !state.data_files_may_be_mixed() => format!(
                "The {} changed after these files were written.",
                changed.words()
            ),
            _ => "A rewrite failed, so these files may not match each other.".to_string(),
        };
        ui.colored_label(color, note);
        let button = ui
            .add_enabled(
                state.can_rewrite_data_files(),
                egui::Button::new("Rewrite CSV/JSON"),
            )
            .on_hover_text(
                "write the CSV, JSON and reps files again with the current calibration and \
                 lift (the overlay video stays as it is)",
            );
        if say_why_it_waits(button, state).clicked() {
            state.start_data_rewrite();
        }
    }
    if let Some(changed) = state.overlay_change() {
        ui.colored_label(
            color,
            format!(
                "The overlay video still uses the earlier {}, so its rep marks can differ. \
                 Re-track to update it.",
                changed.words().replace("the ", "")
            ),
        );
    }
    if let Some(changed) = state.rep_clips_change() {
        ui.colored_label(
            color,
            format!(
                "The rep clips still use the earlier {}. Export all rep clips again to \
                 update them.",
                changed.words().replace("the ", "")
            ),
        );
    }
}
