//! The "Squat / Bench press / Deadlift" control in the side panel, before
//! tracking and in Results. Radio buttons, so Tab reaches them and Space or
//! Enter chooses.

use eframe::egui;
use tracker_core::LiftType;

use super::palette::{self, StatusKind};
use super::side_panel::{section_card, section_label};
use super::state::AppState;
use crate::lift_choice::{lift_label, lift_question, BENCH_NOTE, LIFTS};

/// The side panel's "Lift" card. `asked` is whether the card at the top asks for
/// the lift already: then the question is not repeated here.
pub(super) fn card(ui: &mut egui::Ui, state: &mut AppState, asked: bool) {
    section_card(ui, |ui| {
        section_label(ui, "Lift");
        ui.horizontal_wrapped(|ui| radios(ui, state));
        if state.shown_lift() == LiftType::Unknown {
            ui.label(lift_label(LiftType::Unknown));
            if !asked {
                ui.colored_label(
                    palette::status_color(ui.visuals().dark_mode, StatusKind::Warn),
                    lift_question(state.lift_hint()),
                );
            }
        }
        let warn = palette::status_color(ui.visuals().dark_mode, StatusKind::Warn);
        bench_note(ui, state, warn);
    });
}

/// The three lifts, the chosen one filled. Greyed while a job runs.
pub(super) fn radios(ui: &mut egui::Ui, state: &mut AppState) {
    for lift in LIFTS {
        let button = egui::RadioButton::new(state.shown_lift() == lift, lift_label(lift));
        // A greyed radio button would swallow Tab, so while a job runs it is
        // only faded; `choose_lift` refuses.
        let can_choose = state.can_choose_lift();
        let response = ui
            .scope(|ui| {
                if !can_choose {
                    ui.multiply_opacity(0.5);
                }
                ui.add(button)
            })
            .inner;
        let response = if lift == LiftType::Bench {
            response.on_hover_text(BENCH_NOTE)
        } else {
            response
        };
        let response = match state.busy_hint() {
            Some(why) if !can_choose => response.on_hover_text(why),
            _ => response,
        };
        if response.clicked() {
            state.choose_lift(lift);
        }
    }
}

/// Said beside the control while Bench press is chosen.
pub(super) fn bench_note(ui: &mut egui::Ui, state: &AppState, color: egui::Color32) {
    if state.shown_lift() == LiftType::Bench {
        let note = format!("{}: {BENCH_NOTE}", lift_label(LiftType::Bench));
        ui.colored_label(color, note);
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::super::state::test_support::{meta, paint};
    use super::*;

    type Painted = Vec<(String, egui::Pos2)>;

    fn draw(ctx: &egui::Context, state: &mut AppState, events: Vec<egui::Event>) -> Painted {
        let mut frame = |ctx: &egui::Context| {
            egui::CentralPanel::default().show(ctx, |ui| card(ui, state, false));
        };
        paint(ctx, &mut frame, events)
    }

    fn shows(painted: &Painted, text: &str) -> bool {
        painted.iter().any(|(t, _)| t == text)
    }

    fn key(key: egui::Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn an_unchosen_lift_is_said_and_asked_for() {
        let ctx = egui::Context::default();
        let mut state = AppState::new(PathBuf::from("x.mp4"), meta(Some(30)));
        let painted = draw(&ctx, &mut state, vec![]);
        for wanted in [
            "Squat",
            "Bench press",
            "Deadlift",
            "Not chosen",
            "Which lift is this? Please choose.",
        ] {
            assert!(shows(&painted, wanted), "{wanted}: {painted:?}");
        }
    }

    #[test]
    fn tab_and_enter_choose_a_lift_without_a_mouse() {
        let ctx = egui::Context::default();
        let mut state = AppState::new(PathBuf::from("x.mp4"), meta(Some(30)));
        draw(&ctx, &mut state, vec![]);
        for _ in 0..2 {
            draw(&ctx, &mut state, vec![key(egui::Key::Tab)]);
        }
        draw(&ctx, &mut state, vec![key(egui::Key::Enter)]);
        assert_eq!(state.lift(), LiftType::Bench);
        let painted = draw(&ctx, &mut state, vec![]);
        assert!(!shows(&painted, "Not chosen"), "{painted:?}");
        assert!(
            shows(&painted, "Bench press: Tried on only two videos so far"),
            "{painted:?}"
        );
    }

    #[test]
    fn the_bench_note_takes_the_colour_of_the_text_around_it() {
        let ctx = egui::Context::default();
        let mut state = AppState::new(PathBuf::from("x.mp4"), meta(Some(30)));
        state.choose_lift(LiftType::Bench);
        let out = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default()
                .show(ctx, |ui| bench_note(ui, &state, egui::Color32::BLACK));
        });
        let color = out.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) => Some(t.galley.job.sections[0].format.color),
            _ => None,
        });
        assert_eq!(color, Some(egui::Color32::BLACK));
    }
}
