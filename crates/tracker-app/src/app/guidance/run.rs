//! The cards of a run: under way, paused, lost and broken off.

use super::{reps, Guidance, GuidanceAction, Kind};
use crate::app::state::{format_clip_time, AppState, Phase};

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
            format!("Tracking stopped at {}", time_of(state, reached(state))),
            "The video could not be read any further.",
        )
        .button("Track again", GuidanceAction::Track)
        .technical(error),
    )
}

fn time_of(state: &AppState, frame: u64) -> String {
    let meta = state.metadata();
    format_clip_time(frame, meta.fps_num, meta.fps_den)
}

/// The last picture the run got to.
fn reached(state: &AppState) -> u64 {
    let last = state.tracking_run().last_frame_index;
    last.or(state.seed().map(|s| s.frame_index)).unwrap_or(0)
}

fn lost(state: &AppState) -> Guidance {
    // The moment that the timeline marks. The run looked on for a while.
    let since = state.lost_moments().last().copied();
    let time = time_of(state, since.unwrap_or_else(|| reached(state)));
    let mut card = Guidance::new(
        Kind::CheckThis,
        format!("The bar is lost at {time}"),
        format!("The app can't see the plate any more. Everything before {time} is kept."),
    );
    if state.tracking_run().click_too_close_to_the_edge {
        card.text = "That was too close to the edge of the picture. \
                     The app can't follow the bar from there."
            .to_string();
    }
    card.steps = vec![
        "Click the end of the bar in this picture. Tracking goes on from there.".to_string(),
        "Can't see the bar? Let the app search on. It asks again only after it has found it."
            .to_string(),
    ];
    card.button("Search on", GuidanceAction::SearchOn)
        .button("Finish here", GuidanceAction::Finish)
        .technical(state.tracking_run().status_line())
}

fn under_way(state: &AppState) -> Guidance {
    let count = state.live_reps().unwrap_or(0);
    let doing = match state.searching_since() {
        Some(lost_at) => format!(
            "The bar has been lost since {}. The app is looking for it.",
            time_of(state, lost_at)
        ),
        None => "The app follows the bar to the end of the video and saves the files by itself."
            .to_string(),
    };
    let mut card = Guidance::new(Kind::Working, format!("{} so far", reps(count)), doing)
        .button("Pause", GuidanceAction::Pause)
        .button("Finish here", GuidanceAction::Finish);
    if let Phase::TrackingPath { frame, total } = state.phase() {
        if total > 0 {
            card.progress = Some((frame as f32 / total as f32).min(1.0));
        }
    }
    card
}
