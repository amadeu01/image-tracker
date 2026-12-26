//! Choosing the lift by hand: the three names, the words shown for them and
//! who had the last say. Used by the window and the command line alike, so
//! both say the same.

use tracker_core::{LiftHint, LiftType};

/// The lifts a person can choose, in the order they are offered.
pub const LIFTS: [LiftType; 3] = [LiftType::Squat, LiftType::Bench, LiftType::Deadlift];

/// Shown wherever Bench press is chosen.
pub const BENCH_NOTE: &str = "Tried on only two videos so far";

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

/// The app's reason for a lift, in everyday words.
pub fn plain_reason(reason: &str) -> String {
    if reason.contains("no known lift pattern") {
        "The app could not tell which lift this is.".to_string()
    } else {
        reason.to_string()
    }
}

/// The lift named by a `--lift` word, in any case.
pub fn parse_lift(word: &str) -> Result<LiftType, String> {
    match word.to_lowercase().as_str() {
        "squat" => Ok(LiftType::Squat),
        "bench" | "bench press" => Ok(LiftType::Bench),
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
    fn a_reason_is_said_without_jargon() {
        assert_eq!(
            plain_reason("track matches no known lift pattern"),
            "The app could not tell which lift this is."
        );
        assert_eq!(plain_reason("the bar starts high"), "the bar starts high");
    }

    #[test]
    fn the_lift_words_are_read_and_others_name_the_three() {
        assert_eq!(parse_lift("squat"), Ok(LiftType::Squat));
        assert_eq!(parse_lift("bench"), Ok(LiftType::Bench));
        assert_eq!(parse_lift("deadlift"), Ok(LiftType::Deadlift));
        assert_eq!(parse_lift("Squat"), Ok(LiftType::Squat));
        assert_eq!(parse_lift("bench press"), Ok(LiftType::Bench));
        assert_eq!(parse_lift("Deadlift"), Ok(LiftType::Deadlift));
        for wrong in ["benchpress", "row", "unknown", ""] {
            let e = parse_lift(wrong).unwrap_err();
            assert!(e.contains("squat, bench or deadlift"), "{e}");
        }
    }
}
