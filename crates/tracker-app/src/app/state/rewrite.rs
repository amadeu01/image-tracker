//! "Rewrite CSV/JSON": writing the data exports again after the Calibration
//! changed.

use super::{AppState, EventLevel, ExportKind, Job};
use crate::export_job;

impl AppState {
    /// The files on disk are out of date and no other job is running.
    pub fn can_rewrite_data_files(&self) -> bool {
        self.is_idle() && self.exports_predate_calibration()
    }

    /// Writes the CSV, JSON and reps files again from the results on screen,
    /// in the background. Messages and errors arrive through `poll_export`.
    pub fn start_data_rewrite(&mut self) {
        if !self.can_rewrite_data_files() {
            return;
        }
        let Some(results) = &self.results else {
            return;
        };
        let job = self.export_job_for(results);
        self.export_errors.clear();
        self.rewriting_calibration = self.calibration;
        self.data_files_unsettled = true;
        self.push_event(EventLevel::Info, "rewriting CSV/JSON".to_string());
        self.job = Job::Exporting {
            handle: export_job::spawn_data_rewrite(job),
            kind: ExportKind::DataRewrite,
        };
    }

    /// Whether the data files may be of two Calibrations, because the last
    /// rewrite of them ended without writing every file.
    pub fn data_files_may_be_mixed(&self) -> bool {
        self.data_files_unsettled && self.exporting_kind() != Some(ExportKind::DataRewrite)
    }

    /// Whether the overlay video listed was made under another Calibration
    /// than the one in use. Said only once the data files are up to date;
    /// until then the message about all the files covers it.
    pub fn overlay_predates_calibration(&self) -> bool {
        let overlay = crate::export_job::overlay_path(&self.video_path);
        !self.exports_predate_calibration()
            && self.calibration != self.overlay_calibration
            && self.exported_files.contains(&overlay)
    }

    /// Called when an export ends: after a rewrite that wrote every file, the
    /// files are of the Calibration it started with.
    pub(super) fn finish_data_rewrite(&mut self) {
        if self.exporting_kind() == Some(ExportKind::DataRewrite) && self.export_errors.is_empty() {
            self.exported_calibration = self.rewriting_calibration;
            self.data_files_unsettled = false;
        }
    }
}
