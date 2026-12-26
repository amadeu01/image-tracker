//! The note that reps before an automatic start are not counted. Tracking only
//! goes forward from the Seed, and a bar the app could not find earlier may
//! already have moved. One text for the proposal, Results and command line.

use crate::clip_time::format_clip_time;

/// An automatic start sooner than this leaves no room for a whole rep.
const ROOM_FOR_A_REP_SECONDS: f64 = 2.0;

/// Whether reps may have happened before an automatic Seed on `frame`.
pub fn counting_starts_late(frame: u64, fps_num: u64, fps_den: u64) -> bool {
    let seconds = frame as f64 * fps_den as f64 / fps_num as f64;
    seconds >= ROOM_FOR_A_REP_SECONDS
}

/// The note for an automatic Seed on `frame`, or `None` near the clip's start.
pub fn counting_start_note(frame: u64, fps_num: u64, fps_den: u64) -> Option<String> {
    counting_starts_late(frame, fps_num, fps_den).then(|| {
        format!(
            "Counting starts at {}. Earlier reps are not included.",
            format_clip_time(frame, fps_num, fps_den)
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_late_start_says_when_counting_starts() {
        assert_eq!(
            counting_start_note(700, 60_000, 1001).as_deref(),
            Some("Counting starts at 0:11.7. Earlier reps are not included.")
        );
        assert!(counting_start_note(60, 30, 1).is_some(), "from 2 s on");
    }

    #[test]
    fn a_start_with_the_clip_says_nothing() {
        assert_eq!(counting_start_note(0, 30, 1), None);
        assert_eq!(counting_start_note(59, 30, 1), None);
    }
}
