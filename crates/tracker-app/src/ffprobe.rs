//! ffprobe metadata adapter (task 2.1).
//!
//! Shells out to the `ffprobe` binary (see ADR 0001) to read a video's
//! width, height, rational frame rate, and (when available) frame count.
//! Parsing is separated from the subprocess call so it is unit-testable
//! against canned JSON without touching the filesystem or a real binary.

use std::path::Path;
use std::process::Command;

use crate::timeline::{self, VideoLength};

/// Width/height/fps/frame-count read from a video file via ffprobe.
///
/// fps is the rate frame indices are counted at (`timeline::chosen_rate`):
/// usually the stream's `r_frame_rate`, or its average rate when the former
/// is only the container clock.
///
/// fps is kept as a rational (`fps_num`/`fps_den`) rather than an `f64`
/// because real footage reports odd rates like `600/19`; callers build a
/// `tracker_core::bar_path::Timebase` from these parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoMetadata {
    pub width: u32,
    pub height: u32,
    pub fps_num: u64,
    pub fps_den: u64,
    /// Number of frame indices (`timeline::frame_count`): derived from the
    /// duration and fps, not ffprobe's `nb_frames`, which counts stored
    /// pictures. `None` when ffprobe reports neither.
    pub frame_count: Option<u64>,
    /// Display Matrix rotation in degrees, as reported in
    /// `side_data_list[].rotation` (e.g. `-90`, `90`, `180`). `None` when no
    /// rotation side data is present (the common case for portrait-coded or
    /// unrotated footage). ffmpeg's decoder auto-applies this rotation to
    /// its *decoded pixel output* (rawvideo included) by default — so
    /// `width`/`height` here are the *coded* dimensions ffprobe reports for
    /// the stream, but any adapter that decodes frames (ffmpeg `-i ... -f
    /// rawvideo`) will actually receive frames sized `display_width() x
    /// display_height()`. Use those, not `width`/`height` directly, when
    /// sizing frame buffers or CLI/GUI overlays.
    pub rotation: Option<i32>,
}

impl VideoMetadata {
    /// `true` when the rotation is an odd multiple of 90 degrees (i.e. the
    /// decoded/display frame has width and height swapped relative to the
    /// coded stream dimensions).
    fn swaps_dimensions(&self) -> bool {
        matches!(self.rotation, Some(r) if r % 180 != 0)
    }

    /// Width of frames actually produced by an autorotating ffmpeg decode
    /// (what `FfmpegFrameSource`/`SeekingFrameDecoder` will hand back), as
    /// opposed to `width` (the coded stream width ffprobe reports).
    pub fn display_width(&self) -> u32 {
        if self.swaps_dimensions() {
            self.height
        } else {
            self.width
        }
    }

    /// Height counterpart to `display_width`.
    pub fn display_height(&self) -> u32 {
        if self.swaps_dimensions() {
            self.width
        } else {
            self.height
        }
    }
}

/// Everything that can go wrong probing a video's metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeError {
    /// `ffprobe` is not on PATH.
    FfprobeNotFound,
    /// `ffprobe` ran but exited non-zero (e.g. file missing/unreadable).
    FfprobeFailed { stderr: String },
    /// ffprobe's stdout was not valid JSON.
    InvalidJson(String),
    /// JSON parsed but had no usable video stream entry.
    NoVideoStream,
    /// `r_frame_rate` was present but not a parsable `num/den` rational.
    InvalidFrameRate(String),
}

impl std::fmt::Display for ProbeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProbeError::FfprobeNotFound => {
                write!(f, "ffprobe not found on PATH; install ffmpeg/ffprobe")
            }
            ProbeError::FfprobeFailed { stderr } => {
                write!(f, "ffprobe failed: {stderr}")
            }
            ProbeError::InvalidJson(msg) => write!(f, "ffprobe output was not valid JSON: {msg}"),
            ProbeError::NoVideoStream => write!(f, "no video stream found in ffprobe output"),
            ProbeError::InvalidFrameRate(raw) => {
                write!(f, "could not parse frame rate {raw:?} as num/den")
            }
        }
    }
}

impl std::error::Error for ProbeError {}

// --- JSON shape (only the fields we asked ffprobe for) ---

#[derive(serde::Deserialize)]
struct FfprobeOutput {
    #[serde(default)]
    streams: Vec<FfprobeStream>,
    #[serde(default)]
    format: FfprobeFormat,
}

#[derive(serde::Deserialize, Default)]
struct FfprobeFormat {
    format_name: Option<String>,
    start_time: Option<String>,
    duration: Option<String>,
}

#[derive(serde::Deserialize)]
struct FfprobeStream {
    width: Option<u32>,
    height: Option<u32>,
    r_frame_rate: Option<String>,
    avg_frame_rate: Option<String>,
    nb_frames: Option<String>,
    start_time: Option<String>,
    duration: Option<String>,
    #[serde(default)]
    side_data_list: Vec<FfprobeSideData>,
}

#[derive(serde::Deserialize)]
struct FfprobeSideData {
    rotation: Option<i32>,
}

/// Parses ffprobe's `-of json` stdout into `VideoMetadata`. Pure function,
/// no IO — this is what the unit tests exercise directly.
pub fn parse_ffprobe_json(json: &str) -> Result<VideoMetadata, ProbeError> {
    let output: FfprobeOutput =
        serde_json::from_str(json).map_err(|e| ProbeError::InvalidJson(e.to_string()))?;

    let stream = output.streams.first().ok_or(ProbeError::NoVideoStream)?;

    let width = stream.width.ok_or(ProbeError::NoVideoStream)?;
    let height = stream.height.ok_or(ProbeError::NoVideoStream)?;

    let rate_raw = stream
        .r_frame_rate
        .as_deref()
        .ok_or(ProbeError::NoVideoStream)?;
    // An average that is absent or "0/0" is simply not used; only the base
    // rate has to parse.
    let average = stream
        .avg_frame_rate
        .as_deref()
        .and_then(|raw| parse_rational_rate(raw).ok());
    let (fps_num, fps_den) = timeline::chosen_rate(parse_rational_rate(rate_raw)?, average);

    let frame_count = timeline::frame_count(
        VideoLength {
            stream_start: stream.start_time.as_deref(),
            stream_duration: stream.duration.as_deref(),
            format_name: output.format.format_name.as_deref(),
            format_start: output.format.start_time.as_deref(),
            format_duration: output.format.duration.as_deref(),
            nb_frames: stream.nb_frames.as_deref(),
        },
        fps_num,
        fps_den,
    );

    let rotation = stream.side_data_list.iter().find_map(|sd| sd.rotation);

    Ok(VideoMetadata {
        width,
        height,
        fps_num,
        fps_den,
        frame_count,
        rotation,
    })
}

fn parse_rational_rate(raw: &str) -> Result<(u64, u64), ProbeError> {
    let (num_str, den_str) = raw
        .split_once('/')
        .ok_or_else(|| ProbeError::InvalidFrameRate(raw.to_string()))?;
    let num: u64 = num_str
        .parse()
        .map_err(|_| ProbeError::InvalidFrameRate(raw.to_string()))?;
    let den: u64 = den_str
        .parse()
        .map_err(|_| ProbeError::InvalidFrameRate(raw.to_string()))?;
    if den == 0 {
        return Err(ProbeError::InvalidFrameRate(raw.to_string()));
    }
    Ok((num, den))
}

/// `ffprobe` did not start: it is not there, or it is and cannot be run.
fn spawn_error(e: &std::io::Error) -> ProbeError {
    match e.kind() {
        std::io::ErrorKind::NotFound => ProbeError::FfprobeNotFound,
        _ => ProbeError::FfprobeFailed {
            stderr: format!("could not start ffprobe: {e}"),
        },
    }
}

/// Runs `ffprobe` on `path` and returns its parsed metadata. No `unwrap`/
/// `panic`: subprocess spawn failure, non-zero exit, and unparsable output
/// all become `ProbeError` variants for the caller (UI status bar, 2.6) to
/// surface.
#[tracing::instrument(skip_all, fields(video = %path.display()))]
pub fn probe(path: &Path) -> Result<VideoMetadata, ProbeError> {
    let output = Command::new("ffprobe")
        .arg("-v")
        .arg("error")
        .arg("-select_streams")
        .arg("v:0")
        .arg("-show_entries")
        .arg("stream=width,height,r_frame_rate,avg_frame_rate,nb_frames,start_time,duration:format=format_name,start_time,duration:stream_side_data=rotation")
        .arg("-of")
        .arg("json")
        .arg(timeline::file_arg(path))
        .output()
        .map_err(|e| spawn_error(&e))?;

    if !output.status.success() {
        let stderr = timeline::without_file_arg(&String::from_utf8_lossy(&output.stderr), path);
        tracing::error!(stderr = %stderr, "ffprobe exited with an error");
        return Err(ProbeError::FfprobeFailed { stderr });
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    match parse_ffprobe_json(&stdout) {
        Ok(meta) => {
            tracing::info!(
                width = meta.width,
                height = meta.height,
                display_width = meta.display_width(),
                display_height = meta.display_height(),
                fps_num = meta.fps_num,
                fps_den = meta.fps_den,
                rotation = meta.rotation,
                frame_count = meta.frame_count,
                "probed video metadata"
            );
            Ok(meta)
        }
        Err(e) => {
            tracing::error!(error = %e, "failed to parse ffprobe output");
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_clips::{ffmpeg, TempDir};

    #[test]
    fn parses_odd_rational_fps_with_side_data() {
        // Real ffprobe output shape from test_videos/, including the
        // `side_data_list` field we don't ask about but must ignore.
        let json = r#"{
            "programs": [],
            "streams": [
                {
                    "width": 1024,
                    "height": 576,
                    "r_frame_rate": "600/19",
                    "nb_frames": "1910",
                    "side_data_list": [{}]
                }
            ]
        }"#;

        let meta = parse_ffprobe_json(json).expect("should parse");
        assert_eq!(
            meta,
            VideoMetadata {
                width: 1024,
                height: 576,
                fps_num: 600,
                fps_den: 19,
                frame_count: Some(1910),
                rotation: None,
            }
        );
    }

    #[test]
    fn rotation_minus_90_is_parsed_and_swaps_display_dims() {
        let json = r#"{"streams":[{
            "width": 1024, "height": 576, "r_frame_rate": "30/1", "nb_frames": "100",
            "side_data_list": [{"rotation": -90}]
        }]}"#;

        let meta = parse_ffprobe_json(json).expect("should parse");
        assert_eq!(meta.rotation, Some(-90));
        assert_eq!(meta.display_width(), 576);
        assert_eq!(meta.display_height(), 1024);
    }

    #[test]
    fn rotation_90_also_swaps_display_dims() {
        let json = r#"{"streams":[{
            "width": 1024, "height": 576, "r_frame_rate": "30/1", "nb_frames": "100",
            "side_data_list": [{"rotation": 90}]
        }]}"#;

        let meta = parse_ffprobe_json(json).expect("should parse");
        assert_eq!(meta.rotation, Some(90));
        assert_eq!(meta.display_width(), 576);
        assert_eq!(meta.display_height(), 1024);
    }

    #[test]
    fn rotation_180_does_not_swap_display_dims() {
        let json = r#"{"streams":[{
            "width": 1024, "height": 576, "r_frame_rate": "30/1", "nb_frames": "100",
            "side_data_list": [{"rotation": 180}]
        }]}"#;

        let meta = parse_ffprobe_json(json).expect("should parse");
        assert_eq!(meta.rotation, Some(180));
        assert_eq!(meta.display_width(), 1024);
        assert_eq!(meta.display_height(), 576);
    }

    #[test]
    fn no_side_data_list_is_no_rotation_and_no_swap() {
        let json = r#"{"streams":[{"width": 1024, "height": 576, "r_frame_rate": "30/1"}]}"#;

        let meta = parse_ffprobe_json(json).expect("should parse");
        assert_eq!(meta.rotation, None);
        assert_eq!(meta.display_width(), 1024);
        assert_eq!(meta.display_height(), 576);
    }

    #[test]
    fn side_data_list_present_without_rotation_key_is_none() {
        let json = r#"{"streams":[{
            "width": 1024, "height": 576, "r_frame_rate": "30/1",
            "side_data_list": [{}]
        }]}"#;

        let meta = parse_ffprobe_json(json).expect("should parse");
        assert_eq!(meta.rotation, None);
    }

    #[test]
    fn parses_ntsc_style_fractional_fps() {
        let json = r#"{"streams":[{"width":464,"height":832,"r_frame_rate":"60000/1001","nb_frames":"3778"}]}"#;

        let meta = parse_ffprobe_json(json).expect("should parse");
        assert_eq!(meta.fps_num, 60000);
        assert_eq!(meta.fps_den, 1001);
        assert_eq!(meta.frame_count, Some(3778));
    }

    #[test]
    fn a_container_clock_base_rate_gives_way_to_the_average_rate() {
        // A variable-rate phone clip: 180 frames in 6 s, `r_frame_rate` 90000/1.
        let json = r#"{"streams":[{"width":160,"height":120,
            "r_frame_rate":"90000/1","avg_frame_rate":"810000/27073"}]}"#;

        let meta = parse_ffprobe_json(json).expect("should parse");
        assert_eq!((meta.fps_num, meta.fps_den), (810000, 27073));
    }

    #[test]
    fn a_real_high_frame_rate_is_kept() {
        let json = r#"{"streams":[{"width":160,"height":120,
            "r_frame_rate":"240/1","avg_frame_rate":"240/1"}]}"#;

        let meta = parse_ffprobe_json(json).expect("should parse");
        assert_eq!((meta.fps_num, meta.fps_den), (240, 1));
    }

    #[test]
    fn high_speed_footage_keeps_its_rate_when_most_of_the_clip_is_slower() {
        // 2 s at 240 fps then 8 s at 30 fps averages 72; taking that would
        // skip most of the high-speed pictures. NTSC 240 likewise.
        for (rate, num, den) in [("240/1", 240, 1), ("240000/1001", 240000, 1001)] {
            let json = format!(
                r#"{{"streams":[{{"width":160,"height":120,
                "r_frame_rate":"{rate}","avg_frame_rate":"72/1"}}]}}"#
            );

            let meta = parse_ffprobe_json(&json).expect("should parse");
            assert_eq!((meta.fps_num, meta.fps_den), (num, den), "{rate}");
        }
    }

    #[test]
    fn a_450_clock_rate_gives_way_to_the_average_rate() {
        let json = r#"{"streams":[{"width":160,"height":120,
            "r_frame_rate":"450/1","avg_frame_rate":"30/1"}]}"#;

        let meta = parse_ffprobe_json(json).expect("should parse");
        assert_eq!((meta.fps_num, meta.fps_den), (30, 1));
    }

    #[test]
    fn without_a_usable_average_rate_the_base_rate_is_kept() {
        for average in ["", r#","avg_frame_rate":"0/0""#] {
            let json = format!(
                r#"{{"streams":[{{"width":160,"height":120,"r_frame_rate":"90000/1"{average}}}]}}"#
            );

            let meta = parse_ffprobe_json(&json).expect("should parse");
            assert_eq!((meta.fps_num, meta.fps_den), (90000, 1));
        }
    }

    #[test]
    fn frame_count_is_the_streams_duration_in_frame_indices_not_its_stored_frames() {
        // test_videos/ v1: 1910 stored pictures, 2011 frame indices.
        let json = r#"{"streams":[{"width":1024,"height":576,
            "r_frame_rate":"600/19","start_time":"0.000000",
            "duration":"63.681667","nb_frames":"1910"}],
            "format":{"start_time":"0.000000","duration":"63.681667"}}"#;

        let meta = parse_ffprobe_json(json).expect("should parse");
        assert_eq!(meta.frame_count, Some(2011));
    }

    #[test]
    fn frame_count_includes_the_wait_before_a_late_video_stream_starts() {
        let json = r#"{"streams":[{"width":160,"height":120,"r_frame_rate":"30/1",
            "start_time":"1.900000","duration":"2.000000","nb_frames":"60"}],
            "format":{"start_time":"1.400000","duration":"2.500000"}}"#;

        let meta = parse_ffprobe_json(json).expect("should parse");
        assert_eq!(meta.frame_count, Some(75));
    }

    #[test]
    fn without_a_stream_duration_the_frame_count_comes_from_the_container_duration() {
        // MKV and WebM report neither a stream duration nor `nb_frames`.
        let json = r#"{"streams":[{"width":160,"height":120,"r_frame_rate":"30/1"}],
            "format":{"start_time":"0.000000","duration":"3.010000"}}"#;

        let meta = parse_ffprobe_json(json).expect("should parse");
        assert_eq!(meta.frame_count, Some(90));
    }

    #[test]
    fn a_container_duration_cut_to_whole_milliseconds_does_not_lose_the_last_frame() {
        // Matroska clips of 91, 94 and 241 frames at 30 fps.
        for (duration, frames) in [("3.033000", 91), ("3.133000", 94), ("8.033000", 241)] {
            let json = format!(
                r#"{{"streams":[{{"width":64,"height":48,"r_frame_rate":"30/1"}}],
                "format":{{"format_name":"matroska,webm","start_time":"0.000000",
                "duration":"{duration}"}}}}"#
            );

            let meta = parse_ffprobe_json(&json).expect("should parse");
            assert_eq!(meta.frame_count, Some(frames), "{duration}");
        }
    }

    #[test]
    fn a_matroska_duration_includes_the_start_offset_and_an_flv_one_does_not() {
        // The same 120 frames, both starting at 5 s.
        for (format, duration) in [("matroska,webm", "9.000000"), ("flv", "4.000000")] {
            let json = format!(
                r#"{{"streams":[{{"width":64,"height":48,"r_frame_rate":"30/1",
                "start_time":"5.000000"}}],"format":{{"format_name":"{format}",
                "start_time":"5.000000","duration":"{duration}"}}}}"#
            );

            let meta = parse_ffprobe_json(&json).expect("should parse");
            assert_eq!(meta.frame_count, Some(120), "{format}");
        }
    }

    #[test]
    fn a_late_starting_matroska_clip_has_as_many_frame_indices_as_it_has_frames() {
        let dir = TempDir::new("mkv-offset");
        let clip = dir.path().join("clip.mkv");
        ffmpeg(
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=64x48:rate=30:duration=4",
                "-frames:v",
                "91",
                "-c:v",
                "mpeg4",
                "-output_ts_offset",
                "5",
            ],
            &clip,
        );

        let meta = probe(&clip).expect("probe");
        assert_eq!(meta.frame_count, Some(91));
    }

    #[test]
    fn without_any_duration_the_stored_frame_count_is_used() {
        let json = r#"{"streams":[{"width":160,"height":120,"r_frame_rate":"30/1",
            "duration":"N/A","nb_frames":"77"}],"format":{}}"#;

        let meta = parse_ffprobe_json(json).expect("should parse");
        assert_eq!(meta.frame_count, Some(77));
    }

    #[test]
    fn a_matroska_clip_has_as_many_frame_indices_as_it_decodes() {
        let dir = TempDir::new("mkv-count");
        let clip = dir.path().join("clip.mkv");
        ffmpeg(
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=64x48:rate=30:duration=2",
                "-c:v",
                "mpeg4",
            ],
            &clip,
        );

        let meta = probe(&clip).expect("probe");
        assert_eq!(meta.frame_count, Some(60));
    }

    #[test]
    fn frame_count_absent_becomes_none() {
        let json = r#"{"streams":[{"width":464,"height":832,"r_frame_rate":"60/1"}]}"#;

        let meta = parse_ffprobe_json(json).expect("should parse");
        assert_eq!(meta.frame_count, None);
    }

    #[test]
    fn no_streams_is_no_video_stream_error() {
        let json = r#"{"streams":[]}"#;

        let err = parse_ffprobe_json(json).unwrap_err();
        assert_eq!(err, ProbeError::NoVideoStream);
    }

    #[test]
    fn missing_width_is_no_video_stream_error() {
        let json = r#"{"streams":[{"height":576,"r_frame_rate":"30/1"}]}"#;

        let err = parse_ffprobe_json(json).unwrap_err();
        assert_eq!(err, ProbeError::NoVideoStream);
    }

    #[test]
    fn unparsable_json_is_invalid_json_error() {
        let err = parse_ffprobe_json("not json").unwrap_err();
        assert!(matches!(err, ProbeError::InvalidJson(_)));
    }

    #[test]
    fn malformed_frame_rate_is_invalid_frame_rate_error() {
        let json = r#"{"streams":[{"width":1,"height":1,"r_frame_rate":"garbage"}]}"#;

        let err = parse_ffprobe_json(json).unwrap_err();
        assert_eq!(err, ProbeError::InvalidFrameRate("garbage".to_string()));
    }

    #[test]
    fn zero_denominator_is_invalid_frame_rate_error() {
        let json = r#"{"streams":[{"width":1,"height":1,"r_frame_rate":"30/0"}]}"#;

        let err = parse_ffprobe_json(json).unwrap_err();
        assert_eq!(err, ProbeError::InvalidFrameRate("30/0".to_string()));
    }

    #[test]
    fn probe_missing_file_returns_ffprobe_failed_not_panic() {
        let err = probe(Path::new("/nonexistent/does-not-exist.mp4")).unwrap_err();
        assert!(matches!(err, ProbeError::FfprobeFailed { .. }));
    }

    #[test]
    fn probe_real_test_video() {
        let probe_clip = |name: &str| {
            let path = format!("../../test_videos/WhatsApp Video 2026-07-{name}.mp4");
            probe(Path::new(&path)).expect("ffprobe should succeed on a real test video")
        };
        let meta = probe_clip("05 at 14.03.30");
        assert_eq!(meta.width, 1024);
        assert_eq!(meta.height, 576);
        assert_eq!(meta.fps_num, 600);
        assert_eq!(meta.fps_den, 19);
        assert_eq!(meta.frame_count, Some(2011));
        assert_eq!(meta.rotation, Some(-90));
        assert_eq!(meta.display_width(), 576);
        assert_eq!(meta.display_height(), 1024);

        assert_eq!(probe_clip("05 at 14.11.05").frame_count, Some(2112));
        assert_eq!(probe_clip("08 at 22.55.51").frame_count, Some(3187));
        assert_eq!(probe_clip("08 at 22.56.32").frame_count, Some(3777));
    }

    #[test]
    fn a_probe_failure_names_the_video_as_the_user_does() {
        let dir = TempDir::new("probe-missing");
        let missing = dir.path().join("nothere.mp4");

        let message = probe(&missing).expect_err("no such file").to_string();

        assert!(message.contains(&*missing.to_string_lossy()), "{message}");
        assert!(!message.contains("file:"), "{message}");
    }

    #[cfg(unix)]
    #[test]
    fn a_probe_failure_keeps_a_file_prefix_that_is_part_of_the_name() {
        let dir = TempDir::new("probe-file-colon");
        let missing = dir.path().join("file:nothere.mp4");

        let message = probe(&missing).expect_err("no such file").to_string();

        assert!(message.contains(&*missing.to_string_lossy()), "{message}");
        assert_eq!(message.matches("file:").count(), 1, "{message}");
    }

    #[test]
    fn only_an_ffprobe_that_is_not_there_counts_as_missing() {
        use std::io::{Error, ErrorKind};
        let missing = spawn_error(&Error::from(ErrorKind::NotFound));
        assert_eq!(missing, ProbeError::FfprobeNotFound);
        let locked = spawn_error(&Error::from(ErrorKind::PermissionDenied));
        assert!(matches!(locked, ProbeError::FfprobeFailed { .. }));
    }
}
