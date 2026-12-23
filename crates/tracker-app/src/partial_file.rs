//! Writing an export without risking the one already there.
//!
//! ffmpeg empties its output file when it opens it, so an encode that then
//! fails or is abandoned would leave nothing where a good export was. Instead
//! ffmpeg writes a sibling file, which takes the destination's name only once
//! the whole export has succeeded.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// A file being written beside its destination. Dropping it without
/// `commit` deletes it and leaves the destination as it was.
pub(crate) struct PartialFile {
    temp: PathBuf,
    destination: PathBuf,
}

impl PartialFile {
    pub(crate) fn new(destination: &Path) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        // `<stem>.<pid>-<n>.partial.<ext>`: unique to this write, and still
        // ending in the destination's extension, which is how ffmpeg chooses
        // the container.
        let mut name = OsString::from(destination.file_stem().unwrap_or_default());
        name.push(format!(
            ".{}-{}.partial",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        if let Some(extension) = destination.extension() {
            name.push(".");
            name.push(extension);
        }
        Self {
            temp: destination.with_file_name(name),
            destination: destination.to_owned(),
        }
    }

    /// Where to write.
    pub(crate) fn path(&self) -> &Path {
        &self.temp
    }

    /// Gives the finished file the destination's name, replacing what was
    /// there.
    pub(crate) fn commit(self) -> io::Result<()> {
        // On failure the drop below still removes the temporary file.
        std::fs::rename(&self.temp, &self.destination)
    }
}

impl Drop for PartialFile {
    fn drop(&mut self) {
        // After a successful `commit` there is nothing left under this name.
        let _ = std::fs::remove_file(&self.temp);
    }
}
