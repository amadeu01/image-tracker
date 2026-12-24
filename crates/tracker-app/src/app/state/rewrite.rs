//! Files of an earlier Calibration or lift, and "Rewrite CSV/JSON": writing
//! the data exports again from the results on screen.

use super::{AppState, EventLevel, ExportKind, Job};
use crate::export_job;
use crate::run_info;
use tracker_core::{Calibration, LiftType};

/// What the numbers in an export depend on that can change after tracking.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct FileBasis {
    pub(super) calibration: Option<Calibration>,
    pub(super) lift: LiftType,
}

impl FileBasis {
    pub(super) const NONE: Self = Self {
        calibration: None,
        lift: LiftType::Unknown,
    };
}

/// What differs between the files written and the results on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Changed {
    Calibration,
    Lift,
    Both,
}

impl Changed {
    fn between(written: FileBasis, now: FileBasis) -> Option<Self> {
        match (
            written.calibration != now.calibration,
            written.lift != now.lift,
        ) {
            (true, true) => Some(Self::Both),
            (true, false) => Some(Self::Calibration),
            (false, true) => Some(Self::Lift),
            (false, false) => None,
        }
    }

    /// As in "The ... changed".
    pub fn words(self) -> &'static str {
        match self {
            Self::Calibration => "calibration",
            Self::Lift => "lift",
            Self::Both => "calibration and the lift",
        }
    }
}

impl AppState {
    /// What exports written now would depend on.
    pub(super) fn file_basis(&self, lift: LiftType) -> FileBasis {
        FileBasis {
            calibration: self.calibration,
            lift,
        }
    }

    /// What `written` differs in from the results on screen.
    fn changed_since(&self, written: FileBasis) -> Option<Changed> {
        let results = self.results.as_ref()?;
        Changed::between(written, self.file_basis(results.lift))
    }

    /// Whether the files listed may not hold what the results now show:
    /// written under another Calibration or lift, or left by a rewrite that
    /// did not finish whole.
    pub fn exports_are_stale(&self) -> bool {
        let exported =
            self.exporting_kind() == Some(ExportKind::Auto) || !self.exported_files.is_empty();
        let stale = self.data_change().is_some() || self.data_files_may_be_mixed();
        self.results.is_some() && exported && stale
    }

    /// What changed since the data files were written.
    pub fn data_change(&self) -> Option<Changed> {
        self.changed_since(self.data_basis)
    }

    /// The files on disk are out of date and no other job is running.
    pub fn can_rewrite_data_files(&self) -> bool {
        self.is_idle() && self.exports_are_stale()
    }

    /// Writes the CSV, JSON, reps and `.run.json` files again from the results
    /// on screen, in the background. Messages and errors arrive through
    /// `poll_export`.
    pub fn start_data_rewrite(&mut self) {
        if !self.can_rewrite_data_files() {
            return;
        }
        let Some(results) = &self.results else {
            return;
        };
        let job = self.export_job_for(results);
        self.rewriting_basis = self.file_basis(results.lift);
        self.export_errors.clear();
        self.data_files_unsettled = true;
        self.push_event(EventLevel::Info, "rewriting CSV/JSON".to_string());
        self.job = Job::Exporting {
            handle: export_job::spawn_data_rewrite(job),
            kind: ExportKind::DataRewrite,
        };
    }

    /// Whether the data files may be of two kinds, because the last rewrite of
    /// them ended without writing every file.
    pub fn data_files_may_be_mixed(&self) -> bool {
        self.data_files_unsettled && self.exporting_kind() != Some(ExportKind::DataRewrite)
    }

    /// What changed since the overlay video listed was made. Said only once
    /// the data files are up to date; until then the message about all the
    /// files covers it.
    pub fn overlay_change(&self) -> Option<Changed> {
        let overlay = export_job::overlay_path(&self.video_path);
        if self.exports_are_stale() || !self.exported_files.contains(&overlay) {
            return None;
        }
        self.changed_since(self.overlay_basis)
    }

    /// What changed since the rep clips were cut, said when the overlay's
    /// note would be. Only "Export all rep clips" cuts them again.
    pub fn rep_clips_change(&self) -> Option<Changed> {
        if self.exports_are_stale() || self.exported_files.is_empty() {
            return None;
        }
        self.changed_since(self.clips_basis?)
    }

    /// Whether rep clips cut from an earlier run are left beside the results
    /// of this one.
    pub fn rep_clips_are_of_an_earlier_run(&self) -> bool {
        self.clips_of_earlier_run && self.results.is_some()
    }

    /// Writes `.run.json` alone, at once: who chose the lift can change while
    /// the lift, and with it every other file, stays the same.
    pub(super) fn update_run_file(&mut self) {
        let path = run_info::sidecar_path(&self.video_path);
        if !self.exported_files.contains(&path) || self.exports_are_stale() {
            return;
        }
        let Some(info) = self.results.as_ref().and_then(|r| self.run_info(r.lift)) else {
            return;
        };
        if let Err(e) = run_info::write_run_info(&path, &info) {
            self.note_error(e.to_string());
            self.export_errors.push(e);
        }
    }

    /// Called when an export ends: after a rewrite that wrote every file, the
    /// files are of what it started with.
    pub(super) fn finish_data_rewrite(&mut self) {
        if self.exporting_kind() == Some(ExportKind::DataRewrite) && self.export_errors.is_empty() {
            self.data_basis = self.rewriting_basis;
            self.data_files_unsettled = false;
        }
    }
}

#[cfg(test)]
#[path = "rewrite_lift_tests.rs"]
mod lift_tests;
