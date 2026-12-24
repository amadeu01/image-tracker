//! What is said about a finished run that should not be trusted as it stands.
//! Used by the window and the command line alike, so both say the same.

use tracker_core::LiftType;

use crate::lift_choice::lift_label;

/// How often the bar was lost on the way. A loss shows as a gap, a reseed or
/// both; `gave_up` is the one that ended the run.
pub fn times_lost(gaps: u64, reseeds: u64, gave_up: bool) -> u64 {
    gaps.max(reseeds + u64::from(gave_up))
}

/// That the bar was lost on the way.
pub fn lost_bar_note(gaps: u64, reseeds: u64, gave_up: bool) -> Option<String> {
    let times = times_lost(gaps, reseeds, gave_up);
    let unit = if times == 1 { "time" } else { "times" };
    (times > 0)
        .then(|| format!("The bar was lost {times} {unit}. Check the path against the video."))
}

/// For a chosen lift that found no reps, when the app's own answer is another
/// lift.
pub fn no_reps_note(chosen: LiftType, app: LiftType) -> Option<String> {
    (app != LiftType::Unknown && app != chosen).then(|| {
        format!(
            "No reps found as {}. The path looks like a {}.",
            lift_label(chosen),
            lift_label(app)
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lost_bar_is_said_with_the_number_of_times() {
        assert_eq!(lost_bar_note(0, 0, false), None);
        assert_eq!(
            lost_bar_note(3, 2, false).unwrap(),
            "The bar was lost 3 times. Check the path against the video."
        );
        assert_eq!(
            lost_bar_note(0, 0, true).unwrap(),
            "The bar was lost 1 time. Check the path against the video."
        );
    }

    #[test]
    fn no_reps_is_explained_only_when_the_app_sees_another_lift() {
        assert_eq!(
            no_reps_note(LiftType::Squat, LiftType::Deadlift).unwrap(),
            "No reps found as Squat. The path looks like a Deadlift."
        );
        assert_eq!(no_reps_note(LiftType::Squat, LiftType::Squat), None);
        assert_eq!(no_reps_note(LiftType::Squat, LiftType::Unknown), None);
    }
}
