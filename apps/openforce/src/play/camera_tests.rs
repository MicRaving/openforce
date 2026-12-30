// SPDX-License-Identifier: GPL-3.0-or-later
//! The close-up walk's wide-obstacle steer (r68, CAM-01-14): a building-wide block in the walk's
//! way is slid along to its edge, not stood in front of; a wall with no edge in reach still stands
//! the walk (the round-30 stop).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use super::super::*;
use super::{Pace, WalkPull};
use sf_render::build_live_scene;

const VIEWPORT: (u32, u32) = (1280, 720);

fn drill() -> Game {
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    let hero = Figure {
        owner: 1,
        cell: Cell::new(32, 32),
        ..Figure::default()
    };
    world.insert(1, hero);
    let live = build_live_scene(&world, Some(1)).unwrap();
    let mut game = Game::new(world, live, 1, false);
    game.select(Some(1));
    game
}

fn block(game: &mut Game, cells: impl Iterator<Item = Cell> + Clone) {
    let (mut lo, mut hi) = (Cell::new(63, 63), Cell::new(0, 0));
    for cell in cells {
        let c = game.world().grid.cell(cell).copied().unwrap();
        game.world_for_script().grid.set_dynamic(
            cell,
            c.flags | sf_game::map::cell_flags::BLOCKED,
            c.sector,
            c.path_bits,
        );
        lo = Cell::new(lo.x.min(cell.x), lo.y.min(cell.y));
        hi = Cell::new(hi.x.max(cell.x), hi.y.max(cell.y));
    }
    game.world_for_script().blocking_changed(lo, hi);
}

/// Hold W due east into a block `width` cells wide centred on the hero's row; the hero's cell
/// after `ticks` ticks, and whether it ever stood on a blocked cell.
fn walk_into_block(width: u16, ticks: usize) -> (Cell, bool) {
    let mut game = drill();
    let from = 32 - width / 2;
    block(
        &mut game,
        (from..from + width)
            .map(|y| Cell::new(37, y))
            .collect::<Vec<_>>()
            .into_iter(),
    );
    game.camera.step = 0;
    for _ in 0..3 {
        game.event(LiveEvent::Wheel(1.0), VIEWPORT);
    }
    assert!(game.camera.third_person, "the wheel hands over");
    game.camera.yaw = -std::f32::consts::FRAC_PI_2;
    game.event(
        LiveEvent::Key {
            key: LiveKey::W,
            pressed: true,
        },
        VIEWPORT,
    );
    let mut on_blocked = false;
    for _ in 0..ticks {
        game.step_once();
        game.frame(VIEWPORT);
        let f = game.world().figure(1).unwrap();
        on_blocked |= game.world().grid.flags(f.cell) & sf_game::map::cell_flags::BLOCKED != 0;
    }
    (game.world().figure(1).unwrap().cell, on_blocked)
}

/// A block nine cells wide - past what the slight steer clears - is slid along to its edge and
/// the hero gets past it while W is held. On the base the walk stands at the block (x < 37).
#[test]
fn the_close_up_walk_slides_round_a_wide_block() {
    let (end, on_blocked) = walk_into_block(9, 600);
    assert!(!on_blocked, "the hero stood on a blocked cell");
    assert!(end.x > 37, "the hero never got past the block: {end:?}");
}

/// A wall that runs off the map has no edge in reach: the walk stands at it as before.
#[test]
fn the_close_up_walk_still_stands_at_a_wall_with_no_edge() {
    let (end, on_blocked) = walk_into_block(64, 400);
    assert!(!on_blocked);
    assert!(end.x < 37, "the wall stopped the hero: {end:?}");
}

/// W held toward a 5x5 block of neutrals (owner 0) whose west face is column `x0`: the hero's cell
/// after `ticks` ticks and how many times it changed cell. `job` is the neutrals' job (42 idle is
/// swappable, 0 is not) and `flags` their figure flags.
fn walk_into_crowd(flags: u32, job: u16, ticks: usize, x0: u16) -> (Cell, u32) {
    let mut game = drill();
    let mut next = 10u16;
    for y in 30..=34u16 {
        for x in x0..=x0 + 4 {
            if (x, y) == (32, 32) {
                continue;
            }
            let mut f = Figure {
                owner: 0,
                cell: Cell::new(x, y),
                flags,
                ..Figure::default()
            };
            f.job.id = sf_game::JobId(job);
            game.world_for_script().insert(next, f);
            next += 1;
        }
    }
    game.camera.step = 0;
    for _ in 0..3 {
        game.event(LiveEvent::Wheel(1.0), VIEWPORT);
    }
    assert!(game.camera.third_person, "the wheel hands over");
    game.camera.yaw = -std::f32::consts::FRAC_PI_2;
    game.event(
        LiveEvent::Key {
            key: LiveKey::W,
            pressed: true,
        },
        VIEWPORT,
    );
    let mut moved = 0;
    let mut last = game.world().figure(1).unwrap().cell;
    for _ in 0..ticks {
        game.step_once();
        game.frame(VIEWPORT);
        let c = game.world().figure(1).unwrap().cell;
        if c != last {
            moved += 1;
            last = c;
        }
    }
    (last, moved)
}

#[test]
fn the_close_up_walk_crosses_idle_and_round_frozen_neutrals() {
    use sf_game::figure::figure_flags::{FREEZED, IN_DIALOG};
    // Idle neutrals are swapped past, also with the avatar inside the block; frozen and in-dialog ones
    // cannot be swapped, so the walk goes round the block (r68, logic-r66 case C).
    for (name, flags, job, x0) in [
        ("idle ring", 0, 42, 30),
        ("idle face", 0, 42, 33),
        ("frozen face", FREEZED, 42, 33),
        ("dialog face", IN_DIALOG, 42, 33),
        ("job 0 face", 0, 0, 33),
    ] {
        let (end, _) = walk_into_crowd(flags, job, 400, x0);
        assert!(end.x > 40, "{name}: the avatar stopped at {end:?}");
    }
}

/// Fully enclosed by figures that cannot be swapped (frozen or in a dialog), nothing can move: the
/// walk waits at its start, as the step check dictates (PATH-01-08, 0x006D3117).
#[test]
fn an_avatar_enclosed_by_unswappable_neutrals_waits() {
    use sf_game::figure::figure_flags::{FREEZED, IN_DIALOG};
    for flags in [FREEZED, IN_DIALOG] {
        let (end, moved) = walk_into_crowd(flags, 42, 200, 30);
        assert_eq!((end, moved), (Cell::new(32, 32), 0), "flags {flags:#x}");
    }
}

/// The pull between the walk's line and the motion curve (CAM-01-14): it needs the curve to move.
/// A standing body stays where it is drawn whatever the line wants, a walking one comes over by a
/// share of its step, and a figure the sim placed elsewhere is drawn where it is wanted at once.
#[test]
fn the_walk_lines_pull_moves_the_body_only_while_it_walks() {
    let mut pull = WalkPull::default();
    assert_eq!(pull.follow([10.0, 10.0], [11.0, 10.0]), [11.0, 10.0]);
    // Standing, the line gone: no creep back to the curve.
    for _ in 0..20 {
        assert_eq!(pull.follow([10.0, 10.0], [10.0, 10.0]), [11.0, 10.0]);
    }
    // A step of a quarter cell takes three sixteenths of the offset back.
    let drawn = pull.follow([10.0, 10.25], [10.0, 10.25]);
    assert!(
        (drawn[0] - 10.8125).abs() < 1e-5 && (drawn[1] - 10.25).abs() < 1e-5,
        "{drawn:?}"
    );
    assert_eq!(pull.follow([30.0, 30.0], [30.0, 30.0]), [30.0, 30.0]);
}

/// walkcam29: the close-up's drawn heading turns at the engine's rate (0x007DA8A0) when the walk's
/// view line and the motion's heading swap, instead of taking the new one in one frame.
#[test]
fn the_close_up_facing_turns_at_the_engines_rate() {
    let mut pull = WalkPull::default();
    assert_eq!(pull.face(0.0, 1.0 / 60.0), 0.0, "the first frame takes it");
    // A quarter turn asked for in one 60 Hz frame: 2 pi dt, doubled beyond 45 degrees.
    let turned = pull.face(std::f32::consts::FRAC_PI_2, 1.0 / 60.0);
    assert!(turned > 0.0 && turned < 0.25, "{turned}");
    assert_eq!(
        pull.face(std::f32::consts::FRAC_PI_2, 0.0),
        turned,
        "paused"
    );
    pull.forget_facing();
    assert_eq!(pull.face(2.0, 0.0), 2.0);
}

/// CAM-01-17: when the steady pace ends (a released key, a fight, another view) the body does not
/// move by itself; what it was behind is given up as the avatar walks, with no rush, and never grows.
#[test]
fn the_end_of_the_steady_pace_moves_nothing_and_never_rushes() {
    let mut pull = WalkPull::default();
    let pace = Pace {
        run: true,
        left: f32::INFINITY,
    };
    let mut at = [0.0; 2];
    for k in 0..600 {
        let curve = [k as f32 * 0.04, 0.0];
        let head = pull.follow(curve, curve);
        at = pull.paced(head, 1.0 / 6.0, pace, None);
    }
    let mut curve = [599.0 * 0.04, 0.0];
    let mut off = curve[0] - at[0];
    assert!(off > 0.2, "{off} behind");
    pull.end_pace();
    let stood = pull.follow(curve, curve);
    assert!((stood[0] - at[0]).abs() < 1e-5, "{stood:?} from {at:?}");
    for _ in 0..60 {
        curve[0] += 0.04;
        let now = pull.follow(curve, curve);
        assert!(
            now[0] - at[0] <= 0.04 * 1.25 + 1e-5,
            "a rush: {at:?} {now:?}"
        );
        assert!(curve[0] - now[0] <= off + 1e-5, "it fell back");
        (at, off) = (now, curve[0] - now[0]);
    }
    assert!(off.abs() < 1e-5, "{off} left");
}
