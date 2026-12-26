//! The cards before a run: the bar, the lift and the scale.

use tracker_core::{LiftHint, LiftType};

use super::{Guidance, GuidanceAction, Kind, Plate};
use crate::app::state::{format_clip_time, AppState, Mode};
use crate::lift_choice::{lift_label, LIFTS};

/// What is still to be set, `None` when nothing is asked for.
pub(super) fn card(state: &AppState) -> Option<Guidance> {
    if state.is_tracking() {
        return None;
    }
    if let Mode::Calibrating {
        first_point,
        known_length_meters,
    } = state.mode()
    {
        let mut card = scale_click(state, first_point.is_some());
        card.plate = Some(Plate {
            meters: known_length_meters,
            edges_clicked: usize::from(first_point.is_some()),
        });
        // The clicks come first, and a bar found meanwhile is not forgotten.
        let found = found_bar(state).into_iter();
        card.also.extend(found.flat_map(Guidance::into_checks));
        return Some(card);
    }
    if let Some(card) = found_bar(state) {
        if state.mode().places_the_bar() && state.proposal_unseen() {
            // The person is about to click it themselves.
            let mut click = click_the_bar(HOW_TO_CLICK);
            click.also = card.into_checks();
            return Some(click);
        }
        return Some(card);
    }
    if state.mode().places_the_bar() && state.seed().is_some() {
        return Some(if state.results().is_some() {
            click_the_bar_again()
        } else {
            click_the_bar(HOW_TO_CLICK)
                .button("Keep the bar", GuidanceAction::KeepBar)
                .button("Search again", GuidanceAction::SearchAgain)
        });
    }
    if state.results().is_some() {
        return state.seed_awaits_a_run().then(|| ready_to_track(state));
    }
    if state.tracking_run().error.is_some() {
        return None;
    }
    if state.seed().is_none() {
        return Some(no_bar_yet(state));
    }
    Some(testing_strategies(state).unwrap_or_else(|| ready_to_track(state)))
}

fn found_bar(state: &AppState) -> Option<Guidance> {
    let headline = state.proposal_headline()?;
    let card = if state.proposal_unseen() {
        Guidance::new(
            Kind::YourTurn,
            "The app found a bar",
            "Look at it before you confirm.",
        )
        .button("Show the bar", GuidanceAction::ShowBar)
    } else {
        Guidance::new(
            Kind::YourTurn,
            "Is this your bar?",
            "Look at the marker in the video.",
        )
        .button("Yes, that's my bar", GuidanceAction::ConfirmBar)
    };
    let mut card = card
        .button("Not the bar", GuidanceAction::RejectBar)
        .technical(headline);
    if let Some(from) = state.proposal_counts_from() {
        card.also = starts_late(state, from).into_checks();
    }
    Some(card)
}

/// The first picture with a bar the app is sure of is not the first rep's.
pub(super) fn starts_late(state: &AppState, from: u64) -> Guidance {
    let meta = state.metadata();
    let time = format_clip_time(from, meta.fps_num, meta.fps_den);
    Guidance::new(
        Kind::CheckThis,
        format!("Reps before {time} may be missing"),
        "The app first saw the bar there.",
    )
    .button("Start earlier", GuidanceAction::StartEarlier)
}

fn no_bar_yet(state: &AppState) -> Guidance {
    if let Some(percent) = state.prepass_percent() {
        let mut card = Guidance::new(
            Kind::Working,
            "Looking for your bar",
            "You can also click the end of the bar yourself.",
        )
        .button("Cancel", GuidanceAction::CancelSearch);
        card.progress = Some(percent as f32 / 100.0);
        return card;
    }
    match state.prepass_notice() {
        Some(why) => {
            click_the_bar("The app looked for a moving plate and found none.").technical(why)
        }
        None => click_the_bar(HOW_TO_CLICK),
    }
    .button("Search again", GuidanceAction::SearchAgain)
}

const HOW_TO_CLICK: &str = "Go to a picture that shows it. The app follows it from there.";

fn click_the_bar(text: &str) -> Guidance {
    Guidance::new(Kind::YourTurn, "Click the end of your bar", text)
}

/// Asked for a bar while results are on screen.
fn click_the_bar_again() -> Guidance {
    click_the_bar("Tracking starts at the picture you click. Your results stay until then.")
        .button("Keep these results", GuidanceAction::KeepResults)
}

fn ready_to_track(state: &AppState) -> Guidance {
    let card = next_before_tracking(state);
    if state.results().is_some() {
        card.button("Keep these results", GuidanceAction::KeepResults)
    } else {
        card
    }
}

fn next_before_tracking(state: &AppState) -> Guidance {
    if state.shown_lift() == LiftType::Unknown {
        return which_lift(state);
    }
    if let Some((meters, px)) = state.scale() {
        let mut card = Guidance::new(
            Kind::Done,
            format!("Scale set: {meters:.3} m is {px:.0} px"),
            "The line should touch both edges of the plate.",
        )
        .button("Track the set", GuidanceAction::Track)
        .button("Measure again", GuidanceAction::SetScale);
        card.plate = Some(Plate {
            meters,
            edges_clicked: 2,
        });
        return card;
    }
    Guidance::new(
        Kind::YourTurn,
        "Set the scale or start tracking",
        "Without a scale, speeds are in pixels.",
    )
    .button("Set the scale", GuidanceAction::SetScale)
    .button("Track the set", GuidanceAction::Track)
}

pub(super) fn which_lift(state: &AppState) -> Guidance {
    let why = match state.lift_hint() {
        Some(LiftHint::SquatOrBench) => {
            "The bar went down and came back up. That is a squat or a bench press."
        }
        None => "Squat and bench press go down first, a deadlift goes up first.",
    };
    let card = Guidance::new(Kind::YourTurn, "Which lift is this?", why);
    LIFTS.into_iter().fold(card, |card, lift| {
        card.button(lift_label(lift), GuidanceAction::ChooseLift(lift))
    })
}

fn scale_click(state: &AppState, one_edge_is_set: bool) -> Guidance {
    if let Some(error) = state.scale_error() {
        return Guidance::new(
            Kind::CheckThis,
            "These two clicks are too close",
            "Click two opposite edges of the plate.",
        )
        .technical(error);
    }
    let card = if one_edge_is_set {
        Guidance::new(
            Kind::YourTurn,
            "Now click the bottom edge",
            "The top edge is set. Click straight below it.",
        )
        .button("Undo first click", GuidanceAction::UndoFirstClick)
    } else {
        let without = if state.calibration().is_some() {
            "Keep the scale"
        } else {
            "Skip, use px/s"
        };
        Guidance::new(
            Kind::YourTurn,
            "Click the top edge of the plate",
            "Two clicks on the plate turn pixels into metres.",
        )
        .button(without, GuidanceAction::SkipScale)
    };
    if state.seed().is_some() && state.results().is_none() {
        card.button("Move the bar", GuidanceAction::MoveBar)
    } else {
        card
    }
}

/// The strategy test keeps the app from tracking until it ends.
fn testing_strategies(state: &AppState) -> Option<Guidance> {
    if !state.is_benchmarking() {
        return None;
    }
    let mut card = Guidance::new(
        Kind::Working,
        "Testing strategies",
        "You can track the set when the test ends.",
    );
    card.progress = state
        .benchmark_progress()
        .map(|(started, total)| started as f32 / total.max(1) as f32);
    Some(card)
}
