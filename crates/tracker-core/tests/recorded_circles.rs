//! The bar finder on circles that the plate finder saw in real lifts.
//!
//! The recordings are numbers only, one line per frame: `frame: x y r sx sy,
//! ...`, in whole pixels: centre and radius of a circle and, when it has one,
//! the sleeve end in it. Every frame is there, so that each clip can be sampled
//! in the four ways the pre-pass could, which looks at every fourth one. Where
//! the bar really is was read off the pictures by eye.

use tracker_core::{
    propose_seed, FrameDetections, LiftType, PlateCandidate, Point, SeedProposal,
    SeedProposalConfig,
};

struct Recording {
    fps: f64,
    circles: &'static str,
    /// (frame, x, y) of the plate's middle, in straight lines in between.
    bar: &'static [(u64, f64, f64)],
    /// How far from that middle a seed is still well on the plate.
    reach_px: f64,
}

#[cfg(test)]
impl Recording {
    /// The frames `first`, `first + 4`, `first + 8`, ...
    fn sampled_from(&self, first: u64) -> Vec<FrameDetections> {
        self.circles
            .lines()
            .map(|line| {
                let (frame, circles) = line.split_once(':').expect("frame: circles");
                FrameDetections {
                    frame_index: frame.parse().expect("frame number"),
                    candidates: circles
                        .split(',')
                        .filter(|c| !c.trim().is_empty())
                        .map(circle)
                        .collect(),
                }
            })
            .filter(|d| d.frame_index % 4 == first)
            .collect()
    }

    fn propose(&self, first: u64) -> Option<SeedProposal> {
        propose_seed(
            &self.sampled_from(first),
            &SeedProposalConfig::builder()
                .frames_per_second(self.fps)
                .build(),
        )
    }

    fn is_on_the_bar(&self, p: &SeedProposal) -> bool {
        let after = self.bar.partition_point(|b| b.0 <= p.frame_index);
        let (a, b) = (
            self.bar[after.saturating_sub(1)],
            self.bar[after.min(self.bar.len() - 1)],
        );
        let part = if b.0 > a.0 {
            (p.frame_index - a.0) as f64 / (b.0 - a.0) as f64
        } else {
            0.0
        };
        let (x, y) = (a.1 + part * (b.1 - a.1), a.2 + part * (b.2 - a.2));
        (p.position.x - x).hypot(p.position.y - y) <= self.reach_px
    }
}

#[cfg(test)]
fn circle(text: &str) -> PlateCandidate {
    let n: Vec<f64> = text
        .split_whitespace()
        .map(|v| v.parse().expect("whole pixels"))
        .collect();
    PlateCandidate {
        center: Point::new(n[0], n[1]),
        radius_px: n[2],
        sleeve_end: (n.len() == 5).then(|| Point::new(n[3], n[4])),
        score: 1.0,
    }
}

/// The bar lies on the floor for 18 s, is pulled once and put down, and lies
/// there again until the phone is picked up.
const ONE_PULL_AFTER_A_LONG_REST: Recording = Recording {
    fps: 600.0 / 19.0,
    circles: include_str!("recorded_circles/deadlift_one_pull_after_a_long_rest.txt"),
    bar: &[
        (0, 348.0, 740.0),
        (560, 348.0, 740.0),
        (605, 383.0, 592.0),
        (630, 355.0, 447.0),
        (672, 344.0, 450.0),
        (690, 345.0, 735.0),
        (845, 345.0, 735.0),
    ],
    reach_px: 86.0,
};

const ONE_PULL: Recording = Recording {
    fps: 30.0,
    circles: include_str!("recorded_circles/deadlift_one_pull.txt"),
    bar: &[
        (0, 440.0, 690.0),
        (300, 440.0, 690.0),
        (325, 460.0, 610.0),
        (350, 445.0, 405.0),
        (375, 431.0, 380.0),
        (400, 415.0, 680.0),
        (570, 415.0, 680.0),
    ],
    reach_px: 88.0,
};

/// The top edge cuts the plate off while the lifter stands.
const SQUAT_TWO_REPS: Recording = Recording {
    fps: 600.0 / 19.0,
    circles: include_str!("recorded_circles/squat_two_reps.txt"),
    bar: &[
        (0, 180.0, 100.0),
        (840, 185.0, 95.0),
        (905, 403.0, 75.0),
        (1172, 390.0, 62.0),
        (1190, 358.0, 198.0),
        (1208, 336.0, 318.0),
        (1233, 350.0, 399.0),
        (1258, 369.0, 230.0),
        (1283, 395.0, 60.0),
        (1333, 411.0, 60.0),
        (1383, 368.0, 417.0),
        (1433, 362.0, 112.0),
        (1458, 376.0, 40.0),
        (1533, 248.0, 60.0),
        (1640, 190.0, 90.0),
    ],
    reach_px: 84.0,
};

/// The plate is whole only in the lower part of each rep.
const SQUAT_TWO_REPS_LOW_CAMERA: Recording = Recording {
    fps: 600.0 / 17.0,
    circles: include_str!("recorded_circles/squat_two_reps_low_camera.txt"),
    bar: &[
        (0, 240.0, 10.0),
        (560, 240.0, 10.0),
        (600, 420.0, 10.0),
        (985, 450.0, 40.0),
        (1004, 450.0, 111.0),
        (1029, 442.0, 240.0),
        (1054, 450.0, 300.0),
        (1079, 451.0, 140.0),
        (1090, 455.0, 20.0),
        (1210, 440.0, 60.0),
        (1234, 425.0, 216.0),
        (1267, 446.0, 333.0),
        (1301, 427.0, 150.0),
        (1320, 440.0, 20.0),
        (1500, 398.0, 10.0),
    ],
    reach_px: 96.0,
};

/// The clip v1 of `groundtruth/`: the plate is whole only near the bottom.
const V1: Recording = Recording {
    fps: 600.0 / 19.0,
    circles: include_str!("recorded_circles/v1.txt"),
    bar: &[
        (230, 490.0, 20.0),
        (715, 270.0, 10.0),
        (740, 322.0, 243.0),
        (784, 321.0, 428.0),
        (802, 314.0, 428.0),
        (825, 328.0, 371.0),
        (850, 280.0, 20.0),
        (898, 280.0, 20.0),
        (928, 327.0, 366.0),
        (948, 299.0, 422.0),
        (988, 315.0, 444.0),
        (1015, 290.0, 20.0),
        (1060, 290.0, 20.0),
        (1092, 321.0, 335.0),
        (1110, 330.0, 425.0),
        (1147, 305.0, 433.0),
        (1162, 334.0, 343.0),
        (1188, 300.0, 20.0),
        (1240, 280.0, 20.0),
        (1280, 281.0, 428.0),
        (1335, 300.0, 440.0),
        (1375, 280.0, 20.0),
        (1475, 280.0, 20.0),
        (1510, 311.0, 331.0),
        (1585, 320.0, 420.0),
        (1630, 280.0, 10.0),
        (1700, 480.0, 10.0),
    ],
    reach_px: 112.0,
};

/// The clip v2 of `groundtruth/`, filmed as v1.
const V2: Recording = Recording {
    fps: 30.0,
    circles: include_str!("recorded_circles/v2.txt"),
    bar: &[
        (750, 260.0, 30.0),
        (765, 292.0, 240.0),
        (790, 316.0, 418.0),
        (841, 322.0, 428.0),
        (872, 270.0, 21.0),
        (930, 270.0, 20.0),
        (964, 328.0, 319.0),
        (981, 313.0, 430.0),
        (1021, 304.0, 455.0),
        (1070, 250.0, 32.0),
        (1130, 270.0, 30.0),
        (1155, 315.0, 330.0),
        (1177, 321.0, 435.0),
        (1230, 310.0, 424.0),
        (1265, 270.0, 20.0),
        (1325, 260.0, 20.0),
        (1356, 299.0, 377.0),
        (1420, 291.0, 454.0),
        (1459, 245.0, 37.0),
        (1530, 250.0, 20.0),
        (1566, 310.0, 328.0),
        (1586, 301.0, 423.0),
        (1660, 304.0, 409.0),
        (1700, 260.0, 10.0),
        (1800, 480.0, 10.0),
    ],
    reach_px: 112.0,
};

/// The clip v3 of `groundtruth/`: the plate is whole all the time.
const V3: Recording = Recording {
    fps: 60.0,
    circles: include_str!("recorded_circles/v3.txt"),
    bar: &[
        (0, 424.0, 138.0),
        (100, 421.0, 138.0),
        (225, 341.0, 106.0),
        (275, 297.0, 93.0),
        (575, 277.0, 103.0),
        (625, 286.0, 254.0),
        (675, 299.0, 327.0),
        (725, 280.0, 177.0),
        (740, 270.0, 100.0),
    ],
    reach_px: 54.0,
};

/// The clip v4 of `groundtruth/`, filmed as v3.
const V4: Recording = Recording {
    fps: 60000.0 / 1001.0,
    circles: include_str!("recorded_circles/v4.txt"),
    bar: &[
        (0, 387.0, 160.0),
        (75, 374.0, 148.0),
        (125, 347.0, 147.0),
        (175, 290.0, 153.0),
        (225, 261.0, 148.0),
        (325, 229.0, 147.0),
        (600, 241.0, 154.0),
    ],
    reach_px: 54.0,
};

#[test]
fn a_deadlift_after_a_long_rest_is_found_whichever_frames_are_sampled() {
    for first in 0..4 {
        let p = ONE_PULL_AFTER_A_LONG_REST
            .propose(first)
            .unwrap_or_else(|| panic!("nothing found, sampled from {first}"));
        assert!(
            ONE_PULL_AFTER_A_LONG_REST.is_on_the_bar(&p),
            "sampled from {first}: {p:?}"
        );
        assert!(p.frame_index < 560, "after the pull has begun: {p:?}");
        assert_eq!(p.lift.lift, LiftType::Deadlift, "sampled from {first}");
    }
}

#[test]
fn the_other_deadlift_is_found_before_its_pull() {
    let p = ONE_PULL.propose(0).expect("a bar");
    assert!(ONE_PULL.is_on_the_bar(&p), "{p:?}");
    assert!(p.frame_index < 300, "{p:?}");
    assert_eq!(p.lift.lift, LiftType::Deadlift);
}

/// The first rep that shows enough of the plate is where the seed belongs, so
/// that the reps after it are tracked too.
#[test]
fn a_squat_is_found_on_the_bar_in_its_first_well_seen_rep() {
    for (name, recording, before) in [
        ("two reps", SQUAT_TWO_REPS, 1230),
        ("low camera", SQUAT_TWO_REPS_LOW_CAMERA, 1050),
        ("v1", V1, 1160),
        ("v2", V2, 800),
        ("v3", V3, 600),
        ("v4", V4, 600),
    ] {
        let p = recording
            .propose(0)
            .unwrap_or_else(|| panic!("{name}: nothing found"));
        assert!(recording.is_on_the_bar(&p), "{name}: {p:?}");
        assert!(p.frame_index < before, "{name}: {p:?}");
        assert_ne!(p.lift.lift, LiftType::Deadlift, "{name}: {p:?}");
    }
}

const ALL: [(&str, Recording); 8] = [
    ("two reps", SQUAT_TWO_REPS),
    ("low camera", SQUAT_TWO_REPS_LOW_CAMERA),
    ("long rest", ONE_PULL_AFTER_A_LONG_REST),
    ("one pull", ONE_PULL),
    ("v1", V1),
    ("v2", V2),
    ("v3", V3),
    ("v4", V4),
];

/// Which of the pictures are looked at is chance, so it must not decide.
#[test]
fn the_bar_is_found_whichever_frames_are_sampled() {
    for (name, recording) in ALL {
        for first in 0..4 {
            let p = recording
                .propose(first)
                .unwrap_or_else(|| panic!("{name}: nothing found, sampled from {first}"));
            assert!(
                recording.is_on_the_bar(&p),
                "{name}, sampled from {first}: {p:?}"
            );
        }
    }
}

/// Where the plate is whole before the first rep, tracking starts at the rest
/// before it: on the floor, or after the walk out of the rack.
#[test]
fn the_seed_waits_at_the_rest_before_the_first_rep_whichever_frames_are_sampled() {
    for (name, recording, rest) in [
        ("long rest", ONE_PULL_AFTER_A_LONG_REST, 0..560),
        ("one pull", ONE_PULL, 0..300),
        ("v3", V3, 240..575),
        ("v4", V4, 185..587),
    ] {
        for first in 0..4 {
            let p = recording
                .propose(first)
                .unwrap_or_else(|| panic!("{name}: nothing found, sampled from {first}"));
            assert!(
                rest.contains(&p.frame_index),
                "{name}, sampled from {first}: {p:?}"
            );
        }
    }
}
