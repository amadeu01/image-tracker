//! Side panel (task 7.2): the right-hand space next to the video, previously
//! empty. The card that says what to do comes first (`guidance/card.rs`).
//! Folded under "Technical details" at the end:
//!
//! - **Status**: grouped video/seed/calibration/tracking key-value rows —
//!   the detail that used to be crammed into the single bottom status line.
//! - **Events**: the last few `AppEvent`s from `AppState`'s ring buffer,
//!   mirroring the `tracing` breadcrumbs already written to the log file.
//!
//! Rendering is thin by design: every value shown here is read straight off
//! `AppState`/`TrackingRunState`; the interesting logic (the event ring
//! buffer) lives in `state.rs` and is unit-tested there.

use eframe::egui;

use super::guidance::{self, Guidance, GuidanceAction};
use super::live_panel;
use super::palette::{self, LossSeverity, StatusKind};
use super::results::{self, headline_card, rep_table, velocity_chart};
use super::state::{AppState, DisplayMode, EventLevel, ResultsQuality, SessionResults};
use super::TrackerApp;

/// Widened 320 → 460 in task 13.7 to match the design mock's fixed 460px
/// right column (13.3 had already widened 260 → 320 for the rep table);
/// the panel stays user-resizable.
const PANEL_WIDTH: f32 = 460.0;

/// Metrics education copy, split out to `app/results/education.rs` in task
/// 20.1 alongside the rep table/velocity chart it annotates. Re-exported
/// under this name so `side_panel::education` keeps working as a path (the
/// module's own tests, and anything future that reaches for it here, don't
/// need to know it physically lives in `results::education` now).
pub use results::education;

/// Card chrome for one side-panel section (task 13.7, the design's
/// `#1f1f24` / `#2c2c31` / radius-6 / 14px-padding cards): every section
/// (lift, results, settings, details) renders inside one of these
/// on the darker `side_bg` panel, instead of 12.x's bare
/// separator-delimited stack.
pub(super) fn section_card<R>(
    ui: &mut egui::Ui,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let chrome = palette::chrome_palette(ui.visuals().dark_mode);
    egui::Frame::none()
        .fill(chrome.panel_bg)
        .stroke(egui::Stroke::new(1.0f32, chrome.border))
        .rounding(6.0)
        .inner_margin(egui::Margin::same(14.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add_contents(ui)
        })
        .inner
}

/// Section-header typography (task 13.1): the design specifies uppercase,
/// small (~11px), letter-spaced labels rather than egui's default
/// `heading()` (large, proportionally-weighted). egui has no letter-spacing
/// primitive, so the ~11px tracking is approximated by joining the
/// uppercased characters with a thin space (U+2009) — close enough to the
/// design's "spaced out capitals" look without needing custom font shaping
/// (the design notes explicitly say default fonts are fine for now). Color
/// is the existing muted `StatusKind::Neutral` (not the new chrome accent)
/// so labels read as quiet section dividers, not clickable/emphasized text.
pub(super) fn section_label_inline(ui: &mut egui::Ui, text: &str) {
    let spaced = text
        .to_uppercase()
        .chars()
        .map(|c| c.to_string())
        .collect::<Vec<_>>()
        .join("\u{2009}");
    let color = palette::status_color(ui.visuals().dark_mode, StatusKind::Neutral);
    ui.add(
        egui::Label::new(egui::RichText::new(spaced).size(11.0).color(color).strong()).truncate(),
    );
}

pub(super) fn section_label(ui: &mut egui::Ui, text: &str) {
    section_label_inline(ui, text);
    ui.add_space(2.0);
}

/// Draws the panel with `card` at its top and returns what was asked for with
/// that.
pub fn show(ctx: &egui::Context, app: &mut TrackerApp, card: &Guidance) -> Vec<GuidanceAction> {
    let mut asked = Vec::new();
    let chrome = palette::chrome_palette(ctx.style().visuals.dark_mode);
    // Cap the width so no overflowing widget can make the panel swallow the
    // video canvas (egui's resizable SidePanel adopts its content width) and
    // always preserve at least ~360px (or half the window) for the video.
    let screen_w = ctx.screen_rect().width();
    let max_width = (screen_w * 0.5)
        .min((screen_w - 360.0).max(280.0))
        .max(280.0);
    let default_width = PANEL_WIDTH.min(max_width);
    egui::SidePanel::right("side_panel")
        .default_width(default_width)
        .width_range(280.0..=max_width)
        .resizable(true)
        .frame(
            egui::Frame::default()
                .fill(chrome.side_bg)
                .inner_margin(egui::Margin::same(14.0)),
        )
        .show(ctx, |ui| {
            let mut scroll = egui::ScrollArea::vertical();
            if app.has_a_new_problem(card) {
                // Wherever the person has scrolled to, they get to see it.
                scroll = scroll.vertical_scroll_offset(0.0);
            }
            scroll.show(ui, |ui| {
                asked = guidance::card::show(ui, card, &|action| app.why_it_waits(action));
                let Some(state) = app.state.as_mut() else {
                    return;
                };
                ui.add_space(12.0);
                super::lift_control::card(ui, state, card.asks_for_the_lift());
                ui.add_space(12.0);
                match state.display_mode() {
                    DisplayMode::Live => live_panel::show_side_panel(ui, state),
                    DisplayMode::Results => {
                        if state.results().is_some() {
                            section_card(ui, |ui| results_section(ui, state));
                            ui.add_space(12.0);
                        }
                        section_card(ui, |ui| {
                            super::settings_section::tracking_settings_section(ui, state)
                        });
                    }
                }
                ui.add_space(12.0);
                technical_details(ui, state);
            });
        });
    asked
}

/// What someone looking into a problem wants to know, folded.
fn technical_details(ui: &mut egui::Ui, state: &AppState) {
    section_card(ui, |ui| {
        let color = palette::status_color(ui.visuals().dark_mode, StatusKind::Neutral);
        egui::CollapsingHeader::new(egui::RichText::new("Technical details").color(color))
            .id_salt("technical_details")
            .show(ui, |ui| {
                ui.add_space(4.0);
                section_label(ui, "Status");
                status_section_body(ui, state);
                ui.add_space(12.0);
                section_label(ui, "Events");
                events_section_body(ui, state);
            });
    });
}

#[expect(
    clippy::too_many_lines,
    reason = "longer than the limit when the rule arrived; split in a later change"
)]
fn status_section_body(ui: &mut egui::Ui, state: &AppState) {
    ui.label(egui::RichText::new("Video").strong());
    let name = state
        .video_path()
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| state.video_path().display().to_string());
    kv_row(ui, "file", &name);
    kv_row(
        ui,
        "frame",
        &format!(
            "{} / {}",
            state.current_frame(),
            state.metadata().frame_count.unwrap_or(0).saturating_sub(1)
        ),
    );
    kv_row(
        ui,
        "fps",
        &format!("{}/{}", state.metadata().fps_num, state.metadata().fps_den),
    );

    ui.add_space(6.0);
    ui.label(egui::RichText::new("Seed").strong());
    match state.seed() {
        Some(seed) => {
            kv_row(
                ui,
                "position",
                &format!(
                    "({:.1}, {:.1}) @ frame {}",
                    seed.position.x, seed.position.y, seed.frame_index
                ),
            );
            let suggestion = match state.suggested_tracker() {
                Some(tracker_core::TrackerKind::Color) => "Color",
                Some(tracker_core::TrackerKind::Template) => "Template",
                None => "—",
            };
            kv_row(ui, "suggested tracker", suggestion);
        }
        None => kv_row(ui, "position", "not placed"),
    }

    ui.add_space(6.0);
    ui.label(egui::RichText::new("Calibration").strong());
    match state.calibration() {
        Some(cal) => kv_row(ui, "scale", &format!("{:.1} px/m", cal.px_per_meter())),
        None => kv_row(ui, "scale", "not set"),
    }

    ui.add_space(6.0);
    ui.label(egui::RichText::new("Tracking").strong());
    let run = &state.tracking_run();
    let is_error = run.error.is_some();
    let is_paused = state.is_awaiting_reseed();
    let is_searching = run.is_searching();
    let is_done = !run.running && run.bar_path.is_some();
    let dark_mode = ui.visuals().dark_mode;
    let (state_label, color) = if is_error {
        ("error", palette::status_color(dark_mode, StatusKind::Error))
    } else if is_done {
        (
            "complete",
            palette::status_color(dark_mode, StatusKind::Success),
        )
    } else if is_paused {
        (
            "paused — reseed needed",
            palette::status_color(dark_mode, StatusKind::Warn),
        )
    } else if is_searching {
        (
            "object lost — searching…",
            palette::status_color(dark_mode, StatusKind::Neutral),
        )
    } else if run.running {
        (
            "tracking",
            palette::status_color(dark_mode, StatusKind::Success),
        )
    } else {
        (
            "idle",
            palette::status_color(dark_mode, StatusKind::Neutral),
        )
    };
    kv_row_colored(ui, "state", state_label, color);
    if let Some(e) = &run.error {
        kv_row_colored(
            ui,
            "last error",
            e,
            palette::status_color(dark_mode, StatusKind::Error),
        );
    }
    kv_row(ui, "frames processed", &run.frames_processed.to_string());
    kv_row(ui, "gaps", &run.gap_count.to_string());
    if let Some(pos) = run.last_position {
        kv_row(
            ui,
            "last position",
            &format!("({:.1}, {:.1})", pos.x, pos.y),
        );
    }
    // Task 10.8: live rep counter, recomputed every ~30 processed frames
    // from the partial path (`AppState::poll_tracking`). Shown only while
    // a run is active and at least one recompute has succeeded — before
    // that there's nothing honest to say yet, so the row is omitted rather
    // than showing a misleading "0".
    if run.running {
        if let Some(count) = state.live_reps() {
            kv_row(ui, "reps so far", &count.to_string());
        }
    }
}

/// Results section (task 10.3, headline cards + stop-set banner + loss
/// column added 13.5), shown only once a run has finished
/// (`state.results().is_some()`, the Review step): the headline cards, a
/// "Stop set recommended" banner, a per-rep depth/peak/mean/loss table and
/// chart, and a quality line (gaps/interpolated%/reseeds). What is wrong with
/// the results is said by the card at the top of the panel.
fn results_section(ui: &mut egui::Ui, state: &mut AppState) {
    let Some(results) = state.results() else {
        return;
    };
    section_label(ui, "Results");
    if results.velocity.is_ok() {
        let threshold = state.settings().stop_threshold_pct;
        headline_cards(ui, results, threshold);
        stop_set_note(ui, results, threshold);
        ui.add_space(6.0);
        rep_table(ui, state);
        ui.add_space(6.0);
        velocity_chart(ui, state);
    }

    ui.add_space(6.0);
    // Re-borrowed (`ResultsQuality` is `Copy`) rather than reusing the
    // `results` binding from above: `rep_table` needed `&mut state`.
    let q = state.results().map(|r| r.quality).unwrap_or_default();
    quality_rows(ui, &q);
    files_section(ui, state);
}

/// REPS / SET TIME / VEL. LOSS, per the design.
fn headline_cards(ui: &mut egui::Ui, results: &SessionResults, threshold: f64) {
    let dark_mode = ui.visuals().dark_mode;
    let max_loss = results
        .loss_percent
        .iter()
        .flatten()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max);
    let set_time = results
        .set_duration_seconds()
        .map(|s| format!("{s:.1}s"))
        .unwrap_or_else(|| "—".to_string());
    let (loss_text, loss_color) = if max_loss.is_finite() {
        let severity = palette::loss_severity(max_loss, threshold);
        (
            palette::format_velocity_loss(max_loss),
            Some(palette::loss_severity_color(dark_mode, severity)),
        )
    } else {
        ("—".to_string(), None)
    };
    let reps_text = results.reps.len().to_string();
    ui.columns(3, |cols| {
        headline_card(&mut cols[0], "REPS", reps_text, None, education::TIP_REPS);
        headline_card(
            &mut cols[1],
            "SET TIME",
            set_time,
            None,
            education::TIP_SET_TIME,
        );
        headline_card(
            &mut cols[2],
            "VEL. LOSS",
            loss_text,
            loss_color,
            education::TIP_VEL_LOSS,
        );
    });
}

/// Said once any rep's loss reached the person's limit.
fn stop_set_note(ui: &mut egui::Ui, results: &SessionResults, threshold: f64) {
    let Some(stop) = results.stop_set_evaluation(threshold) else {
        return;
    };
    ui.add_space(6.0);
    let over_color = palette::loss_severity_color(ui.visuals().dark_mode, LossSeverity::Over);
    egui::Frame::none()
        .fill(over_color.linear_multiply(0.15))
        .stroke(egui::Stroke::new(1.0f32, over_color))
        .rounding(6.0)
        .inner_margin(egui::Margin::symmetric(10.0, 8.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.vertical(|ui| {
                ui.label(
                    egui::RichText::new("Stop set recommended")
                        .strong()
                        .color(over_color),
                );
                ui.label(
                    egui::RichText::new(format!(
                        "Velocity loss reached {:.1}% — over your {} threshold at rep {}.",
                        stop.loss,
                        palette::format_threshold(threshold),
                        stop.rep_index + 1
                    ))
                    .small(),
                );
            });
        });
}

fn quality_rows(ui: &mut egui::Ui, q: &ResultsQuality) {
    ui.label(egui::RichText::new("Quality").strong());
    kv_row(ui, "gaps", &q.gap_count.to_string());
    kv_row(ui, "reseeds", &q.reseed_count.to_string());
    let interp_color = if q.interpolated_percent() > 20.0 {
        palette::status_color(ui.visuals().dark_mode, StatusKind::Warn)
    } else {
        ui.visuals().text_color()
    };
    ui.horizontal(|ui| {
        ui.weak("interpolated:");
        ui.colored_label(
            interp_color,
            format!(
                "{}/{} ({:.1}%)",
                q.interpolated_points,
                q.total_points,
                q.interpolated_percent()
            ),
        );
    });
}

/// "Files" list (task 12.6): every export written this session, kept
/// visible in the Results section rather than only flashing through the
/// events feed once — the user question this answers is literally "how do
/// I know from the UI the JSON/CSV was generated?" (PLAN.md 12.6). Each row
/// shows the filename (full path on hover), a copy-path button, and an
/// "open folder" button; a folder-open failure surfaces as an event rather
/// than panicking (`open_containing_folder`'s doc comment).
fn files_section(ui: &mut egui::Ui, state: &mut AppState) {
    if state.exported_files().is_empty() && !state.is_exporting() {
        return;
    }
    let dark_mode = ui.visuals().dark_mode;
    ui.add_space(6.0);
    ui.label(egui::RichText::new("Files").strong());
    if let Some(kind) = state.exporting_kind() {
        let label = match kind {
            super::state::ExportKind::Auto => "Exporting CSV / JSON / overlay video…",
            super::state::ExportKind::RepClips => "Exporting rep clips…",
            super::state::ExportKind::DataRewrite => "Rewriting CSV / JSON…",
        };
        ui.horizontal(|ui| {
            ui.spinner();
            ui.colored_label(palette::status_color(dark_mode, StatusKind::Info), label);
        });
    }
    for path in state.exported_files() {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| path.display().to_string());
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .small_button("Open folder")
                    .on_hover_text("open the containing folder in the system file manager")
                    .clicked()
                {
                    open_containing_folder(path);
                }
                if ui
                    .small_button("Copy path")
                    .on_hover_text("copy the full path to the clipboard")
                    .clicked()
                {
                    ui.output_mut(|o| o.copied_text = path.display().to_string());
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(&name).truncate())
                        .on_hover_text(path.display().to_string());
                });
            });
        });
    }
}

/// Encodes an absolute filesystem path into an RFC 3986 `file://` URI so
/// spaces, commas, `#`, `%`, etc. never break `dbus-send` `array:string:` or
/// file-manager URI parsing.
#[cfg(any(test, not(any(target_os = "macos", target_os = "windows"))))]
fn path_to_file_uri(path: &std::path::Path) -> String {
    let raw = path.to_string_lossy();
    let mut out = String::with_capacity(7 + raw.len());
    out.push_str("file://");
    for byte in raw.bytes() {
        let unreserved =
            byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'_' | b'.' | b'~');
        if unreserved {
            out.push(byte as char);
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// Reveals `path` in the OS file manager on a short-lived background thread so
/// `canonicalize()` and child process reaping never touch the UI thread
/// (`docs/gui-threading.md`):
/// - macOS: `open -R <file>` highlights the exact file in Finder.
/// - Linux: tries `org.freedesktop.FileManager1.ShowItems` via `dbus-send
///   --print-reply`, falling back to `xdg-open <dir>` whenever D-Bus or
///   `FileManager1` is unavailable or returns non-zero.
/// - Windows: `explorer <dir>`.
pub(super) fn open_containing_folder(path: &std::path::Path) {
    let path = path.to_path_buf();
    std::thread::spawn(move || {
        let dir = path.parent().unwrap_or(&path).to_path_buf();

        #[cfg(target_os = "macos")]
        let status = std::process::Command::new("open")
            .arg("-R")
            .arg(&path)
            .status();

        #[cfg(target_os = "windows")]
        let status = std::process::Command::new("explorer").arg(&dir).status();

        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let status = {
            let abs = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            let uri = path_to_file_uri(&abs);
            let dbus_ok = std::process::Command::new("dbus-send")
                .args([
                    "--session",
                    "--print-reply",
                    "--dest=org.freedesktop.FileManager1",
                    "/org/freedesktop/FileManager1",
                    "org.freedesktop.FileManager1.ShowItems",
                    &format!("array:string:{uri}"),
                    "string:",
                ])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            if dbus_ok {
                Ok(std::process::ExitStatus::default())
            } else {
                std::process::Command::new("xdg-open").arg(&dir).status()
            }
        };

        if let Err(e) = status {
            tracing::warn!(dir = %dir.display(), error = %e, "failed to open containing folder");
        }
    });
}

fn events_section_body(ui: &mut egui::Ui, state: &AppState) {
    if state.events().is_empty() {
        ui.weak("(none yet)");
        return;
    }
    let dark_mode = ui.visuals().dark_mode;
    for event in state.events().iter().rev() {
        let color = match event.level {
            EventLevel::Error => palette::status_color(dark_mode, StatusKind::Error),
            EventLevel::Warn => palette::status_color(dark_mode, StatusKind::Warn),
            EventLevel::Info => ui.visuals().text_color(),
        };
        ui.horizontal_top(|ui| {
            ui.weak(format!("+{:>6.1}s", event.elapsed_secs));
            ui.add(egui::Label::new(egui::RichText::new(&event.message).color(color)).wrap());
        });
    }
}

fn kv_row(ui: &mut egui::Ui, key: &str, value: &str) {
    ui.horizontal_top(|ui| {
        ui.weak(format!("{key}:"));
        ui.add(egui::Label::new(value).wrap());
    });
}

fn kv_row_colored(ui: &mut egui::Ui, key: &str, value: &str, color: egui::Color32) {
    ui.horizontal_top(|ui| {
        ui.weak(format!("{key}:"));
        ui.add(egui::Label::new(egui::RichText::new(value).color(color)).wrap());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_to_file_uri_percent_encodes_spaces_and_commas() {
        let uri = path_to_file_uri(std::path::Path::new("/tmp/WhatsApp Video, 100% #1.mp4"));
        assert_eq!(uri, "file:///tmp/WhatsApp%20Video%2C%20100%25%20%231.mp4");
    }
}
