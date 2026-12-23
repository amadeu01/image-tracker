//! Keeps a child process's stderr from filling its pipe.
//!
//! ffmpeg logs as it works, and a damaged clip can produce far more than a
//! pipe holds. A child blocked writing stderr stops producing frames (or
//! taking them), so whoever is waiting on the other pipe waits forever. The
//! log is therefore read on its own thread for as long as the child runs, and
//! only its end is kept, which is where ffmpeg says why it failed.

use std::io::Read;
use std::process::ChildStderr;
use std::thread::{self, JoinHandle};

/// Bytes of stderr kept.
const TAIL_BYTES: usize = 8 * 1024;

/// A child's stderr being drained on a background thread.
pub(crate) struct StderrTail(Option<JoinHandle<String>>);

impl StderrTail {
    /// Starts draining. `None` (stderr not piped) yields an empty log.
    pub(crate) fn drain(stderr: Option<ChildStderr>) -> Self {
        Self(stderr.map(|pipe| thread::spawn(move || read_tail(pipe))))
    }

    /// The end of the log. Blocks until the child closes stderr, so call it
    /// once the child has exited or is about to.
    pub(crate) fn join(&mut self) -> String {
        self.0
            .take()
            .and_then(|reader| reader.join().ok())
            .unwrap_or_default()
    }
}

/// The last `TAIL_BYTES` of `bytes`, as text.
pub(crate) fn tail(bytes: &[u8]) -> String {
    let start = bytes.len().saturating_sub(TAIL_BYTES);
    String::from_utf8_lossy(&bytes[start..]).into_owned()
}

/// Reads `source` to its end (or first error), returning its tail.
fn read_tail(mut source: impl Read) -> String {
    let mut kept = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match source.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                kept.extend_from_slice(&chunk[..n]);
                if kept.len() > 2 * TAIL_BYTES {
                    kept.drain(..kept.len() - TAIL_BYTES);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    tail(&kept)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_end_of_a_long_log_is_kept() {
        let mut log = vec![b'x'; 100_000];
        log.extend_from_slice(b"the reason");

        let kept = read_tail(log.as_slice());
        assert_eq!(kept.len(), TAIL_BYTES);
        assert!(kept.ends_with("the reason"));
    }
}
