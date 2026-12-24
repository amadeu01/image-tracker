//! Every symbol the UI shows must exist in the font that draws it: egui's
//! built-in fonts paint an empty square for the ones they lack.

use std::path::{Path, PathBuf};

use eframe::egui;

use super::*;
use crate::tracking::{LivePhase, LiveSummary, TrackingMessage, TrackingRunState};

/// Adds to `missing` every character of `shape`'s text that the section's own
/// font cannot draw.
fn undrawable(ctx: &egui::Context, shape: &egui::Shape, missing: &mut Vec<String>) {
    match shape {
        egui::Shape::Text(t) => {
            let job = &t.galley.job;
            for section in &job.sections {
                let font = &section.format.font_id;
                for c in job.text[section.byte_range.clone()].chars() {
                    if !c.is_control() && !ctx.fonts(|f| f.has_glyph(font, c)) {
                        missing.push(format!("U+{:04X} in {:?}", c as u32, job.text));
                    }
                }
            }
        }
        egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| undrawable(ctx, s, missing)),
        _ => {}
    }
}

/// Draws every panel on a window tall enough that nothing is scrolled away.
fn check_panels(ctx: &egui::Context, app: &mut TrackerApp, missing: &mut Vec<String>) {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 3000.0),
        )),
        ..Default::default()
    };
    // Panels settle their size over the first frames.
    for _ in 0..3 {
        let out = ctx.run(input.clone(), |ctx| {
            toolbar::show(ctx, app);
            let card = guidance::guidance(app);
            guidance::step_strip::show(ctx, app, &card);
            bottom_bar::show_status_bar(ctx, app.state.as_ref(), None);
            bottom_bar::show_scrub_bar(ctx, app.state.as_mut());
            thumbnail_panel::show(ctx, app);
            side_panel::show(ctx, app, &card);
            video_panel::show(app, ctx);
        });
        for s in &out.shapes {
            undrawable(ctx, &s.shape, missing);
        }
    }
}

fn app_with_video(ctx: &egui::Context) -> TrackerApp {
    let meta = VideoMetadata {
        width: 576,
        height: 1024,
        fps_num: 30,
        fps_den: 1,
        frame_count: Some(300),
        rotation: None,
    };
    let mut app = TrackerApp::empty();
    app.state = Some(AppState::new(PathBuf::from("squat.mp4"), meta));
    let img = egui::ColorImage::new([576, 1024], egui::Color32::DARK_GRAY);
    app.texture = Some(ctx.load_texture("current-frame", img, egui::TextureOptions::LINEAR));
    app.texture_frame = Some(0);
    let (_, messages) = std::sync::mpsc::channel();
    app.thumbnails = Some(thumbnail_worker::ThumbnailHandle {
        frame_indices: vec![0, 150],
        messages,
    });
    app.thumbnail_textures = vec![None; 2];
    app
}

fn two_reps() -> tracker_core::BarPath {
    let timebase = tracker_core::Timebase::new(30, 1).unwrap();
    let mut samples = Vec::new();
    for frame in 0..60u64 {
        let phase = frame % 30;
        let y = if phase <= 10 {
            phase * 10
        } else {
            20u64.saturating_sub(phase) * 10
        };
        samples.push(tracker_core::Sample {
            frame_index: frame,
            position: tracker_core::Point::new(200.0, y as f64),
            source: tracker_core::Source::Tracked,
            confidence: None,
        });
    }
    tracker_core::BarPath::new(&samples, &[], timebase, 0)
}

#[test]
fn the_panels_show_no_symbol_their_font_cannot_draw() {
    let ctx = egui::Context::default();
    let mut missing = Vec::new();

    check_panels(&ctx, &mut TrackerApp::empty(), &mut missing);

    let mut app = app_with_video(&ctx);
    check_panels(&ctx, &mut app, &mut missing);
    app.filmstrip_override = Some(false);
    check_panels(&ctx, &mut app, &mut missing);

    // A running track, once in each phase of a rep.
    let state = app.state.as_mut().unwrap();
    state.toggle_placing_seed();
    state.place_seed(tracker_core::Point::new(200.0, 300.0));
    state.set_display_mode(DisplayMode::Live);
    *state.tracking_run_mut() = TrackingRunState::started();
    state.tracking_run_mut().apply(TrackingMessage::Progress {
        video_frame_index: 0,
        position: tracker_core::Point::new(200.0, 300.0),
        source: tracker_core::Source::Tracked,
        state: tracker_core::SessionState::Tracking,
    });
    for phase in [
        LivePhase::Idle,
        LivePhase::Eccentric,
        LivePhase::Bottom,
        LivePhase::Concentric,
    ] {
        app.state.as_mut().unwrap().live_summary = Some(LiveSummary {
            completed_reps: 2,
            rep_means: vec![100.0, 80.0],
            rep_losses: vec![None, Some(20.0)],
            current_velocity: Some(90.0),
            current_phase: phase,
            calibrated: false,
        });
        check_panels(&ctx, &mut app, &mut missing);
    }

    // A finished run.
    let state = app.state.as_mut().unwrap();
    state.set_display_mode(DisplayMode::Results);
    let path = two_reps();
    *state.bar_path_mut() = Some(path.clone());
    *state.results_mut() = Some(state::SessionResults::build(path, None, 0));
    check_panels(&ctx, &mut app, &mut missing);

    missing.sort();
    missing.dedup();
    assert!(missing.is_empty(), "empty squares:\n{}", missing.join("\n"));
}

fn rust_files(dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, files);
        } else if path.extension().is_some_and(|e| e == "rs") {
            files.push(path);
        }
    }
}

/// `line` without its `//` comment.
fn code_of(line: &str) -> &str {
    let mut in_string = false;
    let mut chars = line.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' if in_string => {
                chars.next();
            }
            '"' => in_string = !in_string,
            '/' if !in_string && chars.peek().is_some_and(|&(_, next)| next == '/') => {
                return &line[..i];
            }
            _ => {}
        }
    }
    line
}

/// The characters written as `\u{..}` escapes in `code`.
fn escaped_chars(code: &str) -> impl Iterator<Item = char> + '_ {
    code.split("\\u{").skip(1).filter_map(|rest| {
        let hex = rest.split('}').next()?;
        char::from_u32(u32::from_str_radix(hex, 16).ok()?)
    })
}

/// Tooltips, opened sections and rare states never reach the shapes above,
/// so this reads the UI's own source. Code is ASCII apart from its literals,
/// and each of those must be drawable by the proportional font, which is the
/// one that draws them unless a widget asks for monospace.
#[test]
fn no_string_in_the_ui_source_has_a_symbol_the_ui_font_lacks() {
    let ctx = egui::Context::default();
    let _ = ctx.run(Default::default(), |_| {});
    let font = egui::FontId::proportional(14.0);
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = vec![src.join("tracking/state.rs")];
    rust_files(&src.join("app"), &mut files);

    let mut missing = Vec::new();
    for file in files {
        if file.ends_with("symbol_tests.rs") {
            continue;
        }
        let source = std::fs::read_to_string(&file).unwrap();
        let shipped = source.lines().take_while(|l| !l.starts_with("mod tests"));
        for (number, line) in shipped.enumerate() {
            let code = code_of(line);
            for c in code.chars().chain(escaped_chars(code)) {
                if !c.is_ascii() && !ctx.fonts(|f| f.has_glyph(&font, c)) {
                    let name = file.strip_prefix(&src).unwrap().display();
                    missing.push(format!("{name}:{}: U+{:04X}", number + 1, c as u32));
                }
            }
        }
    }
    missing.sort();
    assert!(missing.is_empty(), "empty squares:\n{}", missing.join("\n"));
}
