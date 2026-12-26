//! What to tell the person now: one card that says what the app is doing or
//! what to do next, and the four steps of the work with their state.
//!
//! [`guidance`] and [`steps`] are pure functions of the window's state. This
//! is the only place that writes guidance and error texts; the raw text of an
//! error is kept apart in [`Guidance::technical`].
//! Design: `docs/superpowers/specs/2026-12-24-guidance-card-design.md`.

mod actions;
pub(super) mod card;
mod review;
mod run;
mod setup;
pub(super) mod step_strip;
mod steps;
mod symbols;
#[cfg(test)]
mod tests;

use steps::{steps, Step, StepState};

use tracker_core::LiftType;

use super::state::{format_clip_time, AppState};
use super::{OpenFailure, TrackerApp};
use crate::ffprobe::ProbeError;

/// What the card is about, which gives it its colour, icon and word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    YourTurn,
    Working,
    CheckThis,
    Stopped,
    Done,
}

impl Kind {
    /// What the card's strip says beside the icon.
    fn word(self) -> &'static str {
        match self {
            Self::YourTurn => "Your turn",
            Self::Working => "Working",
            Self::CheckThis => "Check this",
            Self::Stopped => "Stopped",
            Self::Done => "Done",
        }
    }
}

/// What the person asked for with a button or the field on the card.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GuidanceAction {
    OpenVideo,
    /// Open the last file once more.
    RetryOpening,
    /// Leave the file that could not be opened and go on with the loaded one.
    BackToVideo,
    NextPicture,
    PreviousPicture,
    CancelSearch,
    ConfirmBar,
    RejectBar,
    ShowBar,
    /// Ask for a click on the bar once more.
    MoveBar,
    /// Leave the bar where it is.
    KeepBar,
    /// Forget the bar and search for one.
    SearchAgain,
    ChooseLift(LiftType),
    SkipScale,
    UndoFirstClick,
    /// The size of the plate, in metres.
    PlateSize(f64),
    SetScale,
    Track,
    Pause,
    GoOn,
    SearchOn,
    Finish,
    ChooseFolder,
    /// Use the chosen folder although it has files of the same names.
    ReplaceFiles,
    /// Do not use the chosen folder.
    LeaveFolder,
    /// Write every file again.
    SaveAgain,
    /// Write the data files again.
    UpdateFiles,
    KeepLift,
    /// Ask for the bar on the picture where the run started.
    StartAgain,
    /// Ask for the bar on the first picture.
    StartEarlier,
    /// Leave the results as they are.
    KeepResults,
    FirstLostMoment,
    PlayRepAgain,
    ShowFiles,
    ExportRepClips,
}

impl GuidanceAction {
    /// Whether this leads on, so that its button stands out when it is the
    /// first on a card of `kind`. The others undo, leave out or stop, or are
    /// one of several equal answers.
    fn is_the_way_on(self, kind: Kind) -> bool {
        match self {
            Self::ChooseLift(_) => kind == Kind::CheckThis,
            Self::CancelSearch
            | Self::KeepBar
            | Self::SearchAgain
            | Self::SkipScale
            | Self::UndoFirstClick
            | Self::Pause
            | Self::KeepResults => false,
            _ => true,
        }
    }
}

/// Something else to look at, listed under the card.
#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    pub title: String,
    /// The files it is about.
    pub files: Vec<String>,
    pub button: Option<(String, GuidanceAction)>,
    pub technical: Option<String>,
}

/// The plate that gives the scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plate {
    pub meters: f64,
    /// The top edge comes first, then the bottom edge.
    pub edges_clicked: usize,
}

/// The card.
#[derive(Debug, Clone, PartialEq)]
pub struct Guidance {
    pub kind: Kind,
    pub title: String,
    pub text: String,
    /// The files it is about, each on a line of its own.
    pub files: Vec<String>,
    /// What to do, one after the other.
    pub steps: Vec<String>,
    /// The main one first.
    pub buttons: Vec<(String, GuidanceAction)>,
    /// The raw error, for someone who has to look into it.
    pub technical: Option<String>,
    /// How far the work has come, from 0 to 1.
    pub progress: Option<f32>,
    /// A command to copy.
    pub command: Option<&'static str>,
    /// Where to click on the plate and how big it is.
    pub plate: Option<Plate>,
    pub also: Vec<Check>,
}

impl Guidance {
    fn new(kind: Kind, title: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            kind,
            title: title.into(),
            text: text.into(),
            files: Vec::new(),
            steps: Vec::new(),
            buttons: Vec::new(),
            technical: None,
            progress: None,
            command: None,
            plate: None,
            also: Vec::new(),
        }
    }

    fn button(mut self, label: impl Into<String>, action: GuidanceAction) -> Self {
        self.buttons.push((label.into(), action));
        self
    }

    fn technical(mut self, raw: impl Into<String>) -> Self {
        self.technical = Some(raw.into());
        self
    }

    /// This card and all that is listed under it, to list under another one.
    fn into_checks(self) -> Vec<Check> {
        let first = Check {
            title: self.title,
            files: self.files,
            button: self.buttons.into_iter().next(),
            technical: self.technical,
        };
        std::iter::once(first).chain(self.also).collect()
    }

    /// The titles of everything on the card that needs a look.
    pub(super) fn problems(&self) -> Vec<String> {
        let first = self.is_a_problem().then_some(&self.title);
        let also = self.also.iter().map(|check| &check.title);
        first.into_iter().chain(also).cloned().collect()
    }

    /// Whether the lift can be chosen on the card itself.
    pub(super) fn asks_for_the_lift(&self) -> bool {
        let mut actions = self.buttons.iter().map(|(_, action)| action);
        actions.any(|action| matches!(action, GuidanceAction::ChooseLift(_)))
    }

    /// A problem is never dropped for a more important one.
    fn is_a_problem(&self) -> bool {
        matches!(self.kind, Kind::CheckThis | Kind::Stopped)
    }
}

#[cfg(test)]
thread_local! {
    static TIMES_WORKED_OUT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The card for what is on screen now. It looks at the whole path of a
/// finished run, so a frame asks for it once.
pub(super) fn guidance(app: &TrackerApp) -> Guidance {
    #[cfg(test)]
    TIMES_WORKED_OUT.set(TIMES_WORKED_OUT.get() + 1);
    let mut found = in_order_of_importance(app).into_iter();
    let mut card = found.next().unwrap_or_else(open_a_video);
    for other in found {
        // A card that is no problem can wait. What is listed under it cannot.
        let waits = usize::from(!other.is_a_problem());
        card.also
            .extend(other.into_checks().into_iter().skip(waits));
    }
    card
}

fn in_order_of_importance(app: &TrackerApp) -> Vec<Guidance> {
    let mut found = Vec::new();
    let loaded = app.state.as_ref();
    if let Some(failure) = &app.open_error {
        found.push(cannot_open(failure, loaded.is_some()));
    }
    let Some(state) = loaded else {
        found.push(opening(app).unwrap_or_else(open_a_video));
        return found;
    };
    found.extend(picture(app, state));
    found.extend(setup::card(state));
    found.extend(run::card(state));
    found.extend(review::unused_folder(state));
    found.extend(review::cards(state));
    found
}

fn open_a_video() -> Guidance {
    Guidance::new(
        Kind::YourTurn,
        "Open a video of your set",
        "Film from the side, with the end of the bar in the picture.",
    )
    .button("Open video…", GuidanceAction::OpenVideo)
}

fn opening(app: &TrackerApp) -> Option<Guidance> {
    let path = &app.probe.as_ref()?.path;
    let name = path.file_name().unwrap_or(path.as_os_str());
    Some(Guidance::new(
        Kind::Working,
        "Opening your video",
        name.to_string_lossy(),
    ))
}

/// How to get ffmpeg here.
const INSTALL_FFMPEG: &str = if cfg!(target_os = "macos") {
    "brew install ffmpeg"
} else if cfg!(target_os = "windows") {
    "winget install ffmpeg"
} else {
    "sudo apt install ffmpeg"
};

fn cannot_open(failure: &OpenFailure, another_is_loaded: bool) -> Guidance {
    let card = match failure.error {
        ProbeError::FfprobeNotFound => {
            let mut card = Guidance::new(
                Kind::Stopped,
                "This video can't be opened yet",
                "The app needs ffmpeg to read videos, and it can't find it on this computer.",
            )
            .button("Try again", GuidanceAction::RetryOpening);
            card.steps = vec![
                "Open Terminal and run the command below.".to_string(),
                "Come back and press Try again.".to_string(),
            ];
            card.command = Some(INSTALL_FFMPEG);
            card
        }
        ProbeError::NoVideoStream => Guidance::new(
            Kind::Stopped,
            "There is no video in this file",
            "Choose an MP4, MOV, MKV, AVI or WebM file.",
        )
        .button("Open another video", GuidanceAction::OpenVideo),
        ProbeError::FfprobeFailed { .. }
        | ProbeError::InvalidJson(_)
        | ProbeError::InvalidFrameRate(_) => Guidance::new(
            Kind::Stopped,
            "This video can't be opened",
            "The file may be damaged or still being copied.",
        )
        .button("Try again", GuidanceAction::RetryOpening)
        .button("Open another video", GuidanceAction::OpenVideo),
    }
    .technical(failure.to_string());
    if another_is_loaded {
        card.button("Back to my video", GuidanceAction::BackToVideo)
    } else {
        card
    }
}

/// The picture on screen is not the one asked for.
fn picture(app: &TrackerApp, state: &AppState) -> Option<Guidance> {
    let frame = state.current_frame();
    if let Some(error) = app.picture_error() {
        let meta = state.metadata();
        let time = format_clip_time(frame, meta.fps_num, meta.fps_den);
        let card = Guidance::new(
            Kind::CheckThis,
            format!("The picture at {time} can't be read"),
            "The rest of the video may be fine.",
        )
        .technical(format!("failed to decode frame {frame}: {error}"));
        let is_last = frame + 1 >= meta.frame_count.unwrap_or(1);
        return Some(if is_last {
            card.button(
                "Go to the previous picture",
                GuidanceAction::PreviousPicture,
            )
        } else {
            card.button("Go to the next picture", GuidanceAction::NextPicture)
        });
    }
    app.clicked_too_early().then(|| {
        Guidance::new(
            Kind::CheckThis,
            "This picture is still loading",
            "Click again when it shows.",
        )
    })
}

/// One lift and several, as they stand in a sentence.
fn lift_words(lift: LiftType) -> (&'static str, &'static str) {
    match lift {
        LiftType::Squat => ("squat", "squats"),
        LiftType::Bench => ("bench press", "bench presses"),
        LiftType::Deadlift => ("deadlift", "deadlifts"),
        LiftType::Unknown => ("rep", "reps"),
    }
}

fn reps(count: usize) -> String {
    let unit = if count == 1 { "rep" } else { "reps" };
    format!("{count} {unit}")
}
