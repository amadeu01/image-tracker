//! Writing an export without risking the one already there.
//!
//! ffmpeg, like any writer, empties its output file when it opens it, so a
//! write that then fails or is abandoned would leave nothing, or a truncated
//! file, where a good export was. Instead the export is written to a sibling
//! file, which takes the destination's name only once the whole of it has
//! succeeded.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::save_error::SaveProblem;

/// A file being written beside its destination. Dropping it without
/// `commit` deletes it and leaves the destination as it was.
pub(crate) struct PartialFile {
    temp: PathBuf,
    destination: PathBuf,
}

impl PartialFile {
    pub(crate) fn new(destination: &Path) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        // `tracker-app-<pid>-<n>.partial.<ext>`: unique to this write, ours to
        // recognise if one is left behind, and still ending in the
        // destination's extension, which is how ffmpeg chooses the container.
        // The destination's own name is left out, so that a name already near
        // the filesystem's limit does not push this one over it.
        let mut name = OsString::from(format!(
            "tracker-app-{}-{}.partial",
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

    /// Why nothing more can be written here, asked of the file system itself:
    /// for a writer, such as ffmpeg, that only says it in words. Ask before
    /// dropping this file, which gives its room back.
    pub(crate) fn write_problem(&self) -> SaveProblem {
        const TRIAL_BYTES: usize = 1 << 20;
        let trial = Self::new(&self.destination);
        match std::fs::write(trial.path(), vec![0; TRIAL_BYTES]) {
            Ok(()) => SaveProblem::Other,
            Err(e) => SaveProblem::from(&e),
        }
    }

    /// Gives the finished file the destination's name, replacing what was
    /// there.
    pub(crate) fn commit(self) -> io::Result<()> {
        // On failure the drop below still removes the temporary file.
        std::fs::rename(&self.temp, &self.destination)
    }
}

/// Replaces `destination` with `contents`, or fails and leaves what was there.
pub(crate) fn write_whole(destination: &Path, contents: &str) -> io::Result<()> {
    let partial = PartialFile::new(destination);
    std::fs::write(partial.path(), contents)?;
    partial.commit()
}

impl Drop for PartialFile {
    fn drop(&mut self) {
        // After a successful `commit` there is nothing left under this name.
        let _ = std::fs::remove_file(&self.temp);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_clips::TempDir;

    #[test]
    fn an_export_with_a_name_near_the_filesystem_limit_can_still_be_written() {
        let dir = TempDir::new("long-name");
        // A video stem of 235 bytes gives a legal 247-byte overlay name.
        let name = format!("{}.overlay.mp4", "a".repeat(235));
        let destination = dir.path().join(&name);

        let partial = PartialFile::new(&destination);
        std::fs::write(partial.path(), b"export").expect("write the partial file");
        assert_eq!(partial.path().parent(), destination.parent());
        assert_eq!(partial.path().extension(), destination.extension());
        partial.commit().expect("commit");

        assert_eq!(std::fs::read(&destination).expect("read"), b"export");
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_without_write_permission_is_named_as_the_reason() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new("locked-folder");
        let partial = PartialFile::new(&dir.path().join("a.mp4"));
        assert_eq!(partial.write_problem(), SaveProblem::Other);
        let lock = |mode| {
            std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(mode))
                .expect("chmod")
        };

        lock(0o555);
        let problem = partial.write_problem();
        lock(0o755);

        assert_eq!(problem, SaveProblem::NoPermission);
        let left = std::fs::read_dir(dir.path()).expect("read dir").count();
        assert_eq!(left, 0, "the trial leaves nothing behind");
    }
}
