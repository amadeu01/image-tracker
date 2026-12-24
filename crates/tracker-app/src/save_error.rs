//! Why a file could not be saved, kept as a type on the way from the thread
//! that writes to the window, which has different advice for each reason.

use std::io;
use std::path::Path;

/// What a person can do something about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveProblem {
    NoPermission,
    DiskFull,
    /// Anything else: the message is all there is to say.
    Other,
}

impl SaveProblem {
    /// Why files were not saved: of several reasons, one that the person can
    /// do something about.
    pub fn behind(errors: &[SaveError]) -> Option<Self> {
        let problems = || errors.iter().map(|e| e.problem);
        problems()
            .find(|p| *p != Self::Other)
            .or_else(|| problems().next())
    }
}

impl From<&io::Error> for SaveProblem {
    fn from(error: &io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => {
                Self::NoPermission
            }
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Self::DiskFull,
            _ => Self::Other,
        }
    }
}

/// One file that was not saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveError {
    pub problem: SaveProblem,
    pub message: String,
}

impl SaveError {
    /// A failure that is about something other than the place written to.
    pub fn other(message: impl Into<String>) -> Self {
        Self {
            problem: SaveProblem::Other,
            message: message.into(),
        }
    }

    /// The file system refused `path`.
    pub fn writing(path: &Path, error: &io::Error) -> Self {
        Self {
            problem: error.into(),
            message: format!("failed to write {}: {error}", path.display()),
        }
    }

    /// The same problem, saying which file it kept from being made.
    pub fn of_file(self, path: &Path) -> Self {
        Self {
            message: format!("failed to write {}: {}", path.display(), self.message),
            ..self
        }
    }
}

impl std::fmt::Display for SaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SaveError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_reason_comes_from_the_kind_of_error_and_not_from_its_words() {
        let kinds = [
            (io::ErrorKind::PermissionDenied, SaveProblem::NoPermission),
            (io::ErrorKind::ReadOnlyFilesystem, SaveProblem::NoPermission),
            (io::ErrorKind::StorageFull, SaveProblem::DiskFull),
            (io::ErrorKind::QuotaExceeded, SaveProblem::DiskFull),
            (io::ErrorKind::NotFound, SaveProblem::Other),
        ];
        for (kind, problem) in kinds {
            let error = io::Error::new(kind, "disk full, permission denied");
            let saved = SaveError::writing(Path::new("/v/a.csv"), &error);
            assert_eq!(saved.problem, problem, "{kind:?}");
            assert_eq!(
                saved.to_string(),
                "failed to write /v/a.csv: disk full, permission denied"
            );
        }
    }

    #[test]
    fn naming_the_file_keeps_the_reason() {
        let error = SaveError {
            problem: SaveProblem::DiskFull,
            message: "no room".to_string(),
        };
        let named = error.of_file(Path::new("/v/a.mp4"));
        assert_eq!(named.problem, SaveProblem::DiskFull);
        assert_eq!(named.message, "failed to write /v/a.mp4: no room");
    }
}
