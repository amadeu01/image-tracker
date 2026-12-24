//! Background threads that can be told to give up, and waited for.
//!
//! A thread left running when the process exits is killed where it stands: it
//! drops nothing, so its ffmpeg lives on and its unfinished file stays.

use std::io;
use std::process::{Child, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(5);

/// A thread whose work looks at a cancel flag as it goes.
pub struct Worker {
    cancel: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

impl Worker {
    pub(crate) fn spawn(work: impl FnOnce(&AtomicBool) + Send + 'static) -> Self {
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancel);
        let thread = thread::spawn(move || work(&flag));
        Self { cancel, thread }
    }

    /// Asks the thread to give up; does not wait for it.
    pub(crate) fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn is_finished(&self) -> bool {
        self.thread.is_finished()
    }
}

/// Cancels every worker, then waits up to `patience` for all of them to end.
pub fn stop_all(workers: Vec<Worker>, patience: Duration) {
    for worker in &workers {
        worker.cancel();
    }
    let deadline = Instant::now() + patience;
    for worker in workers {
        while !worker.is_finished() && Instant::now() < deadline {
            thread::sleep(POLL);
        }
        if !worker.is_finished() {
            tracing::warn!("a background job did not stop in time; leaving it");
        } else if worker.thread.join().is_err() {
            tracing::warn!("a background job had panicked");
        }
    }
}

/// Waits for `child` to exit. `None` if `cancel` was raised first; the child
/// is then still running and the caller's to kill.
pub(crate) fn wait_unless(
    child: &mut Child,
    cancel: &AtomicBool,
) -> io::Result<Option<ExitStatus>> {
    while !cancel.load(Ordering::Relaxed) {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        thread::sleep(POLL);
    }
    Ok(None)
}
