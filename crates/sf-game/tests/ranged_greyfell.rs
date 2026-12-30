// SPDX-License-Identifier: GPL-3.0-or-later
//! The shot chain on Greyfell with the real data (COMBAT-01-09/-10): the hero with the hunters'
//! bow shoots a monster from afar; a monster archer shoots the hero; the numbers come from the
//! item, the unit and the race tables.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use common::{corpus_map, greyfell_grid, install_root, job_table};
use sf_game::handlers::GameEvent;
use sf_game::ranged::{AIM, RECOVER};
use sf_game::units::{UnitCatalog, RANGED_SLOT};
use sf_game::{AvatarChoice, BattleRules, Cell, GridPlanner, JobId, StarterKit, World};

/// The hunters' bow (RTS-01-19): ranged 5..10, range 2..10.
const BOW: u16 = 1402;

fn greyfell() -> Option<(World, Arc<UnitCatalog>)> {
    let (grid, install, map) = (
        greyfell_grid()?,
        install_root()?,
        corpus_map("map/campaign/000_Greyfell.map")?,
    );
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let units = Arc::new(UnitCatalog::from_database(&db));
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let mut world = World::new(grid, job_table(&install));
    world.set_battle_rules(BattleRules::from_database(&db));
    world.units = Some(units.clone());
    // The real spell table: its row 1 must not make the attack order a cast (the order's
    // action sub-type is 1, a spell id only for action types below 10000).
    world.handlers.spells = sf_game::spells::SpellCatalog::from_database(&db);
    world.populate_from_map(&doc, &units);
    Some((world, units))
}

fn add_hero(world: &mut World, units: &UnitCatalog, at: Cell) -> u16 {
    let mut hero = units.build_avatar(&AvatarChoice::default(), &StarterKit::default(), at);
    hero.cell = at;
    hero.destination = at;
    hero.owner = 1;
    let slot = world.free_slot().unwrap();
    world.insert(slot, hero);
    world.start_idle(slot);
    slot
}

#[test]
fn the_hero_with_a_bow_shoots_from_the_edge_of_its_reach() {
    let Some((mut world, units)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    // The first deer of the map stands at (242, 220); the hero eight cells from it.
    let prey = world
        .figures()
        .find(|(_, f)| f.unit_id == 1082)
        .map(|(i, _)| i)
        .expect("unit 1082 on Greyfell");
    let at = world.figure(prey).unwrap().cell;
    // Beyond its hearing the wolf notices the hero only in its line of sight (AI-01-21): the
    // hero stands eight cells off where the wolf sees it.
    let race = world.figure(prey).unwrap().race;
    let vis = world
        .battle
        .as_ref()
        .unwrap()
        .vis_range(race, world.daylight());
    let field = world.sight_field(at, u16::from(vis), 0, sf_game::ai::EYE);
    let spot = [
        (-3, -7),
        (3, -7),
        (-7, -3),
        (7, -3),
        (-7, 3),
        (7, 3),
        (-3, 7),
        (3, 7),
    ]
    .into_iter()
    .map(|(dx, dy): (i32, i32)| {
        Cell::new((i32::from(at.x) + dx) as u16, (i32::from(at.y) + dy) as u16)
    })
    .find(|c| field.sees(*c))
    .expect("a spot the wolf sees");
    let hero = add_hero(&mut world, &units, spot);
    {
        let h = world.figure_mut(hero).unwrap();
        units.equip(h, RANGED_SLOT as u8, BOW);
        assert!(h.shoots, "the hunters' bow gives the hero a shot");
        assert_eq!((h.ranged.min_range, h.ranged.max_range), (2, 10));
    }
    // The wolf's other enemies about leave: it hates everyone it notices alike, and between two
    // the score's random factor decides (0x0075C5C1), so it might run at one of them instead.
    let rivals: Vec<u16> = world
        .figures()
        .filter(|(i, f)| *i != hero && *i != prey && world.enemies(world.figure(prey).unwrap(), f))
        .map(|(i, _)| i)
        .collect();
    for rival in rivals {
        world.vanish(rival);
    }
    world.order_attack(hero, prey);
    let mut planner = GridPlanner;
    let mut shots = Vec::new();
    let mut aim_at = None;
    let mut blow_at = None;
    for _ in 0..120 {
        world.step(&mut planner);
        let h = world.figure(hero).unwrap();
        if h.job.id == AIM && aim_at.is_none() {
            aim_at = Some(world.tick);
        }
        if h.job.id == JobId::HIT_TARGET && blow_at.is_none() {
            blow_at = Some(world.tick);
        }
        for e in world.take_events() {
            if let GameEvent::Shot { .. } = e {
                shots.push(world.tick);
            }
        }
    }
    // The hero did not walk: the monster was already in the bow's reach (8 cells, 2..10).
    assert_eq!(aim_at, Some(1), "the aim starts in the first pass");
    // The release comes after the aim cycle: 13 ticks of J40 * 100 / 100 at race 0.
    assert_eq!(shots.first(), Some(&14), "shots {shots:?}");
    // The cycle of one shot: aim 13 plus recovery 7.
    assert_eq!(shots.get(1), Some(&34), "shots {shots:?}");
    // The deer ran at the hero; once it stood beside it (engine distance 1 < 2) the ordered attack
    // went on with the blow, not the shot.
    assert!(
        blow_at.is_some_and(|t| t > 34),
        "the blow starts at {blow_at:?}"
    );
    // The arrows hurt it.
    assert!(world.figure(prey).unwrap().stats.life.used > 0);
    let h = world.figure(hero).unwrap();
    assert_eq!(h.job.id, JobId::HIT_TARGET);
    let _ = (AIM, RECOVER);
}
