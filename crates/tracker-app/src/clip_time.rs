//! How a moment of the clip is written, for the window and the command line.

/// `M:SS.s` timestamp of `frame` under the `fps_num/fps_den` timebase (the
/// rep table's TIME column, task 13.3 — the mock's `fmtTime`: minutes,
/// zero-padded seconds with one decimal). Degenerate timebases render as
/// `0:00.0` rather than dividing by zero.
pub fn format_clip_time(frame: u64, fps_num: u64, fps_den: u64) -> String {
    let seconds = if fps_num == 0 || fps_den == 0 {
        0.0
    } else {
        frame as f64 * fps_den as f64 / fps_num as f64
    };
    // Round to tenths *before* splitting, so 9.97s carries into "0:10.0"
    // instead of printing "0:010.0" (or "0:60.0" at the minute).
    let tenths = (seconds * 10.0).round() as u64;
    format!("{}:{:02}.{}", tenths / 600, tenths % 600 / 10, tenths % 10)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_clip_time_matches_the_mock_m_ss_s_format() {
        assert_eq!(format_clip_time(0, 30, 1), "0:00.0");
        assert_eq!(format_clip_time(190, 30, 1), "0:06.3");
        assert_eq!(format_clip_time(1854, 30, 1), "1:01.8");
        assert_eq!(format_clip_time(600, 600, 19), "0:19.0");
        assert_eq!(format_clip_time(100, 0, 1), "0:00.0", "degenerate fps");
    }

    #[test]
    fn format_clip_time_carries_a_rounded_up_second_into_the_next_digit() {
        assert_eq!(format_clip_time(299, 30, 1), "0:10.0");
        assert_eq!(format_clip_time(1799, 30, 1), "1:00.0");
    }
}
