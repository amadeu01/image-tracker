//! Auto-export on tracking `Done` (task 10.3): once a run's `BarPath` (and
//! derived `SessionResults`) is ready, write the overlay video plus
//! CSV/JSON/reps exports next to the source video, in the background so
//! the UI thread never blocks on the overlay re-encode.
//!
//! Mirrors the CLI's `run_track` exports (`cli.rs`, task 3.4) file-for-file
//! (`<stem>.csv`, `.json`, `.reps.csv`, `.reps.json`, `.overlay.mp4`), and
//! reuses the exact same overlay render loop (`overlay_export`) so the two
//! paths can't silently diverge.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};

use crate::background::{self, Worker};
use crate::partial_file::{self, PartialFile};
use crate::run_info::{self, RunInfo};
use crate::save_error::SaveError;
use crate::stderr_tail::StderrTail;
use crate::timeline;
use tracker_core::{
    export_csv, export_json, export_reps_csv, export_reps_json, BarPath, Calibration, Rep,
    RepMetrics, VelocitySample,
};

use crate::overlay_export::{render_overlay_video, render_rep_clip_overlay};

/// One update from the background export thread to the UI thread.
#[derive(Debug, Clone)]
pub enum ExportMessage {
    /// One output file was written successfully.
    Written(PathBuf),
    /// One output failed to write; the job keeps going (best-effort, like
    /// the CLI's export step never aborts a whole run over one flag).
    Error(SaveError),
    /// All exports attempted; no more messages follow.
    Done,
}

/// Everything `spawn_export` needs to reproduce the CLI's `run_track`
/// exports for a completed run.
pub struct ExportJob {
    pub video_path: PathBuf,
    /// The files go beside this path and are named after it: the video's own,
    /// or its name in the folder chosen for them.
    pub save_as: PathBuf,
    pub width: u32,
    pub height: u32,
    pub fps_num: u64,
    pub fps_den: u64,
    pub bar_path: BarPath,
    pub calibration: Option<Calibration>,
    /// `None` if `velocity_series` failed for this run (10.9's GUI seam):
    /// CSV/JSON still export positions-only, and reps/metrics are empty.
    pub velocity: Option<Vec<VelocitySample>>,
    pub metrics: Vec<RepMetrics>,
    pub reps: Vec<Rep>,
    /// `<stem>.run.json`: the lift these reps were counted for and who chose
    /// it. `None` when no run is behind the results (tests).
    pub run_info: Option<RunInfo>,
}

/// A handle to a running export job: the read side of its progress channel,
/// and the thread behind it, which only closing the window cancels.
pub struct ExportHandle {
    messages: Receiver<ExportMessage>,
    /// `None` when no thread feeds `messages` (tests).
    worker: Option<Worker>,
}

impl ExportHandle {
    /// A handle fed by the test instead of by a worker.
    #[cfg(test)]
    pub(crate) fn from_receiver(messages: Receiver<ExportMessage>) -> Self {
        Self {
            messages,
            worker: None,
        }
    }

    /// The thread writing the files, to cancel or wait for. Dropping the
    /// handle instead leaves it to finish.
    pub(crate) fn into_worker(self) -> Option<Worker> {
        self.worker
    }

    /// Takes every message the worker has sent so far, without blocking. The
    /// flag is true once the worker has ended and nothing more can arrive.
    pub fn drain(&self) -> (Vec<ExportMessage>, bool) {
        let mut messages = Vec::new();
        loop {
            match self.messages.try_recv() {
                Ok(message) => messages.push(message),
                Err(TryRecvError::Empty) => return (messages, false),
                Err(TryRecvError::Disconnected) => return (messages, true),
            }
        }
    }
}

/// Spawns a background thread that writes every export for `job`, next to
/// `job.save_as`.
pub fn spawn_export(job: ExportJob) -> ExportHandle {
    let (tx, rx) = mpsc::channel();
    let worker = Worker::spawn(move |cancel| run_export(job, &tx, cancel));
    ExportHandle {
        messages: rx,
        worker: Some(worker),
    }
}

/// Writes the CSV, JSON and reps files of `job` again, and not the overlay
/// video, which takes far longer. The reps it marks depend on the
/// Calibration, so the UI says when it is of an earlier one.
pub fn spawn_data_rewrite(job: ExportJob) -> ExportHandle {
    let (tx, rx) = mpsc::channel();
    // Not looking at the cancel flag: these writes are short and each is
    // all-or-nothing.
    let worker = Worker::spawn(move |_| {
        write_data_files(&job, &tx);
        let _ = tx.send(ExportMessage::Done);
    });
    ExportHandle {
        messages: rx,
        worker: Some(worker),
    }
}

/// The CSV, JSON and both reps files, next to `job.save_as`.
fn write_data_files(job: &ExportJob, tx: &Sender<ExportMessage>) {
    let (csv_path, json_path, reps_csv_path, reps_json_path, _) = output_paths(&job.save_as);
    let calibration = job.calibration.as_ref();
    let velocity = job.velocity.as_deref();
    write_file(
        tx,
        &csv_path,
        &export_csv(&job.bar_path, calibration, velocity),
    );
    write_file(
        tx,
        &json_path,
        &export_json(&job.bar_path, calibration, velocity),
    );
    write_file(tx, &reps_csv_path, &export_reps_csv(&job.metrics));
    write_file(tx, &reps_json_path, &export_reps_json(&job.metrics));
    if let Some(info) = &job.run_info {
        write_run_file(tx, &run_info::sidecar_path(&csv_path), info);
    }
}

/// Rep clips whose names are looked for in a folder before it is used: all
/// with two digits, since another lift can count more reps later.
const REP_CLIP_NAMES: usize = 99;

/// Everything that may be written beside `save_as`, the files of a finished
/// run first.
pub(crate) fn every_path(save_as: &Path) -> Vec<PathBuf> {
    let (csv, json, reps_csv, reps_json, overlay) = output_paths(save_as);
    let run_file = run_info::sidecar_path(&csv);
    let clips = (1..=REP_CLIP_NAMES).map(|n| rep_clip_output_path(save_as, n));
    let files = [csv, json, reps_csv, reps_json, run_file, overlay];
    files.into_iter().chain(clips).collect()
}

/// Where a run's overlay video goes.
pub(crate) fn overlay_path(video_path: &Path) -> PathBuf {
    output_paths(video_path).4
}

/// Output paths `run_export` writes to, given the source video path: next
/// to the video, named after its stem.
fn output_paths(video_path: &Path) -> (PathBuf, PathBuf, PathBuf, PathBuf, PathBuf) {
    let out_dir = video_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let stem = video_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("out");
    (
        out_dir.join(format!("{stem}.csv")),
        out_dir.join(format!("{stem}.json")),
        out_dir.join(format!("{stem}.reps.csv")),
        out_dir.join(format!("{stem}.reps.json")),
        out_dir.join(format!("{stem}.overlay.mp4")),
    )
}

fn write_file(tx: &Sender<ExportMessage>, path: &Path, contents: &str) {
    match partial_file::write_whole(path, contents) {
        Ok(()) => {
            tracing::info!(path = %path.display(), "export file done");
            let _ = tx.send(ExportMessage::Written(path.to_path_buf()));
        }
        Err(e) => {
            tracing::warn!(path = %path.display(), error = %e, "export file failed");
            let _ = tx.send(ExportMessage::Error(SaveError::writing(path, &e)));
        }
    }
}

fn write_run_file(tx: &Sender<ExportMessage>, path: &Path, info: &RunInfo) {
    let _ = tx.send(match run_info::write_run_info(path, info) {
        Ok(()) => ExportMessage::Written(path.to_path_buf()),
        Err(e) => ExportMessage::Error(e),
    });
}

fn run_export(job: ExportJob, tx: &Sender<ExportMessage>, cancel: &AtomicBool) {
    tracing::info!(video = %job.video_path.display(), "export job started");
    write_data_files(&job, tx);

    let ExportJob {
        video_path,
        save_as,
        width,
        height,
        fps_num,
        fps_den,
        bar_path,
        reps,
        ..
    } = job;
    let (.., overlay_path) = output_paths(&save_as);

    match render_overlay_video(
        &video_path,
        &overlay_path,
        width,
        height,
        fps_num,
        fps_den,
        &bar_path,
        &reps,
        cancel,
    ) {
        Ok(()) => {
            tracing::info!(path = %overlay_path.display(), "export file done");
            let _ = tx.send(ExportMessage::Written(overlay_path));
        }
        Err(e) => {
            tracing::warn!(path = %overlay_path.display(), error = %e, "export file failed");
            let _ = tx.send(ExportMessage::Error(e.of_file(&overlay_path)));
        }
    }

    tracing::info!(video = %video_path.display(), "export job done");
    let _ = tx.send(ExportMessage::Done);
}

// -- Task 13.3: per-rep clip export ("Export all rep clips") ---------------

/// Everything `spawn_rep_clip_export` needs: the source video plus each
/// rep's video-absolute `(start_frame, end_frame)` bounds and the timebase
/// to turn them into seconds. Frame bounds (not pre-computed seconds) are
/// carried so the seconds math lives in one tested place (`clip_time_range`).
pub struct RepClipJob {
    pub video_path: PathBuf,
    /// As in [`ExportJob`].
    pub save_as: PathBuf,
    pub fps_num: u64,
    pub fps_den: u64,
    /// Per-rep `(start_frame, end_frame)`, in rep order (index 0 = rep 1).
    pub bounds: Vec<(u64, u64)>,
    /// Task 19.3: `Some` when the user has `burn_overlay_in_rep_clips` on
    /// (`TrackingSettings`) — each rep clip then has its own per-rep
    /// bar-path segment (19.1's scoping) burned in via
    /// `render_rep_clip_overlay` instead of a plain ffmpeg stream copy.
    /// `None` reproduces today's behavior exactly (the setting's off
    /// default).
    pub overlay: Option<RepClipOverlayInput>,
}

/// Everything `render_rep_clip_overlay` needs beyond a job's `bounds`: the
/// video's pixel dimensions (the overlay renderer decodes/encodes raw
/// frames, unlike the stream-copy path, so it needs them explicitly) and
/// the full run's `bar_path`/`reps` to scope from.
#[derive(Debug, Clone)]
pub struct RepClipOverlayInput {
    pub width: u32,
    pub height: u32,
    pub bar_path: BarPath,
    /// Full rep list, in rep order (index 0 = rep 1) — parallel to
    /// `RepClipJob::bounds`, so `reps[i]` is the `Rep` burned into clip `i`.
    pub reps: Vec<Rep>,
}

/// Timestamp (seconds) of `frame` under the `fps_num/fps_den` timebase.
/// Degenerate timebases (zero numerator/denominator) collapse to `0.0`
/// rather than dividing by zero — ffprobe should never produce one, but a
/// clip export must not be able to emit `NaN` into an ffmpeg argument.
fn frame_time_seconds(frame: u64, fps_num: u64, fps_den: u64) -> f64 {
    if fps_num == 0 || fps_den == 0 {
        return 0.0;
    }
    frame as f64 * fps_den as f64 / fps_num as f64
}

/// `(start_seconds, end_seconds)` for one rep's frame bounds.
fn clip_time_range(bounds: (u64, u64), fps_num: u64, fps_den: u64) -> (f64, f64) {
    (
        frame_time_seconds(bounds.0, fps_num, fps_den),
        frame_time_seconds(bounds.1, fps_num, fps_den),
    )
}

/// Output path for rep clip `rep_number` (1-based): `<stem>.repNN.mp4` next
/// to the video, NN zero-padded to 2 digits (`video.rep01.mp4`), matching
/// the design mock's clip label ("rep 01 clip").
fn rep_clip_output_path(video_path: &Path, rep_number: usize) -> PathBuf {
    let out_dir = video_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let stem = video_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("out");
    out_dir.join(format!("{stem}.rep{rep_number:02}.mp4"))
}

/// The ffmpeg argument list for one stream-copied clip:
/// `-y -ss <start> -to <end> -i <input> -c copy <output>` — `-ss`/`-to`
/// before `-i` (input seeking, fast) and `-c copy` (no re-encode; cuts land
/// on keyframes, accepted for v1 per the task brief).
fn rep_clip_ffmpeg_args(input: &Path, output: &Path, start_s: f64, end_s: f64) -> Vec<OsString> {
    vec![
        "-y".into(),
        "-ss".into(),
        format!("{start_s:.3}").into(),
        "-to".into(),
        format!("{end_s:.3}").into(),
        "-i".into(),
        timeline::file_arg(input),
        "-c".into(),
        "copy".into(),
        timeline::file_arg(output),
    ]
}

/// Spawns a background thread that writes one `<stem>.repNN.mp4` per rep in
/// `job.bounds` via ffmpeg stream copy, reporting per-file `Written`/`Error`
/// plus a final `Done` over the same `ExportMessage` channel the auto-export
/// job uses — `AppState::poll_export` drains both identically.
pub fn spawn_rep_clip_export(job: RepClipJob) -> ExportHandle {
    let (tx, rx) = mpsc::channel();
    let worker = Worker::spawn(move |cancel| run_rep_clip_export(job, &tx, cancel));
    ExportHandle {
        messages: rx,
        worker: Some(worker),
    }
}

fn run_rep_clip_export(job: RepClipJob, tx: &Sender<ExportMessage>, cancel: &AtomicBool) {
    tracing::info!(
        video = %job.video_path.display(),
        clips = job.bounds.len(),
        burn_overlay = job.overlay.is_some(),
        "rep clip export started"
    );
    // `rep.bottom_index()` indexes into the velocity-aligned frame table, which
    // `render_overlay_video` builds the same way — one entry per
    // `bar_path.points()`, same order (see its own doc comment). Built once
    // here rather than per-clip since it's the same table for every rep.
    let frame_indices: Vec<u64> = job
        .overlay
        .as_ref()
        .map(|o| o.bar_path.points().iter().map(|p| p.frame_index).collect())
        .unwrap_or_default();
    for (i, &bounds) in job.bounds.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let out_path = rep_clip_output_path(&job.save_as, i + 1);
        let result = match &job.overlay {
            Some(overlay) => match overlay.reps.get(i) {
                Some(rep) => render_rep_clip_overlay(
                    &job.video_path,
                    &out_path,
                    overlay.width,
                    overlay.height,
                    job.fps_num,
                    job.fps_den,
                    &overlay.bar_path,
                    rep,
                    &frame_indices,
                    bounds,
                    cancel,
                ),
                None => Err(SaveError::other(format!("no rep data for clip {}", i + 1))),
            },
            None => run_rep_clip_stream_copy(&job, &out_path, bounds, cancel),
        };
        match result {
            Ok(()) => {
                tracing::info!(path = %out_path.display(), "rep clip done");
                let _ = tx.send(ExportMessage::Written(out_path));
            }
            Err(e) => {
                tracing::warn!(path = %out_path.display(), error = %e, "rep clip failed");
                let _ = tx.send(ExportMessage::Error(e.of_file(&out_path)));
            }
        }
    }
    tracing::info!(video = %job.video_path.display(), "rep clip export done");
    let _ = tx.send(ExportMessage::Done);
}

/// Today's plain-clip path (task 13.3, unchanged by 19.3): an ffmpeg
/// input-seeked stream copy, no re-encode.
fn run_rep_clip_stream_copy(
    job: &RepClipJob,
    out_path: &Path,
    bounds: (u64, u64),
    cancel: &AtomicBool,
) -> Result<(), SaveError> {
    let (start_s, end_s) = clip_time_range(bounds, job.fps_num, job.fps_den);
    // Dropped without `commit` on any early return, leaving `out_path` alone.
    let partial = PartialFile::new(out_path);
    let args = rep_clip_ffmpeg_args(&job.video_path, partial.path(), start_s, end_s);
    let failed = |e| {
        SaveError::other(format!(
            "failed to run ffmpeg for {}: {e}",
            out_path.display()
        ))
    };
    let mut child = Command::new("ffmpeg")
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(failed)?;
    let mut log = StderrTail::drain(child.stderr.take());
    let Some(status) = background::wait_unless(&mut child, cancel).map_err(failed)? else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(SaveError::other("cancelled"));
    };
    if status.success() {
        partial
            .commit()
            .map_err(|e| SaveError::writing(out_path, &e))
    } else {
        let message = stream_copy_error(log.join().as_bytes(), &job.video_path, partial.path());
        Err(SaveError {
            problem: partial.write_problem(),
            message,
        })
    }
}

/// The line of ffmpeg's log that says why a stream copy failed.
fn stream_copy_error(stderr: &[u8], input: &Path, output: &Path) -> String {
    let log = String::from_utf8_lossy(stderr);
    let last = log.lines().last().unwrap_or("unknown ffmpeg error");
    let last = timeline::without_file_arg(last, input);
    timeline::without_file_arg(&last, output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::save_error::SaveProblem;
    use crate::test_clips::{ffmpeg, TempDir};

    #[test]
    fn output_paths_are_named_after_the_video_stem_next_to_it() {
        let (csv, json, reps_csv, reps_json, overlay) =
            output_paths(Path::new("/videos/session1.mp4"));
        assert_eq!(csv, PathBuf::from("/videos/session1.csv"));
        assert_eq!(json, PathBuf::from("/videos/session1.json"));
        assert_eq!(reps_csv, PathBuf::from("/videos/session1.reps.csv"));
        assert_eq!(reps_json, PathBuf::from("/videos/session1.reps.json"));
        assert_eq!(overlay, PathBuf::from("/videos/session1.overlay.mp4"));
    }

    #[test]
    fn output_paths_falls_back_to_out_stem_when_path_has_no_file_stem() {
        let (csv, ..) = output_paths(Path::new("/"));
        assert_eq!(csv, PathBuf::from("out.csv"));
    }

    #[test]
    fn rep_clip_output_path_zero_pads_the_rep_number_next_to_the_video() {
        assert_eq!(
            rep_clip_output_path(Path::new("/videos/session1.mp4"), 1),
            PathBuf::from("/videos/session1.rep01.mp4")
        );
        assert_eq!(
            rep_clip_output_path(Path::new("/videos/session1.mp4"), 12),
            PathBuf::from("/videos/session1.rep12.mp4")
        );
    }

    #[test]
    fn frame_time_seconds_uses_the_timebase_and_survives_degenerate_fps() {
        // 600/19 fps (the project's test footage): frame 600 = 19 seconds.
        assert!((frame_time_seconds(600, 600, 19) - 19.0).abs() < 1e-9);
        assert!((frame_time_seconds(30, 30, 1) - 1.0).abs() < 1e-9);
        assert_eq!(frame_time_seconds(100, 0, 1), 0.0);
        assert_eq!(frame_time_seconds(100, 30, 0), 0.0);
    }

    #[test]
    fn clip_time_range_maps_both_bounds() {
        let (start, end) = clip_time_range((60, 90), 30, 1);
        assert!((start - 2.0).abs() < 1e-9);
        assert!((end - 3.0).abs() < 1e-9);
    }

    #[test]
    fn rep_clip_ffmpeg_args_are_input_seeked_stream_copy() {
        let args = rep_clip_ffmpeg_args(
            Path::new("/v/in.mp4"),
            Path::new("/v/in.rep01.mp4"),
            2.0,
            3.5,
        );
        assert_eq!(
            args,
            vec![
                "-y",
                "-ss",
                "2.000",
                "-to",
                "3.500",
                "-i",
                "file:/v/in.mp4",
                "-c",
                "copy",
                "file:/v/in.rep01.mp4",
            ]
        );
    }

    #[test]
    fn a_failed_stream_copy_leaves_the_previous_clip_untouched() {
        let dir = TempDir::new("failed-copy");
        // MP4 cannot hold huffyuv, so ffmpeg fails with the output already open.
        let video = dir.path().join("in.mkv");
        ffmpeg(
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=64x48:rate=30:duration=1",
                "-c:v",
                "huffyuv",
            ],
            &video,
        );
        let out = dir.path().join("in.rep01.mp4");
        std::fs::write(&out, b"the last good clip").expect("write");
        let job = RepClipJob {
            video_path: video.clone(),
            save_as: video,
            fps_num: 30,
            fps_den: 1,
            bounds: vec![(0, 15)],
            overlay: None,
        };

        assert!(run_rep_clip_stream_copy(&job, &out, (0, 15), &AtomicBool::new(false)).is_err());

        assert_eq!(std::fs::read(&out).expect("read"), b"the last good clip");
        assert_eq!(std::fs::read_dir(dir.path()).expect("read dir").count(), 2);
    }

    #[cfg(unix)]
    #[test]
    fn auto_export_replaces_each_text_file_whole_and_never_writes_in_place() {
        let dir = TempDir::new("text-exports");
        let names = ["in.csv", "in.json", "in.reps.csv", "in.reps.json"];
        for name in names {
            let path = dir.path().join(name);
            std::fs::write(&path, b"the last good export").expect("write");
            // A second name for it shows whether it was written into.
            std::fs::hard_link(&path, dir.path().join(format!("kept-{name}"))).expect("link");
        }
        let timebase = tracker_core::Timebase::new(30, 1).expect("timebase");
        // No such video: the overlay fails, the text files do not depend on it.
        let job = ExportJob {
            video_path: dir.path().join("in.mp4"),
            save_as: dir.path().join("in.mp4"),
            width: 4,
            height: 4,
            fps_num: 30,
            fps_den: 1,
            bar_path: BarPath::new(&[], &[], timebase, 0),
            calibration: None,
            velocity: None,
            metrics: Vec::new(),
            reps: Vec::new(),
            run_info: None,
        };

        let (tx, rx) = mpsc::channel();
        run_export(job, &tx, &AtomicBool::new(false));

        let written = rx
            .try_iter()
            .filter(|m| matches!(m, ExportMessage::Written(_)))
            .count();
        assert_eq!(written, 4);
        for name in names {
            let kept = std::fs::read(dir.path().join(format!("kept-{name}"))).expect("read");
            assert_eq!(kept, b"the last good export", "{name} was written in place");
        }
        assert_eq!(
            std::fs::read_dir(dir.path()).expect("read dir").count(),
            8,
            "nothing left behind"
        );
    }

    #[test]
    fn a_failed_stream_copy_names_the_video_as_the_user_does() {
        // How ffmpeg 6 ends its log for a missing input.
        let log = b"[in#0 @ 0x1] Error opening input\nfile:/v/in.mp4: No such file or directory\n";

        let message = stream_copy_error(log, Path::new("/v/in.mp4"), Path::new("/v/out.mp4"));

        assert_eq!(message, "/v/in.mp4: No such file or directory");
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_cannot_be_written_is_the_reason_for_every_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new("locked-exports");
        let video = dir.path().join("in.mp4");
        ffmpeg(
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=64x48:rate=30:duration=1",
            ],
            &video,
        );
        let timebase = tracker_core::Timebase::new(30, 1).expect("timebase");
        let job = ExportJob {
            video_path: video.clone(),
            save_as: video.clone(),
            width: 64,
            height: 48,
            fps_num: 30,
            fps_den: 1,
            bar_path: BarPath::new(&[], &[], timebase, 0),
            calibration: None,
            velocity: None,
            metrics: Vec::new(),
            reps: Vec::new(),
            run_info: None,
        };
        let clips = RepClipJob {
            video_path: video.clone(),
            save_as: video,
            fps_num: 30,
            fps_den: 1,
            bounds: vec![(0, 15)],
            overlay: None,
        };
        let lock = |mode| {
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(mode))
                .expect("chmod")
        };
        let (tx, rx) = mpsc::channel();

        lock(0o555);
        run_export(job, &tx, &AtomicBool::new(false));
        run_rep_clip_export(clips, &tx, &AtomicBool::new(false));
        lock(0o755);

        let problems: Vec<_> = rx
            .try_iter()
            .filter_map(|m| match m {
                ExportMessage::Error(e) => Some(e.problem),
                ExportMessage::Written(path) => panic!("wrote {}", path.display()),
                ExportMessage::Done => None,
            })
            .collect();
        // Four text files, the overlay video and one rep clip.
        assert_eq!(problems, [SaveProblem::NoPermission; 6]);
    }
}
