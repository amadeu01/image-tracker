//! egui app shell (task 2.3): open a video, show a frame, scrub through it.
//!
//! Wires `AppState` (pure domain/session state) to egui panels and off-thread
//! workers (`decode_worker`, `probe_worker`, `thumbnail_worker`, `tracking`,
//! `export_job`, `compare`) so `eframe::App::update` never blocks on IO or
//! subprocesses (`docs/gui-threading.md`).

mod banner;
mod bottom_bar;
#[cfg(test)]
mod exit_tests;
mod icons;
#[cfg(test)]
mod late_proposal_tests;
mod lift_control;
mod live_panel;
mod palette;
mod playback;
#[cfg(test)]
mod playback_tests;
mod proposal_marker;
mod results;
mod settings_section;
mod side_panel;
mod stale_files;
mod state;
#[cfg(test)]
mod symbol_tests;
mod tab_focus;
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

use crate::background::{self, Worker};
use crate::decode_worker::{self, DecodeHandle, DecodeMessage};
use crate::ffprobe::VideoMetadata;
use crate::probe_worker::{self, ProbeHandle, ProbeMessage};
use crate::seek_source::SeekingFrameDecoder;
use crate::thumbnail_worker::{self, ThumbnailHandle, ThumbnailMessage};

const UI_FRAME_CACHE_CAPACITY: usize = 8;
/// How long closing the window waits for background jobs to stop.
const EXIT_PATIENCE: Duration = Duration::from_secs(1);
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
    /// Last frame index sent to `decode_worker` so we don't re-send `want()`
    /// on every UI repaint while waiting for the same frame.
    requested_decode_frame: Option<u64>,
    /// Frame index whose decode most recently failed, preventing an infinite
    /// ffmpeg retry loop when `texture_frame` stays stuck behind `current_frame`.
    failed_decode_frame: Option<u64>,
    pub open_error: Option<String>,
    /// The rep clip being played.
    playback: Option<playback::Playback>,
    thumbnails: Option<ThumbnailHandle>,
    thumbnail_textures: Vec<Option<egui::TextureHandle>>,
    /// `None` = follow OS appearance, `Some(true)` = dark, `Some(false)` = light.
    theme_override: Option<bool>,
    pub filmstrip_override: Option<bool>,
    /// Video canvas zoom/pan + smooth trackpad scroll state (U1.3/U3.1).
    pub viewport: viewport::VideoViewport,
    /// The part of the window the video was last drawn in.
    canvas: Option<egui::Rect>,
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
    /// Jobs of videos since replaced that may still be running.
    retired: Vec<Worker>,
}

/// The OS appearance as egui-winit reports it, dark when the platform does not
/// say. Not read back from the context's visuals: those are our own chrome.
fn system_is_dark(ctx: &egui::Context) -> bool {
    ctx.system_theme() != Some(egui::Theme::Light)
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
            requested_decode_frame: None,
            failed_decode_frame: None,
            open_error: None,
            playback: None,
            thumbnails: None,
            thumbnail_textures: Vec::new(),
            theme_override: theme::load_override(),
            filmstrip_override: None,
            viewport: viewport::VideoViewport::default(),
            canvas: None,
            space_pan_used: false,
            pending_file_dialog: None,
            probe: None,
            last_window_size: theme::load_window_size(),
            pending_window_save: None,
            retired: Vec::new(),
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
                palette::apply_chrome(ctx, system_is_dark(ctx));
                theme::clear_override();
            }
        }
    }

    /// Keeps our chrome visuals installed (13.7 + U1.1): the override if the
    /// user set one, else the OS theme.
    fn sync_theme(&self, ctx: &egui::Context) {
        let dark = self.theme_override.unwrap_or_else(|| system_is_dark(ctx));
        let visuals = &ctx.style().visuals;
        if visuals.dark_mode != dark || visuals.panel_fill != palette::chrome_palette(dark).app_bg {
            palette::apply_chrome(ctx, dark);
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
        if let Some(mut old) = self.state.take() {
            self.retired.retain(|worker| !worker.is_finished());
            self.retired.extend(old.abandon_job());
        }
        let mut state = AppState::new(video_path, metadata);
        let prefs = theme::load_preferences();
        if let Some(pct) = prefs.stop_threshold_pct {
            state.settings_mut().stop_threshold_pct = pct;
        }
        if let Some(show) = prefs.show_path {
            state.set_show_path(show);
        }
        if let Some(burn) = prefs.burn_overlay_in_rep_clips {
            state.settings_mut().burn_overlay_in_rep_clips = burn;
        }
        if let Some(auto_resume) = prefs.auto_resume_on_loss {
            state.settings_mut().auto_resume_on_loss = auto_resume;
        }
        // Find the bar on its own: the pre-pass runs in the background and,
        // if it finds one, proposes it for one-click confirmation. A manual
        // seed still wins at any time (it cancels the search).
        state.start_prepass();
        self.state = Some(state);
        self.decode = Some(decode_worker::spawn_decode_worker(decoder, 16));
        self.frames.clear();
        self.frame_order.clear();
        self.pending_seed_suggestion = None;
        self.texture = None;
        self.texture_frame = None;
        self.requested_decode_frame = None;
        self.failed_decode_frame = None;
        self.playback = None;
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
                    if self.requested_decode_frame == Some(frame_index) {
                        self.requested_decode_frame = None;
                    }
                    if self.failed_decode_frame == Some(frame_index) {
                        self.failed_decode_frame = None;
                    }
                    self.remember_frame(frame_index, frame.clone());
                    if let Some(state) = &mut self.state {
                        if should_display_decoded_frame(
                            frame_index,
                            state.current_frame(),
                            self.texture_frame,
                        ) {
                            let size = [frame.width() as usize, frame.height() as usize];
                            let image = egui::ColorImage::from_rgb(size, frame.rgb());
                            let handle = ctx.load_texture(
                                "current-frame",
                                image,
                                egui::TextureOptions::LINEAR,
                            );
                            self.texture = Some(handle);
                            self.texture_frame = Some(frame_index);
                            if frame_index == state.current_frame() {
                                state.clear_status();
                            }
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
                    if self.requested_decode_frame == Some(frame_index) {
                        self.requested_decode_frame = None;
                    }
                    tracing::error!(frame = frame_index, error = %message, "failed to decode frame");
                    if let Some(state) = &mut self.state {
                        if frame_index == state.current_frame() {
                            self.failed_decode_frame = Some(frame_index);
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

    /// Confirms the pending bar proposal (banner "Confirm"): it becomes the
    /// Seed, and the tracker suggestion is requested for its frame exactly as
    /// for a click-placed seed.
    fn confirm_proposal(&mut self) {
        let Some(state) = &mut self.state else {
            return;
        };
        let Some(seed) = state.confirm_proposal() else {
            return;
        };
        if let Some(frame) = self.frames.get(&seed.frame_index) {
            let kind = tracker_core::suggest_tracker(
                frame,
                seed.position,
                tracker_core::TrackerSuggestionConfig::default(),
            );
            state.note_seed_suggestion(kind);
        } else {
            self.pending_seed_suggestion = Some((seed.frame_index, seed.position));
            if let Some(decode) = &self.decode {
                decode.want(seed.frame_index);
            }
        }
    }

    fn request_current_frame(&mut self, ctx: &egui::Context) {
        let Some(state) = &mut self.state else {
            return;
        };
        let target = state.current_frame();
        if self.texture_frame == Some(target) {
            self.requested_decode_frame = None;
            self.failed_decode_frame = None;
            return;
        }
        if self.failed_decode_frame == Some(target) {
            return;
        }
        self.failed_decode_frame = None;
        if let Some(frame) = self.frames.get(&target).cloned() {
            let size = [frame.width() as usize, frame.height() as usize];
            let image = egui::ColorImage::from_rgb(size, frame.rgb());
            let handle = ctx.load_texture("current-frame", image, egui::TextureOptions::LINEAR);
            self.texture = Some(handle);
            self.texture_frame = Some(target);
            self.requested_decode_frame = None;
            state.clear_status();
            return;
        }
        if self.requested_decode_frame != Some(target) {
            if let Some(decode) = &self.decode {
                decode.want(target);
                self.requested_decode_frame = Some(target);
            }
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
        self.playback = None;
        let mut workers = std::mem::take(&mut self.retired);
        workers.extend(self.state.as_mut().and_then(AppState::abandon_job));
        background::stop_all(workers, EXIT_PATIENCE);
    }
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.sync_theme(ctx);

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
            if state.poll_prepass() {
                ctx.request_repaint();
            }
            // The pre-pass reports whole-percent progress only, so a modest
            // repaint cadence is enough to pick it up (no busy repaint).
            if state.is_finding_bar() {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
            }
            if state.is_tracking() || state.is_exporting() || state.is_benchmarking() {
                ctx.request_repaint();
            }
        }
        self.drive_rep_clip(ctx);
        if self.poll_thumbnails(ctx) {
            ctx.request_repaint();
        }
        if self.poll_decode(ctx) {
            ctx.request_repaint();
        }
        self.request_current_frame(ctx);
        if self.requested_decode_frame.is_some() || self.pending_seed_suggestion.is_some() {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
        handle_shortcuts(
            ctx,
            self.state.as_mut(),
            &mut self.viewport,
            &mut self.space_pan_used,
        );
        self.maybe_persist_window_size(ctx);

        let probing = self.probing_label();
        self.draw(ctx, probing.as_deref());
    }
}

impl TrackerApp {
    /// Draws every panel of the window.
    fn draw(&mut self, ctx: &egui::Context, probing: Option<&str>) {
        toolbar::show(ctx, self);
        self.note_whether_the_bar_is_in_view();
        match banner::show(ctx, self.state.as_mut()) {
            Some(banner::BannerAction::ConfirmProposal) => self.confirm_proposal(),
            Some(banner::BannerAction::ShowBar) => {
                self.viewport.reset();
                if let Some(state) = &mut self.state {
                    state.show_proposal();
                }
            }
            None => {}
        }
        bottom_bar::show_status_bar(ctx, self.state.as_ref(), probing);
        bottom_bar::show_scrub_bar(ctx, self.state.as_mut());
        thumbnail_panel::show(ctx, self);
        side_panel::show(ctx, self.state.as_mut());
        video_panel::show(self, ctx);
    }

    /// Whether the proposed bar is in the picture as last drawn: its frame
    /// decoded, and its ring not zoomed or panned away.
    fn note_whether_the_bar_is_in_view(&mut self) {
        let Some(state) = &mut self.state else {
            return;
        };
        let (Some(canvas), Some(texture), Some(p)) = (self.canvas, &self.texture, state.proposal())
        else {
            return;
        };
        let size = texture.size_vec2();
        let in_view = self.texture_frame == Some(p.frame_index)
            && proposal_marker::ring_in_view(
                canvas,
                self.viewport.image_rect(canvas, size),
                size,
                p.position,
                p.plate_diameter_px / 2.0,
            );
        state.set_proposal_in_view(in_view);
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
    if state.can_scrub() {
        if left {
            state.scrub_frame(state.current_frame() as i64 - step);
        }
        if right {
            state.scrub_frame(state.current_frame() as i64 + step);
        }
    }
    if space_released {
        if *space_pan_used {
            *space_pan_used = false;
        } else if state.can_scrub() && state.results().is_some_and(|r| !r.reps.is_empty()) {
            let target = state.rep_clip().or(state.selected_rep()).unwrap_or(0);
            state.toggle_rep_clip(target);
        }
    }
    if reset_zoom {
        viewport.reset();
    }
}

/// Whether a decoded frame reply should replace the currently displayed video
/// texture. Always accepts exact matches or the very first frame; otherwise
/// accepts any reply closer to `target` than the currently displayed frame so
/// live tracking and fast scrubbing stream updated frames instead of freezing
/// on the starting frame while `decode_worker` lags behind.
fn should_display_decoded_frame(decoded: u64, target: u64, displayed: Option<u64>) -> bool {
    if decoded == target {
        return true;
    }
    match displayed {
        None => true,
        Some(cur) => decoded.abs_diff(target) < cur.abs_diff(target),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ffprobe::VideoMetadata;
    use crate::tracking::{TrackingMessage, TrackingRunState};

    fn make_app_with_video(ctx: &egui::Context, path: &str, w: u32, h: u32) -> TrackerApp {
        let mut app = TrackerApp::empty();
        let meta = VideoMetadata {
            width: w,
            height: h,
            fps_num: 30,
            fps_den: 1,
            frame_count: Some(300),
            rotation: None,
        };
        let mut state = AppState::new(PathBuf::from(path), meta);
        state.note_video_opened(&PathBuf::from(path), &meta);
        app.state = Some(state);
        let img = egui::ColorImage::new([w as usize, h as usize], egui::Color32::DARK_GRAY);
        app.texture = Some(ctx.load_texture("current-frame", img, egui::TextureOptions::LINEAR));
        app.texture_frame = Some(0);
        let (_tx, rx) = std::sync::mpsc::channel();
        app.thumbnails = Some(thumbnail_worker::ThumbnailHandle {
            frame_indices: (0..20).map(|i| i * 15).collect(),
            messages: rx,
        });
        app.thumbnail_textures = vec![None; 20];
        app
    }

    fn raw_input(w: f32, h: f32) -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(w, h),
            )),
            ..Default::default()
        }
    }

    fn run_shell_frame(
        ctx: &egui::Context,
        app: &mut TrackerApp,
        screen: [f32; 2],
    ) -> (egui::Rect, egui::Rect) {
        let raw = raw_input(screen[0], screen[1]);
        let mut before_side = egui::Rect::NOTHING;
        let mut central = egui::Rect::NOTHING;
        let _ = ctx.run(raw, |ctx| {
            palette::apply_chrome(ctx, true);
            toolbar::show(ctx, app);
            banner::show(ctx, app.state.as_mut());
            bottom_bar::show_status_bar(ctx, app.state.as_ref(), None);
            bottom_bar::show_scrub_bar(ctx, app.state.as_mut());
            thumbnail_panel::show(ctx, app);
            before_side = ctx.available_rect();
            side_panel::show(ctx, app.state.as_mut());
            central = ctx.available_rect();
            video_panel::show(app, ctx);
        });
        (before_side, central)
    }

    fn multi_rep_bar_path(reps: u64) -> tracker_core::BarPath {
        let tb = tracker_core::Timebase::new(30, 1).unwrap();
        let mut samples = Vec::new();
        let mut frame = 180u64;
        for rep in 0..reps {
            let speed = (12.0 - rep as f64 * 1.5).max(3.0);
            for i in 0..=10u64 {
                samples.push(tracker_core::Sample {
                    frame_index: frame,
                    position: tracker_core::Point::new(200.0, i as f64 * speed),
                    source: tracker_core::Source::Tracked,
                    confidence: None,
                });
                frame += 1;
            }
            for i in 11..=20u64 {
                samples.push(tracker_core::Sample {
                    frame_index: frame,
                    position: tracker_core::Point::new(200.0, (20 - i) as f64 * speed),
                    source: tracker_core::Source::Tracked,
                    confidence: None,
                });
                frame += 1;
            }
            for _ in 0..10u64 {
                samples.push(tracker_core::Sample {
                    frame_index: frame,
                    position: tracker_core::Point::new(200.0, 0.0),
                    source: tracker_core::Source::Tracked,
                    confidence: None,
                });
                frame += 1;
            }
        }
        tracker_core::BarPath::new(&samples, &[], tb, 0)
    }

    #[test]
    fn side_panel_stays_stable_and_never_collapses_video_across_all_modes() {
        let long_path =
            "/Users/amcavalcante/Videos/2026-12-08-squat-working-set-140kg-camera-side-profile.mp4";
        for screen in [[900.0, 600.0], [1280.0, 820.0], [1920.0, 1080.0]] {
            let ctx = egui::Context::default();
            let mut app = make_app_with_video(&ctx, long_path, 576, 1024);

            // Idle
            for _ in 0..10 {
                let (before, central) = run_shell_frame(&ctx, &mut app, screen);
                let side_w = before.width() - central.width();
                assert!(
                    side_w <= 462.0,
                    "idle side_w ballooned to {side_w} on {screen:?}"
                );
                assert!(
                    central.width() >= screen[0] * 0.45,
                    "idle video collapsed to {} on {screen:?}",
                    central.width()
                );
            }

            // Live tracking
            {
                let st = app.state.as_mut().unwrap();
                st.toggle_placing_seed();
                st.place_seed(tracker_core::Point::new(200.0, 300.0));
                st.set_display_mode(DisplayMode::Live);
                *st.tracking_run_mut() = TrackingRunState::started();
                for i in 0..=10u64 {
                    st.tracking_run_mut().apply(TrackingMessage::Progress {
                        video_frame_index: i,
                        position: tracker_core::Point::new(200.0, i as f64 * 12.0),
                        source: tracker_core::Source::Tracked,
                        state: tracker_core::SessionState::Tracking,
                    });
                }
                for i in 11..=26u64 {
                    st.tracking_run_mut().apply(TrackingMessage::Progress {
                        video_frame_index: i,
                        position: tracker_core::Point::new(200.0, (26 - i) as f64 * 12.0),
                        source: tracker_core::Source::Tracked,
                        state: tracker_core::SessionState::Tracking,
                    });
                }
            }
            for _ in 0..15 {
                let (before, central) = run_shell_frame(&ctx, &mut app, screen);
                let side_w = before.width() - central.width();
                assert!(
                    side_w <= 462.0,
                    "live side_w ballooned to {side_w} on {screen:?}"
                );
                assert!(
                    central.width() >= screen[0] * 0.45,
                    "live video collapsed to {} on {screen:?}",
                    central.width()
                );
            }

            // Results with 5 reps + stop-set banner
            {
                let st = app.state.as_mut().unwrap();
                st.set_display_mode(DisplayMode::Results);
                let bp = multi_rep_bar_path(5);
                *st.bar_path_mut() = Some(bp.clone());
                *st.results_mut() = Some(state::SessionResults::build(bp, None, 0));
            }
            for _ in 0..10 {
                let (before, central) = run_shell_frame(&ctx, &mut app, screen);
                let side_w = before.width() - central.width();
                assert!(
                    side_w <= 462.0,
                    "results side_w ballooned to {side_w} on {screen:?}"
                );
                assert!(
                    central.width() >= screen[0] * 0.45,
                    "results video collapsed to {} on {screen:?}",
                    central.width()
                );
            }
        }
    }

    #[test]
    fn toolbar_never_overlaps_live_results_pill_at_min_window_width() {
        let ctx = egui::Context::default();
        let mut app = make_app_with_video(&ctx, "squat.mp4", 576, 1024);
        let st = app.state.as_mut().unwrap();
        st.toggle_placing_seed();
        st.place_seed(tracker_core::Point::new(200.0, 300.0));
        st.toggle_calibrating();
        let tb = tracker_core::Timebase::new(30, 1).unwrap();
        *st.bar_path_mut() = Some(tracker_core::BarPath::new(&[], &[], tb, 0));

        let raw = raw_input(MIN_WINDOW_SIZE[0], MIN_WINDOW_SIZE[1]);
        let out = ctx.run(raw, |ctx| {
            palette::apply_chrome(ctx, true);
            toolbar::show(ctx, &mut app);
        });
        let mut new_session_right = 0.0f32;
        let mut live_left = f32::INFINITY;
        for s in &out.shapes {
            if let egui::Shape::Text(t) = &s.shape {
                let r = s.shape.visual_bounding_rect();
                if t.galley.text() == "New session" {
                    new_session_right = r.right();
                } else if t.galley.text() == "Live" {
                    live_left = r.left();
                }
            }
        }
        assert!(new_session_right > 0.0 && live_left.is_finite());
        assert!(
            new_session_right + 4.0 < live_left,
            "New session (right={new_session_right}) overlapped Live pill (left={live_left})"
        );

        // Also check NeedsReseed toolbar (Resume + Continue + Finish + Discard) at 900px.
        let mut app2 = make_app_with_video(&ctx, "squat.mp4", 576, 1024);
        {
            let st2 = app2.state.as_mut().unwrap();
            st2.toggle_placing_seed();
            st2.place_seed(tracker_core::Point::new(200.0, 300.0));
            st2.start_tracking();
            st2.tracking_run_mut().apply(TrackingMessage::Progress {
                video_frame_index: 5,
                position: tracker_core::Point::new(200.0, 300.0),
                source: tracker_core::Source::Tracked,
                state: tracker_core::SessionState::Tracking,
            });
            st2.tracking_run_mut().apply(TrackingMessage::Progress {
                video_frame_index: 12,
                position: tracker_core::Point::new(200.0, 300.0),
                source: tracker_core::Source::Interpolated,
                state: tracker_core::SessionState::NeedsReseed,
            });
        }
        let out2 = ctx.run(raw_input(MIN_WINDOW_SIZE[0], MIN_WINDOW_SIZE[1]), |ctx| {
            palette::apply_chrome(ctx, true);
            toolbar::show(ctx, &mut app2);
        });
        let mut discard_right = 0.0f32;
        let mut live_left2 = f32::INFINITY;
        for s in &out2.shapes {
            if let egui::Shape::Text(t) = &s.shape {
                let r = s.shape.visual_bounding_rect();
                if t.galley.text() == "Discard" {
                    discard_right = r.right();
                } else if t.galley.text() == "Live" {
                    live_left2 = r.left();
                }
            }
        }
        assert!(discard_right > 0.0 && live_left2.is_finite());
        assert!(
            discard_right + 4.0 < live_left2,
            "NeedsReseed Discard (right={discard_right}) overlapped Live pill (left={live_left2})"
        );
    }

    #[test]
    fn status_bar_never_overflows_window_width() {
        let ctx = egui::Context::default();
        let mut app = make_app_with_video(
            &ctx,
            "/Users/amcavalcante/Videos/2026-12-08-squat-working-set-140kg-camera-side-profile.mp4",
            576,
            1024,
        );
        let st = app.state.as_mut().unwrap();
        st.toggle_placing_seed();
        st.place_seed(tracker_core::Point::new(200.0, 300.0));
        *st.tracking_run_mut() = TrackingRunState::started();
        st.tracking_run_mut().apply(TrackingMessage::Progress {
            video_frame_index: 120,
            position: tracker_core::Point::new(200.0, 300.0),
            source: tracker_core::Source::Interpolated,
            state: tracker_core::SessionState::NeedsReseed,
        });
        st.set_status("failed to decode frame 120: ffmpeg exited with code 1");

        for w in [900.0f32, 1280.0] {
            let raw = raw_input(w, 600.0);
            let out = ctx.run(raw, |ctx| {
                palette::apply_chrome(ctx, true);
                bottom_bar::show_status_bar(ctx, app.state.as_ref(), None);
            });
            let max_x = out
                .shapes
                .iter()
                .map(|s| s.shape.visual_bounding_rect().right())
                .fold(0.0f32, f32::max);
            assert!(
                max_x <= w + 2.0,
                "status_bar overflowed screen_w={w}: max_x={max_x}"
            );
        }
    }

    #[test]
    fn rep_table_time_column_never_overlaps_play_button() {
        for panel_w in [320.0f32, 340.0, 460.0] {
            let ctx = egui::Context::default();
            let mut app = make_app_with_video(&ctx, "squat.mp4", 576, 1024);
            let st = app.state.as_mut().unwrap();
            let bp = multi_rep_bar_path(2);
            *st.bar_path_mut() = Some(bp.clone());
            *st.results_mut() = Some(state::SessionResults::build(bp, None, 0));

            let raw = raw_input(1280.0, 820.0);
            let out = ctx.run(raw, |ctx| {
                palette::apply_chrome(ctx, true);
                egui::SidePanel::right("rep_test")
                    .exact_width(panel_w)
                    .frame(egui::Frame::default().inner_margin(egui::Margin::same(14.0)))
                    .show(ctx, |ui| {
                        side_panel::section_card(ui, |ui| {
                            results::rep_table(ui, app.state.as_mut().unwrap());
                        });
                    });
            });
            let mut play_left = f32::INFINITY;
            let mut time_right = 0.0f32;
            for s in &out.shapes {
                if let egui::Shape::Text(t) = &s.shape {
                    let r = s.shape.visual_bounding_rect();
                    if t.galley.text() == "▶" {
                        // Play button rect extends ~9px left of the centered glyph.
                        play_left = play_left.min(r.left() - 9.0);
                    } else if t.galley.text().contains('–') {
                        time_right = time_right.max(r.right());
                    }
                }
            }
            assert!(play_left.is_finite());
            if time_right > 0.0 {
                assert!(
                    time_right + 2.0 < play_left,
                    "panel_w={panel_w}: TIME text right ({time_right}) overlapped play button ({play_left})"
                );
            }
        }
    }

    #[test]
    fn scrub_bar_expands_across_wide_window() {
        let ctx = egui::Context::default();
        let mut app = make_app_with_video(&ctx, "squat.mp4", 576, 1024);
        let raw = raw_input(1280.0, 820.0);
        let out = ctx.run(raw, |ctx| {
            palette::apply_chrome(ctx, true);
            bottom_bar::show_scrub_bar(ctx, app.state.as_mut());
        });
        let max_text_x = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(_) => Some(s.shape.visual_bounding_rect().right()),
                _ => None,
            })
            .fold(0.0f32, f32::max);
        assert!(
            max_text_x >= 1150.0,
            "scrub bar should stretch across 1280px window, ended at {max_text_x}"
        );
    }

    #[test]
    fn should_display_decoded_frame_streams_progressively_without_regressing() {
        assert!(should_display_decoded_frame(10, 10, Some(9)));
        assert!(should_display_decoded_frame(5, 20, None));
        assert!(
            should_display_decoded_frame(15, 30, Some(0)),
            "closer frame during live tracking should display immediately"
        );
        assert!(
            !should_display_decoded_frame(5, 30, Some(15)),
            "older stale frame farther from target must not overwrite newer frame"
        );
        assert!(
            should_display_decoded_frame(12, 10, Some(25)),
            "backward scrub should also display closer frames progressively"
        );
    }

    #[test]
    fn auto_theme_follows_an_os_change_made_during_an_override() {
        use egui::Theme::{Dark, Light};
        let ctx = egui::Context::default();
        let mut app = TrackerApp::empty();
        // Set the field rather than calling `cycle_theme`, which writes the
        // user's settings file.
        let mut dark_after_frame = |theme_override: Option<bool>, os: egui::Theme| {
            app.theme_override = theme_override;
            let input = egui::RawInput {
                system_theme: Some(os),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| app.sync_theme(ctx));
            ctx.style().visuals.dark_mode
        };

        assert!(!dark_after_frame(None, Light));
        assert!(dark_after_frame(Some(true), Light));
        assert!(dark_after_frame(Some(true), Dark));
        assert!(!dark_after_frame(Some(false), Dark));
        assert!(dark_after_frame(None, Dark), "Auto must follow the dark OS");
        assert!(!dark_after_frame(None, Light), "and follow it back");
    }

    #[test]
    fn decode_error_does_not_re_request_failed_frame_until_frame_changes() {
        struct CountingFailDecoder {
            calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        }
        impl crate::frame_cache::FrameDecoder for CountingFailDecoder {
            type Frame = tracker_core::Frame;
            type Error = &'static str;
            fn decode_frame(&mut self, _index: u64) -> Result<Self::Frame, Self::Error> {
                self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Err("synthetic decode failure")
            }
        }

        let ctx = egui::Context::default();
        let mut app = TrackerApp::empty();
        let meta = VideoMetadata {
            width: 4,
            height: 4,
            fps_num: 30,
            fps_den: 1,
            frame_count: Some(10),
            rotation: None,
        };
        app.state = Some(AppState::new(
            PathBuf::from("/nonexistent-tracker-test/x.mp4"),
            meta,
        ));
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        app.decode = Some(decode_worker::spawn_decode_worker(
            CountingFailDecoder {
                calls: calls.clone(),
            },
            4,
        ));

        // Request frame 0 across multiple UI frames; should only dispatch once.
        for _ in 0..5 {
            app.request_current_frame(&ctx);
        }
        // Wait briefly for the worker's error reply to arrive.
        for _ in 0..50 {
            if app.poll_decode(&ctx) {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(app.failed_decode_frame, Some(0));
        // Subsequent frames must NOT retry the failed frame.
        for _ in 0..5 {
            app.request_current_frame(&ctx);
        }
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(
            calls.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "failed frame must not trigger an infinite retry loop"
        );
    }

    const VIDEO_SCREEN: [f32; 2] = [800.0, 600.0];

    /// One frame of the video panel alone, returning the strings it painted.
    fn run_video_frame(
        ctx: &egui::Context,
        app: &mut TrackerApp,
        events: Vec<egui::Event>,
    ) -> Vec<String> {
        let mut raw = raw_input(VIDEO_SCREEN[0], VIDEO_SCREEN[1]);
        raw.events = events;
        let out = ctx.run(raw, |ctx| video_panel::show(app, ctx));
        out.shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                _ => None,
            })
            .collect()
    }

    /// Clicks the middle of the video, which is the middle of the picture.
    fn click_video_center(ctx: &egui::Context, app: &mut TrackerApp) {
        let pos = egui::pos2(VIDEO_SCREEN[0] / 2.0, VIDEO_SCREEN[1] / 2.0);
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        run_video_frame(ctx, app, vec![]);
        run_video_frame(ctx, app, vec![egui::Event::PointerMoved(pos)]);
        run_video_frame(ctx, app, vec![button(true)]);
        run_video_frame(ctx, app, vec![button(false)]);
    }

    #[test]
    fn seed_click_is_refused_while_the_picture_shows_another_frame() {
        let ctx = egui::Context::default();
        let mut app = make_app_with_video(&ctx, "/nonexistent-tracker-test/x.mp4", 400, 300);
        let state = app.state.as_mut().unwrap();
        state.toggle_placing_seed();
        // The picture still shows frame 0.
        state.set_frame(40);

        click_video_center(&ctx, &mut app);
        let state = app.state.as_ref().unwrap();
        assert_eq!(state.seed(), None);
        assert_eq!(
            state.status(),
            "This frame's picture is still loading. Click again when it shows."
        );

        app.texture_frame = Some(40);
        click_video_center(&ctx, &mut app);
        let seed = app.state.as_ref().unwrap().seed();
        assert_eq!(seed.map(|s| s.frame_index), Some(40));
    }

    #[test]
    fn a_refused_seed_click_keeps_the_decode_error_on_screen() {
        let ctx = egui::Context::default();
        let mut app = make_app_with_video(&ctx, "/nonexistent-tracker-test/x.mp4", 400, 300);
        let state = app.state.as_mut().unwrap();
        state.toggle_placing_seed();
        state.set_frame(40);
        state.set_status("failed to decode frame 40: broken");
        app.failed_decode_frame = Some(40);

        click_video_center(&ctx, &mut app);
        let state = app.state.as_ref().unwrap();
        assert_eq!(state.seed(), None);
        assert_eq!(state.status(), "failed to decode frame 40: broken");
    }

    #[test]
    fn calibration_clicks_do_not_wait_for_the_picture() {
        let ctx = egui::Context::default();
        let mut app = make_app_with_video(&ctx, "/nonexistent-tracker-test/x.mp4", 400, 300);
        let state = app.state.as_mut().unwrap();
        state.toggle_calibrating();
        state.set_frame(40);

        click_video_center(&ctx, &mut app);
        assert!(matches!(
            app.state.as_ref().unwrap().mode(),
            Mode::Calibrating {
                first_point: Some(_),
                ..
            }
        ));
    }

    /// Hovers the picture, scrolls up over it and returns what was painted.
    fn scroll_over_video(ctx: &egui::Context, app: &mut TrackerApp) -> Vec<String> {
        let pos = egui::pos2(VIDEO_SCREEN[0] / 2.0, VIDEO_SCREEN[1] / 2.0);
        run_video_frame(ctx, app, vec![]);
        run_video_frame(ctx, app, vec![egui::Event::PointerMoved(pos)]);
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, 200.0),
            modifiers: egui::Modifiers::NONE,
        };
        run_video_frame(ctx, app, vec![wheel]);
        // Smooth scrolling arrives over several frames.
        let mut texts = Vec::new();
        for _ in 0..30 {
            texts = run_video_frame(ctx, app, vec![]);
        }
        texts
    }

    #[test]
    fn scrolling_resizes_the_patch_only_before_a_run() {
        for tracking in [false, true] {
            let ctx = egui::Context::default();
            let mut app = make_app_with_video(&ctx, "/nonexistent-tracker-test/x.mp4", 400, 300);
            let state = app.state.as_mut().unwrap();
            state.toggle_placing_seed();
            if tracking {
                // A run paused for a reseed: seed placement is armed again.
                state.place_seed(tracker_core::Point::new(200.0, 150.0));
                state.start_tracking();
                state.tracking_run_mut().session_state =
                    Some(tracker_core::SessionState::NeedsReseed);
                state.toggle_placing_seed();
                assert!(state.is_awaiting_reseed());
                assert_eq!(state.mode(), Mode::PlacingSeed);
            }
            let radius = state.settings().patch_radius;

            let texts = scroll_over_video(&ctx, &mut app);
            let state = app.state.as_ref().unwrap();
            let hint = texts.iter().find(|t| t.starts_with("patch "));
            let hint = hint.unwrap_or_else(|| panic!("no patch hint in {texts:?}"));
            if tracking {
                assert_eq!(state.settings().patch_radius, radius);
                assert!(!hint.contains("scroll to resize"), "{hint}");
            } else {
                assert!(state.settings().patch_radius > radius);
                assert!(hint.contains("scroll to resize"), "{hint}");
            }
        }
    }

    // -- The calibration length field in the toolbar ----------------------

    type Painted = Vec<(String, egui::Pos2)>;

    /// One frame of the toolbar and both panels below it, returning each
    /// painted string with the middle of where it was painted.
    fn run_editor_frame(
        ctx: &egui::Context,
        app: &mut TrackerApp,
        events: Vec<egui::Event>,
    ) -> Painted {
        fn walk(shape: &egui::Shape, out: &mut Painted) {
            match shape {
                egui::Shape::Text(t) => out.push((
                    t.galley.text().to_string(),
                    shape.visual_bounding_rect().center(),
                )),
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let mut raw = raw_input(1600.0, 900.0);
        raw.events = events;
        let out = ctx.run(raw, |ctx| {
            toolbar::show(ctx, app);
            side_panel::show(ctx, app.state.as_mut());
            video_panel::show(app, ctx);
        });
        let mut painted = Vec::new();
        out.shapes.iter().for_each(|s| walk(&s.shape, &mut painted));
        painted
    }

    fn position_of(painted: &Painted, text: &str) -> egui::Pos2 {
        let found = painted.iter().find(|(t, _)| t == text);
        found
            .unwrap_or_else(|| panic!("no {text:?} in {painted:?}"))
            .1
    }

    fn primary_button(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn key(key: egui::Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// Presses and releases at `pos`, over two frames or, as a trackpad tap
    /// can arrive, within one.
    fn click_at(ctx: &egui::Context, app: &mut TrackerApp, pos: egui::Pos2, one_frame: bool) {
        run_editor_frame(ctx, app, vec![egui::Event::PointerMoved(pos)]);
        if one_frame {
            let tap = vec![primary_button(pos, true), primary_button(pos, false)];
            run_editor_frame(ctx, app, tap);
        } else {
            run_editor_frame(ctx, app, vec![primary_button(pos, true)]);
            run_editor_frame(ctx, app, vec![primary_button(pos, false)]);
        }
        run_editor_frame(ctx, app, vec![]);
    }

    /// Calibrate open with a 100 px pair placed at the default 0.450 m.
    fn calibrating_app(ctx: &egui::Context) -> TrackerApp {
        let mut app = make_app_with_video(ctx, "/nonexistent-tracker-test/x.mp4", 400, 300);
        let state = app.state.as_mut().unwrap();
        state.toggle_calibrating();
        state.place_calibration_point(tracker_core::Point::new(0.0, 0.0));
        state.place_calibration_point(tracker_core::Point::new(100.0, 0.0));
        app
    }

    /// The same, over a finished two-rep run with the second rep selected.
    fn calibrating_review_app(ctx: &egui::Context) -> TrackerApp {
        let mut app = calibrating_app(ctx);
        let state = app.state.as_mut().unwrap();
        let bar_path = multi_rep_bar_path(2);
        *state.bar_path_mut() = Some(bar_path.clone());
        *state.results_mut() = Some(state::SessionResults::build(
            bar_path,
            state.calibration().copied(),
            0,
        ));
        state.select_rep(1);
        app
    }

    fn px_per_meter(app: &TrackerApp) -> f64 {
        let calibration = app.state.as_ref().unwrap().calibration();
        calibration.expect("calibrated").px_per_meter()
    }

    fn rep_count(app: &TrackerApp) -> usize {
        let results = app.state.as_ref().unwrap().results();
        results.map_or(0, |r| r.reps.len())
    }

    /// Opens the length field and types `0.35` a key at a time, asserting
    /// nothing is applied while the edit is still going on.
    fn type_length(ctx: &egui::Context, app: &mut TrackerApp) {
        run_editor_frame(ctx, app, vec![]);
        let painted = run_editor_frame(ctx, app, vec![]);
        click_at(ctx, app, position_of(&painted, "0.450"), false);
        let reps = rep_count(app);
        let selected = app.state.as_ref().unwrap().selected_rep();
        for typed in ["0", ".", "3", "5"] {
            run_editor_frame(ctx, app, vec![egui::Event::Text(typed.to_string())]);
            run_editor_frame(ctx, app, vec![]);
            assert!(
                (px_per_meter(app) - 100.0 / 0.45).abs() < 1e-6,
                "applied while typing {typed:?}: {} px/m",
                px_per_meter(app)
            );
            assert_eq!(rep_count(app), reps, "after typing {typed:?}");
            assert_eq!(app.state.as_ref().unwrap().selected_rep(), selected);
        }
    }

    fn assert_typed_length_applied(app: &TrackerApp, how: &str) {
        assert!(
            (px_per_meter(app) - 100.0 / 0.35).abs() < 1e-6,
            "{how}: {} px/m",
            px_per_meter(app)
        );
    }

    #[test]
    fn a_typed_length_applies_once_the_edit_ends() {
        for how in ["Enter", "Tab", "click on the video"] {
            let ctx = egui::Context::default();
            let mut app = calibrating_review_app(&ctx);
            assert_eq!(rep_count(&app), 2);
            type_length(&ctx, &mut app);
            match how {
                "Enter" => drop(run_editor_frame(
                    &ctx,
                    &mut app,
                    vec![key(egui::Key::Enter)],
                )),
                "Tab" => drop(run_editor_frame(&ctx, &mut app, vec![key(egui::Key::Tab)])),
                _ => click_at(&ctx, &mut app, egui::pos2(500.0, 500.0), false),
            }
            for _ in 0..3 {
                run_editor_frame(&ctx, &mut app, vec![]);
            }
            assert_typed_length_applied(&app, how);
            assert_eq!(rep_count(&app), 2, "{how}");
            assert_eq!(app.state.as_ref().unwrap().selected_rep(), Some(1), "{how}");
        }
    }

    #[test]
    fn a_typed_length_survives_leaving_the_field_for_a_mode_button() {
        for button in ["Calibrating", "Place Seed"] {
            for one_frame in [false, true] {
                let ctx = egui::Context::default();
                let mut app = calibrating_review_app(&ctx);
                type_length(&ctx, &mut app);
                let painted = run_editor_frame(&ctx, &mut app, vec![]);
                click_at(&ctx, &mut app, position_of(&painted, button), one_frame);

                let how = format!("{button}, one_frame={one_frame}");
                assert!(!matches!(
                    app.state.as_ref().unwrap().mode(),
                    Mode::Calibrating { .. }
                ));
                assert_typed_length_applied(&app, &how);
            }
        }
    }

    #[test]
    fn a_typed_length_survives_going_straight_to_track() {
        for one_frame in [false, true] {
            let ctx = egui::Context::default();
            let mut app = calibrating_app(&ctx);
            let state = app.state.as_mut().unwrap();
            state.toggle_placing_seed();
            state.place_seed(tracker_core::Point::new(200.0, 150.0));
            state.toggle_calibrating();
            state.place_calibration_point(tracker_core::Point::new(0.0, 0.0));
            state.place_calibration_point(tracker_core::Point::new(100.0, 0.0));

            type_length(&ctx, &mut app);
            let painted = run_editor_frame(&ctx, &mut app, vec![]);
            click_at(&ctx, &mut app, position_of(&painted, "Track"), one_frame);

            assert!(app.state.as_ref().unwrap().is_tracking());
            assert_typed_length_applied(&app, &format!("Track, one_frame={one_frame}"));
        }
    }

    #[test]
    fn dragging_the_length_applies_while_the_button_is_held() {
        let ctx = egui::Context::default();
        let mut app = calibrating_review_app(&ctx);
        run_editor_frame(&ctx, &mut app, vec![]);
        let painted = run_editor_frame(&ctx, &mut app, vec![]);
        let field = position_of(&painted, "0.450");
        run_editor_frame(&ctx, &mut app, vec![egui::Event::PointerMoved(field)]);
        run_editor_frame(&ctx, &mut app, vec![primary_button(field, true)]);
        for dx in [20.0, 40.0] {
            let to = field + egui::vec2(dx, 0.0);
            run_editor_frame(&ctx, &mut app, vec![egui::Event::PointerMoved(to)]);
        }
        assert!(px_per_meter(&app) < 100.0 / 0.45 - 1.0);
    }
}
