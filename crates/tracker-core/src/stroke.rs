//! Strokes: where a circle was seen moving straight up or straight down.
//!
//! A bar that rests for most of the clip and moves once has a stroke, and so
//! does one that never stops. Circles found now on one object and now on
//! another only jump, and a jump is not a stroke. How long anything rests, and
//! how far apart the ends of a track are, does not matter.

/// One movement in one direction, between two indices of the heights given.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Stroke {
    pub start: usize,
    pub end: usize,
    /// Distance between the two ends, in the unit of the heights.
    pub travel: f64,
}

/// The strokes in `heights`, upward and downward ones. A stroke ends at its
/// farthest point, once the movement has come back by more than `slack` or
/// behind its start. One whose largest single step is over `max_step_fraction`
/// of its travel is left out: nobody saw what happened in between.
pub(crate) fn strokes(heights: &[f64], slack: f64, max_step_fraction: f64) -> Vec<Stroke> {
    let mut out = Vec::new();
    let upside_down: Vec<f64> = heights.iter().map(|h| -h).collect();
    for heights in [heights, &upside_down] {
        let mut start = 0;
        while start < heights.len() {
            let travelled = |i: usize| heights[i] - heights[start];
            let mut end = start;
            for i in start..heights.len() {
                if travelled(i) < 0.0 || travelled(i) < travelled(end) - slack {
                    break;
                }
                if travelled(i) > travelled(end) {
                    end = i;
                }
            }
            if end == start {
                start += 1;
                continue;
            }
            let travel = travelled(end);
            let largest_step = heights[start..=end]
                .windows(2)
                .map(|w| (w[1] - w[0]).abs())
                .fold(0.0, f64::max);
            if largest_step <= max_step_fraction * travel {
                out.push(Stroke { start, end, travel });
            }
            start = end;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn longest(heights: &[f64]) -> Option<Stroke> {
        strokes(heights, 5.0, 0.5)
            .into_iter()
            .max_by(|a, b| a.travel.total_cmp(&b.travel))
    }

    #[test]
    fn a_movement_after_a_long_rest_is_a_stroke_of_its_full_travel() {
        let mut heights = vec![500.0; 200];
        heights.extend([480.0, 440.0, 400.0, 360.0, 320.0, 300.0]);
        heights.extend([300.0; 200]);
        let s = longest(&heights).unwrap();
        assert_eq!((s.end, s.travel), (205, 200.0));
    }

    #[test]
    fn down_and_up_are_two_strokes() {
        let down_up = [0.0, 40.0, 80.0, 120.0, 80.0, 40.0, 0.0];
        let found = strokes(&down_up, 5.0, 0.5);
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found.contains(&Stroke {
            start: 0,
            end: 3,
            travel: 120.0
        }));
        assert!(found.contains(&Stroke {
            start: 3,
            end: 6,
            travel: 120.0
        }));
    }

    #[test]
    fn a_jump_to_another_height_is_no_stroke() {
        let mut heights = vec![500.0; 20];
        heights.extend([300.0; 20]);
        assert_eq!(longest(&heights), None);
    }

    #[test]
    fn a_step_of_just_half_the_travel_still_counts() {
        assert!(longest(&[0.0, 50.0, 75.0, 100.0]).is_some());
        assert!(longest(&[0.0, 51.0, 75.0, 100.0]).is_none());
    }

    #[test]
    fn a_small_step_back_does_not_end_a_stroke_and_a_larger_one_does() {
        let s = longest(&[0.0, 30.0, 60.0, 55.0, 90.0, 120.0]).unwrap();
        assert_eq!((s.start, s.end), (0, 5));
        let s = longest(&[0.0, 30.0, 60.0, 54.0, 90.0, 120.0]).unwrap();
        assert!(s.travel < 120.0, "{s:?}");
    }

    #[test]
    fn nothing_to_see_gives_no_strokes() {
        for heights in [&[][..], &[1.0], &[7.0; 50]] {
            assert_eq!(strokes(heights, 5.0, 0.5), vec![]);
        }
    }
}
