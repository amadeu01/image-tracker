//! `groundtruth/extract_frames.sh` writes the pictures the hand labels are
//! placed on, so its frame N must be the tracker's frame N.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Command;

use tracker_app::ffmpeg_source::FfmpegFrameSource;
use tracker_app::ffprobe::probe;
use tracker_core::Frame;

/// A scratch directory under the system temp dir, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    #[cfg(test)]
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "tracker-app-extract-{label}-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
fn run(command: &mut Command) -> Vec<u8> {
    let output = command.output().expect("command should run");
    assert!(
        output.status.success(),
        "{command:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

/// Every picture the tracker reads from `clip`, in order.
#[cfg(test)]
fn tracked(clip: &Path) -> Vec<Frame> {
    let meta = probe(clip).expect("probe");
    let mut source = FfmpegFrameSource::spawn(
        clip,
        meta.display_width(),
        meta.display_height(),
        meta.fps_num,
        meta.fps_den,
    )
    .expect("ffmpeg should spawn");
    std::iter::from_fn(|| source.next_frame_checked().expect("decode")).collect()
}

/// Makes a clip with `args`, extracts `frames` with the script and compares
/// each PNG with the tracker's picture of the same number.
///
/// `base_rate` is what ffprobe must say of the clip, so that a clip that no
/// longer shows its case fails here instead of passing for nothing.
fn assert_script_matches_tracker(label: &str, args: &[&str], base_rate: &str, frames: &[usize]) {
    let dir = TempDir::new(label);
    // The colon is one ffmpeg would read as a protocol name.
    let clip = dir.0.join("a:b.mp4");
    run(Command::new("ffmpeg")
        .args(["-v", "error", "-y"])
        .args(args)
        .arg(&clip));
    let probed = run(Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0"])
        .args(["-show_entries", "stream=r_frame_rate"])
        .args(["-of", "default=nw=1:nk=1"])
        .arg(format!("file:{}", clip.display())));
    assert_eq!(String::from_utf8_lossy(&probed).trim(), base_rate);

    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../groundtruth/extract_frames.sh");
    run(Command::new("bash")
        .arg(script)
        .arg(&clip)
        .arg(&dir.0)
        .arg("clip")
        .args(frames.iter().map(ToString::to_string)));

    let sequential = tracked(&clip);
    for &n in frames {
        let png = dir.0.join(format!("clip_{n}.png"));
        let rgb = run(Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(&png)
            .args(["-f", "rawvideo", "-pix_fmt", "rgb24", "-"]));
        let same: Vec<usize> = (0..sequential.len())
            .filter(|&i| sequential[i].rgb() == rgb.as_slice())
            .collect();
        assert!(
            same.contains(&n),
            "{label}: extracted frame {n} is the tracker's frame {same:?}"
        );
    }
}

/// `testsrc2` changes every picture, so a shifted frame number cannot match.
const SOURCE: [&str; 4] = [
    "-f",
    "lavfi",
    "-i",
    "testsrc2=size=160x120:rate=30:duration=3",
];

#[test]
fn extracted_frames_are_the_trackers_on_a_variable_rate_clip() {
    // Pictures from the 10th on arrive early and twelve are dropped, so
    // stored frame N and tracker frame N differ.
    let mut args = SOURCE.to_vec();
    args.extend([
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
    ]);
    assert_script_matches_tracker("vfr", &args, "300/1", &[0, 9, 10, 39, 45, 52, 70]);
}

#[test]
fn extracted_frames_are_the_trackers_when_the_base_rate_is_only_a_clock() {
    // Pictures up to 10/600 s late make ffprobe report the clock itself as the
    // base rate, far above the average one, which the tracker counts at.
    let mut args = SOURCE.to_vec();
    args.extend([
        "-vf",
        r"settb=1/600,setpts=N*20+mod(N*5\,11)",
        "-fps_mode",
        "vfr",
        "-enc_time_base",
        "1/600",
        "-video_track_timescale",
        "600",
        "-c:v",
        "mpeg4",
    ]);
    assert_script_matches_tracker("clock", &args, "600/1", &[0, 7, 8, 50, 88]);
}

/// The sampled frames are listed twice, and every label sits on one of them.
#[test]
fn the_script_the_index_and_the_labels_name_the_same_frames() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../groundtruth");
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).expect("read ground truth");
    let index: std::collections::HashMap<String, Vec<u64>> =
        serde_json::from_str(&read("frames_index.json")).expect("frames_index.json");
    let script = read("extract_frames.sh").replace("\\\n", " ");

    for (id, frames) in &index {
        let grabbed: Vec<u64> = script
            .lines()
            .filter(|line| line.starts_with("grab \""))
            .filter_map(|line| line.split_once(&format!("\" {id} ")))
            .flat_map(|(_, rest)| rest.split_whitespace())
            .map(|n| n.parse().expect("a frame number"))
            .collect();
        assert_eq!(&grabbed, frames, "{id}: extract_frames.sh");

        // v5-v8 are sampled before they are labelled.
        let Ok(labels) = std::fs::read_to_string(dir.join(format!("{id}.csv"))) else {
            continue;
        };
        for row in labels.lines().skip(1) {
            let frame: u64 = row
                .split(',')
                .nth(1)
                .and_then(|n| n.parse().ok())
                .expect("frame");
            assert!(frames.contains(&frame), "{id}: label on unsampled {frame}");
        }
    }
}
