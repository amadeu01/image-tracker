//! `compare --out` to a destination that is not a file of its own: it must be
//! written to, not renamed over.

#![cfg(unix)]

use std::process::Command;

#[test]
fn out_to_dev_stdout_writes_the_report_to_stdout() {
    let dir = std::env::temp_dir().join(format!("tracker-app-compare-out-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let clip = dir.join("clip.mp4");
    let status = Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg("testsrc2=size=160x120:rate=10:duration=1")
        .args(["-c:v", "mpeg4"])
        .arg(&clip)
        .status()
        .unwrap();
    assert!(status.success());

    let output = Command::new(env!("CARGO_BIN_EXE_tracker-app"))
        .arg("compare")
        .arg(&clip)
        .args(["--seed-frame", "0", "--seed", "80,60", "--frames", "3"])
        .args(["--out", "/dev/stdout"])
        .env("HOME", &dir)
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);

    assert!(output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("{\"strategies\":["), "{stdout}");
}
