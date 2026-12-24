//! Letting go of the running job when its state is about to go away.

use super::{AppState, Job};
use crate::background::Worker;

impl AppState {
    /// Stops listening to the running job and hands back its thread, so that
    /// it can be waited for. A tracking run is told to stop; an export goes on
    /// writing unless the worker is cancelled.
    pub(crate) fn abandon_job(&mut self) -> Option<Worker> {
        match std::mem::replace(&mut self.job, Job::Idle) {
            Job::Tracking { handle, .. } => handle.into_worker(),
            Job::Exporting { handle, .. } => handle.into_worker(),
            // The bar search decodes through ffmpeg too.
            Job::FindingBar { handle, .. } => handle.into_worker(),
            // A benchmark whose handle is gone starts no further strategy,
            // and writes no files.
            Job::Benchmarking { .. } | Job::Idle => None,
        }
    }
}
