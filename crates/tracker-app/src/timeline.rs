//! The video timeline: the one place that says which picture a frame index
//! names, and builds what the probe and both decoders need to agree on it.
//!
//! The rule: **frame index N is the picture on screen at time N / fps**, fps
//! being `chosen_rate`. Both decoders resample to that rate from time zero, so
//! they hold the nearest earlier picture across gaps in a variable-rate clip
//! and agree on every index. One limit: the seek decoder only starts
//! `SEEK_LEAD_FRAMES` before the index it wants, so inside a longer gap it
//! shows the picture after the gap where the sequential decoder still holds
//! the one before it.
//!
//! Pure functions only: no process is spawned here. `ffprobe.rs`,
//! `ffmpeg_source.rs` and `seek_source.rs` run the commands.

use std::ffi::OsString;
use std::path::Path;

/// Arguments for the sequential decode: the first video stream of `path`,
/// one raw RGB24 frame per frame index on stdout.
pub fn sequential_decode_args(path: &Path, fps_num: u64, fps_den: u64) -> Vec<OsString> {
    let mut args = to_args(["-v", "error", "-i"]);
    args.push(file_arg(path));
    args.extend(to_args(FIRST_VIDEO_STREAM));
    if let Some(filter) = resample_filter(fps_num, fps_den) {
        args.extend(to_args(["-vf", filter.as_str()]));
    }
    args.extend(to_args(RAW_RGB_TO_STDOUT));
    args
}

/// Arguments that decode the single frame `index` of `path` as raw RGB24 on
/// stdout, seeking to it rather than decoding everything before it.
pub fn seek_args(path: &Path, fps_num: u64, fps_den: u64, index: u64) -> Vec<OsString> {
    clip_args(path, fps_num, fps_den, index, 1)
}

/// Arguments that decode `count` frames of `path` from frame index `first`,
/// as raw RGB24 on stdout: one seek, then one frame per index.
///
/// Seeking straight to time `first / fps` would return the first picture at or
/// after it. Instead this seeks `SEEK_LEAD_FRAMES` earlier, resamples from
/// there, and starts that many places in, so a picture held from before
/// `first / fps` is seen.
pub fn clip_args(path: &Path, fps_num: u64, fps_den: u64, first: u64, count: u64) -> Vec<OsString> {
    let lead = first.min(SEEK_LEAD_FRAMES);
    let start = format!("{:.6}", seek_seconds(first - lead, fps_num, fps_den));
    let mut args = to_args(["-v", "error", "-ss", start.as_str(), "-i"]);
    args.push(file_arg(path));
    args.extend(to_args(FIRST_VIDEO_STREAM));
    if let Some(filter) = resample_filter(fps_num, fps_den) {
        let filter = format!(r"{filter},select=gte(n\,{lead})");
        args.extend(to_args(["-vf", filter.as_str()]));
    }
    let count = count.to_string();
    args.extend(to_args(["-frames:v", count.as_str()]));
    args.extend(to_args(RAW_RGB_TO_STDOUT));
    args
}

/// The filter that turns a video's own picture timing into one frame per
/// frame index. `None` for a degenerate rate, which has no frame times.
fn resample_filter(fps_num: u64, fps_den: u64) -> Option<String> {
    (fps_num > 0 && fps_den > 0).then(|| format!("fps={fps_num}/{fps_den}:start_time=0"))
}

/// What ffprobe says about how long the first video stream lasts, as the
/// strings it reports. Any of them may be missing or "N/A".
#[derive(Debug, Clone, Copy, Default)]
pub struct VideoLength<'a> {
    pub stream_start: Option<&'a str>,
    pub stream_duration: Option<&'a str>,
    /// The demuxer, which decides what `format_duration` measures.
    pub format_name: Option<&'a str>,
    pub format_start: Option<&'a str>,
    pub format_duration: Option<&'a str>,
    pub nb_frames: Option<&'a str>,
}

/// Number of frame indices in the video at `fps_num/fps_den`.
///
/// `nb_frames` counts stored pictures, which is a different number for a
/// variable-rate clip and is missing altogether from MKV and WebM, so it is
/// the last resort. First available of:
///
/// 1. the stream's end, measured from the start of the file, rounded;
/// 2. the whole frames in the container's duration, allowing for Matroska
///    storing it in whole milliseconds (91 frames at 30 fps read as 3.033 s)
///    and counting it from time zero, not from where the file starts;
/// 3. `nb_frames`.
pub fn frame_count(length: VideoLength<'_>, fps_num: u64, fps_den: u64) -> Option<u64> {
    let seconds = |raw: Option<&str>| raw.and_then(|s| s.parse::<f64>().ok());
    let fps = fps_num as f64 / fps_den.max(1) as f64;
    let usable = |frames: f64| (frames.is_finite() && frames >= 1.0).then_some(frames as u64);

    let from_stream = seconds(length.stream_duration).and_then(|duration| {
        let offset = seconds(length.stream_start).unwrap_or(0.0)
            - seconds(length.format_start).unwrap_or(0.0);
        usable(((offset + duration) * fps).round())
    });
    let from_format = || {
        let duration = seconds(length.format_duration)?;
        let lead = match length.format_name {
            Some(name) if name.contains("matroska") => {
                seconds(length.format_start).unwrap_or(0.0).max(0.0)
            }
            _ => 0.0,
        };
        // Rounding would count a part frame; adding only the millisecond that
        // may have been lost does not. The epsilon absorbs float error.
        usable(((duration - lead + CONTAINER_CLOCK_SECONDS) * fps + 1e-6).floor())
    };
    from_stream
        .or_else(from_format)
        .or_else(|| length.nb_frames.and_then(|s| s.parse().ok()))
}

/// The rational frame rate that frame indices are counted at, given the
/// stream's `r_frame_rate` and, when it reports a usable one, its
/// `avg_frame_rate`.
///
/// `r_frame_rate` is the finest rate that can express every timestamp, so for
/// a variable-rate clip it can be the container clock (90000/1) rather than
/// anything like the rate of the pictures. So a base rate above 240 that is
/// also more than twice the average gives way to the average. ffmpeg draws
/// that line at 210; 240 keeps real high-speed footage, whose average drops
/// when the rest of the clip is slower, from losing pictures.
pub fn chosen_rate(r_frame_rate: (u64, u64), avg_frame_rate: Option<(u64, u64)>) -> (u64, u64) {
    let (r_num, r_den) = r_frame_rate;
    match avg_frame_rate {
        Some((num, den))
            if num > 0
                && den > 0
                && u128::from(r_num) > 240 * u128::from(r_den)
                && u128::from(r_num) * u128::from(den)
                    > 2 * u128::from(num) * u128::from(r_den) =>
        {
            (num, den)
        }
        _ => r_frame_rate,
    }
}

/// The granularity of a Matroska duration.
const CONTAINER_CLOCK_SECONDS: f64 = 0.001;

/// How far before the wanted index the seek decoder starts, in frames.
const SEEK_LEAD_FRAMES: u64 = 30;

/// The probe reads `v:0`, so both decoders must too rather than let ffmpeg
/// pick a stream.
const FIRST_VIDEO_STREAM: [&str; 2] = ["-map", "0:v:0"];

const RAW_RGB_TO_STDOUT: [&str; 5] = ["-f", "rawvideo", "-pix_fmt", "rgb24", "-"];

/// How `path` is named to ffmpeg and ffprobe, as an input or an output.
/// Without the explicit protocol, a relative `a:b.mp4` is read as a URL in a
/// protocol called `a` and fails with "Protocol not found".
pub fn file_arg(path: &Path) -> OsString {
    let mut arg = OsString::from("file:");
    arg.push(path);
    arg
}

/// `log`, from ffmpeg or ffprobe, naming `path` as the user knows it instead
/// of as [`file_arg`] passed it. Text meant for the user goes through this.
pub(crate) fn without_file_arg(log: &str, path: &Path) -> String {
    log.replace(&*file_arg(path).to_string_lossy(), &path.to_string_lossy())
}

/// Seconds-since-start timestamp of `frame_index`.
fn seek_seconds(frame_index: u64, fps_num: u64, fps_den: u64) -> f64 {
    if fps_num == 0 {
        return 0.0;
    }
    frame_index as f64 * fps_den as f64 / fps_num as f64
}

fn to_args<const N: usize>(args: [&str; N]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn sequential_decode_resamples_the_first_video_stream_from_time_zero() {
        assert_eq!(
            sequential_decode_args(Path::new("/v/in.mp4"), 600, 19),
            [
                "-v",
                "error",
                "-i",
                "file:/v/in.mp4",
                "-map",
                "0:v:0",
                "-vf",
                "fps=600/19:start_time=0",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgb24",
                "-"
            ]
        );
    }

    #[test]
    fn seek_decode_of_frame_n_leads_in_and_selects_it() {
        // 600/19 fps: frame 49 is 30 frames after frame 19, at 0.601667 s.
        assert_eq!(
            seek_args(Path::new("/v/in.mp4"), 600, 19, 49),
            [
                "-v",
                "error",
                "-ss",
                "0.601667",
                "-i",
                "file:/v/in.mp4",
                "-map",
                "0:v:0",
                "-vf",
                r"fps=600/19:start_time=0,select=gte(n\,30)",
                "-frames:v",
                "1",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgb24",
                "-"
            ]
        );
    }

    #[test]
    fn seek_decode_near_the_start_leads_in_only_as_far_as_time_zero() {
        let args = seek_args(Path::new("/v/in.mp4"), 30, 1, 7);
        assert!(args.contains(&OsString::from("0.000000")));
        assert!(args.contains(&OsString::from(r"fps=30/1:start_time=0,select=gte(n\,7)")));
    }

    #[test]
    fn a_path_is_named_so_a_colon_in_it_is_not_read_as_a_protocol() {
        assert_eq!(file_arg(Path::new("a:b.mp4")), "file:a:b.mp4");
        assert_eq!(file_arg(Path::new("/v/in.mp4")), "file:/v/in.mp4");
    }

    #[test]
    fn a_degenerate_frame_rate_seeks_to_the_start_instead_of_panicking() {
        assert_eq!(seek_seconds(5, 0, 1), 0.0);
    }

    #[test]
    fn frame_count_is_unknown_when_ffprobe_says_nothing_usable() {
        let length = VideoLength {
            stream_duration: Some("N/A"),
            format_duration: Some("0.000000"),
            nb_frames: Some("N/A"),
            ..VideoLength::default()
        };
        assert_eq!(frame_count(length, 30, 1), None);
    }

    #[test]
    fn a_millisecond_container_duration_gives_exactly_the_frames_it_was_made_from() {
        let rates = [
            (24, 1),
            (25, 1),
            (30, 1),
            (30000, 1001),
            (60, 1),
            (60000, 1001),
            (240, 1),
        ];
        for (num, den) in rates {
            for frames in 1..=3000u64 {
                let millis = frames as f64 * den as f64 * 1000.0 / num as f64;
                // Whether the muxer rounded the duration or cut it off.
                for stored in [millis.round(), millis.floor()] {
                    let duration = format!("{:.6}", stored / 1000.0);
                    let length = VideoLength {
                        format_duration: Some(&duration),
                        ..VideoLength::default()
                    };
                    assert_eq!(
                        frame_count(length, num, den),
                        Some(frames),
                        "{duration} s at {num}/{den}"
                    );
                }
            }
        }
    }

    #[test]
    fn chosen_rate_is_the_streams_base_rate() {
        assert_eq!(chosen_rate((600, 19), Some((600, 19))), (600, 19));
    }
}
