//! The CLI's text exports must never leave a truncated file, or touch the one
//! already there before the new one is complete.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const EXPORTS: [&str; 4] = ["clip.csv", "clip.json", "clip.reps.csv", "clip.reps.json"];
const PREVIOUS: &str = "the last good export";

/// A directory holding a 3 s clip and an `out` directory with a previous
/// export under each of the four names.
struct Fixture(PathBuf);

impl Fixture {
    #[cfg(test)]
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("tracker-app-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("out")).unwrap();
        for export in EXPORTS {
            std::fs::write(root.join("out").join(export), PREVIOUS).unwrap();
        }
        let status = Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i"])
            .arg("testsrc2=size=160x120:rate=30:duration=3")
            .args(["-c:v", "mpeg4"])
            .arg(root.join("clip.mp4"))
            .status()
            .unwrap();
        assert!(status.success());
        Self(root)
    }

    fn out(&self) -> PathBuf {
        self.0.join("out")
    }

    /// `tracker-app track` on the clip, run by a shell after `setup`.
    #[cfg(test)]
    fn track_after(&self, setup: &str) -> Output {
        Command::new("sh")
            .arg("-c")
            .arg(format!(r#"{setup} exec "$0" "$@""#))
            .arg(env!("CARGO_BIN_EXE_tracker-app"))
            .arg("track")
            .arg(self.0.join("clip.mp4"))
            .args(["--seed-frame", "0", "--seed", "80,60", "--out"])
            .arg(self.out())
            .env("HOME", &self.0)
            .env("XDG_STATE_HOME", self.0.join("state"))
            .env_remove("RUST_LOG")
            .output()
            .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn a_text_export_that_fails_part_way_leaves_the_previous_file() {
    let fixture = Fixture::new("cli-part-way");

    // No file may grow past one block, so the CSV stops part-way as it would
    // on a full disk.
    let output = fixture.track_after("trap '' XFSZ; ulimit -f 1;");

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("failed to write"), "{stderr}");
    let csv = std::fs::read_to_string(fixture.out().join("clip.csv")).unwrap();
    assert_eq!(csv, PREVIOUS);
    assert_eq!(names_in(&fixture.out()), EXPORTS, "nothing left behind");
}

#[test]
fn every_text_export_is_replaced_whole_and_never_written_in_place() {
    let fixture = Fixture::new("cli-replaced");
    // A second name for each previous file shows whether it was written into.
    for export in EXPORTS {
        std::fs::hard_link(fixture.out().join(export), fixture.0.join(export)).unwrap();
    }

    let output = fixture.track_after("");

    assert!(output.status.success(), "{output:?}");
    for export in EXPORTS {
        let kept = std::fs::read_to_string(fixture.0.join(export)).unwrap();
        assert_eq!(kept, PREVIOUS, "{export} was written in place");
        let new = std::fs::read_to_string(fixture.out().join(export)).unwrap();
        assert_ne!(new, PREVIOUS, "{export} was not replaced");
    }
    let mut expected = EXPORTS.to_vec();
    expected.push("clip.overlay.mp4");
    expected.push("clip.run.json");
    expected.sort_unstable();
    assert_eq!(names_in(&fixture.out()), expected, "nothing left behind");
}
