//! egui app shell (task 2.3): open a video, show a frame, scrub through it.
//!
//! Wires `AppState` (pure domain/session state) to egui panels and off-thread
//! workers (`decode_worker`, `probe_worker`, `thumbnail_worker`, `tracking`,
//! `export_job`, `compare`) so `eframe::App::update` never blocks on IO or
//! subprocesses (`docs/gui-threading.md`).

mod banner;
mod bottom_bar;
mod icons;
mod live_panel;
mod palette;
mod results;
mod settings_section;
mod side_panel;
mod state;
mod theme;
mod thumbnail_panel;
mod toolbar;
mod video_panel;
mod viewport;

pub use state::{AppState, DisplayMode, Mode, Phase, Seed, DEFAULT_CALIBRATION_LENGTH_METERS};

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::time::{Duration, Instant};

use eframe::egui;

use crate::decode_worker::{self, DecodeHandle, DecodeMessage};
use crate::ffprobe::VideoMetadata;
use crate::probe_worker::{self, ProbeHandle, ProbeMessage};
use crate::seek_source::SeekingFrameDecoder;
use crate::thumbnail_worker::{self, ThumbnailHandle, ThumbnailMessage};

const UI_FRAME_CACHE_CAPACITY: usize = 8;
const VIDEO_EXTENSIONS: &[&str] = &["mp4", "mov", "mkv", "avi", "webm"];
const DEFAULT_WINDOW_SIZE: [f32; 2] = [1280.0, 820.0];
const MIN_WINDOW_SIZE: [f32; 2] = [900.0, 600.0];

type FileDialogFuture = Pin<Box<dyn Future<Output = Option<rfd::FileHandle>>>>;

/// Minimal `std::task::Wake` implementation that nudges egui to repaint as
/// soon as `rfd::AsyncFileDialog` resolves (no tokio/async-std runtime needed).
struct RepaintWaker(egui::Context);

impl Wake for RepaintWaker {
    fn wake(self: Arc<Self>) {
        self.0.request_repaint();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.0.request_repaint();
    }
}

pub struct TrackerApp {
    pub state: Option<AppState>,
    decode: Option<DecodeHandle<tracker_core::Frame>>,
    frames: HashMap<u64, tracker_core::Frame>,
    frame_order: VecDeque<u64>,
    pending_seed_suggestion: Option<(u64, tracker_core::Point)>,
    texture: Option<egui::TextureHandle>,
    texture_frame: Option<u64>,
    pub open_error: Option<String>,
    thumbnails: Option<ThumbnailHandle>,
    thumbnail_textures: Vec<Option<egui::TextureHandle>>,
    /// `None` = follow OS appearance, `Some(true)` = dark, `Some(false)` = light.
    theme_override: Option<bool>,
    /// Last OS appearance observed before/outside an explicit override, so
    /// cycling back to System immediately restores the real OS theme (U1.1).
    system_dark_mode: Option<bool>,
    pub filmstrip_override: Option<bool>,
    /// Video canvas zoom/pan + smooth trackpad scroll state (U1.3/U3.1).
    pub viewport: viewport::VideoViewport,
    /// Set when `Space+drag` panned the video so releasing `Space` does not
    /// also toggle rep-clip playback.
    pub space_pan_used: bool,
    /// In-flight non-blocking native file dialog (PLAN 18.2 / U4.1).
    pending_file_dialog: Option<FileDialogFuture>,
    /// In-flight background `ffprobe` worker (PLAN 18.2 / U4.1).
    probe: Option<ProbeHandle>,
    /// Last persisted logical window size `[w, h]` (U1.3).
    last_window_size: Option<[f32; 2]>,
    /// Debounced pending window-size save `(last_changed, [w, h])` flushed
    /// off-thread after 600ms idle or on `App::on_exit` — never synchronous
    /// disk I/O inside `update()` (`docs/gui-threading.md`).
    pending_window_save: Option<(Instant, [f32; 2])>,
}

impl TrackerApp {
    pub fn new(video_path: PathBuf, metadata: VideoMetadata) -> Self {
        let mut app = Self::empty();
        app.load_video(video_path, metadata);
        app
    }

    pub fn empty() -> Self {
        Self {
            state: None,
            decode: None,
            frames: HashMap::new(),
            frame_order: VecDeque::new(),
            pending_seed_suggestion: None,
            texture: None,
            texture_frame: None,
            open_error: None,
            thumbnails: None,
            thumbnail_textures: Vec::new(),
            theme_override: theme::load_override(),
            system_dark_mode: None,
            filmstrip_override: None,
            viewport: viewport::VideoViewport::default(),
            space_pan_used: false,
            pending_file_dialog: None,
            probe: None,
            last_window_size: theme::load_window_size(),
            pending_window_save: None,
        }
    }

    pub fn theme_override(&self) -> Option<bool> {
        self.theme_override
    }

    /// Cycles System (`None`) -> Dark (`Some(true)`) -> Light (`Some(false)`) -> System (`None`).
    pub fn cycle_theme(&mut self, ctx: &egui::Context) {
        let next = match self.theme_override {
            None => Some(true),
            Some(true) => Some(false),
            Some(false) => None,
        };
        self.theme_override = next;
        match next {
            Some(dark) => {
                palette::apply_chrome(ctx, dark);
                theme::save_override(dark);
            }
            None => {
                let sys_dark = self.system_dark_mode.unwrap_or(true);
                palette::apply_chrome(ctx, sys_dark);
                theme::clear_override();
            }
        }
    }

    /// Human-readable status string while an off-thread `ffprobe` is running.
    pub fn probing_label(&self) -> Option<String> {
        self.probe.as_ref().map(|p| {
            let name = p
                .path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| p.path.display().to_string());
            format!("probing {name}…")
        })
    }

    fn load_video(&mut self, video_path: PathBuf, metadata: VideoMetadata) {
        let decoder = SeekingFrameDecoder::new(
            video_path.clone(),
            metadata.display_width(),
            metadata.display_height(),
            metadata.fps_num,
            metadata.fps_den,
        );
        let thumb_handle = thumbnail_worker::spawn_thumbnails(
            video_path.clone(),
            metadata.display_width(),
            metadata.display_height(),
            metadata.fps_num,
            metadata.fps_den,
            metadata.frame_count.unwrap_or(1),
        );
        self.thumbnail_textures = vec![None; thumb_handle.frame_indices.len()];
        self.thumbnails = Some(thumb_handle);
        let mut state = AppState::new(video_path, metadata);
        if let Some(pct) = theme::load_stop_threshold() {
            state.settings_mut().stop_threshold_pct = pct;
        }
        if let Some(show) = theme::load_show_path() {
            state.set_show_path(show);
        }
        if let Some(burn) = theme::load_burn_overlay_in_rep_clips() {
            state.settings_mut().burn_overlay_in_rep_clips = burn;
        }
        self.state = Some(state);
        self.decode = Some(decode_worker::spawn_decode_worker(decoder, 16));
        self.frames.clear();
        self.frame_order.clear();
        self.pending_seed_suggestion = None;
        self.texture = None;
        self.texture_frame = None;
        self.viewport.reset();
    }

    fn remember_frame(&mut self, frame_index: u64, frame: tracker_core::Frame) {
        if !self.frames.contains_key(&frame_index) {
            self.frame_order.push_back(frame_index);
            while self.frame_order.len() > UI_FRAME_CACHE_CAPACITY {
                if let Some(oldest) = self.frame_order.pop_front() {
                    self.frames.remove(&oldest);
                }
            }
        }
        self.frames.insert(frame_index, frame);
    }

    fn poll_decode(&mut self, ctx: &egui::Context) -> bool {
        let Some(handle) = &self.decode else {
            return false;
        };
        let messages: Vec<_> = handle.results.try_iter().collect();
        let mut any = false;
        for msg in messages {
            any = true;
            match msg {
                DecodeMessage::Decoded { frame_index, frame } => {
                    self.remember_frame(frame_index, frame.clone());
                    if let Some(state) = &mut self.state {
                        if frame_index == state.current_frame {
                            let size = [frame.width() as usize, frame.height() as usize];
                            let image = egui::ColorImage::from_rgb(size, frame.rgb());
                            let handle = ctx.load_texture(
                                "current-frame",
                                image,
                                egui::TextureOptions::LINEAR,
                            );
                            self.texture = Some(handle);
                            self.texture_frame = Some(frame_index);
                            state.clear_status();
                        }
                        if let Some((pending_frame, position)) = self.pending_seed_suggestion {
                            if pending_frame == frame_index {
                                self.pending_seed_suggestion = None;
                                let kind = tracker_core::suggest_tracker(
                                    &frame,
                                    position,
                                    tracker_core::TrackerSuggestionConfig::default(),
                                );
                                state.note_seed_suggestion(kind);
                            }
                        }
                    }
                }
                DecodeMessage::Error {
                    frame_index,
                    message,
                } => {
                    tracing::error!(frame = frame_index, error = %message, "failed to decode frame");
                    if let Some(state) = &mut self.state {
                        if frame_index == state.current_frame {
                            state.set_status(format!(
                                "failed to decode frame {frame_index}: {message}"
                            ));
                        }
                    }
                    if self.pending_seed_suggestion.map(|(f, _)| f) == Some(frame_index) {
                        self.pending_seed_suggestion = None;
                    }
                }
            }
        }
        any
    }

    fn poll_thumbnails(&mut self, ctx: &egui::Context) -> bool {
        let Some(handle) = &self.thumbnails else {
            return false;
        };
        let mut any = false;
        while let Ok(msg) = handle.messages.try_recv() {
            any = true;
            match msg {
                ThumbnailMessage::Thumb {
                    slot,
                    width,
                    height,
                    rgb,
                    ..
                } => {
                    let image = egui::ColorImage::from_rgb([width as usize, height as usize], &rgb);
                    let name = format!("thumb-{slot}");
                    let tex = ctx.load_texture(name, image, egui::TextureOptions::NEAREST);
                    if let Some(slot_ref) = self.thumbnail_textures.get_mut(slot) {
                        *slot_ref = Some(tex);
                    }
                }
                ThumbnailMessage::Done => {}
            }
        }
        any
    }

    /// Starts the non-blocking native file dialog (`rfd::AsyncFileDialog`,
    /// PLAN 18.2 / U4.1) and polls it once immediately so the `RepaintWaker`
    /// is registered on this frame (the dialog opens right away without
    /// waiting for another UI event).
    pub fn prompt_open_video(&mut self, ctx: &egui::Context) {
        if self.pending_file_dialog.is_some() {
            return;
        }
        tracing::info!("file dialog opened");
        let fut = rfd::AsyncFileDialog::new()
            .set_title("Open video")
            .add_filter("Video", VIDEO_EXTENSIONS)
            .pick_file();
        self.pending_file_dialog = Some(Box::pin(fut));
        self.poll_file_dialog(ctx);
        ctx.request_repaint();
    }

    /// Polls any in-flight `AsyncFileDialog` future without blocking.
    fn poll_file_dialog(&mut self, ctx: &egui::Context) -> bool {
        let Some(fut) = self.pending_file_dialog.as_mut() else {
            return false;
        };
        let waker = Waker::from(Arc::new(RepaintWaker(ctx.clone())));
        let mut cx = Context::from_waker(&waker);
        match fut.as_mut().poll(&mut cx) {
            Poll::Pending => false,
            Poll::Ready(picked) => {
                self.pending_file_dialog = None;
                match picked {
                    Some(handle) => {
                        let path = handle.path().to_path_buf();
                        tracing::info!(path = %path.display(), "file dialog picked path");
                        self.open_video(path);
                    }
                    None => {
                        tracing::info!("file dialog cancelled");
                    }
                }
                true
            }
        }
    }

    /// Starts an off-thread `ffprobe` for `video_path` (PLAN 18.2 / U4.1).
    pub fn open_video(&mut self, video_path: PathBuf) {
        tracing::info!(video = %video_path.display(), "probing video off-thread");
        self.open_error = None;
        self.probe = Some(probe_worker::spawn_probe(video_path));
    }

    /// Polls any in-flight background `ffprobe` worker without blocking.
    fn poll_probe(&mut self) -> bool {
        let Some(handle) = &self.probe else {
            return false;
        };
        let Some(msg) = handle.try_recv() else {
            return false;
        };
        self.probe = None;
        match msg {
            ProbeMessage::Probed { path, metadata } => {
                tracing::info!(video = %path.display(), "opening video");
                let metadata_for_event = metadata;
                self.load_video(path.clone(), metadata);
                self.open_error = None;
                if let Some(state) = &mut self.state {
                    state.note_video_opened(&path, &metadata_for_event);
                }
            }
            ProbeMessage::Error { path, message } => {
                let text = format!("failed to open {}: {message}", path.display());
                tracing::error!(video = %path.display(), error = %message, "failed to probe video");
                if let Some(state) = &mut self.state {
                    state.set_status(text.clone());
                    state.note_error(text.clone());
                }
                self.open_error = Some(text);
            }
        }
        true
    }

    fn request_current_frame(&mut self, ctx: &egui::Context) {
        let Some(state) = &mut self.state else {
            return;
        };
        if self.texture_frame == Some(state.current_frame) {
            return;
        }
        if let Some(frame) = self.frames.get(&state.current_frame).cloned() {
            let size = [frame.width() as usize, frame.height() as usize];
            let image = egui::ColorImage::from_rgb(size, frame.rgb());
            let handle = ctx.load_texture("current-frame", image, egui::TextureOptions::LINEAR);
            self.texture = Some(handle);
            self.texture_frame = Some(state.current_frame);
            state.clear_status();
            return;
        }
        if let Some(decode) = &self.decode {
            decode.want(state.current_frame);
        }
    }

    fn maybe_persist_window_size(&mut self, ctx: &egui::Context) {
        let size = ctx.screen_rect().size();
        if size.x < MIN_WINDOW_SIZE[0] * 0.5 || size.y < MIN_WINDOW_SIZE[1] * 0.5 {
            return;
        }
        let rounded = [size.x.round(), size.y.round()];
        let changed = self
            .last_window_size
            .map(|prev| (prev[0] - rounded[0]).abs() >= 4.0 || (prev[1] - rounded[1]).abs() >= 4.0)
            .unwrap_or(true);
        if changed {
            let pending_differs = self
                .pending_window_save
                .map(|(_, s)| (s[0] - rounded[0]).abs() >= 4.0 || (s[1] - rounded[1]).abs() >= 4.0)
                .unwrap_or(true);
            if pending_differs {
                self.pending_window_save = Some((Instant::now(), rounded));
                ctx.request_repaint_after(Duration::from_millis(650));
            }
        }
        if let Some((since, target)) = self.pending_window_save {
            if since.elapsed() >= Duration::from_millis(600) {
                self.pending_window_save = None;
                self.last_window_size = Some(target);
                std::thread::spawn(move || theme::save_window_size(target[0], target[1]));
            }
        }
    }
}

impl eframe::App for TrackerApp {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some((_, target)) = self.pending_window_save.take() {
            theme::save_window_size(target[0], target[1]);
        }
    }
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Track OS theme + keep our chrome visuals installed (13.7 + U1.1).
        {
            let visuals = ctx.style().visuals.clone();
            if self.system_dark_mode.is_none() || self.theme_override.is_none() {
                self.system_dark_mode = Some(visuals.dark_mode);
            }
            let dark = self
                .theme_override
                .unwrap_or_else(|| self.system_dark_mode.unwrap_or(visuals.dark_mode));
            if visuals.dark_mode != dark
                || visuals.panel_fill != palette::chrome_palette(dark).app_bg
            {
                palette::apply_chrome(ctx, dark);
            }
        }

        // Drag-and-drop video open (U1.4).
        if let Some(dropped) =
            ctx.input(|i| i.raw.dropped_files.iter().find_map(|f| f.path.clone()))
        {
            tracing::info!(path = %dropped.display(), "video dropped onto window");
            self.open_video(dropped);
        }

        if self.poll_file_dialog(ctx) {
            ctx.request_repaint();
        }
        if self.poll_probe() {
            ctx.request_repaint();
        }
        if self.probe.is_some() {
            ctx.request_repaint();
        }

        if let Some(state) = &mut self.state {
            if state.poll_tracking() {
                ctx.request_repaint();
            }
            if state.poll_export() {
                ctx.request_repaint();
            }
            if state.poll_benchmark() {
                ctx.request_repaint();
            }
            if state.is_tracking() || state.is_exporting() || state.is_benchmarking() {
                ctx.request_repaint();
            }
            if state.rep_clip().is_some() {
                if state.advance_rep_clip(self.texture_frame) {
                    let (num, den) = (state.metadata.fps_num.max(1), state.metadata.fps_den.max(1));
                    ctx.request_repaint_after(std::time::Duration::from_secs_f64(
                        den as f64 / num as f64,
                    ));
                } else {
                    ctx.request_repaint();
                }
            }
        }
        if self.poll_thumbnails(ctx) {
            ctx.request_repaint();
        }
        if self.poll_decode(ctx) {
            ctx.request_repaint();
        }
        self.request_current_frame(ctx);
        if let Some(state) = &self.state {
            if self.texture_frame != Some(state.current_frame) {
                ctx.request_repaint();
            }
        }
        handle_shortcuts(
            ctx,
            self.state.as_mut(),
            &mut self.viewport,
            &mut self.space_pan_used,
        );
        self.maybe_persist_window_size(ctx);

        let probing = self.probing_label();
        toolbar::show(ctx, self);
        banner::show(ctx, self.state.as_ref());
        bottom_bar::show_status_bar(ctx, self.state.as_ref(), probing.as_deref());
        bottom_bar::show_scrub_bar(ctx, self.state.as_mut());
        thumbnail_panel::show(ctx, self);
        side_panel::show(ctx, self.state.as_mut());
        video_panel::show(self, ctx);
    }
}

/// Global keyboard shortcuts when no text/numeric input is focused:
/// - `←/→` = ±1 frame, `Shift+←/→` = ±10 frames (10.6)
/// - `Space` = play/pause rep clip loop when reps exist (U2.4)
/// - `0` = reset video zoom/pan (U3.1)
fn handle_shortcuts(
    ctx: &egui::Context,
    state: Option<&mut AppState>,
    viewport: &mut viewport::VideoViewport,
    space_pan_used: &mut bool,
) {
    let Some(state) = state else {
        return;
    };
    if ctx.wants_keyboard_input() {
        return;
    }
    let (left, right, shift, space_released, reset_zoom) = ctx.input(|i| {
        (
            i.key_pressed(egui::Key::ArrowLeft),
            i.key_pressed(egui::Key::ArrowRight),
            i.modifiers.shift,
            i.key_released(egui::Key::Space) && !i.modifiers.any(),
            i.key_pressed(egui::Key::Num0) && !i.modifiers.any(),
        )
    });
    let step: i64 = if shift { 10 } else { 1 };
    if left {
        state.set_frame(state.current_frame as i64 - step);
    }
    if right {
        state.set_frame(state.current_frame as i64 + step);
    }
    if space_released {
        if *space_pan_used {
            *space_pan_used = false;
        } else if state.results.as_ref().is_some_and(|r| !r.reps.is_empty()) {
            let target = state.rep_clip().or(state.selected_rep).unwrap_or(0);
            state.toggle_rep_clip(target);
        }
    }
    if reset_zoom {
        viewport.reset();
    }
}

pub fn run(video: Option<(PathBuf, VideoMetadata)>) -> eframe::Result<()> {
    let initial_size = theme::load_window_size().unwrap_or(DEFAULT_WINDOW_SIZE);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id("image-tracker")
            .with_inner_size(initial_size)
            .with_min_inner_size(MIN_WINDOW_SIZE)
            .with_drag_and_drop(true)
            .with_icon(std::sync::Arc::new(app_icon())),
        ..Default::default()
    };
    eframe::run_native(
        "Image Tracker",
        options,
        Box::new(move |_cc| {
            Ok(Box::new(match video {
                Some((path, metadata)) => TrackerApp::new(path, metadata),
                None => TrackerApp::empty(),
            }))
        }),
    )
}

fn app_icon() -> egui::IconData {
    const ICON_BYTES: &[u8] = include_bytes!("../../../../assets/icons/image-tracker.png");
    match image::load_from_memory(ICON_BYTES) {
        Ok(img) => {
            let img = img.into_rgba8();
            let (width, height) = img.dimensions();
            egui::IconData {
                rgba: img.into_raw(),
                width,
                height,
            }
        }
        Err(e) => {
            tracing::error!(error = %e, "failed to decode embedded app icon");
            egui::IconData {
                rgba: vec![0, 0, 0, 0],
                width: 1,
                height: 1,
            }
        }
    }
}
