//! Central video panel (task 7.2 split; polished in UI U1.3/U1.4/U2.2/U2.3/U2.4/U3.1):
//! centered dark-letterboxed video canvas with zoom/pan, precision loupe for
//! seed/calibration clicks, live growing bar path, live velocity HUD badge,
//! active rep clip badge, and empty-state CTA + drag-and-drop overlay.

use eframe::egui;

use super::icons;
use super::live_panel;
use super::palette::{self, StatusKind};
use super::proposal_marker::{draw_proposal_marker, LABEL_PAD};
use super::state::{
    effective_patch_radius, format_clip_time, DisplayMode, Mode, PATCH_RADIUS_RANGE,
};
use super::TrackerApp;

#[expect(
    clippy::too_many_lines,
    reason = "longer than the limit when the rule arrived; split in a later change"
)]
pub fn show(app: &mut TrackerApp, ctx: &egui::Context) {
    let dark_mode = ctx.style().visuals.dark_mode;
    let chrome = palette::chrome_palette(dark_mode);
    let hovering_files = ctx.input(|i| !i.raw.hovered_files.is_empty());

    egui::CentralPanel::default()
        .frame(
            egui::Frame::default()
                .fill(chrome.app_bg)
                .inner_margin(egui::Margin::same(10.0)),
        )
        .show(ctx, |ui| {
            if app.state.is_none() {
                let want_open = empty_state_prompt(
                    ui,
                    app.open_error.as_ref().map(ToString::to_string).as_deref(),
                    app.probing_label().as_deref(),
                    dark_mode,
                );
                if hovering_files {
                    paint_drop_overlay(ui.painter(), ui.max_rect(), &chrome);
                }
                if want_open {
                    app.prompt_open_video(ctx);
                }
                return;
            }
            let Some(texture) = app.texture.clone() else {
                let failed = app.picture_error().is_some();
                let msg = if failed {
                    app.state
                        .as_ref()
                        .map(|s| s.status())
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Failed to decode frame")
                } else {
                    "Decoding first frame…"
                };
                let color = if failed {
                    palette::status_color(dark_mode, StatusKind::Error)
                } else {
                    ui.visuals().weak_text_color()
                };
                ui.centered_and_justified(|ui| {
                    ui.label(egui::RichText::new(msg).color(color));
                });
                if hovering_files {
                    paint_drop_overlay(ui.painter(), ui.max_rect(), &chrome);
                }
                return;
            };

            let decoding_current = app.state.as_ref().is_some_and(|state| {
                app.texture_frame != Some(state.current_frame())
                    && !app.picture_failed(state.current_frame())
            });
            let tex_size = texture.size_vec2();
            let canvas_rect = ui.available_rect_before_wrap();
            app.canvas = Some(canvas_rect);
            let view_before = (app.viewport.zoom, app.viewport.pan);
            let response = ui.allocate_rect(canvas_rect, egui::Sense::click_and_drag());

            // Dark letterbox stage framing the video (U1.3).
            let painter = ui.painter_at(canvas_rect);
            painter.rect(
                canvas_rect,
                4.0,
                chrome.panel_bg,
                egui::Stroke::new(1.0f32, chrome.border),
            );

            // Keep pan clamped on window resizes.
            app.viewport.clamp_pan(canvas_rect, tex_size);

            // Handle zoom (trackpad pinch or Cmd/Ctrl+scroll) and pan (U3.1).
            // While tracking is actively running (outside a NeedsReseed pause),
            // suppress seed/calibration interaction so hovering/clicking/scrolling
            // cannot overwrite the seed or mutate locked tuning mid-run.
            let can_edit_seed = app.state.as_ref().is_some_and(|s| s.can_place_seed());
            // A run keeps the patch radius it started with.
            let tracking = app.state.as_ref().is_some_and(|s| s.is_tracking());
            let can_edit_cal = app.state.as_ref().is_some_and(|s| s.can_edit_calibration());
            let mode = match app.state.as_ref().map(|s| s.mode()) {
                Some(Mode::PlacingSeed) if can_edit_seed => Mode::PlacingSeed,
                Some(m @ Mode::Calibrating { .. }) if can_edit_cal => m,
                _ => Mode::ViewOnly,
            };
            let space_held = !ctx.wants_keyboard_input()
                && ctx.input(|i| i.key_down(egui::Key::Space) && !i.modifiers.any());
            if response.hovered() {
                let (zoom_delta, scroll_y, cmd_or_ctrl) = ctx.input(|i| {
                    (
                        i.zoom_delta(),
                        i.smooth_scroll_delta.y,
                        i.modifiers.command || i.modifiers.ctrl,
                    )
                });
                let anchor = response.hover_pos().unwrap_or(canvas_rect.center());
                if (zoom_delta - 1.0).abs() > 1e-3 {
                    app.viewport
                        .zoom_at(zoom_delta, anchor, canvas_rect, tex_size);
                } else if cmd_or_ctrl && scroll_y.abs() > 0.0 {
                    let factor = (1.0 + scroll_y * 0.004).clamp(0.5, 2.0);
                    app.viewport.zoom_at(factor, anchor, canvas_rect, tex_size);
                } else if mode == Mode::PlacingSeed && !tracking && scroll_y.abs() > 0.0 {
                    // Accumulated smooth-scroll stepping for patch_radius (U3.1).
                    let steps = app.viewport.consume_patch_scroll(scroll_y);
                    if steps != 0 {
                        if let Some(state) = &mut app.state {
                            let next = (state.settings().patch_radius as i64 + steps).clamp(
                                *PATCH_RADIUS_RANGE.start() as i64,
                                *PATCH_RADIUS_RANGE.end() as i64,
                            );
                            state.settings_mut().patch_radius = next as u32;
                        }
                    }
                }
            }

            let pan_drag = response.dragged_by(egui::PointerButton::Middle)
                || response.dragged_by(egui::PointerButton::Secondary)
                || (space_held && response.dragged_by(egui::PointerButton::Primary))
                || (app.viewport.is_zoomed()
                    && mode == Mode::ViewOnly
                    && response.dragged_by(egui::PointerButton::Primary));
            if pan_drag {
                if space_held {
                    app.space_pan_used = true;
                }
                app.viewport
                    .pan_by(response.drag_delta(), canvas_rect, tex_size);
            }

            // Contextual pointer cursor (U1.3 / U3.1).
            if response.hovered() {
                let cursor = if pan_drag {
                    egui::CursorIcon::Grabbing
                } else if space_held || (mode == Mode::ViewOnly && app.viewport.is_zoomed()) {
                    egui::CursorIcon::Grab
                } else if matches!(mode, Mode::PlacingSeed | Mode::Calibrating { .. }) {
                    egui::CursorIcon::Crosshair
                } else {
                    egui::CursorIcon::Default
                };
                ctx.set_cursor_icon(cursor);
            }

            if (app.viewport.zoom, app.viewport.pan) != view_before {
                if let Some(state) = &mut app.state {
                    state.note_acted();
                }
            }

            let image_rect = app.viewport.image_rect(canvas_rect, tex_size);
            let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
            painter.image(texture.id(), image_rect, uv, egui::Color32::WHITE);

            if decoding_current {
                paint_badge(
                    &painter,
                    canvas_rect.min + egui::vec2(10.0, 10.0),
                    "decoding…",
                    egui::Color32::WHITE,
                );
            }

            let Some(state) = &mut app.state else {
                return;
            };
            let calibrating = can_edit_cal && matches!(state.mode(), Mode::Calibrating { .. });
            let placing_seed = can_edit_seed && state.mode() == Mode::PlacingSeed;
            let zoom_chip_rect = app.viewport.is_zoomed().then(|| {
                let chip_size = egui::vec2(126.0, 24.0);
                egui::Rect::from_min_size(
                    egui::pos2(
                        canvas_rect.right() - chip_size.x - 10.0,
                        canvas_rect.bottom() - chip_size.y - 10.0,
                    ),
                    chip_size,
                )
            });

            if response.clicked() {
                if let Some(click_pos) = response.interact_pointer_pos() {
                    let hit_zoom_chip = zoom_chip_rect.is_some_and(|r| r.contains(click_pos));
                    if !hit_zoom_chip {
                        if let Some(image_px) = app.viewport.screen_to_image_px(
                            click_pos,
                            canvas_rect,
                            state.metadata().display_width(),
                            state.metadata().display_height(),
                        ) {
                            if placing_seed && app.texture_frame != Some(state.current_frame()) {
                                // The click was aimed at another frame's picture.
                                // A failed decode already says why on screen.
                                app.early_click = Some(state.current_frame());
                                let failed = app.failed_picture.as_ref();
                                if failed.map(|f| f.0) != Some(state.current_frame()) {
                                    state.set_status(
                                        "This frame's picture is still loading. \
                                         Click again when it shows.",
                                    );
                                }
                            } else if placing_seed {
                                state.place_seed(image_px);
                                if let Some(seed) = state.seed() {
                                    if let Some(frame) = app.frames.get(&seed.frame_index) {
                                        let kind = tracker_core::suggest_tracker(
                                            frame,
                                            seed.position,
                                            tracker_core::TrackerSuggestionConfig::default(),
                                        );
                                        state.note_seed_suggestion(kind);
                                    } else {
                                        app.pending_seed_suggestion =
                                            Some((seed.frame_index, seed.position));
                                        if let Some(decode) = &app.decode {
                                            decode.want(seed.frame_index);
                                        }
                                    }
                                }
                            } else if calibrating {
                                state.place_calibration_point(image_px);
                            }
                        }
                    }
                }
            }

            let patch_radius = effective_patch_radius(state.settings());
            let accent = chrome.accent;

            // Hover preview (patch box + precision loupe in Seed/Calibrate modes).
            if placing_seed || calibrating {
                if let Some(hover_pos) = response.hover_pos() {
                    if let Some(image_px) = app.viewport.screen_to_image_px(
                        hover_pos,
                        canvas_rect,
                        state.metadata().display_width(),
                        state.metadata().display_height(),
                    ) {
                        if placing_seed {
                            draw_patch_region(
                                &painter,
                                image_rect,
                                tex_size,
                                image_px,
                                patch_radius,
                                accent,
                            );
                            draw_patch_hint(
                                &painter,
                                canvas_rect,
                                image_rect,
                                tex_size,
                                image_px,
                                patch_radius,
                                !tracking,
                            );
                        }
                        paint_precision_loupe(
                            &painter,
                            canvas_rect,
                            &texture,
                            tex_size,
                            hover_pos,
                            image_px,
                            &chrome,
                        );
                    }
                }
            }

            // Proposed bar (not yet a Seed): a ring the size of the proposed
            // plate plus a label, only on the frame it was found on.
            if let (Some(p), Some(headline)) = (state.proposal(), state.proposal_headline()) {
                if p.frame_index == state.current_frame() {
                    draw_proposal_marker(
                        &painter,
                        image_rect,
                        tex_size,
                        p.position,
                        p.plate_diameter_px / 2.0,
                        &headline,
                    );
                }
            }

            if let Some(seed) = state.seed() {
                if seed.frame_index == state.current_frame() {
                    draw_patch_region(
                        &painter,
                        image_rect,
                        tex_size,
                        seed.position,
                        patch_radius,
                        accent,
                    );
                    if placing_seed {
                        draw_patch_hint(
                            &painter,
                            canvas_rect,
                            image_rect,
                            tex_size,
                            seed.position,
                            patch_radius,
                            !tracking,
                        );
                    }
                    draw_crosshair(
                        &painter,
                        image_rect,
                        tex_size,
                        seed.position,
                        egui::Color32::from_rgb(255, 60, 60),
                    );
                }
            }

            // Live growing bar path during active tracking (PLAN 15.5 / U2.3).
            // Mirrors 19.1's `show_path` scoping: when `show_path` is off,
            // draws a recent ~120-frame tail so multi-rep tracking stays clean;
            // when `show_path` is on, draws the whole run.
            if state.results().is_none()
                && !state.tracking_run().samples.is_empty()
                && (state.is_tracking() || state.tracking_run().running)
            {
                let samples = &state.tracking_run().samples;
                let slice = if state.show_path() || samples.len() <= 120 {
                    samples.as_slice()
                } else {
                    &samples[samples.len() - 120..]
                };
                draw_polyline_segments(
                    &painter,
                    image_rect,
                    tex_size,
                    slice.iter().map(|s| (s.frame_index, s.position, s.source)),
                    egui::Color32::from_rgb(110, 163, 236),
                );
            }

            // Live tracking crosshair (frozen & gray when searching/lost, 10.2).
            // Only shown before final Review results exist so it never doubles
            // up on top of the Review crosshair on the final frame.
            if state.results().is_none() {
                if let (Some(idx), Some(pos)) = (
                    state.tracking_run().last_frame_index,
                    state.tracking_run().last_tracked_position,
                ) {
                    if idx == state.current_frame() {
                        let color = if state.tracking_run().is_searching() {
                            egui::Color32::from_rgb(150, 150, 150)
                        } else {
                            egui::Color32::from_rgb(60, 255, 120)
                        };
                        draw_crosshair(&painter, image_rect, tex_size, pos, color);
                    }
                }
            }

            if let Mode::Calibrating {
                first_point: Some(first),
                ..
            } = state.mode()
            {
                draw_calibration_pending_point(&painter, image_rect, tex_size, first);
            }

            if let Some((a, b)) = state.last_calibration_segment() {
                draw_calibration_segment(&painter, image_rect, tex_size, a, b);
            }

            // Review bar-path polyline (per-rep by default per 19.1).
            if let Some(results) = state.results() {
                let points = results.path_points_to_draw(state.selected_rep(), state.show_path());
                if !points.is_empty() {
                    draw_polyline_segments(
                        &painter,
                        image_rect,
                        tex_size,
                        points.iter().map(|p| (p.frame_index, p.position, p.source)),
                        egui::Color32::from_rgb(60, 200, 90),
                    );
                    if let Some(point) = results.bar_path.position_at(state.current_frame()) {
                        draw_crosshair(
                            &painter,
                            image_rect,
                            tex_size,
                            point.position,
                            egui::Color32::WHITE,
                        );
                    }
                }
            }

            // Active rep clip pill top-left (U2.4, matches design mock).
            if let Some(clip_idx) = state.rep_clip() {
                if let Some((s, e)) = state
                    .results()
                    .as_ref()
                    .and_then(|r| r.rep_frame_bounds(clip_idx))
                {
                    let label = format!(
                        "▶ rep {:02} clip · {}–{}",
                        clip_idx + 1,
                        format_clip_time(s, state.metadata().fps_num, state.metadata().fps_den),
                        format_clip_time(e, state.metadata().fps_num, state.metadata().fps_den),
                    );
                    let y_offset = if decoding_current { 36.0 } else { 10.0 };
                    // Always use dark-mode bright accent on the fixed dark
                    // translucent backdrop so contrast stays high in light mode.
                    paint_badge(
                        &painter,
                        canvas_rect.min + egui::vec2(10.0, y_offset),
                        &label,
                        palette::chrome_palette(true).accent,
                    );
                }
            }

            // Live velocity HUD top-right (PLAN 13.6 / U2.2).
            if state.display_mode() == DisplayMode::Live || state.is_tracking() {
                if let Some(summary) = state.live_summary() {
                    live_panel::paint_video_velocity_hud(&painter, canvas_rect, summary);
                }
            }

            // Zoom reset chip bottom-right when zoomed (U3.1).
            if let Some(chip_rect) = zoom_chip_rect {
                let label = format!("{:.1}× · Reset (0)", app.viewport.zoom);
                if ui
                    .put(
                        chip_rect,
                        egui::Button::new(egui::RichText::new(label).monospace().size(11.0)),
                    )
                    .on_hover_text(format!(
                        "Reset zoom to fit (0) — zoom with pinch or {}+scroll",
                        icons::CMD_MODIFIER_LABEL
                    ))
                    .clicked()
                {
                    app.viewport.reset();
                }
            }

            if hovering_files {
                paint_drop_overlay(&painter, canvas_rect, &chrome);
            }
        });
}

/// Shared polyline renderer for both Review `PathPoint`s and Live `Sample`s:
/// `tracked_color` for Tracked segments, orange across a Gap (interpolated
/// points or a reseed hole, see `tracker_core::segment_crosses_gap`).
fn draw_polyline_segments(
    painter: &egui::Painter,
    image_rect: egui::Rect,
    image_native_size: egui::Vec2,
    mut points: impl Iterator<Item = (u64, tracker_core::Point, tracker_core::Source)>,
    tracked_color: egui::Color32,
) {
    let gap_color = egui::Color32::from_rgb(255, 165, 0);
    let Some(mut prev) = points.next() else {
        return;
    };
    for curr in points {
        if let (Some(a), Some(b)) = (
            image_px_to_screen(image_rect, image_native_size, prev.1),
            image_px_to_screen(image_rect, image_native_size, curr.1),
        ) {
            let color = if tracker_core::segment_crosses_gap((prev.0, prev.2), (curr.0, curr.2)) {
                gap_color
            } else {
                tracked_color
            };
            painter.line_segment([a, b], egui::Stroke::new(2.0_f32, color));
        }
        prev = curr;
    }
}

/// GPU-sampled 3× precision magnifier loupe drawn near the cursor during
/// Seed placement and Calibration (U3.1) — zero CPU pixel copies. Uses
/// `viewport::loupe_sample_rects` so near frame edges the in-bounds region is
/// clipped instead of stretched, keeping `image_px` aligned on the crosshair.
fn paint_precision_loupe(
    painter: &egui::Painter,
    canvas_rect: egui::Rect,
    texture: &egui::TextureHandle,
    image_size: egui::Vec2,
    cursor: egui::Pos2,
    image_px: tracker_core::Point,
    chrome: &palette::ChromePalette,
) {
    let loupe_size = 96.0_f32;
    let offset = egui::vec2(22.0, -loupe_size - 22.0);
    let mut min = cursor + offset;
    if min.x + loupe_size > canvas_rect.right() - 8.0 {
        min.x = cursor.x - loupe_size - 22.0;
    }
    if min.y < canvas_rect.top() + 8.0 {
        min.y = cursor.y + 22.0;
    }
    let max_x = (canvas_rect.right() - loupe_size - 8.0).max(canvas_rect.left() + 8.0);
    let max_y = (canvas_rect.bottom() - loupe_size - 8.0).max(canvas_rect.top() + 8.0);
    min.x = min.x.clamp(canvas_rect.left() + 8.0, max_x);
    min.y = min.y.clamp(canvas_rect.top() + 8.0, max_y);
    let loupe_rect = egui::Rect::from_min_size(min, egui::Vec2::splat(loupe_size));

    let sample_half_px = 16.0_f32; // 32x32 image px magnified into 96x96 -> 3×
    let Some((dest_rect, uv)) =
        super::viewport::loupe_sample_rects(loupe_rect, image_size, image_px, sample_half_px)
    else {
        return;
    };

    painter.rect_filled(loupe_rect.expand(2.0), 6.0, chrome.app_bg);
    painter.image(texture.id(), dest_rect, uv, egui::Color32::WHITE);
    painter.rect_stroke(loupe_rect, 4.0, egui::Stroke::new(1.5f32, chrome.accent));
    let c = loupe_rect.center();
    let cross = egui::Stroke::new(
        1.0f32,
        egui::Color32::from_rgba_unmultiplied(255, 255, 255, 200),
    );
    painter.line_segment(
        [egui::pos2(c.x - 10.0, c.y), egui::pos2(c.x + 10.0, c.y)],
        cross,
    );
    painter.line_segment(
        [egui::pos2(c.x, c.y - 10.0), egui::pos2(c.x, c.y + 10.0)],
        cross,
    );
}

fn paint_badge(painter: &egui::Painter, top_left: egui::Pos2, text: &str, color: egui::Color32) {
    let galley = painter.layout_no_wrap(text.to_string(), egui::FontId::monospace(11.5), color);
    let text_rect = egui::Align2::LEFT_TOP.anchor_size(top_left, galley.size());
    painter.rect(
        text_rect.expand2(egui::vec2(8.0, 4.0)),
        4.0,
        egui::Color32::from_rgba_unmultiplied(20, 20, 22, 215),
        egui::Stroke::new(1.0f32, egui::Color32::from_rgb(0x3a, 0x3a, 0x40)),
    );
    painter.galley(text_rect.min, galley, color);
}

fn paint_drop_overlay(painter: &egui::Painter, rect: egui::Rect, chrome: &palette::ChromePalette) {
    painter.rect_filled(
        rect,
        6.0,
        egui::Color32::from_rgba_unmultiplied(20, 20, 24, 195),
    );
    painter.rect_stroke(
        rect.shrink(12.0),
        8.0,
        egui::Stroke::new(2.0f32, chrome.accent),
    );
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        "Drop video to open",
        egui::FontId::proportional(20.0),
        egui::Color32::WHITE,
    );
}

pub(super) fn draw_crosshair(
    painter: &egui::Painter,
    image_rect: egui::Rect,
    image_native_size: egui::Vec2,
    px: tracker_core::Point,
    color: egui::Color32,
) {
    let Some(screen) = image_px_to_screen(image_rect, image_native_size, px) else {
        return;
    };
    let radius = 8.0;
    let stroke = egui::Stroke::new(2.0_f32, color);
    painter.line_segment(
        [
            egui::pos2(screen.x - radius, screen.y),
            egui::pos2(screen.x + radius, screen.y),
        ],
        stroke,
    );
    painter.line_segment(
        [
            egui::pos2(screen.x, screen.y - radius),
            egui::pos2(screen.x, screen.y + radius),
        ],
        stroke,
    );
    painter.circle_stroke(screen, radius * 0.6, stroke);
}

fn draw_patch_region(
    painter: &egui::Painter,
    image_rect: egui::Rect,
    image_native_size: egui::Vec2,
    center_px: tracker_core::Point,
    radius: u32,
    accent: egui::Color32,
) {
    let Some(center) = image_px_to_screen(image_rect, image_native_size, center_px) else {
        return;
    };
    let scale_x = image_rect.width() / image_native_size.x;
    let scale_y = image_rect.height() / image_native_size.y;
    let half = radius as f32 + 0.5;
    let rect = egui::Rect::from_center_size(
        center,
        egui::Vec2::new(2.0 * half * scale_x, 2.0 * half * scale_y),
    );
    let outline = egui::Color32::from_black_alpha(180);
    painter.rect_stroke(rect.expand(1.0), 0.0, egui::Stroke::new(1.0f32, outline));
    painter.rect_stroke(rect, 0.0, egui::Stroke::new(1.0f32, accent));
}

fn draw_patch_hint(
    painter: &egui::Painter,
    canvas_rect: egui::Rect,
    image_rect: egui::Rect,
    image_native_size: egui::Vec2,
    center_px: tracker_core::Point,
    radius: u32,
    resizable: bool,
) {
    let Some(center) = image_px_to_screen(image_rect, image_native_size, center_px) else {
        return;
    };
    let scale_x = image_rect.width() / image_native_size.x.max(1.0);
    let side = 2 * radius + 1;
    let mut text = format!("patch {side}\u{d7}{side} px");
    if resizable {
        text.push_str(" \u{2014} scroll to resize");
    }
    let galley =
        painter.layout_no_wrap(text, egui::FontId::proportional(12.0), egui::Color32::WHITE);
    let half_w = (radius as f32 + 0.5) * scale_x;
    let right_x = center.x + half_w + 8.0;
    let (anchor, align) = if right_x + galley.size().x + 6.0 <= canvas_rect.right() {
        (egui::pos2(right_x, center.y), egui::Align2::LEFT_CENTER)
    } else {
        (
            egui::pos2(
                (center.x - half_w - 8.0).max(canvas_rect.left() + 6.0),
                center.y,
            ),
            egui::Align2::RIGHT_CENTER,
        )
    };
    let mut text_rect = align.anchor_size(anchor, galley.size());
    if text_rect.left() < canvas_rect.left() + 6.0 {
        text_rect =
            text_rect.translate(egui::vec2(canvas_rect.left() + 6.0 - text_rect.left(), 0.0));
    }
    if text_rect.top() < canvas_rect.top() + 6.0 {
        text_rect = text_rect.translate(egui::vec2(0.0, canvas_rect.top() + 6.0 - text_rect.top()));
    } else if text_rect.bottom() > canvas_rect.bottom() - 6.0 {
        text_rect = text_rect.translate(egui::vec2(
            0.0,
            canvas_rect.bottom() - 6.0 - text_rect.bottom(),
        ));
    }
    painter.rect_filled(
        text_rect.expand(LABEL_PAD),
        3.0,
        egui::Color32::from_black_alpha(150),
    );
    painter.galley(text_rect.min, galley, egui::Color32::WHITE);
}

/// Empty-state central prompt (U1.4): inline primary CTA button, platform
/// shortcut hint, drag-and-drop cue, probing spinner text, and theme-aware error.
fn empty_state_prompt(
    ui: &mut egui::Ui,
    open_error: Option<&str>,
    probing_label: Option<&str>,
    dark_mode: bool,
) -> bool {
    let mut clicked_open = false;
    let chrome = palette::chrome_palette(dark_mode);
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.30).max(40.0));
        egui::Frame::none()
            .fill(chrome.panel_bg)
            .stroke(egui::Stroke::new(1.0f32, chrome.border))
            .rounding(8.0)
            .inner_margin(egui::Margin::symmetric(32.0, 24.0))
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.heading("Open a video to begin");
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new(format!(
                            "Press {}, drop a video file onto this window, or click below.",
                            icons::OPEN_SHORTCUT_LABEL
                        ))
                        .color(ui.visuals().weak_text_color()),
                    );
                    ui.add_space(14.0);
                    if let Some(probing) = probing_label {
                        ui.label(
                            egui::RichText::new(probing)
                                .monospace()
                                .color(chrome.accent),
                        );
                    } else if ui
                        .add_sized(egui::vec2(160.0, 32.0), egui::Button::new("Open video…"))
                        .clicked()
                    {
                        clicked_open = true;
                    }
                    if let Some(err) = open_error {
                        ui.add_space(10.0);
                        ui.colored_label(palette::status_color(dark_mode, StatusKind::Error), err);
                    }
                });
            });
    });
    clicked_open
}

pub(super) fn image_px_to_screen(
    image_rect: egui::Rect,
    image_native_size: egui::Vec2,
    px: tracker_core::Point,
) -> Option<egui::Pos2> {
    if image_native_size.x <= 0.0 || image_native_size.y <= 0.0 {
        return None;
    }
    let scale_x = image_rect.width() / image_native_size.x;
    let scale_y = image_rect.height() / image_native_size.y;
    Some(image_rect.min + egui::Vec2::new(px.x as f32 * scale_x, px.y as f32 * scale_y))
}

fn draw_calibration_pending_point(
    painter: &egui::Painter,
    image_rect: egui::Rect,
    image_native_size: egui::Vec2,
    point_px: tracker_core::Point,
) {
    if let Some(screen) = image_px_to_screen(image_rect, image_native_size, point_px) {
        let color = egui::Color32::from_rgb(60, 160, 255);
        painter.circle_filled(screen, 4.0, color);
    }
}

fn draw_calibration_segment(
    painter: &egui::Painter,
    image_rect: egui::Rect,
    image_native_size: egui::Vec2,
    a_px: tracker_core::Point,
    b_px: tracker_core::Point,
) {
    let (Some(a), Some(b)) = (
        image_px_to_screen(image_rect, image_native_size, a_px),
        image_px_to_screen(image_rect, image_native_size, b_px),
    ) else {
        return;
    };
    let color = egui::Color32::from_rgb(60, 160, 255);
    let stroke = egui::Stroke::new(2.0_f32, color);
    painter.line_segment([a, b], stroke);
    painter.circle_filled(a, 4.0, color);
    painter.circle_filled(b, 4.0, color);
}

#[cfg(test)]
mod tests {
    use super::super::proposal_marker::label_anchor;
    use super::*;

    fn panel() -> egui::Rect {
        egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(400.0, 700.0))
    }

    #[test]
    fn label_stays_right_when_there_is_room() {
        let a = label_anchor(
            egui::pos2(100.0, 300.0),
            20.0,
            egui::vec2(120.0, 14.0),
            panel(),
        );
        assert_eq!(a, egui::pos2(128.0, 300.0));
    }

    #[test]
    fn label_flips_left_near_the_right_edge() {
        let center = egui::pos2(370.0, 300.0);
        let a = label_anchor(center, 20.0, egui::vec2(120.0, 14.0), panel());
        assert!(
            a.x + 120.0 <= center.x - 20.0,
            "label ends left of the ring"
        );
    }

    #[test]
    fn the_label_never_covers_the_ring_or_its_crosshair() {
        // Too wide for either side of the ring, at the edges and the middle.
        let size = egui::vec2(350.0, 30.0);
        for center in [
            egui::pos2(390.0, 300.0),
            egui::pos2(10.0, 300.0),
            egui::pos2(200.0, 10.0),
            egui::pos2(200.0, 690.0),
        ] {
            let a = label_anchor(center, 20.0, size, panel());
            let label = egui::Align2::LEFT_CENTER.anchor_size(a, size);
            let ring = egui::Rect::from_center_size(center, egui::vec2(40.0, 40.0));
            assert!(!label.intersects(ring), "{center:?}: {label:?}");
            assert!(panel().contains_rect(label), "{center:?}: {label:?}");
        }
    }

    #[test]
    fn label_stays_inside_the_panel_rect() {
        let size = egui::vec2(120.0, 14.0);
        for cx in [0.0f32, 5.0, 60.0, 200.0, 340.0, 380.0, 400.0] {
            let a = label_anchor(egui::pos2(cx, 300.0), 20.0, size, panel());
            assert!(a.x - LABEL_PAD >= panel().left(), "cx {cx}: {a:?}");
            assert!(
                a.x + size.x + LABEL_PAD <= panel().right(),
                "cx {cx}: {a:?}"
            );
        }
    }
}
