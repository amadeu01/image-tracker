//! The cards beside results: saving, what to check, and all done.

use std::path::Path;

use tracker_core::LiftType;

use super::{lift_words, reps, setup, Guidance, GuidanceAction, Kind};
use crate::app::palette::format_threshold;
use crate::app::settings_section::AUTO_RESUME_LABEL;
use crate::app::state::{AppState, Changed, SessionResults, UnusedFolder};
use crate::lift_choice::lift_label;
use crate::save_error::{SaveError, SaveProblem};

/// Everything there is to say about the results, the most important first.
pub(super) fn cards(state: &AppState) -> Vec<Guidance> {
    let Some(results) = state.results() else {
        return Vec::new();
    };
    // Without reps no clip is missing. They may come back with the lift.
    let clip_errors = if state.has_reps_to_cut() {
        state.clip_errors()
    } else {
        &[]
    };
    let checks = [
        not_saved(
            "The files were not saved",
            state.export_errors(),
            GuidanceAction::SaveAgain,
        ),
        not_saved(
            "The rep clips were not saved",
            clip_errors,
            GuidanceAction::ExportRepClips,
        ),
        saving(state),
        (state.shown_lift() == LiftType::Unknown).then(|| setup::which_lift(state)),
        no_reps(state, results),
        lost(state, results),
        state.counted_from().map(|f| setup::starts_late(state, f)),
        no_scale(state),
        out_of_date(state),
        old_overlay(state),
        old_clips(state),
        no_playback(state),
        Some(all_fine(state, results)),
    ];
    checks.into_iter().flatten().collect()
}

fn not_saved(title: &str, errors: &[SaveError], again: GuidanceAction) -> Option<Guidance> {
    let reason = match SaveProblem::behind(errors)? {
        SaveProblem::NoPermission => "You don't have permission to write in this folder.",
        SaveProblem::DiskFull => "The disk is full.",
        SaveProblem::Other => "Something went wrong while writing.",
    };
    let raw: Vec<_> = errors.iter().map(|e| &*e.message).collect();
    Some(
        Guidance::new(
            Kind::Stopped,
            title,
            format!("{reason} Your results are still here."),
        )
        .button("Choose another folder…", GuidanceAction::ChooseFolder)
        .button("Try again", again)
        .technical(raw.join("\n")),
    )
}

/// More names than this would push the buttons out of a small window.
const NAMES_LISTED: usize = 6;

/// About the folder that was chosen last, if the files do not go there.
pub(super) fn unused_folder(state: &AppState) -> Option<Guidance> {
    Some(match state.unused_folder()? {
        UnusedFolder::Busy => Guidance::new(
            Kind::CheckThis,
            "Your folder was not used",
            "The app was still busy when you chose it.",
        )
        .button("Choose another folder…", GuidanceAction::ChooseFolder)
        .button("Leave it", GuidanceAction::LeaveFolder),
        UnusedFolder::HasFiles { folder, names } => {
            let (first, more) = names.split_at(names.len().min(NAMES_LISTED));
            let mut card = Guidance::new(
                Kind::CheckThis,
                "This folder already has files with these names",
                "",
            )
            .button("Keep them", GuidanceAction::LeaveFolder)
            .button("Replace them", GuidanceAction::ReplaceFiles)
            .technical(format!("{}\n{}", folder.display(), names.join("\n")));
            card.files = first.to_vec();
            if !more.is_empty() {
                card.files.push(format!("and {} more", more.len()));
            }
            card
        }
    })
}

fn saving(state: &AppState) -> Option<Guidance> {
    state.is_exporting().then(|| {
        Guidance::new(
            Kind::Working,
            "Saving your files",
            "Your results are ready below.",
        )
    })
}

fn no_reps(state: &AppState, results: &SessionResults) -> Option<Guidance> {
    let no_speeds = results.velocity.as_ref().err().map(ToString::to_string);
    if let Some(other) = state.path_looks_like() {
        let (chosen, several) = lift_words(state.shown_lift());
        let (looks_like, _) = lift_words(other.lift);
        let way = if other.lift == LiftType::Deadlift {
            "up first and then down"
        } else {
            "down first and then up"
        };
        let named = format!("{}: {}", lift_label(other.lift), other.reason);
        let raw: Vec<_> = [Some(named), no_speeds].into_iter().flatten().collect();
        return Some(
            Guidance::new(
                Kind::CheckThis,
                format!("No {several} found"),
                format!("The bar went {way}. That looks like a {looks_like}."),
            )
            .button(
                format!("Count as {looks_like}"),
                GuidanceAction::ChooseLift(other.lift),
            )
            .button(format!("Keep {chosen}"), GuidanceAction::KeepLift)
            .technical(raw.join("\n")),
        );
    }
    if !results.reps.is_empty() {
        return None;
    }
    let mut card = Guidance::new(
        Kind::CheckThis,
        "No reps found",
        "Look at the line. If it isn't on your bar, start again.",
    )
    .button("Start again", GuidanceAction::StartAgain);
    card.technical = no_speeds;
    Some(card)
}

fn lost(state: &AppState, results: &SessionResults) -> Option<Guidance> {
    let times = state.lost_moments().len();
    let title = match times {
        0 => return None,
        1 => "Look at 1 moment".to_string(),
        _ => format!("Look at {times} moments"),
    };
    let card = |text| {
        Guidance::new(Kind::CheckThis, title, text)
            .button("Go to the first one", GuidanceAction::FirstLostMoment)
    };
    if !results.bar_path.ends_lost() {
        return Some(card(
            "The bar was lost there and found again. Is the line still on your bar?",
        ));
    }
    let mut card = card(if times == 1 {
        "The bar was lost there and not found again. Reps after that are not counted."
    } else {
        "The bar was lost there, and not found again after the last one. \
         Reps after that are not counted."
    });
    if state.settings().auto_resume_on_loss {
        let step = format!("Turn off \"{AUTO_RESUME_LABEL}\" in the tracking settings.");
        card.steps.push(step);
    }
    let step = "Track again. When the app loses the bar, click on it.";
    card.steps.push(step.to_string());
    Some(card.button("Track again", GuidanceAction::Track))
}

fn no_scale(state: &AppState) -> Option<Guidance> {
    state.calibration().is_none().then(|| {
        Guidance::new(
            Kind::CheckThis,
            "Speeds are in pixels",
            "Set the scale to see metres per second. You don't have to track again.",
        )
        .button("Set the scale", GuidanceAction::SetScale)
    })
}

fn what_changed(changed: Changed) -> &'static str {
    match changed {
        Changed::Calibration => "the scale",
        Changed::Lift => "the lift",
        Changed::Both => "the scale and the lift",
    }
}

fn out_of_date(state: &AppState) -> Option<Guidance> {
    // Files that were not saved are written again as a whole.
    if !state.exports_are_stale() || !state.export_errors().is_empty() {
        return None;
    }
    let what = what_changed(state.data_change()?);
    let text = format!("You changed {what} after they were saved.");
    Some(
        Guidance::new(Kind::CheckThis, "Your saved files are out of date", text)
            .button("Update the files", GuidanceAction::UpdateFiles),
    )
}

fn old_overlay(state: &AppState) -> Option<Guidance> {
    let what = what_changed(state.overlay_change()?);
    Some(
        Guidance::new(
            Kind::CheckThis,
            "The overlay video is out of date",
            format!("You changed {what} after it was made, so its rep marks can differ."),
        )
        .button("Make it again", GuidanceAction::SaveAgain),
    )
}

fn old_clips(state: &AppState) -> Option<Guidance> {
    // Clips that were not saved are cut again as a whole.
    if !state.clip_errors().is_empty() {
        return None;
    }
    let text = if state.rep_clips_are_of_an_earlier_run() {
        "They are from the earlier run.".to_string()
    } else {
        let what = what_changed(state.rep_clips_change()?);
        format!("You changed {what} after they were made.")
    };
    Some(
        Guidance::new(Kind::CheckThis, "The rep clips are out of date", text)
            .button("Export rep clips", GuidanceAction::ExportRepClips),
    )
}

fn no_playback(state: &AppState) -> Option<Guidance> {
    let error = state.playback_error()?;
    Some(
        Guidance::new(
            Kind::CheckThis,
            "This rep can't be played",
            "Your results are not affected.",
        )
        .button("Try again", GuidanceAction::PlayRepAgain)
        .technical(error),
    )
}

fn all_fine(state: &AppState, results: &SessionResults) -> Guidance {
    let count = reps(results.reps.len());
    let title = match results.set_duration_seconds() {
        Some(seconds) => format!("{count} in {seconds:.1} s"),
        None => count,
    };
    let limit = format_threshold(state.settings().stop_threshold_pct);
    let mut text = Vec::new();
    if let Some(slowdown) = slowdown(results) {
        text.push(format!("{slowdown} Your limit is {limit}."));
    }
    if !state.exported_files().is_empty() {
        text.push(match state.export_folder().and_then(Path::file_name) {
            Some(folder) => format!("The files are saved in {}.", folder.to_string_lossy()),
            None => "The files are saved next to the video.".to_string(),
        });
    }
    Guidance::new(Kind::Done, title, text.join(" "))
        .button("Show the files", GuidanceAction::ShowFiles)
        .button("Export rep clips", GuidanceAction::ExportRepClips)
}

/// How the last rep compares with the first.
fn slowdown(results: &SessionResults) -> Option<String> {
    let last = results.loss_percent.len();
    let loss = (*results.loss_percent.last()?)?;
    let tenths = (loss * 10.0).round() / 10.0;
    Some(if tenths > 0.0 {
        format!("Rep {last} was {tenths:.1}% slower than rep 1.")
    } else if tenths < 0.0 {
        format!("Rep {last} was {:.1}% faster than rep 1.", -tenths)
    } else {
        format!("Rep {last} was as fast as rep 1.")
    })
}
