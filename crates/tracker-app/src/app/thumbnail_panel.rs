//! Timeline thumbnail strip (task 10.6): ~20 sampled-frame thumbnails
//! rendered above the scrub bar, decoded once per video by
//! `thumbnail_worker` and progressively uploaded as textures by
//! `TrackerApp::poll_thumbnails`. Clicking a thumbnail jumps to its frame; a
//! highlighted border marks whichever thumbnail is closest to the current
//! frame. Hidden entirely with no video loaded (10.5's empty state).

use eframe::egui;

use super::icons::{self, Icon};
use super::palette;
use super::TrackerApp;
use crate::thumbnail_strip::{self, THUMBNAIL_HEIGHT};

pub fn show(ctx: &egui::Context, app: &mut TrackerApp) {
    if app.state.is_none() {
        return; // empty state (10.5): no video, nothing to show
    }
    // Cloned up front so the rest of this function can borrow `app` mutably
    // (for texture uploads and jump-to-frame clicks) without also holding a
    // live borrow of `app.thumbnails`.
    let Some(frame_indices) = app.thumbnails.as_ref().map(|h| h.frame_indices.clone()) else {
        return;
    };
    if frame_indices.is_empty() {
        return;
    }
    let current_frame = app.state.as_ref().map(|s| s.current_frame).unwrap_or(0);
    let highlighted = thumbnail_strip::nearest_slot(&frame_indices, current_frame);
    let placeholder_width = app
        .state
        .as_ref()
        .map(|s| {
            let w = s.metadata.display_width().max(1) as f32;
            let h = s.metadata.display_height().max(1) as f32;
            (THUMBNAIL_HEIGHT as f32 * (w / h)).clamp(24.0, 120.0)
        })
        .unwrap_or(THUMBNAIL_HEIGHT as f32 * 16.0 / 9.0);

    // Task 13.7: once results exist the rep-segment scrub is the primary
    // navigation (per the design, which dropped the filmstrip entirely), so
    // the strip defaults to collapsed then — but stays one click away via
    // the Filmstrip toggle below, and stays open by default pre-tracking.
    let has_results = app
        .state
        .as_ref()
        .map(|s| s.results.is_some())
        .unwrap_or(false);
    let open = app.filmstrip_override.unwrap_or(!has_results);
    let chrome = palette::chrome_palette(ctx.style().visuals.dark_mode);

    egui::TopBottomPanel::bottom("thumbnail_strip").show(ctx, |ui| {
        let label = if open {
            "Filmstrip ▾"
        } else {
            "Filmstrip ▸"
        };
        if icons::icon_label_button(ui, Icon::Filmstrip, Some(label), false)
            .on_hover_text(if open {
                "hide the thumbnail filmstrip"
            } else {
                "show the thumbnail filmstrip"
            })
            .clicked()
        {
            app.filmstrip_override = Some(!open);
        }
        if !open {
            return;
        }
        egui::ScrollArea::horizontal()
            .id_salt("filmstrip_scroll")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (slot, &frame_index) in frame_indices.iter().enumerate() {
                        let is_current = highlighted == Some(slot);
                        match &app.thumbnail_textures[slot] {
                            Some(tex) => {
                                let size = tex.size_vec2();
                                let response = ui
                                    .add(
                                        egui::ImageButton::new((tex.id(), size))
                                            .selected(is_current),
                                    )
                                    .on_hover_text(format!("jump to frame {frame_index}"));
                                if response.clicked() {
                                    if let Some(state) = app.state.as_mut() {
                                        let actively_tracking = state.is_tracking()
                                            && !state.is_paused()
                                            && state.tracking_run.session_state
                                                != Some(tracker_core::SessionState::NeedsReseed);
                                        if !actively_tracking {
                                            state.scrub_frame(frame_index as i64);
                                        }
                                    }
                                }
                            }
                            None => {
                                // Aspect-matched placeholder box for a thumbnail
                                // that hasn't arrived from the decode thread yet
                                // (U1.5: avoids layout jumps on portrait video).
                                let (rect, _response) = ui.allocate_exact_size(
                                    egui::vec2(placeholder_width, THUMBNAIL_HEIGHT as f32),
                                    egui::Sense::hover(),
                                );
                                ui.painter().rect(
                                    rect,
                                    2.0,
                                    chrome.button_bg,
                                    egui::Stroke::new(1.0f32, chrome.border),
                                );
                            }
                        }
                    }
                });
            });
    });
}
