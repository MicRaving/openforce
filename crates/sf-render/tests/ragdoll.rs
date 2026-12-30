// SPDX-License-Identifier: GPL-3.0-or-later
//! The thrown corpse of the ragdolls setting (H9, ours): headless checks of the motion's limits.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::corpse::CorpsePose;
use sf_game::Cell;
use sf_render::anim::{AnimTrack, Animation};
use sf_render::figure_motion::{nudge_from, ragdoll_rest, thrown, FallWindow, NUDGE_LIMIT};
use sf_render::math::{Quat, Vec3};
use sf_render::std_camera::CELL_SIZE;
use sf_render::RestPose;

fn pose(push: (i16, i16), roll: i16) -> CorpsePose {
    CorpsePose {
        fall: 0,
        roll,
        yaw: 5,
        slide: (0, 0),
        settle_ticks: 6,
        settle_from: 0,
        push,
        rest_cell: Cell::new(10, 10),
    }
}

const FALL: FallWindow = FallWindow {
    start: 0.6,
    end: 1.1,
};

fn level(_: [f32; 2]) -> f32 {
    0.0
}

// The throw used to start at the death tick and to tip the body by a spring; the two tests of
// that motion (the slide's shape, the roll's limit) went with it (FIG-JOB-61): it slid a standing
// body over the ground on its feet and laid it on its edge.

#[test]
fn a_thrown_body_stands_until_its_movie_falls_and_then_goes_one_way_to_rest() {
    let p = pose((800, 0), 100);
    let end = 800.0 / 1024.0 * CELL_SIZE;
    let mut last = 0.0f32;
    let mut t = 0.0;
    while t < 2.5 {
        let (yaw, rest) = ragdoll_rest(&p, 0.3, t, FALL, [0.0, 0.0], level);
        if t <= FALL.start {
            assert_eq!(
                (yaw, rest),
                (0.3, RestPose::default()),
                "a body on its feet at {t}"
            );
        }
        assert!(rest.slide[0] >= last - 1e-6, "slide went back at {t}");
        assert!(rest.slide[0] <= end + 1e-5, "past the rest");
        assert_eq!(
            (rest.roll, rest.ground),
            (0.0, false),
            "the movie lies flat"
        );
        last = rest.slide[0];
        t += 0.016;
    }
    let settled = ragdoll_rest(&p, 0.3, FALL.at_rest(), FALL, [0.0, 0.0], level);
    assert_eq!(
        settled,
        ragdoll_rest(&p, 0.3, f32::MAX, FALL, [0.0, 0.0], level),
        "after it came to rest nothing moves"
    );
    assert!((settled.1.slide[0] - end).abs() < 1e-5);
    assert_eq!(settled.1.lift, 0.0);
}

#[test]
fn a_body_on_a_hillside_lies_on_the_ground_it_came_to() {
    // Ground rising 0.4 m per metre of x: the body is carried up it and leans with it, and on a
    // cliff it leans no more than the limit.
    let p = pose((512, 0), 0);
    let rest = |rise: f32| ragdoll_rest(&p, 0.0, 9.0, FALL, [0.0, 0.0], move |[dx, _]| dx * rise).1;
    let hill = rest(0.4);
    assert!((hill.lift - hill.slide[0] * 0.4).abs() < 1e-5);
    assert!((hill.slope[0] - 0.4).abs() < 1e-4 && hill.slope[1].abs() < 1e-6);
    assert!(rest(5.0).slope[0] <= 0.7);
}

#[test]
fn the_fall_is_read_from_the_bone_that_carries_the_body_down() {
    // Hips at 1 m until 1 s, down to 0.1 m at 2 s, still until 3 s.
    let track = |heights: Vec<f32>| AnimTrack {
        bone_index: 0,
        duration: 3.0,
        rotation_times: vec![0.0],
        rotations: vec![Quat::IDENTITY],
        position_times: vec![0.0, 1.0, 2.0, 3.0],
        positions: heights
            .into_iter()
            .map(|z| Vec3::new(0.0, 0.0, z))
            .collect(),
    };
    let movie = |heights: Vec<f32>| Animation {
        tracks: std::sync::Arc::new(vec![track(vec![0.0; 4]), track(heights)]),
        duration: 3.0,
    };
    let fall = FallWindow::of(&movie(vec![1.0, 1.0, 0.1, 0.1]));
    assert!((fall.start - 1.1).abs() < 0.06, "{fall:?}");
    assert!((fall.end - 1.95).abs() < 0.06, "{fall:?}");
    // A movie that never goes down takes its middle third.
    let still = FallWindow::of(&movie(vec![1.0; 4]));
    assert!((still.start - 1.0).abs() < 1e-5 && (still.end - 2.0).abs() < 1e-5);
}

#[test]
fn a_walker_nudges_a_corpse_a_little_and_never_far() {
    let body = [10.0, 10.0];
    let mut n = [0.0, 0.0];
    for _ in 0..10_000 {
        n = nudge_from(n, body, [body[0] - 0.3, body[1]]);
    }
    assert!(n[0] > 0.0, "pushed away from the walker");
    assert!(n[0].hypot(n[1]) <= NUDGE_LIMIT + 1e-5);
    // A walker far off does nothing.
    assert_eq!(
        nudge_from([0.0, 0.0], body, [body[0] + CELL_SIZE * 3.0, body[1]]),
        [0.0, 0.0]
    );
}

/// The blood pool is laid at the throw's end before the body gets there (TRACES-01-4).
#[test]
fn a_thrown_body_comes_to_lie_where_its_pool_is_laid() {
    let p = pose((40, -25), 0);
    let (_, rest) = ragdoll_rest(&p, 0.3, FALL.at_rest(), FALL, [0.0, 0.0], level);
    assert_eq!(rest.slide, thrown(&p));
    assert!(rest.slide[0] > 0.0 && rest.slide[1] < 0.0);
}
