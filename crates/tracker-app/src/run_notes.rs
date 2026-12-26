//! What is said about a finished run that should not be trusted as it stands.
//! Used by the window and the command line alike, so both say the same.

use tracker_core::{BarPath, LiftType};

use crate::lift_choice::lift_label;

/// That the bar was lost on the way, and whether for good. Every loss is a gap
/// in `path`, except one that made the run give up (`gave_up`): the tracker still
/// saw something then.
pub fn lost_bar_note(path: &BarPath, gave_up: bool) -> Option<String> {
    let (times, last) = match path.gaps().len() + usize::from(gave_up) {
        0 => return None,
        1 => ("1 time".to_string(), "It"),
        times => (format!("{times} times"), "The last time it"),
    };
    let for_good = if path.ends_lost() || gave_up {
        format!(" {last} was not found again, so reps after that are not counted.")
    } else {
        String::new()
    };
    Some(format!(
        "The bar was lost {times}.{for_good} Check the path against the video."
    ))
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
    use tracker_core::{Gap, Point, Sample, Source, Timebase};

    /// A path that was seen on every frame but those of `gaps`, up to `end`.
    fn path(gaps: &[Gap], end: u64) -> BarPath {
        let lost = |f: &u64| gaps.iter().any(|g| (g.start..=g.end).contains(f));
        let samples: Vec<Sample> = (0..=end)
            .filter(|f| !lost(f))
            .map(|frame_index| Sample {
                frame_index,
                position: Point::new(1.0, 1.0),
                source: Source::Tracked,
                confidence: None,
            })
            .collect();
        BarPath::new(&samples, gaps, Timebase::new(30, 1).unwrap(), 100)
    }

    #[test]
    fn a_lost_bar_is_said_with_the_number_of_times() {
        let gaps = [Gap { start: 2, end: 3 }, Gap { start: 6, end: 40 }];
        assert_eq!(lost_bar_note(&path(&[], 50), false), None);
        assert_eq!(
            lost_bar_note(&path(&gaps[..1], 50), false).unwrap(),
            "The bar was lost 1 time. Check the path against the video."
        );
        assert_eq!(
            lost_bar_note(&path(&gaps, 50), false).unwrap(),
            "The bar was lost 2 times. Check the path against the video."
        );
    }

    #[test]
    fn a_bar_that_was_not_found_again_is_said_to_be_gone() {
        let gaps = [Gap { start: 2, end: 3 }, Gap { start: 6, end: 40 }];
        assert_eq!(
            lost_bar_note(&path(&gaps, 40), false).unwrap(),
            "The bar was lost 2 times. The last time it was not found again, so reps \
             after that are not counted. Check the path against the video."
        );
        // The run gave up while the tracker still saw something: no gap.
        assert_eq!(
            lost_bar_note(&path(&[], 50), true).unwrap(),
            "The bar was lost 1 time. It was not found again, so reps after that are \
             not counted. Check the path against the video."
        );
        let note = lost_bar_note(&path(&gaps, 50), true).unwrap();
        assert!(note.contains("lost 3 times. The last time"), "{note}");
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
