//! The Template Tracker in a drawn gym: a plate with a pattern of its own moves
//! over a still background with another pattern. The right answer is known in
//! every frame, and the background always offers something that looks a little
//! like the plate.

use std::sync::LazyLock;
use tracker_core::tuning::{default_session_config, default_tracker_config};
use tracker_core::{
    Frame, Point, SessionState, Source, TemplateTracker, TemplateTrackerConfig, TrackingSession,
};

const WIDTH: u32 = 140;
const HEIGHT: u32 = 300;
const PLATE_RADIUS: f64 = 45.0;

/// The size of the patterns' spots, in pixels.
const SPOT: f64 = 4.0;
const PLATE: u64 = 2;
const OTHER: u64 = 4;

/// What stands still is worked out once: a pattern for every pixel, row by row.
static WALL: LazyLock<Vec<f64>> = LazyLock::new(|| still(1));
static BEAM: LazyLock<Vec<f64>> = LazyLock::new(|| still(3));

fn still(which: u64) -> Vec<f64> {
    let pixels = 0..WIDTH * HEIGHT;
    let at = |i| pattern(which, f64::from(i % WIDTH), f64::from(i / WIDTH));
    pixels.map(at).collect()
}

/// Where the plate is in one frame, how far it has turned, in degrees, and how
/// much of its look is another pattern by now, from 0 to 1.
#[derive(Debug, Clone, Copy)]
struct Plate {
    x: f64,
    y: f64,
    turned: f64,
    changed: f64,
}

fn plate(x: f64, y: f64) -> Plate {
    Plate {
        x,
        y,
        turned: 0.0,
        changed: 0.0,
    }
}

/// A beam across the picture, in front of the plate. It ends at `BEAM_BOTTOM`,
/// and this many pixels further down nothing of it is left: it is out of focus.
type SoftEdge = Option<f64>;
const BEAM_TOP: f64 = 30.0;
const BEAM_BOTTOM: f64 = 100.0;

/// How much of the beam covers row `y`, from 0 to 1.
fn beam_at(y: f64, beam: SoftEdge) -> f64 {
    match beam {
        Some(edge) if y >= BEAM_TOP => (1.0 - (y - BEAM_BOTTOM) / edge).clamp(0.0, 1.0),
        _ => 0.0,
    }
}

/// A number from 0 to 1 for a spot of a pattern, always the same for the same
/// spot.
fn spot(pattern: u64, column: i64, row: i64) -> f64 {
    let mut n = pattern
        .wrapping_mul(0x9e37_79b9_7f4a_7c15)
        .wrapping_add(column as u64)
        .wrapping_mul(0xbf58_476d_1ce4_e5b9)
        .wrapping_add(row as u64)
        .wrapping_mul(0x94d0_49bb_1331_11eb);
    n ^= n >> 31;
    n = n.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    n ^= n >> 29;
    (n % 1000) as f64 / 999.0
}

/// A soft pattern: the spots with everything between them blended.
fn pattern(which: u64, x: f64, y: f64) -> f64 {
    let (column, row) = ((x / SPOT).floor(), (y / SPOT).floor());
    let (right, down) = (x / SPOT - column, y / SPOT - row);
    let at = |dx: i64, dy: i64| spot(which, column as i64 + dx, row as i64 + dy);
    let above = at(0, 0) * (1.0 - right) + at(1, 0) * right;
    let below = at(0, 1) * (1.0 - right) + at(1, 1) * right;
    above * (1.0 - down) + below * down
}

fn picture(plate: Plate) -> Frame {
    picture_behind(None, plate)
}

#[cfg(test)]
fn picture_behind(beam: SoftEdge, plate: Plate) -> Frame {
    let (wall, beam_pattern) = (WALL.as_slice(), BEAM.as_slice());
    let (sin, cos) = plate.turned.to_radians().sin_cos();
    let mut rgb = Vec::new();
    for y in 0..HEIGHT {
        let hidden = beam_at(f64::from(y), beam);
        let dy = f64::from(y) - plate.y;
        for x in 0..WIDTH {
            let dx = f64::from(x) - plate.x;
            let i = (y * WIDTH + x) as usize;
            let mut light = wall[i];
            if dx * dx + dy * dy <= PLATE_RADIUS * PLATE_RADIUS {
                let (x, y) = (dx * cos + dy * sin, dy * cos - dx * sin);
                light = pattern(PLATE, x, y);
                if plate.changed > 0.0 {
                    light = blend(light, pattern(OTHER, x, y), plate.changed);
                }
            }
            let light = 30.0 + 200.0 * blend(light, beam_pattern[i], hidden);
            rgb.extend([light as u8; 3]);
        }
    }
    Frame::new(WIDTH, HEIGHT, rgb).unwrap()
}

fn blend(a: f64, b: f64, share_of_b: f64) -> f64 {
    a * (1.0 - share_of_b) + b * share_of_b
}

/// The app's own settings. Only the search window is smaller, which takes most of
/// the time of a test: twice as far as the plate goes from frame to frame.
fn tracker_config(path: &[Plate]) -> TemplateTrackerConfig {
    let app = default_tracker_config();
    let steps = path
        .windows(2)
        .map(|p| (p[1].x - p[0].x).hypot(p[1].y - p[0].y));
    let farthest = steps.fold(5.0, f64::max);
    TemplateTrackerConfig::builder()
        .patch_radius(app.patch_radius())
        .search_radius(app.search_radius().min(2 * farthest.ceil() as u32))
        .min_score(app.min_score())
        .update_threshold(app.update_threshold())
        .anchor_floor(app.anchor_floor())
        .max_velocity(app.max_velocity())
        .build()
}

type Session = TrackingSession<TemplateTracker>;

/// Tracks a plate that is at `path[i]` in frame `i`, from a Seed on its centre.
fn track(path: &[Plate], frames_per_second: f64) -> Session {
    track_behind(None, path, frames_per_second)
}

#[cfg(test)]
fn track_behind(beam: SoftEdge, path: &[Plate], frames_per_second: f64) -> Session {
    let seed = Point::new(path[0].x, path[0].y);
    let first = picture_behind(beam, path[0]);
    let tracker = TemplateTracker::new(&first, seed, tracker_config(path)).unwrap();
    let mut session = TrackingSession::new(tracker, 0, seed, default_session_config());
    for &place in &path[1..] {
        if session.state() == SessionState::NeedsReseed {
            break;
        }
        session.step(&picture_behind(beam, place), 1.0 / frames_per_second);
    }
    session
}

/// How far each tracked point is from the centre of the plate in its frame.
fn errors(session: &Session, path: &[Plate]) -> Vec<(u64, f64)> {
    let tracked = session.samples().iter();
    tracked
        .filter(|s| s.source == Source::Tracked)
        .map(|s| {
            let p = path[s.frame_index as usize];
            let off = (s.position.x - p.x).hypot(s.position.y - p.y);
            (s.frame_index, (off * 10.0).round() / 10.0)
        })
        .collect()
}

#[track_caller]
fn assert_followed(path: &[Plate], frames_per_second: f64, within: f64) {
    let session = track(path, frames_per_second);
    let errors = errors(&session, path);
    assert!(errors.iter().all(|&(_, e)| e <= within), "{errors:?}");
    assert_eq!(errors.len(), path.len(), "gaps {:?}", session.gaps());
}

/// In a deadlift the bar turns in the hands. Its look moves away from the Seed's
/// but it is still the bar.
#[test]
fn a_plate_that_turns_on_the_way_up_is_followed() {
    let up = (0..40).map(|i| Plate {
        turned: 4.0 * f64::from(i),
        ..plate(70.0, 230.0 - 4.0 * f64::from(i))
    });
    assert_followed(&up.collect::<Vec<_>>(), 30.0, 3.0);
}

/// The bar comes down faster in every frame, meets the floor and jumps up a
/// little. At that speed the predicted place is as far off as the search window
/// reaches.
#[test]
fn a_plate_that_stops_dead_on_the_floor_is_followed() {
    let fall = (0..=14).map(|i| plate(70.0, 50.0 + f64::from(i * i)));
    let bounce = [6.0, 9.0, 7.0, 3.0, 0.0, 0.0].map(|up| plate(70.0, 246.0 - up));
    assert_followed(&fall.chain(bounce).collect::<Vec<_>>(), 30.0, 1.5);
}

/// Once the plate has left the picture nothing in it is the bar, and the wall
/// that was beside the bar all the time is not either.
#[test]
fn a_plate_that_leaves_the_picture_is_lost_and_not_replaced_by_the_wall() {
    for speed in [5.0, 10.0, 20.0] {
        let up = (0..20).map(|i| plate(70.0, 60.0 - speed * f64::from(i)));
        let path: Vec<Plate> = up.collect();
        let session = track(&path, 30.0);
        let errors = errors(&session, &path);
        assert!(errors.iter().all(|&(_, e)| e <= 3.0), "{speed} {errors:?}");
        assert_eq!(session.state(), SessionState::NeedsReseed, "speed {speed}");
    }
}

/// A clip with a varying frame rate shows most pictures more than once. The bar
/// did not stop there: it comes a long way at every new picture, and still
/// stops dead on the floor.
#[test]
fn a_fast_plate_is_followed_through_repeated_pictures() {
    let fall = (0..=12).map(|i| plate(70.0, 40.0 + 1.5 * f64::from(i * i)));
    let bounce = [10.0, 12.0, 6.0, 0.0].map(|up| plate(70.0, 256.0 - up));
    let shown_four_times = fall.chain(bounce).flat_map(|p| [p; 4]);
    assert_followed(&shown_four_times.collect::<Vec<_>>(), 100.0, 1.5);
}

/// A bar that creeps moves by less than a pixel from frame to frame, so the last
/// look fits best where it was. These small errors must not add up.
#[test]
fn a_plate_that_creeps_is_followed() {
    let creep = (0..60).map(|i| Plate {
        turned: 2.0 * f64::from(i.min(10)),
        ..plate(60.0, 200.0 - 0.4 * f64::from(i))
    });
    assert_followed(&creep.collect::<Vec<_>>(), 30.0, 2.5);
}

/// After a loss the user shows where the bar is now. It was somewhere else in
/// the last picture it was seen in, and that is no reason to lose it again.
#[test]
fn a_plate_that_was_clicked_again_elsewhere_is_followed_from_there() {
    let jump = (0..14).map(|i| plate(70.0, if i < 4 { 70.0 } else { 230.0 - f64::from(i) }));
    let path: Vec<Plate> = jump.collect();
    let mut session = track(&path[..10], 30.0);
    assert_eq!(session.state(), SessionState::NeedsReseed);
    session.reseed_with_click(&picture(path[9]), 9, Point::new(path[9].x, path[9].y));
    for &place in &path[10..] {
        session.step(&picture(place), 1.0 / 30.0);
    }
    let errors = errors(&session, &path);
    assert!(errors.iter().all(|&(_, e)| e <= 1.0), "{errors:?}");
    assert_eq!(errors.last(), Some(&(13, 0.0)));
}

/// A click shows what the bar looks like now, and that may be nothing like it
/// did at the first one: another light, another side of the plate.
#[test]
fn a_plate_that_looks_different_is_followed_after_a_click() {
    for changed in [0.65, 0.7, 0.75, 0.8] {
        let up = (0..24).map(|i| Plate {
            changed: if i < 8 { 0.0 } else { changed },
            ..plate(70.0, 240.0 - 4.0 * f64::from(i))
        });
        let path: Vec<Plate> = up.collect();
        let mut session = track(&path[..8], 30.0);
        for (i, &place) in path.iter().enumerate().skip(8) {
            let shown = picture(place);
            session.step(&shown, 1.0 / 30.0);
            if session.state() == SessionState::NeedsReseed {
                session.reseed_with_click(&shown, i as u64, Point::new(place.x, place.y));
            }
        }
        let errors = errors(&session, &path);
        assert!(errors.iter().all(|&(_, e)| e <= 1.5), "{errors:?}");
        assert!(session.gaps().len() <= 1, "{changed} {:?}", session.gaps());
    }
}

/// The plate goes behind a beam and fades into it, so no picture differs much
/// from the one before. The beam was there all the time, and it stays there when
/// the plate goes on.
#[test]
fn a_plate_that_goes_behind_a_beam_is_lost_and_not_replaced_by_the_beam() {
    for speed in [1.0, 2.0, 4.0] {
        let up = (0..160).map(|i| plate(70.0, 160.0 - speed * f64::from(i)));
        let path: Vec<Plate> = up.take_while(|p| p.y > 10.0).collect();
        let session = track_behind(Some(30.0), &path, 30.0);
        assert_eq!(session.state(), SessionState::NeedsReseed, "speed {speed}");
        // Its lower half still shows below the beam when the point stays behind.
        let errors = errors(&session, &path);
        assert!(errors.iter().all(|&(_, e)| e <= 40.0), "{speed} {errors:?}");
    }
}

/// The plate has turned by the time it is back on the floor and does not move
/// there any more. That it looks nothing like at the start is no reason to ask
/// for it.
#[test]
fn a_turned_plate_that_rests_on_the_floor_is_followed() {
    for turn in [90.0, 180.0] {
        let up_and_down = (0..=20).chain((0..20).rev()).map(f64::from);
        let rest = std::iter::repeat_n(0.0, 10);
        let path: Vec<Plate> = up_and_down
            .chain(rest)
            .enumerate()
            .map(|(frame, height)| Plate {
                turned: turn * frame.min(40) as f64 / 40.0,
                ..plate(70.0, 230.0 - 8.0 * height)
            })
            .collect();
        assert_followed(&path, 30.0, 4.5);
    }
}
