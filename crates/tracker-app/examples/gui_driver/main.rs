//! Drives the real `TrackerApp` window from a script, for end-to-end checks
//! by hand (`scripts/gui-e2e.sh`). It needs a display.
//!
//! `gui_driver <video> <script> <screenshot-dir>`
//!
//! With a folder for a video the window opens without one. `GUI_WINDOW`
//! (`900x600`) sets the size of the window.
//!
//! Input is injected through eframe's `raw_input_hook` and the screenshots
//! are the app's own rendering, so no screen or accessibility permission is
//! needed. The video's folder gets the app's exports and `HOME` its settings:
//! point both at copies. Exit status: 0 the script ran through, 1 something it
//! waited for never happened, 2 bad arguments or script, 3 the window stopped
//! drawing.

mod script;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;
use tracker_app::{app::TrackerApp, ffprobe};

use script::{Command, Step};

/// How long one step may wait for what it needs, unless `GUI_STEP_TIMEOUT`
/// (seconds) says otherwise. Generous, for slow machines.
const STEP_TIMEOUT_SECONDS: u64 = 180;
/// How long the window may go without drawing a frame.
const STALL_TIMEOUT: u64 = 30;
/// How long the window may be open, unless `GUI_RUN_TIMEOUT` (seconds) says
/// otherwise.
const RUN_TIMEOUT_SECONDS: u64 = 300;

/// How the run ended; `None` while it has not.
type Outcome = Arc<Mutex<Option<Result<(), String>>>>;

struct Driver {
    app: TrackerApp,
    steps: Vec<Step>,
    at: usize,
    /// Set once the current step's input has been sent.
    sent: bool,
    since: Instant,
    step_timeout: Duration,
    /// What the current `still` or `advances` step saw last.
    seen: Option<(u64, u64)>,
    /// When `seen` last changed, for `settle`.
    changed_at: Instant,
    /// Frame changes the current `advances` step has counted.
    changes: u32,
    /// Injected one per frame.
    queued: Vec<egui::Event>,
    /// What the last frame painted.
    texts: Vec<(String, egui::Rect)>,
    picture: Option<egui::Rect>,
    /// Where `aim` pointed.
    aimed: Option<egui::Pos2>,
    /// Screenshot asked for and not yet saved.
    shot: Option<String>,
    failure: Option<String>,
    video_dir: PathBuf,
    out: PathBuf,
    outcome: Outcome,
    frames_drawn: Arc<AtomicU64>,
    started: Instant,
}

impl Driver {
    fn say(&self, message: &str) {
        println!("[{:6.1}s] {message}", self.started.elapsed().as_secs_f32());
    }

    /// Every painted text containing `wanted`, exact matches only if there are
    /// any, topmost first.
    fn find(&self, wanted: &str) -> Vec<egui::Rect> {
        let matching = |exact: bool| -> Vec<egui::Rect> {
            self.texts
                .iter()
                .filter(|(t, _)| {
                    if exact {
                        t == wanted
                    } else {
                        t.contains(wanted)
                    }
                })
                .map(|(_, r)| *r)
                .collect()
        };
        let mut hits = matching(true);
        if hits.is_empty() {
            hits = matching(false);
        }
        hits.sort_by(|a, b| a.top().total_cmp(&b.top()));
        hits
    }

    fn click(&mut self, pos: egui::Pos2) {
        self.queued.push(egui::Event::PointerMoved(pos));
        for pressed in [true, false] {
            self.queued.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
    }

    /// The scrub bar's frame box: the current frame number standing between
    /// the two step buttons.
    fn frame_box(&self) -> Option<egui::Pos2> {
        let current = self.app.state.as_ref()?.current_frame().to_string();
        let prev = *self.find("<< prev").first()?;
        let next = *self.find("next >>").first()?;
        self.find(&current)
            .into_iter()
            .map(|r| r.center())
            .find(|c| {
                c.x > prev.right()
                    && c.x < next.left()
                    && (c.y - prev.center().y).abs() < prev.height()
            })
    }

    /// The window position of a video pixel.
    fn on_picture(&self, x: f32, y: f32) -> Option<egui::Pos2> {
        let picture = self.picture?;
        let video = *self.app.state.as_ref()?.metadata();
        Some(egui::pos2(
            picture.left() + x / video.display_width() as f32 * picture.width(),
            picture.top() + y / video.display_height() as f32 * picture.height(),
        ))
    }

    /// Whether the app is not still saying that it decodes a picture.
    fn picture_is_current(&self) -> bool {
        self.find("decoding").is_empty() && self.find("Decoding").is_empty()
    }

    /// The frame on show and the number of frames tracked so far.
    fn progress(&self) -> Option<(u64, u64)> {
        let state = self.app.state.as_ref()?;
        Some((state.current_frame(), state.tracking_run().frames_processed))
    }

    /// Whether `value` stands just under `label`, as in the value cards.
    fn stat_reads(&self, label: &str, value: &str) -> bool {
        let values = self.find(value);
        let exact = |text: &str| self.texts.iter().any(|(t, _)| t == text);
        exact(value)
            && self.find(label).iter().any(|l| {
                values.iter().any(|v| {
                    (v.left() - l.left()).abs() < 8.0
                        && (-2.0..30.0).contains(&(v.top() - l.bottom()))
                })
            })
    }

    fn still(&mut self, seconds: f32) -> Result<bool, String> {
        let now = self.progress().ok_or("no video is open")?;
        let first = *self.seen.get_or_insert(now);
        if now != first {
            return Err(format!(
                "it moved: (frame, tracked) went from {first:?} to {now:?}"
            ));
        }
        Ok(self.since.elapsed().as_secs_f32() >= seconds)
    }

    fn settle(&mut self, seconds: f32) -> Result<bool, String> {
        let now = self.progress().ok_or("no video is open")?;
        if self.seen.replace(now) != Some(now) {
            self.changed_at = Instant::now();
        }
        Ok(self.changed_at.elapsed().as_secs_f32() >= seconds)
    }

    fn advances(&mut self, count: u32, first: u64, last: u64) -> Result<bool, String> {
        let now = self.progress().ok_or("no video is open")?;
        if !(first..=last).contains(&now.0) {
            return Err(format!("frame {} is outside {first}..{last}", now.0));
        }
        if self
            .seen
            .replace(now)
            .is_some_and(|before| before.0 != now.0)
        {
            self.changes += 1;
        }
        Ok(self.changes >= count)
    }

    fn file_beside_the_video(&self, part: &str) -> bool {
        std::fs::read_dir(&self.video_dir).is_ok_and(|entries| {
            entries
                .flatten()
                .any(|e| e.file_name().to_string_lossy().contains(part))
        })
    }

    /// Tries the current step. `Ok(true)` once it is done.
    fn attempt(&mut self, command: &Command) -> Result<bool, String> {
        Ok(match command {
            Command::Wait(seconds) => self.since.elapsed().as_secs_f32() >= *seconds,
            Command::WaitFor(text) => !self.find(text).is_empty(),
            Command::WaitGone(text) => self.find(text).is_empty(),
            Command::WaitFile(part) => self.file_beside_the_video(part),
            Command::WaitPicture => self.picture.is_some() && self.picture_is_current(),
            Command::Stat(label, value) => self.stat_reads(label, value),
            Command::OnPicture(text) => self.picture.is_some_and(|picture| {
                self.find(text).iter().any(|r| picture.contains(r.center()))
            }),
            Command::Still(seconds) => self.still(*seconds)?,
            Command::Settle(seconds) => self.settle(*seconds)?,
            Command::Advances(count, first, last) => self.advances(*count, *first, *last)?,
            Command::Click(label) => match self.find(label).first() {
                Some(r) => {
                    self.click(r.center());
                    true
                }
                None => false,
            },
            // The app ignores a click while the picture is of another frame.
            Command::Video(x, y) => match self.on_picture(*x, *y) {
                Some(pos) if self.picture_is_current() => {
                    self.click(pos);
                    true
                }
                _ => false,
            },
            Command::Aim(x, y) => match self.on_picture(*x, *y) {
                Some(pos) if self.picture_is_current() => {
                    self.aimed = Some(pos);
                    true
                }
                _ => false,
            },
            Command::Fire => {
                let pos = self.aimed.ok_or("nothing was aimed at")?;
                self.click(pos);
                true
            }
            Command::Frame(frame) => self.type_frame(*frame)?,
            Command::Key(key) => {
                for pressed in [true, false] {
                    self.queued.push(egui::Event::Key {
                        key: *key,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    });
                }
                true
            }
            Command::Shot(name) => {
                self.shot = Some(name.clone());
                true
            }
            Command::Texts => {
                for (text, r) in &self.texts {
                    println!("   {:4.0},{:4.0} {text:?}", r.left(), r.top());
                }
                true
            }
            Command::Open(name) => {
                self.app.open_video(self.video_dir.join(name));
                true
            }
            Command::Close => {
                self.at = self.steps.len();
                true
            }
        })
    }

    /// Clicks the frame box, types the number and presses Enter, then checks
    /// that the app went there.
    fn type_frame(&mut self, frame: u64) -> Result<bool, String> {
        if self.sent {
            let now = self.app.state.as_ref().map(|s| s.current_frame());
            return match now {
                Some(now) if now == frame => Ok(true),
                _ => Err(format!("the frame box left the app on frame {now:?}")),
            };
        }
        let Some(pos) = self.frame_box() else {
            return Ok(false);
        };
        self.click(pos);
        // The box becomes a text field on the frame after the click.
        self.queued.push(egui::Event::PointerMoved(pos));
        self.queued.push(egui::Event::Text(frame.to_string()));
        self.queued.push(egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        self.queued.push(egui::Event::PointerMoved(pos));
        self.sent = true;
        Ok(false)
    }

    fn step(&mut self, ctx: &egui::Context) {
        // A screenshot that never arrives must not hang the run.
        if self.shot.is_some() && self.since.elapsed() > self.step_timeout {
            let why = self
                .failure
                .take()
                .unwrap_or_else(|| format!("no screenshot after {:?}", self.step_timeout));
            self.end(ctx, Err(why));
            return;
        }
        if !self.queued.is_empty() || self.shot.is_some() {
            return;
        }
        if let Some(failure) = self.failure.take() {
            // Its screenshot has been saved by now.
            self.end(ctx, Err(failure));
            return;
        }
        let Some(step) = self.steps.get(self.at).cloned() else {
            self.end(ctx, Ok(()));
            return;
        };
        let result = self.attempt(&step.command).and_then(|done| {
            if !done && self.since.elapsed() > self.step_timeout {
                Err(format!("still not there after {:?}", self.step_timeout))
            } else {
                Ok(done)
            }
        });
        match result {
            Ok(true) => {
                self.say(&step.source);
                // `close` has already moved past the end.
                self.at = self.steps.len().min(self.at + 1);
                self.sent = false;
                self.seen = None;
                self.changes = 0;
                self.since = Instant::now();
            }
            Ok(false) => {}
            Err(why) => {
                self.shot = Some(format!("failure-line-{}", step.line));
                self.failure = Some(format!("line {} `{}`: {why}", step.line, step.source));
                // The screenshot gets its own time to arrive.
                self.since = Instant::now();
            }
        }
    }

    fn end(&mut self, ctx: &egui::Context, result: Result<(), String>) {
        if let Ok(mut outcome) = self.outcome.lock() {
            outcome.get_or_insert(result);
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Notes what this frame painted, and where the video picture is.
    fn read_screen(&mut self, ctx: &egui::Context) {
        let layers: Vec<_> = ctx.memory(|m| m.layer_ids().collect());
        let mut texts = Vec::new();
        // The largest textured shape; thumbnails are smaller.
        let mut picture: Option<egui::Rect> = None;
        ctx.graphics(|graphics| {
            for id in layers {
                let Some(list) = graphics.get(id) else {
                    continue;
                };
                for clipped in list.all_entries() {
                    let mut stack = vec![&clipped.shape];
                    while let Some(shape) = stack.pop() {
                        let textured = match shape {
                            egui::Shape::Vec(shapes) => {
                                stack.extend(shapes);
                                None
                            }
                            egui::Shape::Text(t) => {
                                let r = shape.visual_bounding_rect();
                                if clipped.clip_rect.intersects(r) {
                                    texts.push((t.galley.text().to_string(), r));
                                }
                                None
                            }
                            egui::Shape::Mesh(mesh) => (mesh.texture_id
                                != egui::TextureId::default())
                            .then(|| mesh.calc_bounds()),
                            egui::Shape::Rect(r) => {
                                (r.fill_texture_id != egui::TextureId::default()).then_some(r.rect)
                            }
                            _ => None,
                        };
                        if let Some(r) = textured {
                            if picture.is_none_or(|best| r.area() > best.area()) {
                                picture = Some(r);
                            }
                        }
                    }
                }
            }
        });
        self.texts = texts;
        self.picture = picture;
    }

    fn save(&mut self, image: &egui::ColorImage) {
        let Some(name) = self.shot.take() else {
            return;
        };
        let path = self.out.join(format!("{name}.png"));
        let saved = image::save_buffer(
            &path,
            image.as_raw(),
            image.width() as u32,
            image.height() as u32,
            image::ColorType::Rgba8,
        );
        match saved {
            Ok(()) => self.say(&format!("saved {}", path.display())),
            Err(e) => self.failure = Some(format!("cannot save {}: {e}", path.display())),
        }
    }
}

impl eframe::App for Driver {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        // Real mouse and keyboard input would disturb the script.
        raw.events
            .retain(|e| matches!(e, egui::Event::Screenshot { .. }));
        raw.modifiers = egui::Modifiers::NONE;
        for event in raw.events.clone() {
            if let egui::Event::Screenshot { image, .. } = event {
                self.save(&image);
            }
        }
        if !self.queued.is_empty() {
            raw.events.push(self.queued.remove(0));
        }
    }

    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.frames_drawn.fetch_add(1, Ordering::Relaxed);
        self.app.update(ctx, frame);
        self.read_screen(ctx);
        let waiting_for_shot = self.shot.is_some();
        self.step(ctx);
        if !waiting_for_shot && self.shot.is_some() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot);
        }
        ctx.request_repaint();
    }

    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        self.app.on_exit(gl);
    }
}

/// Ends the process if the window stops drawing, which no step timeout would
/// notice.
fn watch_for_a_stall(frames_drawn: Arc<AtomicU64>) {
    std::thread::spawn(move || {
        let mut last = 0;
        loop {
            std::thread::sleep(Duration::from_secs(STALL_TIMEOUT));
            let drawn = frames_drawn.load(Ordering::Relaxed);
            if drawn == last {
                eprintln!(
                    "the window drew nothing for {STALL_TIMEOUT} s: is the screen asleep or locked?"
                );
                std::process::exit(3);
            }
            last = drawn;
        }
    });
}

/// Ends the process after `limit`, or when whoever started it is gone, so that
/// a window nobody looks after does not stay open and keep its memory.
fn never_stay_behind(limit: Duration) {
    let started = Instant::now();
    let starter = parent_process();
    std::thread::spawn(move || {
        let why = loop {
            std::thread::sleep(Duration::from_secs(1));
            if started.elapsed() > limit {
                break format!("the script took more than {limit:?}");
            }
            if parent_process() != starter {
                break "whoever started this is gone".to_string();
            }
        };
        eprintln!("FAILED: {why}");
        std::process::exit(4);
    });
}

#[cfg(unix)]
fn parent_process() -> Option<u32> {
    Some(std::os::unix::process::parent_id())
}

#[cfg(not(unix))]
fn parent_process() -> Option<u32> {
    None
}

/// The seconds in the variable `name`, if it is set to a number.
fn seconds_from(name: &str, default: u64) -> Duration {
    let set = std::env::var(name).ok().and_then(|s| s.parse().ok());
    Duration::from_secs(set.unwrap_or(default))
}

/// Everything read from the command line before a window is opened.
fn prepare(args: &[String]) -> Result<(TrackerApp, Vec<Step>, PathBuf, PathBuf), String> {
    let [video, script, out] = args else {
        return Err("usage: gui_driver <video> <script> <screenshot-dir>".to_string());
    };
    let video = PathBuf::from(video);
    let text = std::fs::read_to_string(script).map_err(|e| format!("cannot read {script}: {e}"))?;
    let steps = script::parse(&text).map_err(|e| format!("{script}: {e}"))?;
    std::fs::create_dir_all(out).map_err(|e| format!("cannot create {out}: {e}"))?;
    if video.is_dir() {
        return Ok((TrackerApp::empty(), steps, video, PathBuf::from(out)));
    }
    let metadata =
        ffprobe::probe(&video).map_err(|e| format!("cannot open {}: {e}", video.display()))?;
    let video_dir = video
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .to_path_buf();
    Ok((
        TrackerApp::new(video, metadata),
        steps,
        video_dir,
        PathBuf::from(out),
    ))
}

/// `GUI_WINDOW`, else the size the app has at first.
fn window_size() -> Result<[f32; 2], String> {
    let Ok(wanted) = std::env::var("GUI_WINDOW") else {
        return Ok([1280.0, 820.0]);
    };
    wanted
        .split_once('x')
        .and_then(|(width, height)| Some([width.parse().ok()?, height.parse().ok()?]))
        .ok_or_else(|| format!("GUI_WINDOW is not a size like 900x600: {wanted}"))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let ready = prepare(&args).and_then(|ready| Ok((ready, window_size()?)));
    let ((app, steps, video_dir, out), window) = match ready {
        Ok(ready) => ready,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    never_stay_behind(seconds_from("GUI_RUN_TIMEOUT", RUN_TIMEOUT_SECONDS));
    let outcome: Outcome = Arc::default();
    let frames_drawn: Arc<AtomicU64> = Arc::default();
    watch_for_a_stall(Arc::clone(&frames_drawn));
    let driver = Driver {
        app,
        steps,
        at: 0,
        sent: false,
        since: Instant::now(),
        step_timeout: seconds_from("GUI_STEP_TIMEOUT", STEP_TIMEOUT_SECONDS),
        seen: None,
        changed_at: Instant::now(),
        changes: 0,
        queued: Vec::new(),
        texts: Vec::new(),
        picture: None,
        aimed: None,
        shot: None,
        failure: None,
        video_dir,
        out,
        outcome: Arc::clone(&outcome),
        frames_drawn,
        started: Instant::now(),
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(window)
            .with_active(false),
        ..Default::default()
    };
    let window = eframe::run_native(
        "Image Tracker (scripted check)",
        options,
        Box::new(move |_| Ok(Box::new(driver))),
    );
    if let Err(e) = window {
        eprintln!("cannot open a window: {e}");
        return ExitCode::from(3);
    }
    let result = outcome.lock().ok().and_then(|mut o| o.take());
    match result {
        Some(Ok(())) => ExitCode::SUCCESS,
        Some(Err(why)) => {
            eprintln!("FAILED {why}");
            ExitCode::from(1)
        }
        None => {
            eprintln!("FAILED: the window closed before the script ended");
            ExitCode::from(1)
        }
    }
}
