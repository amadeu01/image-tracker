//! The cards of a run: under way, paused, lost and broken off.

use super::{reps, Guidance, GuidanceAction, Kind};
use crate::app::state::{AppState, Phase};
use crate::clip_time::format_clip_second;

pub(super) fn card(state: &AppState) -> Option<Guidance> {
    if state.is_awaiting_reseed() {
        return Some(lost(state));
    }
    if state.is_paused() {
        return Some(
            Guidance::new(
                Kind::YourTurn,
                "Tracking is paused",
                "Everything so far is kept.",
            )
            .button("Go on", GuidanceAction::GoOn)
            .button("Finish here", GuidanceAction::Finish),
        );
    }
    if state.is_tracking() {
        return Some(under_way(state));
    }
    let error = state.tracking_run().error.as_ref()?;
    Some(
        Guidance::new(
            Kind::Stopped,
            format!("Tracking stopped at {}", second_reached(state)),
            "The video could not be read any further.",
        )
        .button("Track again", GuidanceAction::Track)
        .technical(error),
    )
}

/// The clock on the last picture the run got to.
fn second_reached(state: &AppState) -> String {
    let last = state.tracking_run().last_frame_index;
    let frame = last.or(state.seed().map(|s| s.frame_index)).unwrap_or(0);
    let meta = state.metadata();
    format_clip_second(frame, meta.fps_num, meta.fps_den)
}

fn lost(state: &AppState) -> Guidance {
    let time = second_reached(state);
    let mut card = Guidance::new(
        Kind::CheckThis,
        format!("The bar is lost at {time}"),
        format!("The app can't see the plate any more. Everything before {time} is kept."),
    );
    card.steps = vec![
        "Click the end of the bar in this picture. Tracking goes on from there.".to_string(),
        "Can't see the bar? Let the app search on.".to_string(),
    ];
    card.button("Search on", GuidanceAction::SearchOn)
        .button("Finish here", GuidanceAction::Finish)
        .technical(state.tracking_run().status_line())
}

fn under_way(state: &AppState) -> Guidance {
    let count = state.live_reps().unwrap_or(0);
    let mut card = Guidance::new(
        Kind::Working,
        format!("{} so far", reps(count)),
        "The app follows the bar to the end of the video and saves the files by itself.",
    )
    .button("Pause", GuidanceAction::Pause)
    .button("Finish here", GuidanceAction::Finish);
    if let Phase::TrackingPath { frame, total } = state.phase() {
        if total > 0 {
            card.progress = Some((frame as f32 / total as f32).min(1.0));
        }
    }
    card
}
