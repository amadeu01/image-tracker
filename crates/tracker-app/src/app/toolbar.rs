//! Top toolbar (task 7.2 split): Place Seed / Calibrate toggles, known
//! length field, and the Track/Resume action. Thin — all decisions
//! (mode toggling, whether Track is enabled, resuming) live on `AppState`.

use eframe::egui;

use super::tab_focus::greyable;

use super::icons::{self, Icon};
use super::palette::{self, StatusKind};
use super::state::{DisplayMode, Mode};
use super::TrackerApp;

#[expect(
    clippy::too_many_lines,
    reason = "longer than the limit when the rule arrived; split in a later change"
)]
pub fn show(ctx: &egui::Context, app: &mut TrackerApp) {
    // Task 13.7: the toolbar sits on its own strip color (design #1d1d21)
    // with a hairline bottom border, distinct from the app background.
    let chrome = palette::chrome_palette(ctx.style().visuals.dark_mode);
    egui::TopBottomPanel::top("toolbar")
        .frame(
            egui::Frame::default()
                .fill(chrome.toolbar_bg)
                .inner_margin(egui::Margin::symmetric(10.0, 7.0))
                .stroke(egui::Stroke::new(1.0f32, chrome.border)),
        )
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                // Theme cycle (task 12.4 / U1.1): cycles System -> Dark -> Light -> System
                // with crisp vector icons (U1.2) instead of emoji glyphs.
                let dark_mode = ctx.style().visuals.dark_mode;
                let (icon, label, hover) = match app.theme_override() {
                    None => (
                        Icon::ThemeSystem,
                        "Auto",
                        "Theme: System (click to switch to Dark)",
                    ),
                    Some(true) => (
                        Icon::ThemeDark,
                        "Dark",
                        "Theme: Dark (click to switch to Light)",
                    ),
                    Some(false) => (
                        Icon::ThemeLight,
                        "Light",
                        "Theme: Light (click to follow System)",
                    ),
                };
                if icons::icon_label_button(ui, icon, Some(label), false)
                    .on_hover_text(hover)
                    .clicked()
                {
                    app.cycle_theme(ctx);
                }
                ui.separator();

                // Always available (10.5): opening a video works from an empty
                // window and any time afterward (loads a fresh session on the
                // new file).
                let open_tooltip = format!(
                    "open a video file to track ({})",
                    icons::OPEN_SHORTCUT_LABEL
                );
                if ui
                    .button("Open video…")
                    .on_hover_text(open_tooltip)
                    .clicked()
                {
                    app.prompt_open_video(ctx);
                }
                let open_shortcut = ui.ctx().input(|i| {
                    i.key_pressed(egui::Key::O) && (i.modifiers.command || i.modifiers.ctrl)
                });
                if open_shortcut {
                    app.prompt_open_video(ctx);
                }
                ui.separator();

                let Some(state) = app.state.as_mut() else {
                    return;
                };

                let paused = state.is_awaiting_reseed();
                let can_edit_seed = state.can_place_seed();
                let can_edit_cal = state.can_edit_calibration();

                // Mode buttons take effect after the length field below is
                // drawn: a click that leaves the field must let it apply its
                // text first, even when press and release share a frame.
                let mut seed_clicked = false;
                let mut calibrate_clicked = false;
                let label = if state.mode() == Mode::PlacingSeed {
                    "Placing Seed"
                } else {
                    "Place Seed"
                };
                // Disabled while a seed click would be refused (a run in
                // progress, or the benchmark); `toggle_placing_seed` also
                // refuses to arm in those states, covering the S key.
                let selected = state.mode() == Mode::PlacingSeed;
                if greyable(
                    ui,
                    can_edit_seed,
                    egui::Button::new(label).selected(selected).frame(selected),
                )
                    .on_hover_text(
                        "click a frame to mark the object to track (S toggles this mode); \
                         unavailable while a run is in progress",
                    )
                    .clicked()
                {
                    seed_clicked = true;
                }
                // Key toggle, e.g. 's' for seed placement — guarded against
                // text fields, modified combos, and active tracking runs.
                let wants_kb = ui.ctx().wants_keyboard_input();
                if can_edit_seed
                    && !wants_kb
                    && ui
                        .ctx()
                        .input(|i| i.key_pressed(egui::Key::S) && !i.modifiers.any())
                {
                    state.toggle_placing_seed();
                }

                ui.separator();

                let calibrating = matches!(state.mode(), Mode::Calibrating { .. });
                let cal_label = if calibrating {
                    "Calibrating"
                } else {
                    "Calibrate"
                };
                let selected = calibrating;
                if greyable(
                    ui,
                    can_edit_cal,
                    egui::Button::new(cal_label).selected(selected).frame(selected),
                )
                    .on_hover_text(
                        "click two points a known real-world distance apart, \
                     to convert pixels to meters (C toggles this mode)",
                    )
                    .clicked()
                {
                    calibrate_clicked = true;
                }
                // Key toggle, 'c' for calibration — guarded against text
                // fields, modified combos, and active tracking runs.
                if can_edit_cal
                    && !wants_kb
                    && ui
                        .ctx()
                        .input(|i| i.key_pressed(egui::Key::C) && !i.modifiers.any())
                {
                    state.toggle_calibrating();
                }

                // It also corrects the length once both points are placed.
                let length = match state.mode() {
                    Mode::Calibrating {
                        known_length_meters,
                        ..
                    } => Some(known_length_meters),
                    _ if can_edit_cal => state.scale().map(|(meters, _)| meters),
                    _ => None,
                };
                if let Some(length) = length {
                    ui.label("length (m):");
                    let mut meters = length;
                    if ui
                        .add(
                            egui::DragValue::new(&mut meters)
                                .speed(0.001)
                                .range(0.001..=10.0)
                                // Half-typed text such as "0" must not reach
                                // the Calibration; dragging is still live.
                                .update_while_editing(false),
                        )
                        .on_hover_text(
                            "real-world distance between the two calibration points, in meters \
                         (defaults to a 0.450 m competition plate diameter)",
                        )
                        .changed()
                    {
                        state.set_calibration_length(meters);
                    }
                }
                if seed_clicked {
                    state.toggle_placing_seed();
                }
                if calibrate_clicked {
                    state.toggle_calibrating();
                }

                ui.separator();

                if paused {
                    let ready = state
                        .seed()
                        .map(|s| Some(s.frame_index) == state.tracking_run().last_frame_index)
                        .unwrap_or(false);
                    ui.colored_label(
                        palette::status_color(dark_mode, StatusKind::Warn),
                        "Reseed:",
                    )
                    .on_hover_text("tracking paused: click a new seed on the frame, then Resume");
                    if greyable(ui, ready, egui::Button::new("Resume"))
                        .on_hover_text(
                            "resume tracking from the new seed you just placed on the paused frame",
                        )
                        .clicked()
                    {
                        state.resume_tracking();
                    }
                    let can_continue = state.can_continue_from_last_position();
                    if greyable(ui, can_continue, egui::Button::new("Continue"))
                        .on_hover_text(
                            "continue tracking from the last known position without placing a new seed",
                        )
                        .clicked()
                    {
                        state.continue_tracking_from_last_position();
                    }
                    // Task 15.4: the user must be able to end the run from
                    // the reseed pause too — this is exactly where a real
                    // session got stuck hitting a Finish that only the
                    // running-branch below offered.
                    finish_discard_buttons(ui, state);
                } else if state.is_tracking() {
                    // Task 10.4: session lifecycle controls, shown while a run
                    // is active (running or user-paused) instead of the Track
                    // button — mirrors the reseed-pause branch above, which
                    // swaps Track for its own Resume.
                    if state.is_paused() {
                        if ui
                            .button("Resume")
                            .on_hover_text("resume the paused tracking run")
                            .clicked()
                        {
                            state.unpause_tracking();
                        }
                    } else if greyable(ui, state.can_pause_tracking(), egui::Button::new("Pause"))
                        .on_hover_text("pause the active tracking run")
                        .clicked()
                    {
                        state.pause_tracking();
                    }
                    finish_discard_buttons(ui, state);
                } else if job_button(
                    ui,
                    state,
                    state.can_start_tracking(),
                    "Track",
                    "start tracking the seeded object from its frame to the end",
                ) {
                    state.start_tracking();
                }

                // Shown throughout Review, so a running export disables them
                // rather than making them vanish.
                if state.in_review() {
                    ui.separator();
                    if job_button(
                        ui,
                        state,
                        state.can_retrack(),
                        "Re-track",
                        "clear this run's results and immediately start a new run \
                         from the same seed and calibration",
                    ) {
                        state.retrack();
                    }
                    if job_button(
                        ui,
                        state,
                        state.can_start_new_session(),
                        "New session",
                        "clear the seed, calibration, and results and start over \
                         on the same video",
                    ) {
                        state.start_new_session();
                    }
                }

                // Live/Results pill toggle (task 13.1, design's toolbar-right
                // element). Must be the LAST child of the row: a nested
                // right-to-left layout claims all remaining row width. Only
                // right-align when enough space remains so it can never
                // backtrack over earlier toolbar controls on narrow windows.
                if ui.available_width() >= 130.0 {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        display_mode_pill(ui, state, true);
                    });
                } else {
                    ui.separator();
                    display_mode_pill(ui, state, false);
                }
            });
        });
}

/// A button that a running job can disable, saying what it is waiting for.
/// Returns whether it was clicked.
fn job_button(
    ui: &mut egui::Ui,
    state: &super::state::AppState,
    enabled: bool,
    label: &str,
    hover: &str,
) -> bool {
    let response = greyable(ui, enabled, egui::Button::new(label)).on_hover_text(hover);
    say_why_it_waits(response, state).clicked()
}

/// Gives a button disabled by a running job the reason as its hover text.
pub(super) fn say_why_it_waits(
    response: egui::Response,
    state: &super::state::AppState,
) -> egui::Response {
    match state.busy_hint() {
        Some(why) => response.on_disabled_hover_text(why),
        None => response,
    }
}

/// Finish/Discard controls for an active run (task 15.4): shown both in the
/// running/user-paused branch and in the reseed-pause branch, so the user
/// can always end a run — the reseed pause previously offered only Resume,
/// which is where a real session got stuck. "Finish" (renamed from "Stop")
/// keeps the results collected so far; a finished run can't resume.
fn finish_discard_buttons(ui: &mut egui::Ui, state: &mut super::state::AppState) {
    if greyable(ui, state.can_stop_tracking(), egui::Button::new("Finish"))
        .on_hover_text(
            "end the run now and keep the results so far — a finished run can't resume; \
             Re-track starts over from the seed",
        )
        .clicked()
    {
        state.stop_tracking();
    }
    if greyable(
        ui,
        state.can_discard_tracking(),
        egui::Button::new("Discard"),
    )
    .on_hover_text("abort the run and throw away its results, keeping the seed")
    .clicked()
    {
        state.discard_tracking();
    }
}

/// Draws the Live/Results pill toggle (task 13.1): two selectable labels
/// side by side, with a small dot next to "Live" that pulses (sine-wave
/// alpha) while `Live` is selected — the design's "recording" affordance.
/// Pure UI selection; task 13.6 owns building out the dedicated Live panel
/// content this switches to.
fn display_mode_pill(ui: &mut egui::Ui, state: &mut super::state::AppState, rtl: bool) {
    let dark_mode = ui.visuals().dark_mode;
    let accent = palette::chrome_palette(dark_mode).accent;
    let live_selected = state.display_mode() == DisplayMode::Live;

    let draw_results = |ui: &mut egui::Ui, state: &mut super::state::AppState| {
        if ui
            .selectable_label(state.display_mode() == DisplayMode::Results, "Results")
            .on_hover_text("show the finished set's rep table, chart, and headline cards")
            .clicked()
        {
            state.set_display_mode(DisplayMode::Results);
        }
    };
    let draw_live = |ui: &mut egui::Ui, state: &mut super::state::AppState| {
        if ui
            .selectable_label(live_selected, "Live")
            .on_hover_text("show the in-progress run: live rep count and phase")
            .clicked()
        {
            state.set_display_mode(DisplayMode::Live);
        }
    };
    let draw_dot = |ui: &mut egui::Ui| {
        if live_selected {
            let t = ui.input(|i| i.time);
            let dot_color = accent.gamma_multiply(palette::pulse_alpha(t));
            let (rect, _response) =
                ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
            ui.painter().circle_filled(rect.center(), 4.0, dot_color);
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(33));
        }
    };

    if rtl {
        draw_results(ui, state);
        draw_live(ui, state);
        draw_dot(ui);
    } else {
        draw_dot(ui);
        draw_live(ui, state);
        draw_results(ui, state);
    }
}
