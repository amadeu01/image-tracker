//! Draws the card at the top of the side panel.

use eframe::egui::{self, Color32, RichText};

use super::{symbols, Check, Guidance, GuidanceAction, Kind, Plate};
use crate::app::palette::{self, CardColors};
use crate::app::tab_focus::greyable;

const PADDING: f32 = 14.0;
/// Big enough to hit without aiming.
const BUTTON_HEIGHT: f32 = 30.0;
/// How long "Copied" stands in for "Copy command".
const COPIED_SECONDS: f64 = 2.0;

/// Says why a button cannot be pressed now, `None` for one that can.
type WhyItWaits<'a> = &'a dyn Fn(GuidanceAction) -> Option<&'static str>;

/// Draws `card` and returns what was asked for with it.
pub(in crate::app) fn show(
    ui: &mut egui::Ui,
    card: &Guidance,
    why_it_waits: WhyItWaits,
) -> Vec<GuidanceAction> {
    let dark = ui.visuals().dark_mode;
    let colors = palette::card_colors(dark, card.kind);
    let mut pressed = Vec::new();
    egui::Frame::none()
        .fill(palette::chrome_palette(dark).panel_bg)
        .stroke(egui::Stroke::new(1.0f32, colors.line))
        .rounding(6.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            header(ui, card.kind, &colors);
            egui::Frame::none()
                .inner_margin(egui::Margin::same(PADDING))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 8.0;
                    ui.set_width(ui.available_width());
                    // Sentences to read, not the grey of captions.
                    let text = palette::card_colors(dark, Kind::Working).text;
                    ui.visuals_mut().override_text_color = Some(text);
                    body(ui, card, &colors, why_it_waits, &mut pressed);
                });
        });
    pressed
}

/// The coloured strip that says in a word what the card is about.
fn header(ui: &mut egui::Ui, kind: Kind, colors: &CardColors) {
    let corners = egui::Rounding {
        nw: 6.0,
        ne: 6.0,
        sw: 0.0,
        se: 0.0,
    };
    egui::Frame::none()
        .fill(colors.ground)
        .rounding(corners)
        .inner_margin(egui::Margin::symmetric(PADDING, 7.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                symbols::show(ui, kind, colors.text);
                let word = RichText::new(kind.word()).color(colors.text).size(13.0);
                ui.label(word);
            });
        });
}

fn body(
    ui: &mut egui::Ui,
    card: &Guidance,
    colors: &CardColors,
    why_it_waits: WhyItWaits,
    pressed: &mut Vec<GuidanceAction>,
) {
    let strong = ui.visuals().strong_text_color();
    let wrapped = |ui: &mut egui::Ui, text: RichText| ui.add(egui::Label::new(text).wrap());
    wrapped(ui, RichText::new(&card.title).size(20.0).color(strong));
    if !card.text.is_empty() {
        wrapped(ui, RichText::new(&card.text).size(13.5));
    }
    files(ui, &card.files);
    if let Some(progress) = card.progress {
        ui.add(egui::ProgressBar::new(progress).desired_height(8.0));
    }
    if let Some(plate) = &card.plate {
        pressed.extend(plate_help(ui, plate));
    }
    for (number, step) in (1..).zip(&card.steps) {
        ui.horizontal_top(|ui| {
            symbols::numbered(ui, number, colors);
            ui.vertical(|ui| {
                // Beside the middle of the number.
                ui.add_space(2.0);
                ui.add(egui::Label::new(step).wrap());
            });
        });
    }
    if let Some(command) = card.command {
        command_to_copy(ui, command);
    }
    if !card.buttons.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for (i, (label, action)) in card.buttons.iter().enumerate() {
                let main = i == 0 && action.is_the_way_on(card.kind);
                if button(ui, label, main, why_it_waits(*action)) {
                    pressed.push(*action);
                }
            }
        });
    }
    technical_message(ui, &card.title, card.technical.as_deref());
    if !card.also.is_empty() {
        ui.separator();
        ui.label(RichText::new("Also check").color(strong));
    }
    for check in &card.also {
        pressed.extend(also(ui, check, why_it_waits));
    }
}

fn also(ui: &mut egui::Ui, check: &Check, why_it_waits: WhyItWaits) -> Option<GuidanceAction> {
    let colors = palette::card_colors(ui.visuals().dark_mode, Kind::CheckThis);
    let mut pressed = None;
    // Its height, so that the words stand in the middle beside the button.
    ui.spacing_mut().interact_size.y = BUTTON_HEIGHT;
    ui.horizontal_wrapped(|ui| {
        symbols::show(ui, Kind::CheckThis, colors.text);
        ui.label(&check.title);
        if let Some((label, action)) = &check.button {
            if button(ui, label, false, why_it_waits(*action)) {
                pressed = Some(*action);
            }
        }
    });
    files(ui, &check.files);
    technical_message(ui, &check.title, check.technical.as_deref());
    pressed
}

fn files(ui: &mut egui::Ui, names: &[String]) {
    if !names.is_empty() {
        ui.add(egui::Label::new(RichText::new(names.join("\n")).size(13.5)).wrap());
    }
}

/// Returns whether it was pressed.
fn button(ui: &mut egui::Ui, label: &str, main: bool, waits: Option<&str>) -> bool {
    let text = RichText::new(label).size(13.5);
    let button = if main {
        egui::Button::new(text.color(Color32::WHITE)).fill(palette::MAIN_BUTTON)
    } else {
        egui::Button::new(text)
    };
    let button = button
        .min_size(egui::vec2(0.0, BUTTON_HEIGHT))
        .wrap_mode(egui::TextWrapMode::Extend);
    let response = ui
        .scope(|ui| {
            ui.spacing_mut().button_padding.x = 11.0;
            greyable(ui, waits.is_none(), button)
        })
        .inner;
    match waits {
        Some(why) => response.on_disabled_hover_text(why).clicked(),
        None => response.clicked(),
    }
}

/// The raw error, folded: it is for someone who has to look into it.
fn technical_message(ui: &mut egui::Ui, title: &str, raw: Option<&str>) {
    let Some(raw) = raw else {
        return;
    };
    egui::CollapsingHeader::new(RichText::new("Technical message").size(12.0))
        .id_salt(("technical message", title))
        .show(ui, |ui| {
            let raw = RichText::new(raw).monospace().size(11.5);
            ui.add(egui::Label::new(raw).wrap());
        });
}

fn command_to_copy(ui: &mut egui::Ui, command: &str) {
    let chrome = palette::chrome_palette(ui.visuals().dark_mode);
    egui::Frame::none()
        .fill(chrome.side_bg)
        .stroke(egui::Stroke::new(1.0f32, chrome.border))
        .rounding(4.0)
        .inner_margin(egui::Margin::symmetric(10.0, 6.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().interact_size.y = BUTTON_HEIGHT;
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(command).monospace());
                let copied_at = ui.id().with("copied at");
                let now = ui.input(|i| i.time);
                let since = ui.data(|d| d.get_temp::<f64>(copied_at)).map(|t| now - t);
                let copied = since.is_some_and(|s| s < COPIED_SECONDS);
                let label = if copied { "Copied" } else { "Copy command" };
                if button(ui, label, false, None) {
                    ui.output_mut(|o| o.copied_text = command.to_string());
                    ui.data_mut(|d| d.insert_temp(copied_at, now));
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_secs_f64(COPIED_SECONDS));
                }
            });
        });
}

/// Where to click on the plate, and how big it is.
fn plate_help(ui: &mut egui::Ui, plate: &Plate) -> Option<GuidanceAction> {
    let mut typed = None;
    ui.horizontal_top(|ui| {
        symbols::plate(ui, plate.edges_clicked);
        ui.vertical(|ui| {
            ui.label("Plate size in metres");
            let mut meters = plate.meters;
            let field = egui::DragValue::new(&mut meters)
                .speed(0.001)
                .range(0.001..=10.0)
                .fixed_decimals(3)
                // Half-typed text such as "0" is not a size.
                .update_while_editing(false);
            if ui.add(field).changed() {
                typed = Some(GuidanceAction::PlateSize(meters));
            }
            let hint = "0.450 is a competition plate. Measure yours if you are not sure.";
            ui.add(egui::Label::new(RichText::new(hint).size(12.0)).wrap());
        });
    });
    typed
}
