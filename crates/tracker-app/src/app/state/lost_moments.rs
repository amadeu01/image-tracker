//! Where in the clip the bar was lost, for the card and the timeline.

use super::AppState;
use tracker_core::Source;

impl AppState {
    /// The first frame of every loss, in order: of the finished run, else of
    /// the one under way.
    pub fn lost_moments(&self) -> Vec<u64> {
        let Some(results) = &self.results else {
            return self.lost_so_far();
        };
        let path = &results.bar_path;
        let gaps = path.gaps().iter();
        gaps.map(|g| path.start_frame() + g.start).collect()
    }

    pub fn show_first_lost_moment(&mut self) {
        if let Some(&frame) = self.lost_moments().first() {
            self.scrub_frame(frame as i64);
        }
    }

    /// The first frame of the loss that the run is searching on from right now.
    /// `None` too for a few missed frames in a row, which it coasts over.
    pub fn searching_since(&self) -> Option<u64> {
        let run = &self.tracking_run;
        if run.last_source != Some(Source::Interpolated) {
            return None;
        }
        let since = self.lost_so_far().last().copied()?;
        let missed = (run.last_frame_index? + 1).saturating_sub(since);
        (missed > u64::from(self.settings.coast_limit)).then_some(since)
    }

    /// While a run is under way only its samples tell: a loss is a stretch of
    /// guessed positions.
    fn lost_so_far(&self) -> Vec<u64> {
        if !self.is_tracking() {
            return Vec::new();
        }
        let samples = &self.tracking_run.samples;
        let guessed = |i: usize| samples[i].source == Source::Interpolated;
        let mut moments: Vec<u64> = (0..samples.len())
            .filter(|&i| guessed(i) && (i == 0 || !guessed(i - 1)))
            .map(|i| samples[i].frame_index)
            .collect();
        // Paused for a click without a guess before it.
        if self.is_awaiting_reseed()
            && samples
                .last()
                .is_some_and(|s| s.source != Source::Interpolated)
        {
            moments.extend(self.tracking_run.last_frame_index);
        }
        moments
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{sample, state_in_review, state_with_active_run};
    use super::super::SessionResults;
    use crate::tracking::TrackingMessage;
    use tracker_core::{BarPath, Gap, Point, SessionState, Source, Timebase};

    #[test]
    fn a_finished_run_was_lost_where_its_gaps_start() {
        let mut state = state_in_review();
        let samples: Vec<_> = (0..=20)
            .map(|i| sample(i, 0.0, 0.0, Source::Tracked))
            .collect();
        let gaps = [Gap { start: 5, end: 6 }, Gap { start: 12, end: 15 }];
        let timebase = Timebase::new(30, 1).unwrap();
        let path = BarPath::new(&samples, &gaps, timebase, 100);
        state.results = Some(SessionResults::build(path, None, 0));
        assert_eq!(state.lost_moments(), [105, 112]);
    }

    #[test]
    fn a_run_under_way_was_lost_where_positions_are_guessed() {
        let mut state = state_with_active_run();
        let guessed = [false, true, true, false, false, true, true];
        for (frame, guess) in (3..).zip(guessed) {
            state.tracking_run.apply(TrackingMessage::Progress {
                video_frame_index: frame,
                position: Point::new(1.0, 1.0),
                source: if guess {
                    Source::Interpolated
                } else {
                    Source::Tracked
                },
                state: SessionState::Tracking,
            });
        }
        assert_eq!(state.lost_moments(), [4, 8]);
    }
}
