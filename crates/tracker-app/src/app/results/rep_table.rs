//! The Results rep table (task 13.3, split out of `side_panel.rs` in 20.1):
//! one clickable row per rep with #(1-based)/DEPTH/PEAK V/MEAN V/LOSS/TIME/▶
//! columns per the design mock. egui's `Grid` can't do row backgrounds or
//! clicks, so each row is an allocated `Sense::click` rect with a painted
//! 3px loss-colored left border and monospace text at fixed x-offsets (the
//! design notes' egui mapping). Ends with the "Export all rep clips" button.

use eframe::egui;

use super::super::tab_focus::greyable;

use super::education;
use crate::app::palette;
use crate::app::state::{format_clip_time, AppState};

/// Rep-table row height (design mock: ~26px rows for comfortable click targets).
const REP_ROW_HEIGHT: f32 = 25.0;
/// Two lines: a column's name and its unit.
const HEADER_HEIGHT: f32 = 28.0;
/// ▶ button width, right-aligned in each row.
const REP_PLAY_WIDTH: f32 = 24.0;

/// Minimum row width required to render the `TIME` range column without
/// colliding with the right-aligned `▶` play button. Below this width, the
/// time range is omitted from the row and surfaced in the row hover tooltip.
const REP_TIME_MIN_ROW_WIDTH: f32 = 360.0;
/// Reserved horizontal width for the `M:SS.s–M:SS.s` time range column.
const REP_TIME_WIDTH: f32 = 96.0;

fn show_time_column(row_width: f32) -> bool {
    row_width >= REP_TIME_MIN_ROW_WIDTH
}

/// Computes responsive column anchor x-offsets inside a row (U1.5):
/// - `#` (left-aligned at `col[0]`)
/// - `DEPTH`, `PEAK V`, `MEAN V`, `LOSS` (right-aligned at `col[1..=4]` so
///   decimal places and digits align cleanly across rows)
/// - `TIME` (left-aligned at `col[5]`, when [`show_time_column`] is true)
fn rep_col_offsets(row_width: f32) -> [f32; 6] {
    let x0 = 10.0;
    let play_left = (row_width - REP_PLAY_WIDTH - 4.0).max(180.0);
    if show_time_column(row_width) {
        let x5 = (play_left - 6.0 - REP_TIME_WIDTH).max(x0 + 170.0);
        let num_end = (x5 - 10.0).max(x0 + 160.0);
        let span = num_end - x0;
        [
            x0,
            x0 + span * 0.23,
            x0 + span * 0.49,
            x0 + span * 0.74,
            num_end,
            x5,
        ]
    } else {
        let num_end = (play_left - 10.0).max(x0 + 140.0);
        let span = num_end - x0;
        [
            x0,
            x0 + span * 0.23,
            x0 + span * 0.49,
            x0 + span * 0.74,
            num_end,
            play_left - 4.0,
        ]
    }
}

/// What a click inside the rep table asked for, resolved after the render
/// loop (the rows borrow `state.results()` immutably while drawing).
enum RepTableAction {
    /// Row click: select + jump (the mock's `onSelect`).
    Select(usize),
    /// ▶ click: toggle the rep's clip loop (the mock's `onPlay`, which
    /// `stopPropagation`s — here the button response is checked *before*
    /// the row response so ▶ never also triggers row-select-and-clear-clip).
    Play(usize),
}

#[expect(
    clippy::too_many_lines,
    reason = "longer than the limit when the rule arrived; split in a later change"
)]
pub fn rep_table(ui: &mut egui::Ui, state: &mut AppState) {
    struct Row {
        depth: String,
        peak: String,
        mean: String,
        loss: Option<f64>,
        range: String,
        clip_armed: bool,
        selected: bool,
    }

    let calibrated = state
        .results()
        .is_some_and(|r| matches!(r.unit, Some(tracker_core::VelocityUnit::MetersPerSecond)));
    let (depth_header, peak_header, mean_header) = if calibrated {
        ("DEPTH\nm", "PEAK V\nm/s", "MEAN V\nm/s")
    } else {
        ("DEPTH\npx", "PEAK V\npx/s", "MEAN V\npx/s")
    };

    let rows: Vec<Row> = {
        let Some(results) = state.results() else {
            return;
        };
        if results.metrics.is_empty() {
            ui.weak("(no reps detected)");
            return;
        }
        // Uncalibrated (px) values render as whole pixels, calibrated
        // (m, m/s) with 2 decimals — the mock's `fmtV`/`fmtD`.
        let fmt = |v: f64| {
            if calibrated {
                format!("{v:.2}")
            } else {
                format!("{}", v.round() as i64)
            }
        };
        let (num, den) = (state.metadata().fps_num, state.metadata().fps_den);
        results
            .metrics
            .iter()
            .enumerate()
            .map(|(i, m)| Row {
                depth: fmt(m.depth),
                peak: fmt(m.peak_concentric_speed),
                mean: fmt(m.mean_concentric_velocity),
                loss: results.loss_percent.get(i).copied().flatten(),
                range: results
                    .rep_frame_bounds(i)
                    .map(|(s, e)| {
                        format!(
                            "{}–{}",
                            format_clip_time(s, num, den),
                            format_clip_time(e, num, den)
                        )
                    })
                    .unwrap_or_else(|| "—".to_string()),
                clip_armed: state.rep_clip() == Some(i),
                selected: state.selected_rep() == Some(i),
            })
            .collect()
    };

    let dark_mode = ui.visuals().dark_mode;
    let chrome = palette::chrome_palette(dark_mode);
    let threshold = state.settings().stop_threshold_pct;
    let font = egui::FontId::monospace(11.0);
    let weak_color = ui.visuals().weak_text_color();
    let text_color = ui.visuals().text_color();

    // Header row: uppercase weak labels at responsive column offsets, each
    // hoverable for its 19.4 education tooltip.
    // The unit goes under the name, so the columns stay narrow.
    let headers: [(&str, &str); 6] = [
        ("#", "Rep number (1-based)."),
        (depth_header, education::TIP_DEPTH),
        (peak_header, education::TIP_PEAK_V),
        (mean_header, education::TIP_MEAN_V),
        ("LOSS", education::TIP_LOSS),
        ("TIME", education::TIP_TIME),
    ];
    let (header_rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), HEADER_HEIGHT),
        egui::Sense::hover(),
    );
    let col_x = rep_col_offsets(header_rect.width());
    let has_time = show_time_column(header_rect.width());
    let header_painter = ui.painter_at(header_rect);
    let col_align = [
        egui::Align2::LEFT_CENTER,
        egui::Align2::RIGHT_CENTER,
        egui::Align2::RIGHT_CENTER,
        egui::Align2::RIGHT_CENTER,
        egui::Align2::RIGHT_CENTER,
        egui::Align2::LEFT_CENTER,
    ];
    for (i, ((label, tooltip), x)) in headers.iter().zip(col_x).enumerate() {
        if i == 5 && !has_time {
            continue;
        }
        // A galley of its own, so that both lines align to the column's edge.
        let mut text = egui::text::LayoutJob::simple(
            label.to_string(),
            egui::FontId::monospace(9.5),
            weak_color,
            f32::INFINITY,
        );
        text.halign = col_align[i].x();
        let galley = header_painter.layout_job(text);
        // The galley is placed by the edge it is aligned to; names stand on
        // the first line whether or not they have a unit under them.
        let pos = egui::pos2(header_rect.left() + x, header_rect.top() + 3.0);
        header_painter.galley(pos, galley, weak_color);
        let (cell_left, cell_right) = match i {
            0 => (0.0, (col_x[1] - 32.0).max(col_x[0] + 18.0)),
            1..=4 => {
                let prev = if i == 1 {
                    (col_x[1] - 46.0).max(col_x[0] + 18.0)
                } else {
                    col_x[i - 1]
                };
                (prev, col_x[i])
            }
            _ => (
                col_x[5],
                (header_rect.width() - REP_PLAY_WIDTH - 6.0).max(col_x[5] + 24.0),
            ),
        };
        let cell_rect = egui::Rect::from_min_max(
            egui::pos2(header_rect.left() + cell_left, header_rect.top()),
            egui::pos2(header_rect.left() + cell_right, header_rect.bottom()),
        );
        ui.interact(
            cell_rect,
            ui.id().with(("rep_table_header", i)),
            egui::Sense::hover(),
        )
        .on_hover_text(*tooltip);
    }

    let mut action: Option<RepTableAction> = None;
    for (i, row) in rows.iter().enumerate() {
        let (rect, response) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), REP_ROW_HEIGHT),
            egui::Sense::click(),
        );
        if !ui.is_rect_visible(rect) {
            continue;
        }
        let col_x = rep_col_offsets(rect.width());
        let row_has_time = show_time_column(rect.width());
        let painter = ui.painter_at(rect);
        if row.selected {
            painter.rect_filled(rect, 0.0, chrome.accent.gamma_multiply(0.18));
        } else if response.hovered() {
            painter.rect_filled(rect, 0.0, weak_color.gamma_multiply(0.10));
        }
        // Subtle row divider matching the design mock.
        painter.line_segment(
            [
                egui::pos2(rect.left(), rect.bottom()),
                egui::pos2(rect.right(), rect.bottom()),
            ],
            egui::Stroke::new(1.0f32, chrome.border.gamma_multiply(0.6)),
        );
        // 3px left border in the loss-severity color (rep 1's missing loss
        // counts as 0% → green, matching the mock's `lossColor` for rep 1).
        let severity = palette::loss_severity(row.loss.unwrap_or(0.0), threshold);
        let loss_color = palette::loss_severity_color(dark_mode, severity);
        painter.rect_filled(
            egui::Rect::from_min_max(rect.min, egui::pos2(rect.left() + 3.0, rect.bottom())),
            0.0,
            loss_color,
        );
        let cy = rect.center().y;
        let col = |idx: usize, text: &str, color: egui::Color32| {
            painter.text(
                egui::pos2(rect.left() + col_x[idx], cy),
                col_align[idx],
                text,
                font.clone(),
                color,
            );
        };
        col(0, &(i + 1).to_string(), weak_color);
        col(1, &row.depth, text_color);
        col(2, &row.peak, text_color);
        col(3, &row.mean, text_color);
        match row.loss {
            Some(loss) => col(4, &palette::format_velocity_loss(loss), loss_color),
            None => col(4, "—", weak_color),
        }
        // ▶ (or ■ while looping) button, right-aligned; its response is
        // checked before the row's so a ▶ click never also row-selects.
        let button_rect = egui::Rect::from_min_size(
            egui::pos2(rect.right() - REP_PLAY_WIDTH - 4.0, rect.top() + 2.0),
            egui::vec2(REP_PLAY_WIDTH, REP_ROW_HEIGHT - 4.0),
        );
        if row_has_time {
            let time_clip = egui::Rect::from_min_max(
                rect.min,
                egui::pos2((button_rect.left() - 4.0).max(rect.left()), rect.bottom()),
            );
            ui.painter_at(time_clip).text(
                egui::pos2(rect.left() + col_x[5], cy),
                col_align[5],
                &row.range,
                font.clone(),
                weak_color,
            );
        }
        let glyph = if row.clip_armed { "■" } else { "▶" };
        let play = ui
            .put(
                button_rect,
                egui::Button::new(egui::RichText::new(glyph).size(10.0)).small(),
            )
            .on_hover_text(if row.clip_armed {
                "stop the rep clip loop"
            } else {
                "play this rep as a loop"
            });
        if play.clicked() {
            action = Some(RepTableAction::Play(i));
        } else if response.clicked() {
            action = Some(RepTableAction::Select(i));
        } else if response.hovered() {
            response.on_hover_text(format!("Rep {} ({}): click to jump", i + 1, row.range));
        }
    }
    match action {
        Some(RepTableAction::Play(i)) => state.toggle_rep_clip(i),
        Some(RepTableAction::Select(i)) => state.select_rep(i),
        None => {}
    }

    ui.add_space(6.0);
    // Task 19.3: remembered checkbox, default off — burning re-encodes
    // (slower than the plain stream copy), so it's opt-in rather than a
    // silent slowdown on the existing "just cut my clips" flow. Changing it
    // persists immediately (`theme::save_burn_overlay_in_rep_clips`), same
    // pattern as the "Full Path" toggle (15.2) and the stop threshold
    // (13.5), so the choice survives both later exports this session and a
    // restart.
    if ui
        .checkbox(
            &mut state.settings_mut().burn_overlay_in_rep_clips,
            "Burn bar-path overlay into clips",
        )
        .on_hover_text(
            "when on, each exported clip has its own rep's bar-path drawn in \
             (slower — re-encodes instead of a plain stream copy)",
        )
        .changed()
    {
        crate::app::theme::save_burn_overlay_in_rep_clips(
            state.settings().burn_overlay_in_rep_clips,
        );
    }
    let button = greyable(
        ui,
        state.can_export_rep_clips(),
        egui::Button::new("Export all rep clips"),
    )
    .on_hover_text(
        "write one <video>.repNN.mp4 per rep next to the video \
             (ffmpeg, in the background)",
    );
    if crate::app::toolbar::say_why_it_waits(button, state).clicked() {
        state.start_rep_clip_export();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rep_col_offsets_increase_monotonically_and_leave_room_for_play_button() {
        for width in [300.0, 430.0, 600.0] {
            let cols = rep_col_offsets(width);
            for pair in cols.windows(2) {
                assert!(pair[1] > pair[0], "columns must increase for width={width}");
            }
            assert!(
                cols[5] < width - REP_PLAY_WIDTH,
                "TIME column must leave space for play button at width={width}"
            );
        }
    }
}
