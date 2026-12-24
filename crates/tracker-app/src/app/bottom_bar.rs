//! Bottom bars (task 7.2 split): a one-line status summary and the scrub
//! bar. Detailed status (seed/calibration/tracking breakdown, events) moved
//! to the side panel (`side_panel.rs`) — this stays intentionally terse.

use eframe::egui;

use super::tab_focus::greyable;

use super::icons::{self, Icon};
use super::lost_marks::{self, LostMarks};
use super::palette::{self, StatusKind};
use super::state::{format_clip_time, AppState};
use super::theme;

/// Design's status bar (task 13.1) is "a monospace one-liner: file · frame ·
/// mode · seed · calibration" — `state.status_line()` already assembles the
/// mode/seed/calibration clause (see `state.rs`), so this restyle is font +
/// chrome only: every label goes through `egui::TextStyle::Monospace`
/// (numbers/paths line up instead of proportional-font jitter) and the
/// panel picks up the design's hairline top border via `chrome_palette`.
pub fn show_status_bar(ctx: &egui::Context, state: Option<&AppState>, probing_label: Option<&str>) {
    let dark_mode = ctx.style().visuals.dark_mode;
    let border = palette::chrome_palette(dark_mode).border;
    egui::TopBottomPanel::bottom("status_bar")
        .frame(egui::Frame::side_top_panel(&ctx.style()).stroke(egui::Stroke::new(1.0f32, border)))
        .show(ctx, |ui| {
            let Some(state) = state else {
                let text = probing_label.map(str::to_string).unwrap_or_else(|| {
                    format!(
                        "no video open — {} or \"Open video…\" (or drop a video here)",
                        icons::OPEN_SHORTCUT_LABEL
                    )
                });
                ui.label(egui::RichText::new(text).monospace());
                return;
            };
            let file_name = state
                .video_path()
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| state.video_path().display().to_string());
            let left_summary = format!(
                "{}  ·  frame {}/{}  ·  {}",
                file_name,
                state.current_frame(),
                state.metadata().frame_count.unwrap_or(0).saturating_sub(1),
                state.status_line(),
            );
            let left_tooltip = format!("{}\n{}", state.video_path().display(), state.status_line());
            // What went wrong is said by the card.
            let tracking_active = state.tracking_run().error.is_none()
                && (state.is_tracking() || state.bar_path().is_some());

            // Place the live tracking status on the right first so it is never
            // clipped off-screen, while the left-hand file/mode summary
            // truncates gracefully inside the remaining space.
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if tracking_active {
                        let color = if state.is_awaiting_reseed() {
                            palette::status_color(dark_mode, StatusKind::Warn)
                        } else {
                            palette::status_color(dark_mode, StatusKind::Success)
                        };
                        let line = state.tracking_run().status_line();
                        ui.add(
                            egui::Label::new(egui::RichText::new(&line).monospace().color(color))
                                .truncate(),
                        )
                        .on_hover_text(&line);
                        ui.separator();
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        if let Some(probing) = probing_label {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(probing)
                                        .monospace()
                                        .color(palette::status_color(dark_mode, StatusKind::Info)),
                                )
                                .truncate(),
                            )
                            .on_hover_text(probing);
                            ui.separator();
                        }
                        ui.add(
                            egui::Label::new(egui::RichText::new(&left_summary).monospace())
                                .truncate(),
                        )
                        .on_hover_text(&left_tooltip);
                    });
                });
            });
        });
}

/// The name of the timeline's widget.
pub(super) const TIMELINE: &str = "timeline";
/// Height of the rep-segment strip, matching the design mock's 34px track.
const SEGMENT_BAR_HEIGHT: f32 = 34.0;
/// Vertical inset of segment blocks inside the strip (mock: top/bottom 6px).
const SEGMENT_INSET: f32 = 6.0;

/// `(left, width)` of a rep segment as fractions of the bar width — the
/// mock's `leftPct`/`widthPct` math (`start/total`, `(end-start)/total`),
/// clamped into `[0, 1]` so a rep whose bounds overshoot a mis-reported
/// `frame_count` can't paint outside the track. Zero/degenerate `total`
/// collapses to a zero-width segment at 0 rather than dividing by zero.
fn segment_fraction(start_frame: u64, end_frame: u64, total_frames: u64) -> (f32, f32) {
    if total_frames == 0 {
        return (0.0, 0.0);
    }
    let total = total_frames as f64;
    let left = (start_frame as f64 / total).clamp(0.0, 1.0);
    let right = (end_frame as f64 / total).clamp(0.0, 1.0);
    (left as f32, (right - left).max(0.0) as f32)
}

/// Which rep segment (index into `bounds`) contains a click at `frac`
/// (0..=1 across the bar) — the widget's hit test, kept as a pure function.
/// Ends are inclusive (a click exactly on a rep's last frame still selects
/// it); when adjacent reps share a boundary frame the earlier rep wins.
fn segment_at(bounds: &[(u64, u64)], total_frames: u64, frac: f32) -> Option<usize> {
    bounds.iter().position(|&(start, end)| {
        let (left, width) = segment_fraction(start, end, total_frames);
        frac >= left && frac <= left + width
    })
}

#[expect(
    clippy::too_many_lines,
    reason = "longer than the limit when the rule arrived; split in a later change"
)]
pub fn show_scrub_bar(ctx: &egui::Context, state: Option<&mut AppState>) {
    let panel = egui::TopBottomPanel::bottom("scrub_bar");
    // Tall enough for both rows on the very first frame.
    let panel = panel.default_height(2.0 * SEGMENT_BAR_HEIGHT + 8.0);
    panel.show(ctx, |ui| {
        let Some(state) = state else {
            return;
        };
        show_timeline(ui, state);
        let can_scrub = state.can_scrub();
        let has_reps = state.results().is_some_and(|r| !r.reps.is_empty());
        let max = state.metadata().frame_count.unwrap_or(1).saturating_sub(1);
        let timecode = format_clip_time(
            state.current_frame(),
            state.metadata().fps_num,
            state.metadata().fps_den,
        );
        let readout = format!("{} / {} · {timecode}", state.current_frame(), max);

        ui.horizontal(|ui| {
            // Bigger prev/next buttons (10.6) -- easier click targets than
            // the old text-sized buttons, since these get used far more
            // often than a one-off toolbar action.
            let button_size = egui::vec2(56.0, 28.0);
            let readout_w = ui
                .painter()
                .layout_no_wrap(
                    readout.clone(),
                    egui::FontId::monospace(11.5),
                    ui.visuals().weak_text_color(),
                )
                .size()
                .x;
            // Expand the scrub slider to fill the remaining horizontal bar
            // width rather than sitting at egui's ~100px default.
            let spacing = ui.spacing().item_spacing.x;
            let play_w = if has_reps { 30.0 + spacing } else { 0.0 };
            let full_path_w = 96.0;
            let slider_value_box_w = 56.0;
            let fixed_w = button_size.x * 2.0
                + play_w
                + readout_w
                + full_path_w
                + slider_value_box_w
                + spacing * 6.0;
            let target_slider_w = (ui.available_width() - fixed_w).max(100.0);

            ui.add_enabled_ui(can_scrub, |ui| {
                let step = |ui: &mut egui::Ui, label| {
                    let button = egui::Button::new(label).min_size(button_size);
                    greyable(ui, can_scrub, button)
                };
                if step(ui, "<< prev")
                    .on_hover_text("previous frame (Left arrow)")
                    .clicked()
                {
                    state.prev_frame();
                }
                let mut frame_val = state.current_frame();
                let prev_slider_w = ui.spacing().slider_width;
                ui.spacing_mut().slider_width = target_slider_w;
                let slider = ui
                    .add(egui::Slider::new(&mut frame_val, 0..=max))
                    .on_hover_text("scrub to a frame (Left/Right = ±1, Shift+Left/Right = ±10)");
                ui.spacing_mut().slider_width = prev_slider_w;
                if slider.changed() {
                    state.scrub_frame(frame_val as i64);
                }
                if step(ui, "next >>")
                    .on_hover_text("next frame (Right arrow)")
                    .clicked()
                {
                    state.next_frame();
                }
            });
            // Transport play/pause for the selected rep clip (U2.4) + frame &
            // timecode readout matching the VBT design mock.
            if has_reps {
                let playing = state.rep_clip().is_some();
                let play_icon = if playing { Icon::Stop } else { Icon::Play };
                let play_tip = if playing {
                    "stop rep clip loop (Space)"
                } else {
                    "play selected rep as a loop (Space)"
                };
                if ui
                    .add_enabled_ui(can_scrub, |ui| {
                        icons::icon_label_button(ui, play_icon, None, playing)
                            .on_hover_text(play_tip)
                    })
                    .inner
                    .clicked()
                {
                    let target = state.rep_clip().or(state.selected_rep()).unwrap_or(0);
                    state.toggle_rep_clip(target);
                }
            }
            ui.label(
                egui::RichText::new(readout)
                    .monospace()
                    .size(11.5)
                    .color(ui.visuals().weak_text_color()),
            );
            // Bar-path overlay scope toggle (task 15.2, repurposed by
            // 19.1, crisp vector icon U1.2).
            let show = state.show_path();
            let path_icon = if show { Icon::Eye } else { Icon::EyeOff };
            if icons::icon_label_button(ui, path_icon, Some("Full Path"), show)
                .on_hover_text(
                    "off: show only the selected rep's path; on: show the whole set's path",
                )
                .clicked()
            {
                let next = !show;
                state.set_show_path(next);
                theme::save_show_path(next);
            }
        });
    });
}

/// The timeline above the frame slider (task 13.2): one clickable block per
/// rep positioned by start/end frame once there are results, a mark wherever
/// the bar was lost, a 2px playhead, and in/out markers while a rep clip is
/// active. It is there from the start, so that neither a loss nor results
/// move the picture above it. Clicking a segment selects that rep and jumps
/// to its start; clicking a mark goes to that frame; clicking the empty track
/// is a coarse seek (the design notes' deviation: the slider below stays for
/// fine scrub).
fn show_timeline(ui: &mut egui::Ui, state: &mut AppState) {
    let total = state.metadata().frame_count.unwrap_or(1).saturating_sub(1);
    if total == 0 {
        return;
    }
    let bounds: Vec<(u64, u64)> = state.results().map_or_else(Vec::new, |results| {
        (0..results.reps.len())
            .filter_map(|i| results.rep_frame_bounds(i))
            .collect()
    });
    let desired = egui::vec2(ui.available_width(), SEGMENT_BAR_HEIGHT);
    let (_, rect) = ui.allocate_space(desired);
    let response = ui.interact(rect, egui::Id::new(TIMELINE), egui::Sense::click());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let frac_x = |frac: f32| rect.left() + frac * rect.width();
    let lost = LostMarks::new(state, |frame| {
        frac_x(segment_fraction(frame, frame, total).0)
    });
    paint_timeline(ui, state, rect, &bounds, total);
    lost.paint(&ui.painter_at(rect), rect, ui.visuals().dark_mode);

    // Tooltip ("Rep N") + click handling, hit-tested through the pure
    // helpers so the logic stays unit-testable.
    let pointer_frac = |pos: egui::Pos2| ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0);
    if let Some(hover) = response.hover_pos() {
        if let Some(frame) = lost.at(hover.x) {
            let told = lost_marks::tooltip(state, frame);
            response.clone().on_hover_text(told);
        } else if let Some(i) = segment_at(&bounds, total, pointer_frac(hover)) {
            response.clone().on_hover_text(format!("Rep {}", i + 1));
        }
    }
    if response.clicked() && state.can_scrub() {
        if let Some(pos) = response.interact_pointer_pos() {
            let frac = pointer_frac(pos);
            if let Some(frame) = lost.at(pos.x) {
                state.scrub_frame(frame as i64);
            } else if let Some(i) = segment_at(&bounds, total, frac) {
                state.select_rep(i);
            } else {
                // Empty track: coarse seek to the clicked frame (disarms any active clip).
                state.scrub_frame((frac as f64 * total as f64).round() as i64);
            }
        }
    }
}

/// The track, the reps on it, the playhead and the ends of a playing clip.
fn paint_timeline(
    ui: &egui::Ui,
    state: &AppState,
    rect: egui::Rect,
    bounds: &[(u64, u64)],
    total: u64,
) {
    let chrome = palette::chrome_palette(ui.visuals().dark_mode);
    let painter = ui.painter_at(rect);
    // Lighter than the window, so that an empty track is seen as one; the
    // border inside, or half of it would be cut off.
    painter.rect(
        rect.shrink(0.5),
        4.0,
        chrome.panel_bg,
        egui::Stroke::new(1.0f32, chrome.border),
    );

    // Segment blocks: accent fill at 0.16 alpha, selected at 0.45 + solid
    // accent border (the mock's rgba pairs, via gamma_multiply per the
    // design notes).
    let frac_x = |frac: f32| rect.left() + frac * rect.width();
    for (i, &(start, end)) in bounds.iter().enumerate() {
        let (left, width) = segment_fraction(start, end, total);
        let seg_rect = egui::Rect::from_min_max(
            egui::pos2(frac_x(left), rect.top() + SEGMENT_INSET),
            egui::pos2(frac_x(left + width), rect.bottom() - SEGMENT_INSET),
        );
        let selected = state.selected_rep() == Some(i);
        let fill = chrome
            .accent
            .gamma_multiply(if selected { 0.45 } else { 0.16 });
        let border = if selected {
            chrome.accent
        } else {
            chrome.accent.gamma_multiply(0.35)
        };
        painter.rect(seg_rect, 3.0, fill, egui::Stroke::new(1.0f32, border));
    }

    // 2px lines over the whole height.
    let line = |frac: f32, color| {
        let x = frac_x(frac);
        painter.vline(x, rect.y_range(), egui::Stroke::new(2.0f32, color));
    };
    let playhead = segment_fraction(state.current_frame(), state.current_frame(), total).0;
    line(playhead, ui.visuals().strong_text_color());
    if let Some(clip_bounds) = state
        .rep_clip()
        .and_then(|i| state.results()?.rep_frame_bounds(i))
    {
        let (left, width) = segment_fraction(clip_bounds.0, clip_bounds.1, total);
        line(left, chrome.accent);
        line(left + width, chrome.accent);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segment_fraction_matches_the_mock_left_and_width_math() {
        // start/total and (end-start)/total, as in the design's JS.
        let (left, width) = segment_fraction(50, 100, 200);
        assert!((left - 0.25).abs() < 1e-6);
        assert!((width - 0.25).abs() < 1e-6);
    }

    #[test]
    fn segment_fraction_clamps_bounds_beyond_total_and_survives_zero_total() {
        let (left, width) = segment_fraction(150, 300, 200);
        assert!((left - 0.75).abs() < 1e-6);
        assert!((width - 0.25).abs() < 1e-6, "right edge clamps to 1.0");
        assert_eq!(segment_fraction(10, 20, 0), (0.0, 0.0));
    }

    #[test]
    fn segment_at_finds_the_containing_rep_inclusive_of_ends() {
        let bounds = [(10, 40), (60, 90)];
        assert_eq!(segment_at(&bounds, 100, 0.25), Some(0));
        assert_eq!(segment_at(&bounds, 100, 0.10), Some(0), "start inclusive");
        assert_eq!(segment_at(&bounds, 100, 0.40), Some(0), "end inclusive");
        assert_eq!(segment_at(&bounds, 100, 0.75), Some(1));
        assert_eq!(segment_at(&bounds, 100, 0.50), None, "gap between reps");
        assert_eq!(segment_at(&bounds, 100, 0.95), None, "after last rep");
    }

    #[test]
    fn segment_at_prefers_the_earlier_rep_on_a_shared_boundary() {
        let bounds = [(0, 50), (50, 100)];
        assert_eq!(segment_at(&bounds, 100, 0.5), Some(0));
    }
}
