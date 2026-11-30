// SPDX-License-Identifier: GPL-3.0-or-later
//! G1-NEW-5 (W-F7 session `bow1`, Mirraw Thur): the hero at (34,154) "ordered at a hostile at
//! (58,153) did not move". The session's log shows the last click was no attack at all: the
//! figure stood in the fog, so the click picked the ground and the order was `walk to (58, 154)`,
//! and (58,154) is a blocked cell (path bits 0, sector 0). A walk onto a blocked cell is refused
//! as the engine does (PATH-01 `NO_WAY_TO_TARGET`, `tests/walk_recovery.rs`), so the hero stood.
//! This pins both halves: the attack order on that far hostile walks the hero there (a bow in
//! hand too), and the blocked-cell walk leaves the hero idle with the failure flag.
//! Corpus test: skips without the install or the corpus.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use common::{corpus_map, install_root, job_table};
use sf_game::figure::figure_flags;
use sf_game::path::heuristic;
use sf_game::units::{UnitCatalog, RANGED_SLOT};
use sf_game::{
    AvatarChoice, BattleRules, Cell, GridPlanner, JobId, MapGrid, Order, OrderMode, StarterKit,
    World,
};

/// The hunters' bow (RTS-01-19): range 2..10.
const BOW: u16 = 1402;
const HERO_AT: Cell = Cell::new(34, 154);

fn mirraw() -> Option<(World, u16)> {
    let (install, map) = (
        install_root()?,
        corpus_map("map/campaign2/P101_Mirraw_Thur.map")?,
    );
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let catalog = Arc::new(UnitCatalog::from_database(&db));
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).unwrap();
    let mut world = World::new(grid, job_table(&install));
    world.set_battle_rules(BattleRules::from_database(&db));
    world.units = Some(catalog.clone());
    world.handlers.spells = sf_game::spells::SpellCatalog::from_database(&db);
    world.populate_from_map(&doc, &catalog);
    let mut hero = catalog.build_avatar(&AvatarChoice::default(), &StarterKit::default(), HERO_AT);
    hero.cell = HERO_AT;
    hero.destination = HERO_AT;
    hero.owner = 1;
    catalog.equip(&mut hero, RANGED_SLOT as u8, BOW);
    let slot = world.free_slot().unwrap();
    world.insert(slot, hero);
    world.start_idle(slot);
    Some((world, slot))
}

/// The hostile the session aimed at: unit 689 of clan 5, at (58,153).
fn far_hostile(world: &World) -> u16 {
    world
        .figures()
        .find(|(_, f)| !f.is_free() && f.unit_id == 689 && f.cell == Cell::new(58, 153))
        .map(|(i, _)| i)
        .expect("unit 689 stands at (58,153)")
}

#[test]
fn an_attack_order_on_a_far_hostile_walks_the_hero_there() {
    let Some((mut world, hero)) = mirraw() else {
        eprintln!("skipped: install or corpus absent");
        return;
    };
    let target = far_hostile(&world);
    assert!(heuristic(HERO_AT, world.figure(target).unwrap().cell) >= 20);
    assert!(world.issue(
        hero,
        Order::Attack {
            target,
            all: false,
            forced: false,
        },
        OrderMode::Now,
    ));
    for _ in 0..200 {
        world.step(&mut GridPlanner);
    }
    let f = world.figure(hero).unwrap();
    assert_eq!(f.job.id, JobId::MANUAL_WALK_TO_TARGET, "{:?}", f.job);
    assert!(
        heuristic(f.cell, HERO_AT) >= 20,
        "the hero walked toward it: {:?}",
        f.cell
    );
}

#[test]
fn a_walk_onto_the_blocked_cell_beside_it_leaves_the_hero_standing() {
    let Some((mut world, hero)) = mirraw() else {
        eprintln!("skipped: install or corpus absent");
        return;
    };
    let blocked = Cell::new(58, 154);
    assert_eq!(world.grid.cell(blocked).map(|c| c.path_bits), Some(0));
    assert!(world.issue(
        hero,
        Order::Walk {
            to: blocked,
            run: true
        },
        OrderMode::Now
    ));
    // The plan refuses the blocked cell at once (PATH-01 `NO_WAY_TO_TARGET`, world.rs's NoWay
    // arm): the flag is read as soon as it is raised, because the engine's idle check may then
    // start a fight without walking (COMBAT-01-37) and a new job clears it.
    let mut refused = false;
    for _ in 0..10 {
        world.step(&mut GridPlanner);
        refused |= world
            .figure(hero)
            .is_some_and(|f| f.has_flag(figure_flags::NO_WAY_TO_TARGET));
    }
    assert!(refused, "the blocked cell is refused and flagged (PATH-01)");
    for _ in 0..190 {
        world.step(&mut GridPlanner);
    }
    let f = world.figure(hero).unwrap();
    assert_eq!(
        f.cell, HERO_AT,
        "the refused walk leaves the hero where it stood"
    );
    // The hero holds no walk job: the blocked cell was refused (PATH-01 `NO_WAY_TO_TARGET`). It is
    // not idle in job 42, and that is the engine's own rule: a fresh world's avatar is the engine's
    // avatar (auto-attack mode 0, COMBAT-01-37), whose idle check now answers an enemy inside its
    // own reach - job 40 here, at the map's creature beside it. Before AUTO-DEF (owner 2026-11-24)
    // mode 0 switched the whole check off, which is the state this assertion was written in.
    assert!(
        !matches!(
            f.job.id,
            JobId::MANUAL_WALK_TO_TARGET | JobId::WALK_TO_BASE_POINT | JobId::GOTO
        ),
        "the refused walk left no walk job: {:?}",
        f.job
    );
}
