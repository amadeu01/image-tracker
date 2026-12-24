//! The bar paths recorded in tracker-core's tests, read from that file so that
//! the numbers live in one place.

use tracker_core::{PathPoint, Point, Source};

const FILE: &str = include_str!("../../tracker-core/tests/recorded_paths.rs");

/// The plate diameter and every frame of the recording called `name`, in
/// straight lines between the recorded ones.
pub(crate) fn recorded(name: &str) -> (f64, Vec<PathPoint>) {
    let start = FILE
        .find(&format!("const {name}: Recording"))
        .expect("a recording of that name");
    let block = &FILE[start..];
    let block = &block[..block.find("\n};").expect("its end")];
    let field = |key: &str| -> f64 {
        let rest = &block[block.find(key).expect(key) + key.len()..];
        rest[..rest.find(',').expect("comma")]
            .trim()
            .parse()
            .expect(key)
    };
    let (fps, plate) = (field("fps:"), field("plate_px:"));
    let list = &block[block.find("thinned: &[").expect("points") + "thinned: &[".len()..];
    let numbers: Vec<i64> = list
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|n| n.parse().ok())
        .collect();
    let mut points = Vec::new();
    for w in numbers.as_chunks::<2>().0.windows(2) {
        let (a, ya, b, yb) = (w[0][0], w[0][1], w[1][0], w[1][1]);
        for frame in a..b {
            let part = (frame - a) as f64 / (b - a) as f64;
            points.push(PathPoint {
                frame_index: frame as u64,
                t_seconds: frame as f64 / fps,
                position: Point::new(0.0, ya as f64 + part * (yb - ya) as f64),
                source: Source::Tracked,
                confidence: None,
            });
        }
    }
    (plate, points)
}
