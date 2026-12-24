//! Keeping Tab going past greyed controls.
//!
//! egui 0.29 hands Tab's focus to a greyed control, which drops it again, and
//! the next Tab starts from the first button, so everything behind a greyed
//! control is out of the keyboard's reach. A greyed button that only senses
//! the pointer is skipped, and still says why on hover.

use eframe::egui;

/// Adds `button`, greyed and out of Tab's way unless `enabled`.
pub(super) fn greyable(ui: &mut egui::Ui, enabled: bool, button: egui::Button) -> egui::Response {
    let button = if enabled {
        button
    } else {
        button.sense(egui::Sense::hover())
    };
    ui.add_enabled(enabled, button)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::PathBuf;

    use super::super::state::test_support::{deliver_proposal, meta};
    use super::super::{guidance, side_panel, toolbar, AppState, TrackerApp};

    /// The texts on the controls that Tab stops at, drawing the panels as
    /// the window does.
    fn reached_with_tab(app: &mut TrackerApp) -> BTreeSet<String> {
        let ctx = egui::Context::default();
        let mut reached = BTreeSet::new();
        for turn in 0..80 {
            let events = (turn > 2)
                .then_some(egui::Event::Key {
                    key: egui::Key::Tab,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                })
                .into_iter()
                .collect();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1600.0, 2000.0),
                )),
                events,
                ..Default::default()
            };
            let out = ctx.run(input, |ctx| {
                toolbar::show(ctx, app);
                let card = guidance::guidance(app);
                guidance::step_strip::show(ctx, app, &card);
                side_panel::show(ctx, app, &card);
            });
            let focused = ctx.memory(|m| m.focused());
            let Some(rect) = focused.and_then(|id| ctx.read_response(id)).map(|r| r.rect) else {
                continue;
            };
            for shape in &out.shapes {
                if let egui::Shape::Text(t) = &shape.shape {
                    if rect
                        .expand(1.0)
                        .contains(shape.shape.visual_bounding_rect().center())
                    {
                        reached.insert(t.galley.text().to_string());
                    }
                }
            }
        }
        reached
    }

    #[test]
    fn tab_reaches_the_card_and_the_lift_past_the_greyed_track_button() {
        let mut app = TrackerApp::empty();
        let mut state = AppState::new(PathBuf::from("x.mp4"), meta(Some(30)));
        deliver_proposal(
            &mut state,
            tracker_core::SeedProposal {
                frame_index: 0,
                position: tracker_core::Point::new(10.0, 10.0),
                plate_diameter_px: 40.0,
                lift: tracker_core::LiftClassification {
                    lift: tracker_core::LiftType::Unknown,
                    hint: None,
                    reason: "test reason".to_string(),
                },
                confidence: 0.9,
            },
        );
        app.state = Some(state);

        let reached = reached_with_tab(&mut app);

        for wanted in [
            "Squat",
            "Bench press",
            "Deadlift",
            "Yes, that's my bar",
            "Not the bar",
        ] {
            assert!(reached.contains(wanted), "{wanted}: {reached:?}");
        }
    }
}
