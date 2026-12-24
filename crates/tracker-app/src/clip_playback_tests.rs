use std::cell::{Cell, RefCell};
use std::rc::Rc;

use super::*;
use crate::test_clips::{ffmpeg, TempDir};

/// A pretend decoder on a pretend clock. Each "frame" is its own index.
#[derive(Clone)]
struct World {
    start: Instant,
    now: Rc<Cell<Duration>>,
    /// Time a stream takes to open, then per frame.
    seek: Rc<Cell<Duration>>,
    per_frame: Duration,
    /// Frames the video holds.
    length: u64,
    /// The index at which every stream breaks off with an error.
    breaks_at: Option<u64>,
    open: Rc<Cell<usize>>,
    opened: Rc<RefCell<Vec<(u64, u64)>>>,
}

struct FakeStream {
    world: World,
    from: u64,
    to: u64,
    given: u64,
    ready: Duration,
}

impl FrameStream for FakeStream {
    type Frame = u64;

    fn try_next(&mut self) -> Next<u64> {
        let index = self.from + self.given;
        if index > self.to || index >= self.world.length {
            return Next::End(None);
        }
        if self.world.now.get() < self.ready {
            return Next::Pending;
        }
        if self.world.breaks_at == Some(index) {
            return Next::End(Some("broken".to_string()));
        }
        self.ready += self.world.per_frame;
        self.given += 1;
        Next::Frame(index)
    }
}

impl Drop for FakeStream {
    fn drop(&mut self) {
        self.world.open.set(self.world.open.get() - 1);
    }
}

impl World {
    fn new(per_frame_ms: u64) -> Self {
        Self {
            start: Instant::now(),
            now: Rc::default(),
            seek: Rc::new(Cell::new(Duration::from_millis(80))),
            per_frame: Duration::from_millis(per_frame_ms),
            length: 10_000,
            breaks_at: None,
            open: Rc::default(),
            opened: Rc::default(),
        }
    }

    fn player(&self, first: u64, last: u64) -> Player<FakeStream> {
        let world = self.clone();
        Player::new(first, last, 1.0 / 60.0, move |from, to| {
            world.open.set(world.open.get() + 1);
            world.opened.borrow_mut().push((from, to));
            FakeStream {
                world: world.clone(),
                from,
                to,
                given: 0,
                ready: world.now.get() + world.seek.get(),
            }
        })
    }

    /// Asks every `step` for `total`; returns (time, index) of each frame shown.
    fn run(
        &self,
        player: &mut Player<FakeStream>,
        step: Duration,
        total: Duration,
    ) -> Vec<(Duration, u64)> {
        let mut shown = Vec::new();
        while self.now.get() < total {
            let tick = player.poll(self.start + self.now.get());
            assert_eq!(tick.error, None);
            if let Some((index, picture)) = tick.frame {
                assert_eq!(picture, index, "a frame shown under another index");
                shown.push((self.now.get(), index));
            }
            self.now.set(self.now.get() + step);
        }
        shown
    }
}

const TICK: Duration = Duration::from_millis(8);

/// The index a 60 fps loop over `first..=last` is at, `seconds` after it began.
fn expected(first: u64, last: u64, seconds: f64) -> u64 {
    first + (seconds * 60.0 + 1e-6) as u64 % (last - first + 1)
}

/// How many frames behind the clock `index` is, round the loop.
fn behind(first: u64, last: u64, seconds: f64, index: u64) -> u64 {
    let len = last - first + 1;
    (expected(first, last, seconds) + len - index) % len
}

#[test]
fn every_frame_is_shown_at_its_time_when_decoding_keeps_up() {
    let world = World::new(2);
    let mut player = world.player(100, 399);
    let shown = world.run(&mut player, TICK, Duration::from_secs(3));

    let began = shown[0].0;
    for &(at, index) in &shown {
        let seconds = (at - began).as_secs_f64();
        assert!(
            behind(100, 399, seconds, index) <= 1,
            "{index} at {seconds}"
        );
    }
    let indices: Vec<_> = shown.iter().map(|s| s.1).collect();
    assert_eq!(
        indices,
        (100..100 + indices.len() as u64).collect::<Vec<_>>()
    );
    assert!(indices.len() >= 170, "only {} frames", indices.len());
}

#[test]
fn a_slow_screen_leaves_frames_out_and_stays_on_time() {
    let world = World::new(2);
    let mut player = world.player(0, 299);
    let shown = world.run(
        &mut player,
        Duration::from_millis(50),
        Duration::from_secs(3),
    );

    let began = shown[0].0;
    for &(at, index) in &shown {
        let seconds = (at - began).as_secs_f64();
        assert!(behind(0, 299, seconds, index) <= 1, "{index} at {seconds}");
    }
    assert!(shown.len() < 70);
}

#[test]
fn a_slow_decoder_leaves_frames_out_instead_of_slowing_the_clip() {
    // 25 ms a frame: two thirds of the video's rate.
    let world = World::new(25);
    let mut player = world.player(0, 599);
    let shown = world.run(&mut player, TICK, Duration::from_secs(8));

    let began = shown[0].0;
    for &(at, index) in &shown {
        let seconds = (at - began).as_secs_f64();
        let late = behind(0, 599, seconds, index);
        assert!(late <= 40, "{index} is {late} frames late at {seconds}");
    }
}

#[test]
fn the_clip_loops_inside_its_bounds_with_the_next_pass_opened_ahead() {
    let world = World::new(2);
    let mut player = world.player(50, 109);
    let shown = world.run(&mut player, TICK, Duration::from_millis(3500));

    assert!(shown.iter().all(|s| (50..=109).contains(&s.1)));
    let wraps: Vec<_> = shown.windows(2).filter(|w| w[1].1 < w[0].1).collect();
    assert_eq!(wraps.len(), 3);
    for wrap in wraps {
        assert_eq!((wrap[0].1, wrap[1].1), (109, 50));
        assert!(
            wrap[1].0 - wrap[0].0 <= Duration::from_millis(24),
            "{wrap:?}"
        );
    }
    assert_eq!(world.open.get(), 2, "one playing and one ahead");
    drop(player);
    assert_eq!(world.open.get(), 0);
}

#[test]
fn a_video_shorter_than_the_clip_loops_over_what_it_has() {
    let mut world = World::new(2);
    world.length = 80;
    let mut player = world.player(50, 199);
    let shown = world.run(&mut player, TICK, Duration::from_secs(2));

    assert_eq!(player.bounds(), (50, 79));
    assert!(shown.iter().filter(|s| s.1 == 79).count() >= 2);
    assert!(shown.iter().all(|s| (50..=79).contains(&s.1)));
}

#[test]
fn a_skip_past_the_end_of_the_video_does_not_stop_the_clip() {
    let mut world = World::new(25);
    world.length = 300;
    let mut player = world.player(0, 599);
    let shown = world.run(&mut player, TICK, Duration::from_secs(60));

    let last = shown.last().expect("frames").0;
    assert!(last > Duration::from_secs(55), "froze at {last:?}");
}

#[test]
fn a_clip_that_breaks_off_is_an_error_not_a_shorter_loop() {
    let mut world = World::new(2);
    world.breaks_at = Some(70);
    let mut player = world.player(50, 199);

    let mut error = None;
    while error.is_none() && world.now.get() < Duration::from_secs(5) {
        error = player.poll(world.start + world.now.get()).error;
        world.now.set(world.now.get() + TICK);
    }
    assert_eq!(error.as_deref(), Some("broken"));
    assert_eq!(player.bounds(), (50, 199));
}

#[test]
fn a_queue_of_large_frames_is_bounded_in_bytes() {
    assert_eq!(buffered_frames(464, 832), 8);
    for (width, height) in [(1920u32, 1080u32), (3840, 2160)] {
        let bytes = buffered_frames(width, height) * width as usize * height as usize * 3;
        assert!(bytes <= 50_000_000, "{width}x{height} queues {bytes} bytes");
        assert!(buffered_frames(width, height) >= 2);
    }
}

#[test]
fn a_clip_that_gives_no_frame_is_an_error() {
    let mut world = World::new(2);
    world.length = 0;
    let mut player = world.player(5, 20);

    let tick = player.poll(world.start);
    assert_eq!(tick.error.as_deref(), Some("no frame was decoded"));
}

#[test]
fn a_clip_shorter_than_it_takes_to_open_still_plays() {
    let world = World::new(2);
    world.seek.set(Duration::from_millis(1100));
    let mut player = world.player(0, 29);
    let shown = world.run(&mut player, TICK, Duration::from_secs(20));

    // At least one whole pass for every two openings.
    let passes = shown.iter().filter(|s| s.1 == 29).count();
    assert!(passes >= 8, "{passes} passes, {} frames", shown.len());
    let last = shown.last().expect("frames").0;
    assert!(last > Duration::from_secs(17), "froze at {last:?}");
    assert!(world.opened.borrow().len() <= 2 * passes + 3);
}

#[test]
fn a_stream_that_is_slow_to_open_after_a_skip_is_waited_for() {
    // Decoding at two thirds of the video's rate forces skips ahead, and
    // every stream opened after the first takes much longer than it did.
    let world = World::new(25);
    let mut player = world.player(0, 599);
    let mut shown = world.run(&mut player, TICK, Duration::from_secs(1));
    world.seek.set(Duration::from_secs(3));
    shown.extend(world.run(&mut player, TICK, Duration::from_secs(40)));

    // One seek, and never the string of them that shows nothing.
    let gap = shown.windows(2).map(|w| w[1].0 - w[0].0).max();
    assert!(
        gap < Some(Duration::from_secs(4)),
        "stood still for {gap:?}"
    );
}

/// 3 s at 30 fps with pictures arriving early and twelve dropped.
fn variable_rate_clip(dir: &TempDir) -> ClipVideo {
    let path = dir.path().join("vfr.mp4");
    ffmpeg(
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=160x120:rate=30:duration=3",
            "-vf",
            r"settb=1/600,setpts=N*20-if(gte(N\,10)\,6\,0),select=not(between(n\,40\,51))",
            "-fps_mode",
            "vfr",
            "-enc_time_base",
            "1/600",
            "-video_track_timescale",
            "600",
            "-c:v",
            "mpeg4",
        ],
        &path,
    );
    ClipVideo {
        path,
        width: 160,
        height: 120,
        fps_num: 30,
        fps_den: 1,
    }
}

fn take_all(clip: &mut FfmpegClip) -> Vec<Frame> {
    let started = Instant::now();
    let mut frames = Vec::new();
    loop {
        match clip.try_next() {
            Next::Frame(frame) => frames.push(frame),
            Next::Pending => {
                assert!(started.elapsed() < Duration::from_secs(60), "no frames");
                thread::sleep(Duration::from_millis(5));
            }
            Next::End(error) => {
                assert_eq!(error, None);
                return frames;
            }
        }
    }
}

#[test]
fn a_streamed_index_names_the_picture_the_sequential_decoder_gives_it() {
    let dir = TempDir::new("clip-vfr");
    let video = variable_rate_clip(&dir);
    let mut source =
        FfmpegFrameSource::spawn(&video.path, 160, 120, 30, 1).expect("ffmpeg should spawn");
    let sequential: Vec<Frame> =
        std::iter::from_fn(|| source.next_frame_checked().expect("decode")).collect();

    for (first, last) in [(0, 89), (7, 60), (49, 89), (45, 45)] {
        let streamed = take_all(&mut FfmpegClip::open(&video, first, last));
        let wanted = &sequential[first as usize..=last as usize];
        assert_eq!(streamed.len(), wanted.len(), "{first}..={last}");
        for (k, (a, b)) in streamed.iter().zip(wanted).enumerate() {
            assert!(a.rgb() == b.rgb(), "frame {} differs", first + k as u64);
        }
    }
}

/// Whether any process has `dir` among its arguments.
fn ffmpeg_running_on(dir: &TempDir) -> bool {
    Command::new("pgrep")
        .arg("-f")
        .arg(dir.path())
        .status()
        .expect("run pgrep")
        .success()
}

#[test]
fn dropping_a_clip_leaves_no_ffmpeg_behind() {
    let dir = TempDir::new("clip-drop");
    let video = variable_rate_clip(&dir);
    // One dropped while it is still starting, one once it is blocked on us.
    drop(FfmpegClip::open(&video, 0, 89));
    let mut clip = FfmpegClip::open(&video, 0, 89);
    while matches!(clip.try_next(), Next::Pending) {
        thread::sleep(Duration::from_millis(1));
    }
    drop(clip);
    assert!(!ffmpeg_running_on(&dir));
}

#[test]
fn a_clip_of_a_missing_video_says_why() {
    let dir = TempDir::new("clip-missing");
    let mut video = variable_rate_clip(&dir);
    video.path = dir.path().join("gone.mp4");
    let mut clip = FfmpegClip::open(&video, 0, 9);
    let started = Instant::now();
    let why = loop {
        match clip.try_next() {
            Next::Pending => thread::sleep(Duration::from_millis(5)),
            Next::End(Some(why)) => break why,
            other => panic!("{other:?}"),
        }
        assert!(started.elapsed() < Duration::from_secs(60));
    };
    assert!(why.contains("gone.mp4") && !why.contains("file:"), "{why}");
}
