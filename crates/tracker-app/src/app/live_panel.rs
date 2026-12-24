//! Dedicated Live mode side panel & video velocity HUD (PLAN 13.6 / UI U2.2).
//!
//! Implements the Live half of `docs/design/vbt-tracker-ui.dc.html`:
//! - 2-column `REPS` ("rep N in progress") + `PHASE` (`Eccentric / Bottom /
//!   Concentric / Idle` with pulsing dot) cards
//! - Custom-painted velocity-loss progress bar vs rep 1 with a vertical marker
//!   at the user's `stop_threshold_pct`
//! - Compact completed-reps list (`#N  0.82 m/s  −11.0%`)
//! - Live status footer (`frames processed · gaps · fps`)
//! - Top-right translucent velocity badge overlaid on the video canvas.

use eframe::egui;

use super::palette::{self, LossSeverity, StatusKind};
use super::side_panel::{section_card, section_label, section_label_inline};
use super::state::AppState;
use crate::tracking::{LivePhase, LiveSummary};
use tracker_core::LiftType;

/// Formats velocity according to calibration state (`0.82` for m/s, whole px/s
/// when uncalibrated).
pub fn format_live_velocity(v: f64, calibrated: bool) -> String {
    if calibrated {
        format!("{v:.2}")
    } else {
        format!("{}", v.round() as i64)
    }
}

/// Renders the Live mode side-panel cards inside the right column.
#[expect(
    clippy::too_many_lines,
    reason = "longer than the limit when the rule arrived; split in a later change"
)]
pub fn show_side_panel(ui: &mut egui::Ui, state: &AppState) {
    let dark_mode = ui.visuals().dark_mode;
    let chrome = palette::chrome_palette(dark_mode);
    let weak = ui.visuals().weak_text_color();
    let threshold = state.settings().stop_threshold_pct;
    let summary = state.live_summary();
    let running = state.is_tracking();
    let searching = state.tracking_run().is_searching();

    // -- 2-column headline row: REPS + PHASE ------------------------------
    // `ui.columns` splits the *current* width exactly, so the row can never
    // report more width than it was given. The previous hand-rolled
    // `col_w - 28` math ignored the frame stroke and `item_spacing`, so the
    // row overflowed by ~20px; the resizable `SidePanel` adopted that as its
    // new width every frame, growing until the central video panel collapsed
    // to zero as soon as tracking switched the side panel into Live mode.
    const LIVE_CARD_VALUE_HEIGHT: f32 = 38.0;
    ui.columns(2, |cols| {
        let (left, right) = cols.split_at_mut(1);
        let (ui, right) = (&mut left[0], &mut right[0]);
        // REPS card
        card_frame(&chrome).show(ui, |ui| {
            ui.set_width(ui.available_width());
            card_kicker(ui, "REPS", weak);
            let reps = summary
                .map(|s| s.completed_reps)
                .or_else(|| state.live_reps())
                .unwrap_or(0);
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), LIVE_CARD_VALUE_HEIGHT),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.label(
                        egui::RichText::new(reps.to_string())
                            .monospace()
                            .size(30.0)
                            .strong(),
                    );
                },
            );
            let sub = if running {
                format!("rep {} in progress", reps + 1)
            } else if state.results().is_some() {
                "set complete".to_string()
            } else {
                "ready to track".to_string()
            };
            ui.add(egui::Label::new(egui::RichText::new(sub).size(11.5).color(weak)).truncate());
        });

        // PHASE card
        let ui = right;
        card_frame(&chrome).show(ui, |ui| {
            ui.set_width(ui.available_width());
            card_kicker(ui, "PHASE", weak);
            let phase = summary.map(|s| s.current_phase).unwrap_or(LivePhase::Idle);
            let (label, color, pulse) = if searching {
                (
                    "Searching…",
                    palette::status_color(dark_mode, StatusKind::Warn),
                    true,
                )
            } else if !running {
                (
                    "Idle",
                    palette::status_color(dark_mode, StatusKind::Neutral),
                    false,
                )
            } else {
                phase_style(phase, dark_mode, chrome.accent)
            };

            let phase_font = if ui.available_width() < 145.0 {
                14.5
            } else {
                18.0
            };
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), LIVE_CARD_VALUE_HEIGHT),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    let alpha = if pulse {
                        ui.ctx()
                            .request_repaint_after(std::time::Duration::from_millis(33));
                        palette::pulse_alpha(ui.input(|i| i.time))
                    } else {
                        0.5
                    };
                    let (dot_rect, _) =
                        ui.allocate_exact_size(egui::vec2(10.0, 20.0), egui::Sense::hover());
                    ui.painter()
                        .circle_filled(dot_rect.center(), 4.5, color.gamma_multiply(alpha));
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(label)
                                .size(phase_font)
                                .strong()
                                .color(color),
                        )
                        .truncate(),
                    );
                },
            );
            ui.add(
                egui::Label::new(
                    egui::RichText::new(phase_order_line(state.shown_lift()))
                        .size(11.5)
                        .color(weak),
                )
                .truncate(),
            );
        });
    });

    ui.add_space(12.0);

    // -- Velocity loss progress bar vs rep 1 ------------------------------
    let latest_loss = summary.and_then(|s| s.rep_losses.iter().rev().flatten().copied().next());
    section_card(ui, |ui| {
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                match latest_loss {
                    Some(loss) => {
                        let sev = palette::loss_severity(loss, threshold);
                        let col = palette::loss_severity_color(dark_mode, sev);
                        ui.label(
                            egui::RichText::new(palette::format_velocity_loss(loss))
                                .monospace()
                                .size(15.0)
                                .strong()
                                .color(col),
                        );
                    }
                    None => {
                        ui.label(egui::RichText::new("—").monospace().size(15.0).color(weak));
                    }
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    section_label_inline(ui, "Velocity loss vs rep 1");
                });
            });
        });
        ui.add_space(6.0);
        paint_loss_bar(
            ui,
            latest_loss.unwrap_or(0.0).max(0.0),
            threshold,
            dark_mode,
            &chrome,
        );
        ui.add_space(4.0);
        let max_scale = loss_bar_max_pct(threshold);
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("0%").monospace().size(11.0).color(weak));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(
                    egui::RichText::new(format!("{max_scale:.0}%"))
                        .monospace()
                        .size(11.0)
                        .color(weak),
                );
                ui.add_space(12.0);
                ui.label(
                    egui::RichText::new(format!(
                        "stop at {}",
                        palette::format_threshold(threshold)
                    ))
                    .monospace()
                    .size(11.0)
                    .color(weak),
                );
            });
        });
    });

    ui.add_space(12.0);

    // -- Completed reps compact list --------------------------------------
    section_card(ui, |ui| {
        section_label(ui, "Completed reps");
        ui.add_space(4.0);
        match summary {
            Some(s) if !s.rep_means.is_empty() => {
                let unit = if s.calibrated { "m/s" } else { "px/s" };
                for (i, &mean) in s.rep_means.iter().enumerate() {
                    let loss = s.rep_losses.get(i).copied().flatten();
                    let sev = palette::loss_severity(loss.unwrap_or(0.0), threshold);
                    let loss_color = palette::loss_severity_color(dark_mode, sev);
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!("#{:<2}", i + 1))
                                .monospace()
                                .size(12.5)
                                .color(weak),
                        );
                        ui.label(
                            egui::RichText::new(format!(
                                "{:>6} {unit}",
                                format_live_velocity(mean, s.calibrated)
                            ))
                            .monospace()
                            .size(12.5),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            match loss {
                                Some(l) => ui.label(
                                    egui::RichText::new(palette::format_velocity_loss(l))
                                        .monospace()
                                        .size(12.5)
                                        .color(loss_color),
                                ),
                                None => ui.label(
                                    egui::RichText::new("baseline")
                                        .monospace()
                                        .size(11.5)
                                        .color(weak),
                                ),
                            };
                        });
                    });
                }
            }
            _ => {
                ui.label(
                    egui::RichText::new(if running {
                        "Waiting for first completed rep…"
                    } else {
                        "Place a seed and click Track to stream live metrics."
                    })
                    .size(12.0)
                    .color(weak),
                );
            }
        }
    });

    ui.add_space(8.0);
    let fps = state.metadata().fps_num as f64 / state.metadata().fps_den.max(1) as f64;
    ui.add(
        egui::Label::new(
            egui::RichText::new(format!(
                "frames processed: {} · gaps: {} · {:.1} fps",
                state.tracking_run().frames_processed,
                state.tracking_run().gap_count,
                fps
            ))
            .monospace()
            .size(11.5)
            .color(weak),
        )
        .wrap(),
    );
}

/// Draws the top-right translucent live velocity badge over `canvas_rect`
/// while tracking is active or Live mode is selected with a summary.
/// Always uses dark-palette foreground colors because the badge sits on a
/// fixed dark translucent backdrop (`#141416`, readable over bright or dark
/// video in both light and dark app themes).
pub fn paint_video_velocity_hud(
    painter: &egui::Painter,
    canvas_rect: egui::Rect,
    summary: &LiveSummary,
) {
    let Some(vel) = summary.current_velocity else {
        return;
    };
    let dark_chrome = palette::chrome_palette(true);
    let unit = if summary.calibrated { "m/s" } else { "px/s" };
    let val_str = format!("{} {unit}", format_live_velocity(vel, summary.calibrated));
    let (phase_label, phase_color, _) =
        phase_style(summary.current_phase, true, dark_chrome.accent);

    let val_galley = painter.layout_no_wrap(val_str, egui::FontId::monospace(20.0), phase_color);
    let phase_galley = painter.layout_no_wrap(
        phase_label.to_uppercase(),
        egui::FontId::proportional(10.5),
        egui::Color32::from_rgb(0x9a, 0x9a, 0xa2),
    );
    let inner_w = val_galley.size().x.max(phase_galley.size().x);
    let inner_h = val_galley.size().y + 3.0 + phase_galley.size().y;
    let pad = egui::vec2(12.0, 7.0);
    let box_size = egui::vec2(inner_w, inner_h) + pad * 2.0;
    let box_rect = egui::Rect::from_min_size(
        egui::pos2(
            canvas_rect.right() - box_size.x - 10.0,
            canvas_rect.top() + 10.0,
        ),
        box_size,
    );
    painter.rect(
        box_rect,
        5.0,
        egui::Color32::from_rgba_unmultiplied(20, 20, 22, 220),
        egui::Stroke::new(1.0f32, egui::Color32::from_rgb(0x3a, 0x3a, 0x40)),
    );
    painter.galley(
        egui::pos2(
            box_rect.right() - pad.x - val_galley.size().x,
            box_rect.top() + pad.y,
        ),
        val_galley,
        phase_color,
    );
    painter.galley(
        egui::pos2(
            box_rect.right() - pad.x - phase_galley.size().x,
            box_rect.bottom() - pad.y - phase_galley.size().y,
        ),
        phase_galley,
        egui::Color32::from_rgb(0x9a, 0x9a, 0xa2),
    );
}

/// The parts of one rep, in the order the lift goes through them.
fn phase_order_line(lift: LiftType) -> &'static str {
    match lift {
        LiftType::Deadlift => "con > top > ecc",
        _ => "ecc > bottom > con",
    }
}

fn phase_style(
    phase: LivePhase,
    dark_mode: bool,
    accent: egui::Color32,
) -> (&'static str, egui::Color32, bool) {
    match phase {
        LivePhase::Concentric => (
            "Concentric",
            palette::loss_severity_color(dark_mode, LossSeverity::Ok),
            true,
        ),
        LivePhase::Eccentric => ("Eccentric", accent, true),
        LivePhase::Bottom => (
            "Bottom",
            palette::loss_severity_color(dark_mode, LossSeverity::Warn),
            true,
        ),
        LivePhase::Idle => (
            "Idle",
            palette::status_color(dark_mode, StatusKind::Neutral),
            false,
        ),
    }
}

fn loss_bar_max_pct(threshold: f64) -> f64 {
    (threshold * 1.5).max(30.0)
}

fn paint_loss_bar(
    ui: &mut egui::Ui,
    loss_pct: f64,
    threshold: f64,
    dark_mode: bool,
    chrome: &palette::ChromePalette,
) {
    let max_pct = loss_bar_max_pct(threshold);
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 10.0), egui::Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let painter = ui.painter();
    // Use `side_bg` + hairline border for the unfilled track so it stays
    // clearly distinguishable from `panel_bg` (#ffffff) in light mode as well
    // as dark mode.
    let track_bg = if dark_mode {
        chrome.button_bg
    } else {
        chrome.side_bg
    };
    painter.rect(
        rect,
        4.0,
        track_bg,
        egui::Stroke::new(1.0f32, chrome.border),
    );
    let frac = (loss_pct / max_pct).clamp(0.0, 1.0) as f32;
    if frac > 0.0 {
        let sev = palette::loss_severity(loss_pct, threshold);
        let fill_color = palette::loss_severity_color(dark_mode, sev);
        let fill_rect =
            egui::Rect::from_min_size(rect.min, egui::vec2(rect.width() * frac, rect.height()));
        painter.rect_filled(fill_rect, 4.0, fill_color);
    }
    // Threshold marker line.
    let marker_frac = (threshold / max_pct).clamp(0.0, 1.0) as f32;
    let mx = rect.left() + rect.width() * marker_frac;
    painter.rect_filled(
        egui::Rect::from_min_max(
            egui::pos2(mx - 1.0, rect.top() - 2.0),
            egui::pos2(mx + 1.0, rect.bottom() + 2.0),
        ),
        1.0,
        ui.visuals().strong_text_color(),
    );
}

fn card_frame(chrome: &palette::ChromePalette) -> egui::Frame {
    egui::Frame::none()
        .fill(chrome.panel_bg)
        .stroke(egui::Stroke::new(1.0f32, chrome.border))
        .rounding(6.0)
        .inner_margin(egui::Margin::same(14.0))
}

fn card_kicker(ui: &mut egui::Ui, text: &str, color: egui::Color32) {
    let spaced = text
        .chars()
        .map(|c| c.to_string())
        .collect::<Vec<_>>()
        .join("\u{2009}");
    ui.label(egui::RichText::new(spaced).size(10.5).color(color).strong());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_deadlift_rep_is_shown_pull_first() {
        assert_eq!(phase_order_line(LiftType::Deadlift), "con > top > ecc");
        assert_eq!(phase_order_line(LiftType::Squat), "ecc > bottom > con");
        assert_eq!(phase_order_line(LiftType::Bench), "ecc > bottom > con");
    }

    #[test]
    fn format_live_velocity_uses_two_decimals_when_calibrated_and_whole_px_otherwise() {
        assert_eq!(format_live_velocity(0.742, true), "0.74");
        assert_eq!(format_live_velocity(312.6, false), "313");
    }

    #[test]
    fn loss_bar_max_pct_always_leaves_headroom_past_threshold() {
        assert!(loss_bar_max_pct(20.0) >= 30.0);
        assert!(loss_bar_max_pct(40.0) > 40.0);
    }
}
