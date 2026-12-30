// SPDX-License-Identifier: GPL-3.0-or-later
//! Winterdeep (p107): the "Wundbrand" dwarf (npc 5840, `script/p107/n5840.lua`) is held by its own
//! platform script - `OnPlatformOneTimeEvent { HoldPosition{NpcId = self}, SetFreezeFlagTrue }`,
//! with the file's own comment "NpcId behaelt die Position bei auch bei Kaempfen" (the npc keeps
//! its position even in fights). SCRIPT-01-53: the engine's handler (0x006FC8AE) empties the base
//! point (0x006CF120 into 0x006B67C0) instead of writing the cell the figure stands on, dispatches
//! job 3 (the kind's own default job, 0x006DF980) and clears bits 0x88 of the AI byte (+510) when
//! `FreeWill` is 0 (`GdsActions.lua:1001`: "Wenn das FreeWill Flag TRUE ist wird HoldPosition
//! wieder aufgehoben"). Skips when the install or the corpus is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use sf_game::{GridPlanner, JobId, World};
use sf_scriptapi::ScriptApi;

struct Run {
    world: World,
    api: ScriptApi,
}

fn start() -> Option<Run> {
    let install = common::install_root()?;
    let map = common::corpus_map("map/campaign2/P107_Winterdeep.map")?;
    let doc = sf_map::MapDocument::load(&map).ok()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
    let grid = sf_game::MapGrid::from_map_with(&doc, Some(&footprints)).ok()?;
    let units = Arc::new(sf_game::units::UnitCatalog::from_database(&db));
    let mut world = World::new(grid, common::job_table(&install));
    world.set_battle_rules(common::battle_rules(&install)?);
    world.platform = 107;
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
    let mut api = ScriptApi::new(&install, 107).expect("script host");
    api.load(&sf_scriptapi::loader::figures_of(&world));
    Some(Run { world, api })
}

/// The dwarf is held: its base point is empty (the give-up 0x006F471A has no post to walk home
/// to) and the FreeWill bits 0x88 of its AI byte are clear. Fails before SCRIPT-01-53: the host
/// wrote the dwarf's own cell into the base point.
#[test]
fn the_wundbrand_dwarf_is_held_by_its_platform_script() {
    let Some(mut run) = start() else {
        eprintln!("skipped: install or corpus not found");
        return;
    };
    let Some(dwarf) = run.world.find_npc(5840) else {
        panic!("npc 5840 is not on p107");
    };
    // The state a previous `HoldPosition{FreeWill = TRUE}` leaves (the cutscene n32493_CutsceneKaiser
    // lifts and re-sets it on 9906): the AI byte's free-will bits set. The action must clear them.
    run.world.figure_mut(dwarf).unwrap().ai_flags |= 0x88;
    let cell = run.world.figure(dwarf).unwrap().cell;
    assert_ne!(
        run.world.figure(dwarf).unwrap().destination,
        sf_game::Cell::default(),
        "a placed figure carries a base point before the script runs"
    );
    let mut fired = None;
    for _ in 0..60u64 {
        run.world.step(&mut GridPlanner);
        run.api.pump(&mut run.world);
        if run.world.figure(dwarf).unwrap().destination == sf_game::Cell::default() {
            fired = Some(run.world.tick);
            break;
        }
    }
    let tick = fired.expect("the platform's one-time event never held npc 5840");
    let f = run.world.figure(dwarf).unwrap();
    assert_eq!(
        f.destination,
        sf_game::Cell::default(),
        "tick {tick}: the base point must be emptied, not set to the cell it stands on ({cell:?})"
    );
    assert_eq!(
        f.ai_flags & 0x88,
        0,
        "tick {tick}: FreeWill FALSE clears the free-will bits of the AI byte"
    );
    assert_eq!(
        f.job.id,
        JobId::WARRIOR_NOTHING,
        "tick {tick}: job 3 goes through the kind's dispatch (kinds 9-12 -> job 42)"
    );
    // It stays held: nothing takes the base point back over the next 200 ticks.
    for _ in 0..200u64 {
        run.world.step(&mut GridPlanner);
        run.api.pump(&mut run.world);
    }
    let f = run.world.figure(dwarf).unwrap();
    assert_eq!(f.destination, sf_game::Cell::default());
    assert_eq!(f.ai_flags & 0x88, 0);
}

/// `0x006F98A2`, the validity test in front of HoldPosition: a free slot, a dead or reserved
/// figure and a summoned pet (kind 12) are left as they were; the other figure is held.
#[test]
fn hold_position_skips_free_dead_reserved_and_pet_figures() {
    use sf_game::figure::figure_flags;
    use sf_game::{Cell, Figure, JobTable, MapGrid};
    let make = |owner: u16, flags: u32, task: u8| {
        let mut w = World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
        let mut f = Figure {
            owner,
            cell: Cell::new(3, 3),
            destination: Cell::new(4, 4),
            ai_flags: 0x88,
            flags,
            ..Figure::default()
        };
        f.job.task = task;
        w.insert(1, f);
        w
    };
    for (owner, flags, task, why) in [
        (0xFFFFu16, 0u32, 11u8, "a free slot"),
        (1, figure_flags::DEAD, 11, "a dead figure"),
        (1, figure_flags::RESERVED_ONLY, 11, "a reserved figure"),
        (1, 0, sf_game::figure::KIND_PET, "a pet"),
    ] {
        let mut w = make(owner, flags, task);
        sf_scriptapi::figures::hold_position(&mut w, 1, false);
        let f = w.figure(1).unwrap();
        assert_eq!(
            f.destination,
            Cell::new(4, 4),
            "{why}: the base point stays"
        );
        assert_eq!(f.ai_flags, 0x88, "{why}: the AI byte stays");
    }
    let mut w = make(1, 0, 11);
    sf_scriptapi::figures::hold_position(&mut w, 1, false);
    let f = w.figure(1).unwrap();
    assert_eq!(f.destination, Cell::default(), "the held figure stands");
    assert_eq!(f.ai_flags & 0x88, 0, "FreeWill FALSE clears the bits");
}
