//! Choosing the lift by hand: the three names, the words shown for them and
//! who had the last say. Used by the window and the command line alike, so
//! both say the same.

use tracker_core::{LiftHint, LiftType};

/// The lifts a person can choose, in the order they are offered.
pub const LIFTS: [LiftType; 3] = [LiftType::Squat, LiftType::Bench, LiftType::Deadlift];

/// Shown wherever Bench press is chosen.
pub const BENCH_NOTE: &str = "Not tested on real video yet";

/// The name of a lift on screen.
pub fn lift_label(lift: LiftType) -> &'static str {
    match lift {
        LiftType::Squat => "Squat",
        LiftType::Deadlift => "Deadlift",
        LiftType::Bench => "Bench press",
        LiftType::Unknown => "Not chosen",
    }
}

/// What to ask the person while the lift is unknown.
pub fn lift_question(hint: Option<LiftHint>) -> &'static str {
    match hint {
        Some(LiftHint::SquatOrBench) => "Squat or bench press: please choose",
        None => "Which lift is this? Please choose.",
    }
}

/// The lift named by a `--lift` word.
pub fn parse_lift(word: &str) -> Result<LiftType, String> {
    match word {
        "squat" => Ok(LiftType::Squat),
        "bench" => Ok(LiftType::Bench),
        "deadlift" => Ok(LiftType::Deadlift),
        _ => Err(format!(
            "unknown lift \"{word}\": use squat, bench or deadlift"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_on_screen_are_the_three_lifts_and_not_chosen() {
        assert_eq!(LIFTS.map(lift_label), ["Squat", "Bench press", "Deadlift"]);
        assert_eq!(lift_label(LiftType::Unknown), "Not chosen");
    }

    #[test]
    fn the_question_says_which_lifts_are_left() {
        assert_eq!(
            lift_question(Some(LiftHint::SquatOrBench)),
            "Squat or bench press: please choose"
        );
        assert_eq!(lift_question(None), "Which lift is this? Please choose.");
    }

    #[test]
    fn the_lift_words_are_read_and_others_name_the_three() {
        assert_eq!(parse_lift("squat"), Ok(LiftType::Squat));
        assert_eq!(parse_lift("bench"), Ok(LiftType::Bench));
        assert_eq!(parse_lift("deadlift"), Ok(LiftType::Deadlift));
        for wrong in ["Bench press", "row", "unknown", ""] {
            let e = parse_lift(wrong).unwrap_err();
            assert!(e.contains("squat, bench or deadlift"), "{e}");
        }
    }
}
