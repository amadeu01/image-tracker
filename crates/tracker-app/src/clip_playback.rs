//! Playing a span of frames, a rep's clip, at the video's own speed.
//!
//! A seek per frame starts an ffmpeg and decodes the lead-in every time, which
//! is several times slower than the video. Here one ffmpeg streams the whole
//! span ([`FfmpegClip`]) and [`Player`] picks the frame the clock has reached,
//! leaving out any it is too late for. The pass after the current one is
//! opened ahead, so the loop does not stall where it wraps. Frame indices
//! name the same pictures as everywhere else (`timeline.rs`).

use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use tracker_core::{Frame, FrameSource};

use crate::ffmpeg_source::FfmpegFrameSource;
use crate::stderr_tail::StderrTail;
use crate::timeline;

/// What an [`FfmpegClip`] may queue ahead of the player, and the frames that
/// comes to at most and at least. There are two clips while one plays.
const QUEUE_BYTES: usize = 32 * 1024 * 1024;
const MOST_QUEUED_FRAMES: usize = 8;
/// Two, so that a screen slower than the video finds the frame it skips to.
const FEWEST_QUEUED_FRAMES: usize = 2;
/// How far the decoder may fall behind the clock before the player gives up on
/// the frames in between and seeks ahead.
const MAX_LAG_SECONDS: f64 = 0.5;
/// How soon to look again for a frame that is due but not decoded yet.
const PENDING_WAIT: Duration = Duration::from_millis(4);

/// What a stream has for the player right now.
#[derive(Debug)]
pub enum Next<F> {
    Frame(F),
    /// Still decoding.
    Pending,
    /// No more frames; the reason if it failed.
    End(Option<String>),
}

/// Frames in index order, taken without waiting. Dropping one stops whatever
/// produces them.
pub trait FrameStream {
    type Frame;
    fn try_next(&mut self) -> Next<Self::Frame>;
}

/// One ffmpeg decoding a span of a video. The process is started and read on
/// a thread of its own, and killed on drop.
pub struct FfmpegClip {
    frames: Receiver<Result<Frame, String>>,
    child: Arc<Mutex<Slot>>,
}

#[derive(Default)]
struct Slot {
    child: Option<Child>,
    /// Set on drop, for a drop that comes before the child exists.
    closed: bool,
}

/// What it takes to decode a video.
#[derive(Debug, Clone)]
pub struct ClipVideo {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub fps_num: u64,
    pub fps_den: u64,
}

/// Frames queued for a `width x height` video.
fn buffered_frames(width: u32, height: u32) -> usize {
    let frame = (width as usize * height as usize * 3).max(1);
    (QUEUE_BYTES / frame).clamp(FEWEST_QUEUED_FRAMES, MOST_QUEUED_FRAMES)
}

impl FfmpegClip {
    /// Frames `first..=last` of `video`.
    pub fn open(video: &ClipVideo, first: u64, last: u64) -> Self {
        let (send, frames) = sync_channel(buffered_frames(video.width, video.height));
        let child = Arc::new(Mutex::new(Slot::default()));
        let slot = Arc::clone(&child);
        let video = video.clone();
        thread::spawn(move || {
            if let Err(e) = decode(&video, first, last, &slot, &send) {
                // Nobody is listening once the clip has been dropped.
                let _ = send.send(Err(e));
            }
        });
        Self { frames, child }
    }
}

/// Runs ffmpeg and hands its frames over until the span ends or the receiver
/// is gone. An error if ffmpeg failed, or complained and gave fewer frames
/// than asked for: without a complaint the video is just shorter.
fn decode(
    video: &ClipVideo,
    first: u64,
    last: u64,
    slot: &Mutex<Slot>,
    send: &SyncSender<Result<Frame, String>>,
) -> Result<(), String> {
    let count = last.saturating_sub(first) + 1;
    let (stdout, mut log) = {
        // Held while spawning, so that a drop cannot miss the child.
        let mut slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.closed {
            return Ok(());
        }
        let mut child = Command::new("ffmpeg")
            .args(timeline::clip_args(
                &video.path,
                video.fps_num,
                video.fps_den,
                first,
                count,
            ))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot run ffmpeg: {e}"))?;
        let stdout = child.stdout.take().ok_or("no ffmpeg output")?;
        let log = StderrTail::drain(child.stderr.take());
        slot.child = Some(child);
        (stdout, log)
    };
    let forwarded = forward(stdout, video.width, video.height, send);
    if matches!(forwarded, Ok(None)) {
        // Nobody is listening: the drop kills ffmpeg.
        return Ok(());
    }
    // Its output has ended, so it is exiting. Waited for outside the lock.
    let child = slot
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .child
        .take();
    let status = child.and_then(|mut child| child.wait().ok());
    let log = timeline::without_file_arg(log.join().trim(), &video.path);
    let why = match forwarded {
        Err(e) => e,
        Ok(_) if status.is_some_and(|s| !s.success()) => "ffmpeg failed".to_string(),
        Ok(sent) if sent.is_some_and(|n| n < count) && !log.is_empty() => String::new(),
        Ok(_) => {
            if !log.is_empty() {
                tracing::warn!(log = %log, "ffmpeg complained while playing a clip");
            }
            return Ok(());
        }
    };
    Err(if log.is_empty() { why } else { log })
}

/// Sends every frame on: how many once the output ends, `None` if the
/// receiver went first.
fn forward(
    stdout: impl Read,
    width: u32,
    height: u32,
    send: &SyncSender<Result<Frame, String>>,
) -> Result<Option<u64>, String> {
    let mut source = FfmpegFrameSource::from_reader(stdout, width, height);
    let mut sent = 0;
    while let Some(frame) = source.next_frame().map_err(|e| e.to_string())? {
        if send.send(Ok(frame)).is_err() {
            return Ok(None);
        }
        sent += 1;
    }
    Ok(Some(sent))
}

impl FrameStream for FfmpegClip {
    type Frame = Frame;

    fn try_next(&mut self) -> Next<Frame> {
        match self.frames.try_recv() {
            Ok(Ok(frame)) => Next::Frame(frame),
            Ok(Err(e)) => Next::End(Some(e)),
            Err(TryRecvError::Empty) => Next::Pending,
            Err(TryRecvError::Disconnected) => Next::End(None),
        }
    }
}

impl Drop for FfmpegClip {
    fn drop(&mut self) {
        let mut slot = self.child.lock().unwrap_or_else(PoisonError::into_inner);
        slot.closed = true;
        if let Some(mut child) = slot.child.take() {
            // It may have ended already. A killed child is reaped at once.
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// What a [`Player`] has to say at one moment.
#[derive(Debug)]
pub struct Tick<F> {
    /// The frame to show now, if it is not the one already shown.
    pub frame: Option<(u64, F)>,
    /// When to ask again.
    pub wait: Duration,
    /// Why nothing can be played. The player is finished.
    pub error: Option<String>,
}

struct Running<S> {
    stream: S,
    /// Index of the next frame the stream will give.
    next_index: u64,
    /// The index it was opened at.
    opened_at: u64,
    ended: bool,
}

/// Loops over `first..=last` by the clock: frame `first + k` is shown `k`
/// frame times after `first` was.
pub struct Player<S: FrameStream> {
    open: Box<dyn FnMut(u64, u64) -> S>,
    first: u64,
    last: u64,
    frame_seconds: f64,
    current: Running<S>,
    /// The pass after this one.
    ahead: Option<S>,
    /// When `first` was due in this pass. `None` until a frame arrives.
    origin: Option<Instant>,
    /// When the player was first asked, and how long after that a frame came:
    /// what a seek costs, in frames.
    asked: Option<Instant>,
    seek_cost: Option<u64>,
}

impl<S: FrameStream> Player<S> {
    /// `open(from, to)` starts a stream of the frames `from..=to`.
    pub fn new(
        first: u64,
        last: u64,
        frame_seconds: f64,
        mut open: impl FnMut(u64, u64) -> S + 'static,
    ) -> Self {
        let current = Running::new(open(first, last), first);
        Self {
            open: Box::new(open),
            first,
            last: last.max(first),
            frame_seconds,
            current,
            ahead: None,
            origin: None,
            asked: None,
            seek_cost: None,
        }
    }

    pub fn bounds(&self) -> (u64, u64) {
        (self.first, self.last)
    }

    /// Frames from `first` that the clock has passed.
    fn frames_since(&self, origin: Instant, now: Instant) -> u64 {
        // The margin absorbs float error at a frame's exact time.
        (now.saturating_duration_since(origin).as_secs_f64() / self.frame_seconds + 1e-6) as u64
    }

    fn time_of(&self, index: u64) -> Duration {
        Duration::from_secs_f64((index - self.first) as f64 * self.frame_seconds)
    }

    /// Starts the next pass if this one's time is up.
    fn wrap(&mut self, now: Instant) {
        let Some(origin) = self.origin else {
            return;
        };
        if !self.current.ended && self.current.is_unheard() {
            // Its time went by while it was opening. Another would take as
            // long, so wait for this one and start the clock when it speaks.
            self.origin = None;
            return;
        }
        let pass = self.time_of(self.last + 1);
        let elapsed = now.saturating_duration_since(origin);
        if elapsed < pass {
            return;
        }
        // After a long stall, start the clock again instead of racing on.
        self.origin = (elapsed < pass * 2).then(|| origin + pass);
        let stream = self
            .ahead
            .take()
            .unwrap_or_else(|| (self.open)(self.first, self.last));
        self.current = Running::new(stream, self.first);
    }

    pub fn poll(&mut self, now: Instant) -> Tick<S::Frame> {
        let asked = *self.asked.get_or_insert(now);
        self.wrap(now);
        let mut due = self.origin.map_or(self.current.next_index, |o| {
            self.first + self.frames_since(o, now)
        });
        let mut frame = None;
        while !self.current.ended && self.current.next_index <= due.min(self.last) {
            match self.current.stream.try_next() {
                Next::Frame(picture) => {
                    let index = self.current.next_index;
                    self.current.next_index += 1;
                    frame = Some((index, picture));
                    if self.origin.is_none() {
                        self.origin = now.checked_sub(self.time_of(index));
                        due = index;
                        let frames = |d: Duration| (d.as_secs_f64() / self.frame_seconds) as u64;
                        self.seek_cost
                            .get_or_insert(frames(now.saturating_duration_since(asked)).max(1));
                    }
                }
                Next::Pending => {
                    // A pass starts when its first frame is there.
                    if self.current.next_index == self.first {
                        self.origin = None;
                    }
                    break;
                }
                Next::End(Some(why)) => return Tick::failed(why),
                Next::End(None) => {
                    self.current.ended = true;
                    if self.current.next_index == self.first {
                        return Tick::failed("no frame was decoded".to_string());
                    }
                    if self.current.is_unheard() {
                        // Sought past the end of the video: play from the
                        // start again.
                        let stream = (self.open)(self.first, self.last);
                        self.current = Running::new(stream, self.first);
                        self.origin = None;
                        break;
                    }
                    // The video is shorter than the span: loop over what
                    // there is.
                    self.last = self.current.next_index - 1;
                    self.ahead = None;
                }
            }
        }
        if frame.is_some() && self.ahead.is_none() {
            self.ahead = Some((self.open)(self.first, self.last));
        }
        self.skip_if_too_far_behind(due);
        let wait = match self.origin {
            Some(origin) if self.current.next_index > due || self.current.ended => {
                let index = if self.current.ended {
                    self.last + 1
                } else {
                    self.current.next_index
                };
                (origin + self.time_of(index)).saturating_duration_since(now)
            }
            _ => PENDING_WAIT,
        };
        Tick {
            frame,
            wait,
            error: None,
        }
    }

    /// Seeks ahead of the clock when decoding cannot keep up with it, so the
    /// clip keeps the video's speed and leaves frames out.
    fn skip_if_too_far_behind(&mut self, due: u64) {
        let allowed = (MAX_LAG_SECONDS / self.frame_seconds).ceil() as u64;
        let behind = due.saturating_sub(self.current.next_index);
        // A stream not heard from yet is still opening: another would be too.
        let waiting = self.current.ended || self.current.is_unheard();
        if self.origin.is_none() || waiting || behind < allowed {
            return;
        }
        let target = due
            .saturating_add(self.seek_cost.unwrap_or(1))
            .min(self.last);
        if target > self.current.next_index {
            self.current = Running::new((self.open)(target, self.last), target);
        }
    }
}

impl<F> Tick<F> {
    fn failed(why: String) -> Self {
        Self {
            frame: None,
            wait: PENDING_WAIT,
            error: Some(why),
        }
    }
}

impl<S> Running<S> {
    /// Whether no frame has come from it yet.
    fn is_unheard(&self) -> bool {
        self.next_index == self.opened_at
    }

    fn new(stream: S, from: u64) -> Self {
        Self {
            stream,
            next_index: from,
            opened_at: from,
            ended: false,
        }
    }
}

#[cfg(test)]
#[path = "clip_playback_tests.rs"]
mod tests;
