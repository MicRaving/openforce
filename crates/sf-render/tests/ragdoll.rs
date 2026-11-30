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
use sf_render::figure_motion::{
    nudge_from, ragdoll_rest, NUDGE_LIMIT, RAGDOLL_REST_SECONDS, RAGDOLL_ROLL_LIMIT,
};
use sf_render::std_camera::CELL_SIZE;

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

#[test]
fn the_throw_slides_monotonically_and_ends_exactly_at_rest() {
    let p = pose((800, 0), 100);
    let mut last = 0.0f32;
    let mut t = 0.0;
    while t < 2.5 {
        let (_, rest) = ragdoll_rest(&p, 0.3, t, [0.0, 0.0]);
        assert!(rest.slide[0] >= last - 1e-6, "slide went back at {t}");
        assert!(
            rest.slide[0] <= 800.0 / 1024.0 * CELL_SIZE + 1e-5,
            "past the rest"
        );
        last = rest.slide[0];
        t += 0.016;
    }
    let (yaw_a, a) = ragdoll_rest(&p, 0.3, RAGDOLL_REST_SECONDS, [0.0, 0.0]);
    let (yaw_b, b) = ragdoll_rest(&p, 0.3, 30.0, [0.0, 0.0]);
    assert_eq!(
        (yaw_a, a),
        (yaw_b, b),
        "after the settle time nothing moves"
    );
    assert_eq!(a.lift, 0.0);
}

#[test]
fn the_roll_never_passes_the_joint_limit_and_does_not_jitter_at_rest() {
    for roll in [-114i16, -57, 57, 114] {
        let p = pose((300, 300), roll);
        let mut t = 0.0;
        while t < 3.0 {
            let (_, rest) = ragdoll_rest(&p, 0.0, t, [0.0, 0.0]);
            assert!(rest.roll.abs() <= RAGDOLL_ROLL_LIMIT + 1e-6);
            t += 0.01;
        }
        // Past the settle the roll is constant to the last bit.
        let (_, a) = ragdoll_rest(&p, 0.0, 1.6, [0.0, 0.0]);
        let (_, b) = ragdoll_rest(&p, 0.0, 2.9, [0.0, 0.0]);
        assert_eq!(a.roll, b.roll);
    }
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
