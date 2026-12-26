//! The strip above the video with the four steps of the work. Its height
//! never changes, so that nothing it says moves the picture under the
//! person's pointer.

use eframe::egui::{self, Color32, Stroke, Vec2};

use super::{steps, symbols, Guidance, Kind, Step, StepState};
use crate::app::palette::{self, ChromePalette};
use crate::app::TrackerApp;

const HEIGHT: f32 = 40.0;
const PILL_HEIGHT: f32 = 28.0;
const CIRCLE: f32 = 20.0;

pub(in crate::app) fn show(ctx: &egui::Context, app: &TrackerApp, card: &Guidance) {
    let steps = steps(app, card);
    let dark = ctx.style().visuals.dark_mode;
    let chrome = palette::chrome_palette(dark);
    let frame = egui::Frame::default()
        .fill(chrome.hint_bg)
        .inner_margin(egui::Margin::symmetric(10.0, 0.0))
        .stroke(Stroke::new(1.0f32, chrome.border));
    egui::TopBottomPanel::top("step_strip")
        .frame(frame)
        .show_separator_line(false)
        .exact_height(HEIGHT)
        .show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                for (number, step) in (1..).zip(&steps) {
                    if number > 1 {
                        joint(ui, &chrome);
                    }
                    pill(ui, number, step, &chrome);
                }
            });
        });
}

fn joint(ui: &mut egui::Ui, chrome: &ChromePalette) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(16.0, 1.0), egui::Sense::hover());
    let line = Stroke::new(1.0f32, chrome.button_border);
    ui.painter().hline(rect.x_range(), rect.center().y, line);
}

fn pill(ui: &mut egui::Ui, number: usize, step: &Step, chrome: &ChromePalette) {
    let dark = ui.visuals().dark_mode;
    let (text, fill, border) = match step.state {
        StepState::Current(kind) => {
            let colors = palette::card_colors(dark, kind);
            (colors.text, colors.ground, colors.line)
        }
        StepState::Done => (
            ui.visuals().text_color(),
            Color32::TRANSPARENT,
            Color32::TRANSPARENT,
        ),
        StepState::Todo | StepState::Skipped => {
            (chrome.hint_text, Color32::TRANSPARENT, Color32::TRANSPARENT)
        }
    };
    let font = egui::FontId::proportional(13.5);
    let label = ui
        .painter()
        .layout_no_wrap(step.label.to_string(), font, text);
    let width = 6.0 + CIRCLE + 6.0 + label.size().x + 12.0;
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(width, PILL_HEIGHT), egui::Sense::hover());
    response.widget_info(|| {
        let said = format!("{number}. {}: {}", step.label, said(step.state));
        egui::WidgetInfo::labeled(egui::WidgetType::Label, true, said)
    });
    let painter = ui.painter();
    painter.rect(rect, PILL_HEIGHT / 2.0, fill, Stroke::new(1.0f32, border));
    let center = rect.left_center() + Vec2::new(6.0 + CIRCLE / 2.0, 0.0);
    let radius = CIRCLE / 2.0;
    match step.state {
        StepState::Done => {
            let done = palette::card_colors(dark, Kind::Done);
            painter.circle_filled(center, radius, done.ground);
            symbols::check_mark(painter, center, done.text);
        }
        StepState::Current(kind) => {
            painter.circle_filled(center, radius, text);
            let sign = match kind {
                Kind::CheckThis | Kind::Stopped => "!".to_string(),
                Kind::YourTurn | Kind::Working | Kind::Done => number.to_string(),
            };
            symbols::in_circle(painter, center, &sign, fill);
        }
        StepState::Todo | StepState::Skipped => {
            painter.circle_stroke(center, radius - 0.5, Stroke::new(1.0f32, text));
            symbols::in_circle(painter, center, &number.to_string(), text);
        }
    }
    let at = center + Vec2::new(radius + 6.0, -label.size().y / 2.0);
    painter.galley(at, label, text);
}

fn said(state: StepState) -> &'static str {
    match state {
        StepState::Todo => "to do",
        StepState::Current(kind) => kind.word(),
        StepState::Done => "done",
        StepState::Skipped => "skipped",
    }
}
