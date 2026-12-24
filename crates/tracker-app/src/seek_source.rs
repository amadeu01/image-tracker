//! Random-access single-frame decode via `ffmpeg -ss ... -vframes 1`
//! (task 2.3). Implements `frame_cache::FrameDecoder` so it can sit behind
//! the LRU cache: each call spawns a short-lived ffmpeg process seeking to
//! the requested frame's timestamp and decoding exactly one frame.
//!
//! This trades per-seek latency (process spawn + input-side seek) for O(1)
//! memory regardless of video length, which is the right tradeoff for a
//! scrub bar over a ~2000 frame video: see `frame_cache.rs` for the memory
//! math that ruled out full-video caching.

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use tracker_core::Frame;

use crate::frame_cache::FrameDecoder;
use crate::stderr_tail;
use crate::timeline;

/// Everything that can go wrong seeking to and decoding a single frame.
#[derive(Debug)]
pub enum SeekError {
    FfmpegNotFound,
    Io(std::io::Error),
    /// ffmpeg exited non-zero.
    ProcessFailed {
        stderr: String,
    },
    /// ffmpeg produced no frame at all (e.g. seek past end of stream).
    NoFrameDecoded,
    /// ffmpeg produced fewer bytes than one full frame.
    ShortRead {
        expected: usize,
        got: usize,
    },
}

impl std::fmt::Display for SeekError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SeekError::FfmpegNotFound => write!(f, "ffmpeg not found on PATH; install ffmpeg"),
            SeekError::Io(e) => write!(f, "I/O error decoding frame: {e}"),
            SeekError::ProcessFailed { stderr } => {
                write!(f, "ffmpeg exited with an error: {stderr}")
            }
            SeekError::NoFrameDecoded => {
                write!(f, "ffmpeg produced no frame for the requested seek")
            }
            SeekError::ShortRead { expected, got } => write!(
                f,
                "ffmpeg produced a partial frame: expected {expected} bytes, got {got}"
            ),
        }
    }
}

impl std::error::Error for SeekError {}

impl From<std::io::Error> for SeekError {
    fn from(e: std::io::Error) -> Self {
        SeekError::Io(e)
    }
}

/// Decodes single frames from a video file by index, seeking with ffmpeg's
/// `-ss` on each call. `fps` (as a rational) converts a frame index into a
/// seek timestamp in seconds.
pub struct SeekingFrameDecoder {
    path: PathBuf,
    width: u32,
    height: u32,
    fps_num: u64,
    fps_den: u64,
}

impl SeekingFrameDecoder {
    pub fn new(path: PathBuf, width: u32, height: u32, fps_num: u64, fps_den: u64) -> Self {
        Self {
            path,
            width,
            height,
            fps_num,
            fps_den,
        }
    }
}

/// Runs `command` to completion with no stdin, collecting what it writes.
fn run(mut command: Command) -> Result<Output, SeekError> {
    command
        .stdin(Stdio::null())
        .output()
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => SeekError::FfmpegNotFound,
            // Spawned, or present but not runnable: say what happened.
            _ => SeekError::Io(e),
        })
}

impl FrameDecoder for SeekingFrameDecoder {
    type Error = SeekError;
    type Frame = Frame;

    fn frames_per_second(&self) -> f64 {
        if self.fps_num == 0 || self.fps_den == 0 {
            return 30.0;
        }
        self.fps_num as f64 / self.fps_den as f64
    }

    fn decode_frame(&mut self, index: u64) -> Result<Frame, SeekError> {
        let frame_len = self.width as usize * self.height as usize * 3;

        // `output` reads stdout and stderr together, so neither can fill and
        // stall ffmpeg while the other is being waited on.
        let mut command = Command::new("ffmpeg");
        command.args(timeline::seek_args(
            &self.path,
            self.fps_num,
            self.fps_den,
            index,
        ));
        let output = run(command)?;

        if !output.status.success() {
            return Err(SeekError::ProcessFailed {
                stderr: timeline::without_file_arg(&stderr_tail::tail(&output.stderr), &self.path),
            });
        }
        let buf = output.stdout;

        if buf.is_empty() {
            return Err(SeekError::NoFrameDecoded);
        }
        if buf.len() != frame_len {
            return Err(SeekError::ShortRead {
                expected: frame_len,
                got: buf.len(),
            });
        }

        Frame::new(self.width, self.height, buf).map_err(|_| SeekError::NoFrameDecoded)
        // buffer length already checked above
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ffmpeg_source::FfmpegFrameSource;
    use crate::test_clips::{ffmpeg, TempDir};

    #[test]
    fn decodes_a_real_frame_by_seek() {
        let path = PathBuf::from("../../test_videos/WhatsApp Video 2026-07-05 at 14.03.30.mp4");
        let mut dec = SeekingFrameDecoder::new(path, 1024, 576, 600, 19);
        let frame = dec.decode_frame(100).expect("should decode frame 100");
        assert_eq!(frame.width(), 1024);
        assert_eq!(frame.height(), 576);
    }

    /// Every picture the sequential decoder yields, in order.
    fn decode_all(path: &std::path::Path, width: u32, height: u32) -> Vec<Frame> {
        let mut source =
            FfmpegFrameSource::spawn(path, width, height, 30, 1).expect("ffmpeg should spawn");
        std::iter::from_fn(|| source.next_frame_checked().expect("decode")).collect()
    }

    /// Indices whose seeked picture differs from the sequential one.
    fn disagreements(dec: &mut SeekingFrameDecoder, sequential: &[Frame]) -> Vec<usize> {
        (0..sequential.len())
            .filter(|&i| match dec.decode_frame(i as u64) {
                Ok(frame) => frame.rgb() != sequential[i].rgb(),
                Err(_) => true,
            })
            .collect()
    }

    #[test]
    fn a_frame_index_names_the_same_picture_to_both_decoders_on_a_variable_rate_clip() {
        let dir = TempDir::new("vfr");
        let clip = dir.path().join("vfr.mp4");
        // 3 s at 30 fps with every picture from the 10th on arriving early
        // and twelve pictures dropped.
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
            &clip,
        );

        let sequential = decode_all(&clip, 160, 120);
        assert_eq!(sequential.len(), 90);
        let mut dec = SeekingFrameDecoder::new(clip, 160, 120, 30, 1);
        assert_eq!(disagreements(&mut dec, &sequential), Vec::<usize>::new());
    }

    #[test]
    fn both_decoders_read_the_first_video_stream() {
        let dir = TempDir::new("two-streams");
        let clip = dir.path().join("two.mkv");
        // The second stream is larger, so ffmpeg's own choice would be it.
        ffmpeg(
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=64x48:rate=30:duration=1",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=128x96:rate=30:duration=4",
                "-map",
                "0",
                "-map",
                "1",
                "-c:v",
                "mpeg4",
                "-disposition:v:0",
                "0",
                "-disposition:v:1",
                "0",
            ],
            &clip,
        );

        let sequential = decode_all(&clip, 64, 48);
        assert_eq!(sequential.len(), 30);
        let mut dec = SeekingFrameDecoder::new(clip, 64, 48, 30, 1);
        assert_eq!(disagreements(&mut dec, &sequential), Vec::<usize>::new());
    }

    #[test]
    fn a_missing_binary_is_reported_as_ffmpeg_not_found() {
        let err = run(Command::new("/nonexistent/ffmpeg")).unwrap_err();
        assert!(matches!(err, SeekError::FfmpegNotFound), "got {err}");
    }

    /// Any other failure to run it: here, a file that may not be executed.
    #[cfg(unix)]
    #[test]
    fn a_failure_other_than_a_missing_binary_is_an_io_error() {
        let err = run(Command::new("/dev/null")).unwrap_err();
        assert!(matches!(err, SeekError::Io(_)), "got {err}");
    }

    #[test]
    fn a_seek_failure_names_the_video_as_the_user_does() {
        let missing = std::env::temp_dir().join("tracker-app-no-such-video.mp4");
        let mut dec = SeekingFrameDecoder::new(missing.clone(), 4, 4, 30, 1);

        let message = dec.decode_frame(0).expect_err("no such file").to_string();

        assert!(message.contains(&*missing.to_string_lossy()), "{message}");
        assert!(!message.contains("file:"), "{message}");
    }
}
