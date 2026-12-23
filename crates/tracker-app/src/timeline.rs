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
    args.push(input_arg(path));
    args.extend(to_args(FIRST_VIDEO_STREAM));
    if let Some(filter) = resample_filter(fps_num, fps_den) {
        args.extend(to_args(["-vf", filter.as_str()]));
    }
    args.extend(to_args(RAW_RGB_TO_STDOUT));
    args
}

/// Arguments that decode the single frame `index` of `path` as raw RGB24 on
/// stdout, seeking to it rather than decoding everything before it.
///
/// Seeking straight to time `index / fps` would return the first picture at or
/// after it. Instead this seeks `SEEK_LEAD_FRAMES` earlier, resamples from
/// there, and takes the frame that many places in, so a picture held from
/// before `index / fps` is seen.
pub fn seek_args(path: &Path, fps_num: u64, fps_den: u64, index: u64) -> Vec<OsString> {
    let lead = index.min(SEEK_LEAD_FRAMES);
    let start = format!("{:.6}", seek_seconds(index - lead, fps_num, fps_den));
    let mut args = to_args(["-v", "error", "-ss", start.as_str(), "-i"]);
    args.push(input_arg(path));
    args.extend(to_args(FIRST_VIDEO_STREAM));
    if let Some(filter) = resample_filter(fps_num, fps_den) {
        let filter = format!(r"{filter},select=gte(n\,{lead})");
        args.extend(to_args(["-vf", filter.as_str()]));
    }
    args.extend(to_args(["-frames:v", "1"]));
    args.extend(to_args(RAW_RGB_TO_STDOUT));
    args
}

/// The filter that turns a video's own picture timing into one frame per
/// frame index. `None` for a degenerate rate, which has no frame times.
fn resample_filter(fps_num: u64, fps_den: u64) -> Option<String> {
    (fps_num > 0 && fps_den > 0).then(|| format!("fps={fps_num}/{fps_den}:start_time=0"))
}

/// Number of frames in the video, from ffprobe's `nb_frames`. `None` when
/// the container does not say.
pub fn frame_count(nb_frames: Option<&str>) -> Option<u64> {
    nb_frames.and_then(|s| s.parse().ok())
}

/// The rational frame rate that frame indices are counted at, given the
/// stream's `r_frame_rate` and, when it reports a usable one, its
/// `avg_frame_rate`.
///
/// `r_frame_rate` is the finest rate that can express every timestamp, so for
/// a variable-rate clip it can be the container clock (90000/1) rather than
/// anything like the rate of the pictures. ffmpeg's own rule: a base rate
/// above 210 that is also more than twice the average gives way to the
/// average.
pub fn chosen_rate(r_frame_rate: (u64, u64), avg_frame_rate: Option<(u64, u64)>) -> (u64, u64) {
    let (r_num, r_den) = r_frame_rate;
    match avg_frame_rate {
        Some((num, den))
            if num > 0
                && den > 0
                && u128::from(r_num) > 210 * u128::from(r_den)
                && u128::from(r_num) * u128::from(den)
                    > 2 * u128::from(num) * u128::from(r_den) =>
        {
            (num, den)
        }
        _ => r_frame_rate,
    }
}

/// How far before the wanted index the seek decoder starts, in frames.
const SEEK_LEAD_FRAMES: u64 = 30;

/// The probe reads `v:0`, so both decoders must too rather than let ffmpeg
/// pick a stream.
const FIRST_VIDEO_STREAM: [&str; 2] = ["-map", "0:v:0"];

const RAW_RGB_TO_STDOUT: [&str; 5] = ["-f", "rawvideo", "-pix_fmt", "rgb24", "-"];

/// How `path` is named to ffmpeg as an input.
fn input_arg(path: &Path) -> OsString {
    path.as_os_str().to_owned()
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
                "/v/in.mp4",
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
                "/v/in.mp4",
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
    fn a_degenerate_frame_rate_seeks_to_the_start_instead_of_panicking() {
        assert_eq!(seek_seconds(5, 0, 1), 0.0);
    }

    #[test]
    fn frame_count_comes_from_the_containers_stored_count() {
        assert_eq!(frame_count(Some("1910")), Some(1910));
        assert_eq!(frame_count(Some("N/A")), None);
        assert_eq!(frame_count(None), None);
    }

    #[test]
    fn chosen_rate_is_the_streams_base_rate() {
        assert_eq!(chosen_rate((600, 19), Some((600, 19))), (600, 19));
    }
}
