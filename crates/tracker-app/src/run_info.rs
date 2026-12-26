//! `<stem>.run.json`: provenance sidecar of a run, from the command line or
//! the window.
//!
//! The export `<stem>.json`/`.csv`/`.reps.json` shapes are deliberately left
//! alone; what the reps were counted for (the lift and who chose it), the
//! seed, and whether a person confirmed it live here instead. A missing
//! sidecar means an older run with a manual seed.
//! File IO lives in this crate; `tracker-core` stays pure.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tracker_core::LiftType;

use crate::save_error::SaveError;

/// Who had the last say on the lift. Sidecars from before this was written
/// down were all the app's own answer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChosenBy {
    Person,
    #[default]
    App,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunInfo {
    /// `deadlift` | `squat` | `bench` | `unknown`.
    pub lift: String,
    pub lift_reason: String,
    #[serde(default)]
    pub lift_chosen_by: ChosenBy,
    pub verified: bool,
    pub seed_frame: u64,
    pub seed: [f64; 2],
    /// `None` when the bar was not looked for: the seed was placed by hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detected_plate_px: Option<f64>,
}

/// The `lift_reason` of a lift a person chose.
pub const CHOSEN_BY_HAND: &str = "chosen by hand";

/// The `lift_reason` when nobody chose and the app did not look.
pub const NOT_LOOKED_FOR: &str = "seed placed by hand, lift not looked for";

/// Stable lowercase name used in the sidecar and the manifest.
pub fn lift_name(lift: LiftType) -> &'static str {
    match lift {
        LiftType::Squat => "squat",
        LiftType::Deadlift => "deadlift",
        LiftType::Bench => "bench",
        LiftType::Unknown => "unknown",
    }
}

/// `<stem>.<anything>` -> `<stem>.run.json` next to it.
pub fn sidecar_path(sibling_file: &Path) -> PathBuf {
    sibling_file.with_extension("run.json")
}

pub fn write_run_info(path: &Path, info: &RunInfo) -> Result<(), SaveError> {
    let text = serde_json::to_string_pretty(info)
        .map_err(|e| SaveError::other(format!("failed to serialize run info: {e}")))?;
    crate::partial_file::write_whole(path, &text).map_err(|e| SaveError::writing(path, &e))
}

/// `Ok(None)` when the sidecar does not exist (an older manual run).
pub fn read_run_info(path: &Path) -> Result<Option<RunInfo>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|e| format!("{} is not valid run info: {e}", path.display()))
}

/// Why the lift in a run file is what it is, and who chose it: the person's
/// choice first, else what the plate search (and the tracked path) said, if
/// the bar was searched for at all.
pub fn lift_provenance(person_chose: bool, app_reason: Option<&str>) -> (String, ChosenBy) {
    let (reason, chosen_by) = match app_reason {
        _ if person_chose => (CHOSEN_BY_HAND, ChosenBy::Person),
        Some(reason) => (reason, ChosenBy::App),
        None => (NOT_LOOKED_FOR, ChosenBy::App),
    };
    (reason.to_string(), chosen_by)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_info_roundtrips_through_the_sidecar() {
        let dir = std::env::temp_dir().join(format!("run-info-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = sidecar_path(&dir.join("clip.csv"));
        assert_eq!(path, dir.join("clip.run.json"));
        let info = RunInfo {
            lift: lift_name(LiftType::Squat).into(),
            lift_reason: "bar dips below start".into(),
            lift_chosen_by: ChosenBy::App,
            verified: false,
            seed_frame: 40,
            seed: [123.5, 456.0],
            detected_plate_px: Some(88.25),
        };
        write_run_info(&path, &info).unwrap();
        assert_eq!(read_run_info(&path).unwrap(), Some(info));
    }

    #[test]
    fn a_sidecar_from_before_the_choice_still_loads_as_the_apps_answer() {
        let dir = std::env::temp_dir().join(format!("run-info-old-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("old.run.json");
        std::fs::write(
            &path,
            r#"{"lift":"squat","lift_reason":"r","verified":false,"seed_frame":1,"seed":[1.0,2.0],"detected_plate_px":80.0}"#,
        )
        .unwrap();
        let info = read_run_info(&path).unwrap().unwrap();
        assert_eq!(info.lift_chosen_by, ChosenBy::App);
        assert_eq!(info.detected_plate_px, Some(80.0));
    }

    #[test]
    fn who_chose_is_written_as_a_plain_word() {
        assert_eq!(
            serde_json::to_string(&ChosenBy::Person).unwrap(),
            "\"person\""
        );
        assert_eq!(serde_json::to_string(&ChosenBy::App).unwrap(), "\"app\"");
    }

    #[test]
    fn absent_sidecar_reads_as_none_and_corrupt_is_an_error() {
        let dir = std::env::temp_dir().join(format!("run-info-bad-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(read_run_info(&dir.join("none.run.json")).unwrap(), None);
        std::fs::write(dir.join("bad.run.json"), "{oops").unwrap();
        let e = read_run_info(&dir.join("bad.run.json")).unwrap_err();
        assert!(e.contains("bad.run.json"), "{e}");
    }
}
