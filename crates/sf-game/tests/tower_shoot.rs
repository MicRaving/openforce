// SPDX-License-Identifier: GPL-3.0-or-later
//! A built tower shoots an enemy in reach (RTS-01-40, SPELL-01 "Tower Arrow", FIG-JOB 142): its
//! crew's reach is the arrow's range (15, trace T-001), the sight pass lets it see the monster,
//! the battle AI casts the arrow at it, and the shot records no cast cue (PreCast 0x006EC750).
//! Headless, Greyfell (`SPELLFORCE_INSTALL` / `SPELLFORCE_CORPUS`); skips when either is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use common::{greyfell_grid, install_root, job_table};
use sf_game::effects::{kind::SPELL_CAST, EffectAt};
use sf_game::footprint::FootprintCatalog;
use sf_game::rts::construction::tower_unit;
use sf_game::rts::{RtsCatalog, RtsState};
use sf_game::units::UnitCatalog;
use sf_game::{BattleRules, Cell, GridPlanner, World};

/// A wolf (a monster, owner 0) six cells from the tower.
const WOLF: u16 = 750;

struct Scene {
    world: World,
    units: Arc<UnitCatalog>,
    doc: sf_map::MapDocument,
}

fn greyfell() -> Option<Scene> {
    let grid = greyfell_grid()?;
    let install = install_root()?;
    let map = common::corpus_map("map/campaign/000_Greyfell.map")?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let units = Arc::new(UnitCatalog::from_database(&db));
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let mut world = World::new(grid, job_table(&install));
    world.handlers.spells = sf_game::spells::SpellCatalog::from_database(&db);
    world.set_battle_rules(BattleRules::from_database(&db));
    world.units = Some(units.clone());
    world.populate_from_map(&doc, &units);
    world.rts = RtsState::from_map(
        &doc,
        Some(Arc::new(RtsCatalog::from_database(&db))),
        Some(Arc::new(FootprintCatalog::from_database(&db))),
        60,
    );
    Some(Scene { world, units, doc })
}

#[test]
fn a_built_tower_shoots_an_enemy_in_reach_without_a_cast_cue() {
    let Some(Scene {
        mut world, units, ..
    }) = greyfell()
    else {
        println!("skip: install or corpus absent");
        return;
    };
    let stock = world.rts.stocks.get_mut(1);
    for g in 0..8u8 {
        stock.add(sf_game::rts::goods::side_of_race(1), g, 100_000);
    }
    let tower = world
        .place_building(1, 13, Cell::new(180, 286), 0, &[])
        .unwrap();
    world.complete_building(tower);
    let shooter = world
        .tower_crew(tower)
        .expect("the completed tower has its crew");
    assert_eq!(world.figure(shooter).unwrap().unit_id, 833);
    assert_eq!(
        (
            world.figure(shooter).unwrap().range_min,
            world.figure(shooter).unwrap().range_max
        ),
        (0, 15),
        "the crew's reach is the arrow's range (trace T-001)"
    );

    let wolf = units
        .build_figure(WOLF, Cell::new(186, 286), 0, 0)
        .expect("the wolf unit");
    let slot = world.free_slot().unwrap();
    world.insert(slot, wolf);
    let hurt_from = world.figure(slot).unwrap().stats.life.used;

    // Other casters on the map (Greyfell's healers) record cues of their own; count the cues
    // whose source is the tower's shooter.
    let mut planner = GridPlanner;
    let mut cues = 0;
    // The owner's "crossbow shooters on towers move on their own": the crew must stand on the
    // tower the whole time it fires - its cell never leaves the building's.
    let tower_cell = world.rts.records[&tower].cell;
    let mut drifted = None;
    for _ in 0..300 {
        world.step(&mut planner);
        cues += world
            .visual_effects
            .iter()
            .filter(|(_, e)| e.kind == SPELL_CAST && e.source == EffectAt::Figure(shooter))
            .count();
        let cell = world.figure(shooter).map(|f| f.cell);
        if cell != Some(tower_cell) {
            drifted = cell;
        }
    }
    let hurt = world
        .figure(slot)
        .is_none_or(|f| f.stats.life.used != hurt_from);
    assert!(hurt, "the tower's arrows reach the wolf six cells away");
    assert_eq!(cues, 0, "a tower's shot records no spell cast cue");
    assert_eq!(
        drifted, None,
        "the shooter's cell never leaves the tower (it stands on it, {tower_cell:?})"
    );
}

#[test]
fn a_map_tower_has_its_crew_from_the_first_tick() {
    let Some(Scene { mut world, doc, .. }) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let catalog = Arc::new(RtsCatalog::from_database(
        &sf_data::Database::load(&install_root().unwrap().join("data").join("GameData.cff"))
            .unwrap(),
    ));
    let footprints = Arc::new(FootprintCatalog::from_database(
        &sf_data::Database::load(&install_root().unwrap().join("data").join("GameData.cff"))
            .unwrap(),
    ));
    world.init_rts(&doc, Some(catalog), Some(footprints));
    let towers: Vec<u16> = world
        .rts
        .records
        .iter()
        .filter(|(_, r)| r.flags & 1 != 0 && tower_unit(r.kind).is_some())
        .map(|(i, _)| *i)
        .collect();
    for tower in towers {
        assert!(
            world.tower_crew(tower).is_some(),
            "a complete map tower stands with its crew"
        );
    }
}
