// SPDX-License-Identifier: GPL-3.0-or-later
//! Raven Pass (p207): `PlayerUnitExists` (CGdsRTSUnitExists) decides the attacker bands of the
//! second fortress - `script/P207/n10907_Zweite_Festung_Halten_Truppe01_Anfuehrer.lua` starts the
//! 70-and-more band only at `PlayerUnitExists{UnitId = 0, Amount = 70, NoWorkers = TRUE}`, the
//! 20..39 band at 20, and so on. SCRIPT-02-22: the engine's evaluate (0x008E9AF0) never counts
//! the hero-like kinds 9 (hero) and 10 (avatar) and, with `NoWorkers`, only kinds 9..=12 (a
//! worker, kind 2, is left out); the host counted every owned figure. Skips when the install or
//! the corpus is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use sf_game::{Cell, GridPlanner, World};
use sf_scriptapi::ScriptApi;

const BAND_FLAG: &str = "gfg_P207_Zweite_Festung_Angreifer_Gespawnt";

struct Run {
    world: World,
    api: ScriptApi,
}

fn start() -> Option<Run> {
    let install = common::install_root()?;
    let map = common::corpus_map("map/campaign3/P207_Raven_Pass.map")?;
    let doc = sf_map::MapDocument::load(&map).ok()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
    let grid = sf_game::MapGrid::from_map_with(&doc, Some(&footprints)).ok()?;
    let units = Arc::new(sf_game::units::UnitCatalog::from_database(&db));
    let mut world = World::new(grid, common::job_table(&install));
    world.set_battle_rules(common::battle_rules(&install)?);
    world.platform = 207;
    world.place_campaign_objects(&doc);
    world.buildings = sf_game::buildings::Buildings::from_map(&doc);
    world.populate_from_map(&doc, &units);
    let at = sf_game::campaign_start_cell(&doc, world.grid.size())?;
    let mut hero = units.build_avatar(
        &sf_game::AvatarChoice::default(),
        &sf_game::StarterKit::default(),
        at,
    );
    hero.cell = at;
    hero.destination = at;
    let avatar = world.free_slot()?;
    world.insert(avatar, hero);
    world.start_idle(avatar);
    world.units = Some(units);
    let mut api = ScriptApi::new(&install, 207).expect("script host");
    api.load(&sf_scriptapi::loader::figures_of(&world));
    Some(Run { world, api })
}

/// Spawn `n` player figures with the given kind byte and unit id. The kind is set by hand for the
/// worker case (a unit-table figure is born with 11, COMBAT-01-32; the engine's creation writes 2
/// for a worker), which is what the condition reads.
fn spawn(run: &mut Run, n: usize, kind: u8, unit: u16) {
    let mut spawned = 0;
    let side = run.world.grid.size();
    'outer: for y in (8..side.saturating_sub(8)).step_by(3) {
        for x in (8..side.saturating_sub(8)).step_by(3) {
            if spawned == n {
                break 'outer;
            }
            let Some(cell) = run.world.spawn_cell(Cell::new(x, y), &[]) else {
                continue;
            };
            if let Some(slot) = run.world.spawn_figure(unit, cell, 1) {
                if let Some(f) = run.world.figure_mut(slot) {
                    f.job.task = kind;
                }
                spawned += 1;
            }
        }
    }
    assert_eq!(spawned, n, "every setup figure must be placed");
}

#[test]
fn the_attacker_band_counts_units_and_not_workers() {
    let Some(mut run) = start() else {
        eprintln!("skipped: install or corpus not found");
        return;
    };
    // A unit id the map's own figures carry, so the spawn builds a real figure.
    let unit = run
        .world
        .figures()
        .find(|(_, f)| !f.is_free() && f.unit_id != 0)
        .map(|(_, f)| f.unit_id)
        .expect("a unit-table figure on p207");
    // 18 units and 60 workers: the engine counts 18, so no band of n10907 is reached (the lowest
    // is 20). The host counted 78 before SCRIPT-02-22 and started the 70-and-more band.
    spawn(&mut run, 18, sf_game::figure::KIND_UNIT, unit);
    spawn(&mut run, 60, 2, unit);
    // The n0 event that stamps `g_p207_defend_second_base` is a monument capture away; the band's
    // own timer (60 ticks) is the only prerequisite set here (the item is the count, not the timer).
    run.api.set_global_flag("gtg_p207_defend_second_base", true);
    for _ in 0..900u64 {
        run.world.step(&mut GridPlanner);
        run.api.pump(&mut run.world);
    }
    assert_eq!(
        run.api.global_flag(BAND_FLAG).unwrap_or(0),
        0,
        "18 units and 60 workers are not 70 units: no attacker band may start"
    );
    // The positive control: 60 more real units reach the 70 band.
    spawn(&mut run, 60, sf_game::figure::KIND_UNIT, unit);
    let mut fired = None;
    for _ in 0..900u64 {
        run.world.step(&mut GridPlanner);
        run.api.pump(&mut run.world);
        if run.api.global_flag(BAND_FLAG) == Some(1) {
            fired = Some(run.world.tick);
            break;
        }
    }
    assert!(
        fired.is_some(),
        "78 units must reach the 70-and-more band (`{BAND_FLAG}`)"
    );
}
