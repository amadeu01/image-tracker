//! The video timeline: the one place that says which picture a frame index
//! names, and builds what the probe and both decoders need to agree on it.
//!
//! Pure functions only: no process is spawned here. `ffprobe.rs`,
//! `ffmpeg_source.rs` and `seek_source.rs` run the commands.

use std::ffi::OsString;
use std::path::Path;

/// Arguments for the sequential decode: every frame of `path`, in order, as
/// raw RGB24 on stdout.
pub fn sequential_decode_args(path: &Path) -> Vec<OsString> {
    let mut args = to_args(["-v", "error", "-i"]);
    args.push(input_arg(path));
    args.extend(to_args(RAW_RGB_TO_STDOUT));
    args
}

/// Arguments that decode the single frame `index` of `path` as raw RGB24 on
/// stdout, seeking to it rather than decoding everything before it.
pub fn seek_args(path: &Path, fps_num: u64, fps_den: u64, index: u64) -> Vec<OsString> {
    let start = format!("{:.6}", seek_seconds(index, fps_num, fps_den));
    let mut args = to_args(["-v", "error", "-ss", start.as_str(), "-i"]);
    args.push(input_arg(path));
    args.extend(to_args(["-frames:v", "1"]));
    args.extend(to_args(RAW_RGB_TO_STDOUT));
    args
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
    fn sequential_decode_reads_the_whole_video_as_raw_rgb() {
        assert_eq!(
            sequential_decode_args(Path::new("/v/in.mp4")),
            [
                "-v",
                "error",
                "-i",
                "/v/in.mp4",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgb24",
                "-"
            ]
        );
    }

    #[test]
    fn seek_decode_of_frame_n_starts_at_time_n_over_fps() {
        // 600/19 fps: frame 19 is at 19 * 19 / 600 seconds.
        assert_eq!(
            seek_args(Path::new("/v/in.mp4"), 600, 19, 19),
            [
                "-v",
                "error",
                "-ss",
                "0.601667",
                "-i",
                "/v/in.mp4",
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
