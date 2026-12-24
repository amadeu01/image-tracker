//! The notes in Results about files that were written under an earlier
//! calibration or lift, with "Rewrite CSV/JSON".

use eframe::egui;

use super::palette::{self, StatusKind};
use super::state::{AppState, Changed};
use super::tab_focus::greyable;
use super::toolbar::say_why_it_waits;

const EARLIER_RUN_CLIPS: &str =
    "The rep clips are from the earlier run. Export all rep clips again to update them.";

fn overlay_note(changed: Changed) -> &'static str {
    match changed {
        Changed::Calibration => {
            "The overlay video still uses the earlier calibration, so its rep marks can \
             differ. Re-track to update it."
        }
        Changed::Lift => {
            "The overlay video still uses the earlier lift, so its rep marks can differ. \
             Re-track to update it."
        }
        Changed::Both => {
            "The overlay video still uses the earlier calibration and lift, so its rep marks \
             can differ. Re-track to update it."
        }
    }
}

fn clips_note(changed: Changed) -> &'static str {
    match changed {
        Changed::Calibration => {
            "The rep clips still use the earlier calibration. Export all rep clips again to \
             update them."
        }
        Changed::Lift => {
            "The rep clips still use the earlier lift. Export all rep clips again to update them."
        }
        Changed::Both => {
            "The rep clips still use the earlier calibration and lift. Export all rep clips \
             again to update them."
        }
    }
}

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
        let button = greyable(
            ui,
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
        ui.colored_label(color, overlay_note(changed));
    }
    if state.rep_clips_are_of_an_earlier_run() {
        ui.colored_label(color, EARLIER_RUN_CLIPS);
    } else if let Some(changed) = state.rep_clips_change() {
        ui.colored_label(color, clips_note(changed));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_note_is_a_whole_sentence_for_each_change() {
        for (changed, earlier) in [
            (Changed::Calibration, "earlier calibration"),
            (Changed::Lift, "earlier lift"),
            (Changed::Both, "earlier calibration and lift"),
        ] {
            assert_eq!(
                overlay_note(changed),
                format!(
                    "The overlay video still uses the {earlier}, so its rep marks can differ. \
                     Re-track to update it."
                )
            );
            assert_eq!(
                clips_note(changed),
                format!(
                    "The rep clips still use the {earlier}. Export all rep clips again to \
                     update them."
                )
            );
        }
    }
}
