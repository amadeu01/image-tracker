//! ffmpeg encode adapter (task 3.2): `VideoSink` port implementation.
//!
//! Spawns `ffmpeg -f rawvideo -pix_fmt rgb24 -i - ... -c:v libx264 <out.mp4>`
//! and streams frames to its stdin, one `width * height * 3` chunk at a
//! time. See ADR 0001 — video IO shells out to the ffmpeg binary rather
//! than linking an encode library.
//!
//! The writer logic is factored out as `FfmpegVideoSink<W>`, generic over
//! any `io::Write`, so it is unit-testable against an in-memory buffer
//! without spawning a real process (mirrors `FfmpegFrameSource<R>` in
//! `ffmpeg_source.rs` on the decode side).

use std::io::{self, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::AtomicBool;

use tracker_core::{Frame, VideoSink};

use crate::background;
use crate::partial_file::PartialFile;
use crate::save_error::SaveProblem;
use crate::stderr_tail::StderrTail;
use crate::timeline;

/// Everything that can go wrong encoding a video via ffmpeg.
#[derive(Debug)]
pub enum FfmpegEncodeError {
    /// `ffmpeg` is not on PATH (or otherwise failed to spawn).
    FfmpegNotFound,
    /// Failed to capture the child process's stdin pipe.
    NoStdin,
    /// An I/O error occurred while writing frame bytes to the pipe.
    Io(io::Error),
    /// A frame's dimensions didn't match the sink's configured width/height.
    DimensionMismatch {
        expected_width: u32,
        expected_height: u32,
        actual_width: u32,
        actual_height: u32,
    },
    /// The child process exited with a non-zero status. `problem` is what
    /// the file system says about the place it was writing to.
    ProcessFailed {
        stderr: String,
        problem: SaveProblem,
    },
    /// `finish` was called before any frame was written.
    NoFrames,
}

impl std::fmt::Display for FfmpegEncodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FfmpegEncodeError::FfmpegNotFound => {
                write!(f, "ffmpeg not found on PATH; install ffmpeg")
            }
            FfmpegEncodeError::NoStdin => {
                write!(f, "failed to capture ffmpeg stdin pipe")
            }
            FfmpegEncodeError::Io(e) => write!(f, "I/O error writing ffmpeg input: {e}"),
            FfmpegEncodeError::DimensionMismatch {
                expected_width,
                expected_height,
                actual_width,
                actual_height,
            } => write!(
                f,
                "frame dimensions {actual_width}x{actual_height} do not match sink dimensions {expected_width}x{expected_height}"
            ),
            FfmpegEncodeError::ProcessFailed { stderr, .. } => {
                write!(f, "ffmpeg exited with an error: {stderr}")
            }
            FfmpegEncodeError::NoFrames => write!(f, "no frames to encode"),
        }
    }
}

impl std::error::Error for FfmpegEncodeError {}

impl FfmpegEncodeError {
    /// Whether the place written to is the reason.
    pub(crate) fn save_problem(&self) -> SaveProblem {
        match self {
            FfmpegEncodeError::ProcessFailed { problem, .. } => *problem,
            FfmpegEncodeError::Io(e) => e.into(),
            _ => SaveProblem::Other,
        }
    }
}

impl From<io::Error> for FfmpegEncodeError {
    fn from(e: io::Error) -> Self {
        FfmpegEncodeError::Io(e)
    }
}

/// Writes a stream of raw RGB24 frames of fixed `width x height` to any
/// `io::Write`, implementing the `VideoSink` port.
pub struct FfmpegVideoSink<W: Write> {
    writer: Option<W>,
    width: u32,
    height: u32,
    /// Held only to close stdin and reap/kill the child; `None` when
    /// constructed directly from an in-memory writer (tests).
    child: Option<Child>,
    /// The child's stderr, drained as it runs.
    log: StderrTail,
    frames_written: u64,
    /// The file the child writes until `finish` gives it the real name;
    /// `None` when not writing to a file (tests).
    output: Option<PartialFile>,
}

impl<W: Write> FfmpegVideoSink<W> {
    /// Wrap an arbitrary writer as a rawvideo RGB24 frame sink. Used
    /// directly by tests (e.g. with `Vec<u8>`); production code goes
    /// through `FfmpegVideoSink::spawn`.
    pub fn from_writer(writer: W, width: u32, height: u32) -> Self {
        Self {
            writer: Some(writer),
            width,
            height,
            child: None,
            log: StderrTail::drain(None),
            frames_written: 0,
            output: None,
        }
    }

    fn write_frame_bytes(&mut self, frame: &Frame) -> Result<(), FfmpegEncodeError> {
        if frame.width() != self.width || frame.height() != self.height {
            return Err(FfmpegEncodeError::DimensionMismatch {
                expected_width: self.width,
                expected_height: self.height,
                actual_width: frame.width(),
                actual_height: frame.height(),
            });
        }
        let Some(writer) = self.writer.as_mut() else {
            return Err(FfmpegEncodeError::Io(io::ErrorKind::BrokenPipe.into()));
        };
        match writer.write_all(frame.rgb()) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Err(self.why_it_stopped(e)),
            Err(e) => Err(e.into()),
        }
    }

    /// The child's log, with its output file named as a plain path.
    fn join_log(&mut self) -> String {
        let log = self.log.join();
        match &self.output {
            Some(output) => timeline::without_file_arg(&log, output.path()),
            None => log,
        }
    }

    /// What keeps the output from being written, if its place does.
    fn write_problem(&self) -> SaveProblem {
        self.output
            .as_ref()
            .map_or(SaveProblem::Other, PartialFile::write_problem)
    }

    /// The child stopped reading. Its stderr says why, which "Broken pipe"
    /// does not: reap it and report that instead.
    fn why_it_stopped(&mut self, broken_pipe: io::Error) -> FfmpegEncodeError {
        // Close stdin first, so a child still reading sees the end of it.
        self.writer.take();
        let Some(mut child) = self.child.take() else {
            return broken_pipe.into();
        };
        if let Err(e) = child.wait() {
            return e.into();
        }
        let stderr = self.join_log();
        tracing::error!(stderr = %stderr, "ffmpeg encode process stopped taking frames");
        let problem = self.write_problem();
        FfmpegEncodeError::ProcessFailed { stderr, problem }
    }
}

impl FfmpegVideoSink<ChildStdin> {
    /// Spawns `ffmpeg -v error -f rawvideo -pix_fmt rgb24 -s WxH -r <fps>
    /// -i - -vf pad=... -c:v libx264 -pix_fmt yuv420p -movflags +faststart
    /// <out>` and streams frames to its stdin. An odd width or height comes
    /// out one pixel larger. `out_path` is only replaced once `finish`
    /// succeeds.
    ///
    /// `fps_num`/`fps_den` are passed through as a rational (`"num/den"`)
    /// rather than collapsed to a float, since source videos can have odd
    /// rates (e.g. 600/19) that don't round-trip cleanly through decimal.
    pub fn spawn(
        out_path: &Path,
        width: u32,
        height: u32,
        fps_num: u64,
        fps_den: u64,
    ) -> Result<Self, FfmpegEncodeError> {
        let size = format!("{width}x{height}");
        let fps = format!("{fps_num}/{fps_den}");

        tracing::debug!(
            out = %out_path.display(),
            width,
            height,
            fps = %fps,
            "spawning ffmpeg encode process"
        );

        let output = PartialFile::new(out_path);
        let mut command = Command::new("ffmpeg");
        command
            .arg("-v")
            .arg("error")
            .arg("-y")
            .arg("-f")
            .arg("rawvideo")
            .arg("-pix_fmt")
            .arg("rgb24")
            .arg("-s")
            .arg(&size)
            .arg("-r")
            .arg(&fps)
            .arg("-i")
            .arg("-")
            // yuv420p halves both sides for chroma, so an odd one is padded
            // by a pixel; even sizes pass through unchanged.
            .arg("-vf")
            .arg("pad=ceil(iw/2)*2:ceil(ih/2)*2")
            .arg("-c:v")
            .arg("libx264")
            .arg("-pix_fmt")
            .arg("yuv420p")
            .arg("-movflags")
            .arg("+faststart")
            .arg(timeline::file_arg(output.path()));
        let mut sink = Self::from_command(command, width, height)?;
        sink.output = Some(output);
        Ok(sink)
    }

    /// Spawns `command`, which must read raw RGB24 frames of
    /// `width x height` from stdin.
    fn from_command(
        mut command: Command,
        width: u32,
        height: u32,
    ) -> Result<Self, FfmpegEncodeError> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|_| FfmpegEncodeError::FfmpegNotFound)?;

        let stdin = child.stdin.take().ok_or(FfmpegEncodeError::NoStdin)?;
        let log = StderrTail::drain(child.stderr.take());

        Ok(Self {
            writer: Some(stdin),
            width,
            height,
            child: Some(child),
            log,
            frames_written: 0,
            output: None,
        })
    }
}

impl<W: Write> FfmpegVideoSink<W> {
    /// `finish`, giving up if `cancel` is raised while ffmpeg is still
    /// encoding: the child is killed and the destination left as it was.
    pub(crate) fn finish_unless(mut self, cancel: &AtomicBool) -> Result<(), FfmpegEncodeError> {
        // Drop the writer to close stdin (EOF signal to ffmpeg), then, if
        // this is a real spawned process, wait for it to finish encoding
        // and surface a non-zero exit. No writer means a write already
        // failed, so there is no finished video to report.
        if self.writer.take().is_none() {
            return Err(FfmpegEncodeError::Io(io::ErrorKind::BrokenPipe.into()));
        }

        if let Some(child) = self.child.as_mut() {
            // Returning early leaves the child to `drop`, which kills it.
            let Some(status) = background::wait_unless(child, cancel)? else {
                return Err(FfmpegEncodeError::Io(io::ErrorKind::Interrupted.into()));
            };
            self.child = None;
            let stderr_buf = self.join_log();
            if !status.success() {
                tracing::error!(stderr = %stderr_buf, "ffmpeg encode process exited with an error");
                return Err(FfmpegEncodeError::ProcessFailed {
                    stderr: stderr_buf,
                    problem: self.write_problem(),
                });
            }
        }
        // ffmpeg exits 0 after no input and leaves a file with no streams.
        if self.frames_written == 0 {
            return Err(FfmpegEncodeError::NoFrames);
        }
        if let Some(output) = self.output.take() {
            output.commit()?;
        }
        Ok(())
    }
}

impl<W: Write> VideoSink for FfmpegVideoSink<W> {
    type Error = FfmpegEncodeError;

    fn write_frame(&mut self, frame: &Frame) -> Result<(), Self::Error> {
        let written = self.write_frame_bytes(frame);
        match written {
            Ok(()) => self.frames_written += 1,
            // A video missing a frame must never be committed: with the
            // writer gone, `finish` fails.
            Err(_) => drop(self.writer.take()),
        }
        written
    }

    fn finish(self) -> Result<(), Self::Error> {
        self.finish_unless(&AtomicBool::new(false))
    }
}

impl<W: Write> Drop for FfmpegVideoSink<W> {
    /// If `finish` was never called (e.g. an error path unwound early),
    /// kill the child rather than leave a dangling ffmpeg process waiting
    /// on stdin that will never come. The unfinished output is deleted after
    /// this, when the fields drop, so the child is gone by then.
    fn drop(&mut self) {
        self.writer.take();
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_clips::TempDir;

    fn synthetic_frame(width: u32, height: u32, fill: u8) -> Frame {
        Frame::new(
            width,
            height,
            vec![fill; width as usize * height as usize * 3],
        )
        .unwrap()
    }

    #[test]
    fn buffer_contains_exact_bytes_for_each_frame() {
        let mut sink = FfmpegVideoSink::from_writer(Vec::new(), 2, 1);
        sink.write_frame(&synthetic_frame(2, 1, 9)).unwrap();
        sink.write_frame(&synthetic_frame(2, 1, 8)).unwrap();

        // Peek at the writer before finish consumes self.
        let written = sink.writer.as_ref().unwrap().clone();
        assert_eq!(written.len(), 12); // two 2x1 RGB frames, 6 bytes each
        assert_eq!(&written[..6], &[9, 9, 9, 9, 9, 9]);
        assert_eq!(&written[6..], &[8, 8, 8, 8, 8, 8]);

        sink.finish().unwrap();
    }

    #[test]
    fn dimension_mismatch_is_rejected() {
        let mut sink = FfmpegVideoSink::from_writer(Vec::new(), 4, 3);
        let wrong = synthetic_frame(2, 2, 0);
        let err = sink.write_frame(&wrong).unwrap_err();
        match err {
            FfmpegEncodeError::DimensionMismatch {
                expected_width,
                expected_height,
                actual_width,
                actual_height,
            } => {
                assert_eq!((expected_width, expected_height), (4, 3));
                assert_eq!((actual_width, actual_height), (2, 2));
            }
            other => panic!("expected DimensionMismatch, got {other:?}"),
        }
    }

    #[test]
    fn an_encode_with_no_frames_fails_and_the_previous_export_stays() {
        let dir = TempDir::new("empty-encode");
        let out = dir.path().join("clip.overlay.mp4");
        std::fs::write(&out, b"the last good export").expect("write");

        let sink = FfmpegVideoSink::spawn(&out, 64, 48, 30, 1).expect("spawn");

        assert!(sink.finish().is_err());
        assert_eq!(std::fs::read(&out).expect("read"), b"the last good export");
        assert_eq!(files_in(dir.path()), ["clip.overlay.mp4"]);
    }

    #[test]
    fn encodes_synthetic_frames_to_real_mp4_and_ffprobe_confirms_dims_and_count() {
        let width = 64u32;
        let height = 48u32;
        let frame_count = 30u32;
        let out_dir = std::env::temp_dir().join("tracker-app-ffmpeg-sink-test");
        std::fs::create_dir_all(&out_dir).unwrap();
        let out_path = out_dir.join("synthetic.mp4");

        let mut sink =
            FfmpegVideoSink::spawn(&out_path, width, height, 30, 1).expect("ffmpeg should spawn");

        for i in 0..frame_count {
            let mut rgb = vec![0u8; width as usize * height as usize * 3];
            // Moving square: a 8x8 block that shifts right each frame.
            let sq = 8usize;
            let x0 = (i as usize * 2) % (width as usize - sq);
            let y0 = height as usize / 2 - sq / 2;
            for y in y0..y0 + sq {
                for x in x0..x0 + sq {
                    let idx = (y * width as usize + x) * 3;
                    rgb[idx] = 255;
                    rgb[idx + 1] = 0;
                    rgb[idx + 2] = 0;
                }
            }
            let frame = Frame::new(width, height, rgb).unwrap();
            sink.write_frame(&frame).unwrap();
        }
        sink.finish().expect("encode should finish cleanly");

        // ffprobe the result back: dims + frame count.
        let output = Command::new("ffprobe")
            .arg("-v")
            .arg("error")
            .arg("-select_streams")
            .arg("v:0")
            .arg("-count_frames")
            .arg("-show_entries")
            .arg("stream=width,height,nb_read_frames")
            .arg("-of")
            .arg("csv=p=0")
            .arg(&out_path)
            .output()
            .expect("ffprobe should run");
        assert!(output.status.success(), "ffprobe failed: {output:?}");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stdout = stdout.trim();
        let parts: Vec<&str> = stdout.split(',').collect();
        assert_eq!(parts.len(), 3, "unexpected ffprobe output: {stdout}");
        assert_eq!(parts[0], width.to_string());
        assert_eq!(parts[1], height.to_string());
        assert_eq!(parts[2], frame_count.to_string());

        let _ = std::fs::remove_file(&out_path);
    }

    /// A shell standing in for ffmpeg: more on stderr than a pipe holds,
    /// before it reads any of stdin.
    #[cfg(unix)]
    #[test]
    fn an_encoder_that_logs_more_than_a_pipe_holds_still_takes_its_frames() {
        let mut command = Command::new("sh");
        command.args([
            "-c",
            r"head -c 200000 /dev/zero | tr '\0' x >&2; cat >/dev/null",
        ]);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut sink = FfmpegVideoSink::from_command(command, 64, 48).expect("spawn");
            for _ in 0..40 {
                sink.write_frame(&synthetic_frame(64, 48, 0))
                    .expect("write");
            }
            let _ = tx.send(sink.finish().is_ok());
        });

        let finished = rx
            .recv_timeout(std::time::Duration::from_secs(20))
            .expect("encoder hung on its child's stderr");
        assert!(finished);
    }

    #[test]
    fn an_odd_sized_video_is_encoded_padded_to_even_sides() {
        let dir = TempDir::new("odd-size");
        let out = dir.path().join("odd.mp4");

        let mut sink = FfmpegVideoSink::spawn(&out, 161, 121, 30, 1).expect("spawn");
        for i in 0..5 {
            sink.write_frame(&synthetic_frame(161, 121, i * 40))
                .expect("write");
        }
        sink.finish().expect("encode");

        let meta = crate::ffprobe::probe(&out).expect("probe");
        assert_eq!((meta.width, meta.height), (162, 122));
    }

    #[cfg(unix)]
    #[test]
    fn an_encoder_that_quits_early_reports_what_it_said() {
        let mut command = Command::new("sh");
        command.args(["-c", "echo 'no such encoder' >&2; exit 1"]);
        let mut sink = FfmpegVideoSink::from_command(command, 64, 48).expect("spawn");

        // Frames go into the pipe until the child is gone.
        let err = std::iter::repeat_with(|| sink.write_frame(&synthetic_frame(64, 48, 0)))
            .take(10_000)
            .find_map(Result::err)
            .expect("writing to an exited child should fail");

        assert!(
            matches!(&err, FfmpegEncodeError::ProcessFailed { stderr, .. } if stderr.contains("no such encoder")),
            "got {err}"
        );
        // The sink is spent: neither another frame nor `finish` can succeed.
        assert!(sink.write_frame(&synthetic_frame(64, 48, 0)).is_err());
        assert!(sink.finish().is_err());
    }

    #[test]
    fn an_abandoned_encode_leaves_the_previous_export_untouched() {
        let dir = TempDir::new("abandoned-encode");
        let out = dir.path().join("clip.overlay.mp4");
        std::fs::write(&out, b"the last good export").expect("write");

        let mut sink = FfmpegVideoSink::spawn(&out, 64, 48, 30, 1).expect("spawn");
        // Far more than the pipe holds, so ffmpeg is well under way.
        for i in 0..100 {
            sink.write_frame(&synthetic_frame(64, 48, i))
                .expect("write");
        }
        drop(sink);

        assert_eq!(std::fs::read(&out).expect("read"), b"the last good export");
        assert_eq!(files_in(dir.path()), ["clip.overlay.mp4"]);
    }

    #[test]
    fn a_finished_encode_replaces_the_previous_export() {
        let dir = TempDir::new("finished-encode");
        let out = dir.path().join("clip.overlay.mp4");
        std::fs::write(&out, b"the last good export").expect("write");

        let mut sink = FfmpegVideoSink::spawn(&out, 64, 48, 30, 1).expect("spawn");
        sink.write_frame(&synthetic_frame(64, 48, 7))
            .expect("write");
        sink.finish().expect("encode");

        assert_eq!(crate::ffprobe::probe(&out).expect("probe").width, 64);
        assert_eq!(files_in(dir.path()), ["clip.overlay.mp4"]);
    }

    /// Fails its first write with an error other than a broken pipe, then
    /// accepts everything.
    #[derive(Default)]
    struct FailsOnce(bool);

    impl Write for FailsOnce {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if std::mem::replace(&mut self.0, true) {
                Ok(buf.len())
            } else {
                Err(io::Error::other("disk on fire"))
            }
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn after_any_failed_write_finish_fails_and_the_previous_export_stays() {
        let dir = TempDir::new("failed-write");
        let out = dir.path().join("clip.overlay.mp4");
        // The frame that cannot be written: refused by the pipe, or the wrong
        // size.
        for bad in [synthetic_frame(4, 3, 0), synthetic_frame(2, 2, 0)] {
            std::fs::write(&out, b"the last good export").expect("write");
            let output = PartialFile::new(&out);
            std::fs::write(output.path(), b"a short video").expect("write");
            let mut sink = FfmpegVideoSink::from_writer(FailsOnce::default(), 4, 3);
            sink.output = Some(output);

            assert!(sink.write_frame(&bad).is_err());

            assert!(sink.finish().is_err());
            assert_eq!(std::fs::read(&out).expect("read"), b"the last good export");
            assert_eq!(files_in(dir.path()), ["clip.overlay.mp4"]);
        }
    }

    fn files_in(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .expect("read dir")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        names.sort();
        names
    }

    #[test]
    fn an_encode_failure_names_its_output_without_the_protocol() {
        let dir = TempDir::new("encode-nowhere");
        let out = dir.path().join("no-such-dir").join("clip.overlay.mp4");

        let mut sink = FfmpegVideoSink::spawn(&out, 64, 48, 30, 1).expect("spawn");
        // Whichever call notices that ffmpeg has quit carries its log.
        let err = match sink.write_frame(&synthetic_frame(64, 48, 0)) {
            Ok(()) => sink.finish().expect_err("no such directory"),
            Err(e) => e,
        };

        let message = err.to_string();
        assert!(message.contains("no-such-dir"), "{message}");
        assert!(!message.contains("file:"), "{message}");
    }
}
