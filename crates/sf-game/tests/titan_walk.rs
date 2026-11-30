// SPDX-License-Identifier: GPL-3.0-or-later
//! The owner's movement row (2026-11-25, lane move12): "evade and rearrange when units are
//! walking through other own units is missing; the titans clip through the rest of the army."
//!
//! The rule is the engine's step check (PATH-01-08, PATH-01-T5, 0x006D26FB) and the walk-step
//! handler around it (FIG-JOB-T7, 0x007693A0): a walker whose next cell holds an own figure of a
//! pushable job (0x006E3D30) swaps cells with it (0x006D3117); the displaced figure walks one
//! step aside (job 2, the idle jobs of 0x006E3A90, destination = its new cell) and the walker
//! carries on. A walker that is *not* the avatar searches with every figure charged (PATH-01-02),
//! so in the open it bends round a crowd and in a corridor it has to swap - which is what the
//! tests below pin, with the walker built like the free game's titan (the player's big unit) and
//! the crowd made of the player's own idle soldiers.
//!
//! Measured on T-001 (the engine's own run, `tools/trace/decode.py`): job 2 lasts 3..12 ticks -
//! the step's own time - with `walk_to` equal to the figure's own cell, and no keyframe of the
//! trace ever has two live figures on one cell (116 keyframes, up to 172 figures).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::collision::STEP_ASIDE;
use sf_game::figure::{figure_flags, Cell, Figure};
use sf_game::job::{JobId, JobTable};
use sf_game::map::{cell_flags, MapGrid};
use sf_game::stats::AttributeId;
use sf_game::world::{GridPlanner, World};

/// The jobs the fixtures need: the idle job, the walk, the step aside.
fn world() -> World {
    let jobs = JobTable::from_millis(&[
        (JobId::WARRIOR_NOTHING, 500),
        (JobId::GOTO, 790),
        (STEP_ASIDE, 790),
    ]);
    World::new(MapGrid::flat(48), jobs)
}

fn figure(owner: u16, x: u16, y: u16) -> Figure {
    let mut f = Figure {
        owner,
        unit_id: 1,
        cell: Cell::new(x, y),
        ..Figure::default()
    };
    f.stats.get_mut(AttributeId::WalkSpeed).base = 100;
    f.stats.get_mut(AttributeId::Life).base = 50;
    f.stats.get_mut(AttributeId::Stamina).base = 50;
    f.job.id = JobId::WARRIOR_NOTHING;
    f.countdown = 3;
    f
}

/// A walker built like the free game's titan: the player's, a lot of life, a quick walk.
fn titan(x: u16, y: u16) -> Figure {
    let mut f = figure(1, x, y);
    f.unit_id = 1099;
    f.stats.get_mut(AttributeId::WalkSpeed).base = 160;
    f.stats.get_mut(AttributeId::Life).base = 900;
    f
}

/// The cell two live figures stand on, if any: the owner's "clip through the army".
fn shared_cell(w: &World) -> Option<(u16, u16)> {
    let mut seen = std::collections::BTreeSet::new();
    for (_, f) in w.figures() {
        if f.is_free() || f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY) {
            continue;
        }
        if !seen.insert((f.cell.x, f.cell.y)) {
            return Some((f.cell.x, f.cell.y));
        }
    }
    None
}

fn run(w: &mut World, ticks: u32) {
    for _ in 0..ticks {
        w.step(&mut GridPlanner);
    }
}

/// A one-cell-wide corridor from x 8 to 18 on y 20: the walls keep the walker on the line, so it
/// has to swap with whoever stands in it (the engine's step check, not a detour).
fn corridor(w: &mut World) {
    for x in 8..=18 {
        w.grid
            .set_dynamic(Cell::new(x, 19), cell_flags::BLOCKED, 0, 0);
        w.grid
            .set_dynamic(Cell::new(x, 21), cell_flags::BLOCKED, 0, 0);
    }
    w.blocking_changed(Cell::new(8, 19), Cell::new(18, 21));
}

/// The owner's "titans clip through the rest of the army": a big own walker crosses a packed
/// column of own idle soldiers. It reaches the far end, the soldiers are pushed back along the
/// line one behind the other (not through the walker, not on each other), at least one of them
/// takes the engine's step-aside job 2, and no two figures share a cell at any tick.
#[test]
fn a_titan_walks_through_a_packed_group_of_own_units() {
    let mut w = world();
    corridor(&mut w);
    w.insert(1, titan(10, 20));
    // A packed column of the player's idle soldiers in the corridor: 13, 14, 15.
    for (n, x) in (13u16..=15).enumerate() {
        let mut soldier = figure(1, x, 20);
        soldier.countdown = 5000;
        w.insert(n as u16 + 2, soldier);
    }
    w.order_walk(1, Cell::new(17, 20), false);
    let mut aside = 0usize;
    let mut swapped = false;
    for _ in 0..400 {
        run(&mut w, 1);
        assert_eq!(
            shared_cell(&w),
            None,
            "two figures on one cell at tick {}",
            w.tick
        );
        swapped |= w
            .figures()
            .any(|(_, f)| f.has_flag(figure_flags::IS_SWAPPING));
        aside += w.figures().filter(|(_, f)| f.job.id == STEP_ASIDE).count();
    }
    assert!(swapped, "the walker never swapped with a soldier");
    assert!(aside > 0, "no soldier took the step-aside job (0x006E3A90)");
    assert_eq!(
        w.figure(1).map(|f| f.cell),
        Some(Cell::new(17, 20)),
        "the titan did not get through the column"
    );
    // Each soldier took the cell the walker left: the column stepped back one cell each.
    let mut cells: Vec<Cell> = w
        .figures()
        .filter(|(i, _)| *i != 1)
        .map(|(_, f)| f.cell)
        .collect();
    cells.sort_unstable();
    assert_eq!(
        cells,
        vec![Cell::new(12, 20), Cell::new(13, 20), Cell::new(14, 20)],
        "the soldiers did not step back along the column"
    );
}

/// The engine's step aside (0x007693A0 codes 16..23, FIG-JOB-T7): the idle soldier whose cell
/// the walker enters exchanges cells with the walker, takes job 2 with `walk_to` = its **new**
/// cell (the walker's old one) and stays in it for a step's time - T-001 measured 3..12 ticks -
/// before its kind's idle job runs again at that same cell (here job 42, a warrior's idle).
#[test]
fn a_pushed_soldier_steps_aside_for_a_step_and_then_idles_where_it_stood() {
    let mut w = world();
    corridor(&mut w);
    w.insert(1, titan(10, 20));
    let mut soldier = figure(1, 11, 20);
    soldier.countdown = 5000;
    w.insert(2, soldier);
    w.order_walk(1, Cell::new(15, 20), false);
    // The swap: the soldier takes the walker's old cell (10, 20) and job 2 toward it.
    let mut found = None;
    for _ in 0..120 {
        run(&mut w, 1);
        if let Some(f) = w.figure(2) {
            if f.job.id == STEP_ASIDE {
                found = Some((f.cell, f.job.walk_to, f.countdown));
            }
        }
        if found.is_some() {
            break;
        }
    }
    let (cell, walk_to, countdown) = found.expect("the soldier never took job 2");
    assert_eq!(
        cell,
        Cell::new(10, 20),
        "the soldier did not take the walker's old cell"
    );
    assert_eq!(
        walk_to,
        (cell.x, cell.y),
        "job 2 walks to the cell the swap gave it, not a further one"
    );
    assert!(
        countdown > 0,
        "the aside walk arms the step's time (T-001: 3..12 ticks)"
    );
    // A step's time later it is a warrior's idle again, on the same cell.
    run(&mut w, u32::from(countdown) + 40);
    let f = w.figure(2).expect("the soldier is still there");
    assert_eq!(f.job.id, JobId::WARRIOR_NOTHING, "kind 11 idles in 42");
    assert_eq!(f.cell, Cell::new(10, 20), "it stayed where the swap put it");
    assert_eq!(
        w.figure(1).map(|f| f.cell),
        Some(Cell::new(15, 20)),
        "the walker went on"
    );
}
