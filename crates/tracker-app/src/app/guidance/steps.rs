//! The four steps of the work, for the strip above the video.

use tracker_core::LiftType;

use super::{Guidance, Kind};
use crate::app::state::{AppState, Mode};
use crate::app::TrackerApp;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepState {
    Todo,
    /// The step the card is about.
    Current(Kind),
    Done,
    /// Left out by the person.
    Skipped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    pub label: &'static str,
    pub state: StepState,
}

const BAR: usize = 0;
const SCALE: usize = 1;
const TRACK: usize = 2;
const RESULTS: usize = 3;

/// The steps while `card` is on screen.
pub(in crate::app) fn steps(app: &TrackerApp, card: &Guidance) -> [Step; 4] {
    let mut states = match &app.state {
        Some(state) => reached(state),
        None => [StepState::Todo; 4],
    };
    let current = match &app.state {
        Some(state) => Some(where_the_work_is(state)),
        // Nothing to work on yet, unless that is what went wrong.
        None => app.open_error.as_ref().map(|_| BAR),
    };
    if let Some(current) = current {
        states[current] = StepState::Current(card.kind);
    }
    let scale = if states[SCALE] == StepState::Skipped {
        "Scale skipped"
    } else {
        "Scale"
    };
    let labels = ["Bar", scale, "Track", "Results"];
    std::array::from_fn(|i| Step {
        label: labels[i],
        state: states[i],
    })
}

fn has_run(state: &AppState) -> bool {
    state.results().is_some()
}

fn runs_or_broke_off(state: &AppState) -> bool {
    state.is_tracking() || (!has_run(state) && state.tracking_run().error.is_some())
}

fn scale_skipped(state: &AppState) -> bool {
    state.calibration().is_none()
        && (state.scale_skipped() || has_run(state) || runs_or_broke_off(state))
}

fn reached(state: &AppState) -> [StepState; 4] {
    let done = |yes| {
        if yes {
            StepState::Done
        } else {
            StepState::Todo
        }
    };
    let scale = if scale_skipped(state) {
        StepState::Skipped
    } else {
        done(state.calibration().is_some())
    };
    [
        done(state.seed().is_some()),
        scale,
        done(has_run(state)),
        done(has_run(state)),
    ]
}

fn where_the_work_is(state: &AppState) -> usize {
    if runs_or_broke_off(state) {
        return TRACK;
    }
    if matches!(state.mode(), Mode::Calibrating { .. }) {
        return SCALE;
    }
    let again = state.seed_awaits_a_run();
    let asks_again = state.mode().places_the_bar();
    if has_run(state) && !again && !asks_again {
        return RESULTS;
    }
    let bar_is_set = state.seed().is_some() && (!has_run(state) || again);
    if asks_again || !bar_is_set || state.shown_lift() == LiftType::Unknown {
        BAR
    } else if state.calibration().is_none() && !scale_skipped(state) {
        SCALE
    } else {
        TRACK
    }
}
