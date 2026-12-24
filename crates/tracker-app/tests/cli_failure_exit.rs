//! A failing CLI run must exit with its code *and* leave its ERROR line in the
//! log file. The file writer is non-blocking and is flushed by the telemetry
//! guard `main` holds, so ending the process without dropping that guard loses
//! the line on some runs only, hence the repetition.

use std::path::Path;
use std::process::Command;

const RUNS: usize = 60;

/// The binary with its log directory inside `home` (`HOME` covers macOS,
/// `XDG_STATE_HOME` covers Linux).
fn tracker_app(home: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_tracker-app"));
    cmd.env("HOME", home)
        .env("XDG_STATE_HOME", home.join("state"))
        .env_remove("RUST_LOG");
    cmd
}

/// Concatenated contents of every log file under `dir`.
#[cfg(test)]
fn read_logs(dir: &Path) -> String {
    let mut text = String::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            text += &read_logs(&path);
        } else if path
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("image-tracker.log"))
        {
            text += &std::fs::read_to_string(&path).unwrap();
        }
    }
    text
}

#[cfg(test)]
fn temp_home(name: &str) -> std::path::PathBuf {
    let home = std::env::temp_dir().join(format!("tracker-app-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    home
}

#[test]
fn failing_run_exits_1_and_keeps_its_error_line() {
    let root = temp_home("exit1");
    let mut lost = 0;
    for run in 0..RUNS {
        let home = root.join(run.to_string());
        std::fs::create_dir_all(&home).unwrap();
        let output = tracker_app(&home)
            .arg("track")
            .arg(home.join("missing.mp4"))
            .args(["--seed-frame", "0", "--seed", "1,1", "--out"])
            .arg(home.join("out"))
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1), "run {run}");
        if !read_logs(&home).contains("\"level\":\"ERROR\"") {
            lost += 1;
        }
    }
    std::fs::remove_dir_all(&root).unwrap();
    assert_eq!(
        lost, 0,
        "ERROR line missing from the log in {lost}/{RUNS} runs"
    );
}

#[test]
fn usage_error_exits_2() {
    let home = temp_home("exit2");
    let output = tracker_app(&home).arg("track").output().unwrap();
    std::fs::remove_dir_all(&home).unwrap();
    assert_eq!(output.status.code(), Some(2));
}
