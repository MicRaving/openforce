// SPDX-License-Identifier: GPL-3.0-or-later
//! Building repair, upgrades and the dwarves' third (RTS-01-36..-38), headless on Greyfell.
//!
//! Repair: 0x006E4020's damaged branch with the per-race cost 0x006def20. Upgrades: chunk 2036
//! with command 0xFA6 (0x00726f40 / 0x00726980), the countdown 0x006daef0, the completion
//! 0x006d8c50 and the spawners 0x006f6dc9 (titan) and 0x006f6781 (swarm). The dwarves' third:
//! 0x006D6D80's gate on upgrade 0x12.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use common::{corpus_map, greyfell_grid, install_root, job_table};
use sf_game::footprint::FootprintCatalog;
use sf_game::rts::goods::side_of_race;
use sf_game::rts::upgrades::{dwarf_third, repair_amount, UpgradeError};
use sf_game::rts::{good, ProductionItem, RtsCatalog, RtsState, Stock};
use sf_game::units::UnitCatalog;
use sf_game::{AvatarChoice, BattleRules, Cell, GridPlanner, JobId, StarterKit, World};

const MONUMENT: Cell = Cell::new(194, 293);

fn greyfell() -> Option<World> {
    greyfell_at(AvatarChoice::default().level)
}

/// Greyfell with the player's figure made from a hero choice at `level` (the hero's recorded
/// level, [`AvatarChoice::level`]: 1 for a new character, the saved level for an imported one).
fn greyfell_at(level: u8) -> Option<World> {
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
    world.populate_from_map(&doc, &units);
    world.rts = RtsState::from_map(
        &doc,
        Some(Arc::new(RtsCatalog::from_database(&db))),
        Some(Arc::new(FootprintCatalog::from_database(&db))),
        60,
    );
    let at = Cell::new(193, 285);
    let choice = AvatarChoice {
        level,
        ..AvatarChoice::default()
    };
    let mut hero = units.build_avatar(&choice, &StarterKit::default(), at);
    hero.cell = at;
    hero.destination = at;
    hero.owner = 1;
    let slot = world.free_slot().unwrap();
    world.insert(slot, hero);
    world.start_idle(slot);
    Some(world)
}

fn run(world: &mut World, ticks: u64) {
    for _ in 0..ticks {
        world.step(&mut GridPlanner);
    }
}

/// Claim the monument and bring out `n` workers.
fn workers(world: &mut World, n: usize) -> Vec<u16> {
    let monument = world.rts.monument_at(MONUMENT).unwrap();
    world.claim_monument(1, monument).unwrap();
    let mut out = Vec::new();
    for _ in 0..n {
        out.push(
            world
                .queue_production(1, monument, ProductionItem::Worker)
                .unwrap(),
        );
    }
    run(world, 40 * n as u64 + 60);
    out
}

/// A complete building of `kind` for player 1 on the free site nearest `near` (its cost given,
/// fast-build). `require` names the buildings that must stand first (the headquarters trio).
fn building_with(world: &mut World, kind: u8, near: Cell, require: &[u8]) -> u16 {
    for r in require {
        building_with(world, *r, near, &[]);
    }
    world.rts.fast_build = true;
    let def = world.rts.catalog.as_ref().unwrap().buildings[&kind].clone();
    for (g, n) in &def.cost {
        world.rts.stocks.get_mut(1).add(
            sf_game::rts::goods::side_of_race(def.race),
            *g,
            u32::from(*n),
        );
    }
    for r in 0..40u16 {
        for dy in 0..=2 * r {
            for dx in 0..=2 * r {
                let at = Cell::new(near.x + dx - r, near.y + dy - r);
                if world.site_free(kind, at, 0) {
                    let b = world.place_building(1, kind, at, 0, &[]).unwrap();
                    world.complete_building(b);
                    return b;
                }
            }
        }
    }
    panic!("no site for building {kind} near {near:?}");
}

fn building(world: &mut World, kind: u8, near: Cell) -> u16 {
    building_with(world, kind, near, &[])
}

/// The human large headquarters (the titan's building), trio 2 / 1 / 3.
fn large_hq(world: &mut World, near: Cell) -> u16 {
    building_with(world, 3, near, &[2, 1])
}

/// `(wood, stone)` of player 1's light bank.
fn wood_stone(world: &World) -> (u32, u32) {
    let s = world.rts.stocks.get(1);
    (s.amount(0, good::WOOD), s.amount(0, good::STONE))
}

#[test]
fn a_builder_repairs_a_damaged_hut_every_fourth_stroke() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let crew = workers(&mut world, 1);
    let hut = building(&mut world, 4, Cell::new(200, 280));
    // Damage the hut and pay the worker's first repair costs.
    world.rts.records.get_mut(&hut).unwrap().health = 30;
    let (wood, stone) = (200, 200);
    world.rts.stocks.get_mut(1).add(0, good::WOOD, wood);
    world.rts.stocks.get_mut(1).add(0, good::STONE, stone);
    let (w0, s0) = wood_stone(&world);
    world.order_repair(&crew, hut);
    // The walk out (about sixty ticks) plus the strokes: 200 ticks cover several payments.
    run(&mut world, 200);
    let rec = world.rts.records.get(&hut).unwrap();
    assert!(rec.health > 30, "the hut gained life");
    let (w1, s1) = wood_stone(&world);
    assert!(w0 - w1 >= 1, "wood paid");
    assert!(s0 - s1 >= 1, "stone paid");
}

#[test]
fn the_repair_cost_follows_the_building_s_race() {
    assert_eq!(
        sf_game::rts::upgrades::repair_cost(1),
        &[(good::WOOD, 1), (good::STONE, 1)]
    );
    assert_eq!(
        sf_game::rts::upgrades::repair_cost(4),
        &[(good::WOOD, 1), (good::STONE, 1)]
    );
    assert_eq!(sf_game::rts::upgrades::repair_cost(2), &[(good::STONE, 2)]);
    assert_eq!(sf_game::rts::upgrades::repair_cost(6), &[(good::STONE, 2)]);
    assert_eq!(sf_game::rts::upgrades::repair_cost(3), &[(good::WOOD, 2)]);
    assert_eq!(sf_game::rts::upgrades::repair_cost(5), &[(good::WOOD, 2)]);
    assert_eq!(repair_amount(100), 2);
    assert_eq!(repair_amount(1390), 28);
    assert_eq!(dwarf_third(300), 100);
    assert_eq!(dwarf_third(3), 1);
}

#[test]
fn a_repair_without_the_goods_leaves_the_builder_idle() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let crew = workers(&mut world, 1);
    let hut = building(&mut world, 4, Cell::new(200, 280));
    world.rts.records.get_mut(&hut).unwrap().health = 10;
    world.order_repair(&crew, hut);
    // No wood or stone anywhere: the builder stops at the first payment (the fifth stroke
    // after the walk out).
    run(&mut world, 200);
    let job = world.figure(crew[0]).unwrap().job.id.0;
    assert!(matches!(job, 1 | 2), "the builder idled, job {job}");
    // The engine adds the fourth stroke's life before it checks the cost (0x006E4020's
    // damaged branch runs ahead of 0x006def20's check in the same invocation), so the
    // first payment of 2 went through without goods and the builder then stopped.
    let rec = world.rts.records.get(&hut).unwrap();
    assert_eq!(rec.health, 12, "one unpaid repair, then none");
}

#[test]
fn the_titan_is_bought_at_the_large_headquarters_and_spawns() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let hq = large_hq(&mut world, Cell::new(210, 270));
    let db_titan = world.rts.catalog.as_ref().unwrap().upgrades[&1].clone();
    assert_eq!(db_titan.building, 3, "the human titan sits at the large HQ");
    assert_eq!(db_titan.ticks(), 1200, "120000 ms is 1200 ticks");
    // Refusals first: wrong building (the small HQ 2), then missing goods.
    let small = world
        .rts
        .records
        .iter()
        .find(|(_, r)| r.owner == 1 && r.kind == 2)
        .map(|(i, _)| *i)
        .unwrap();
    assert_eq!(
        world.activate_upgrade(1, small, 1),
        Err(UpgradeError::WrongBuilding)
    );
    assert_eq!(
        world.activate_upgrade(1, hq, 1),
        Err(UpgradeError::MissingGoods)
    );
    for (g, n) in &db_titan.cost {
        world.rts.stocks.get_mut(1).add(0, *g, u32::from(*n));
    }
    let iron = world.rts.stocks.get(1).amount(0, good::IRON);
    world.activate_upgrade(1, hq, 1).unwrap();
    assert!(world.holds_upgrade(1, 1), "the id is pending");
    assert!(!world.has_upgrade(1, 1), "not learned while it runs");
    assert_eq!(
        world.activate_upgrade(1, hq, 1),
        Err(UpgradeError::Held),
        "a second purchase is refused while it runs"
    );
    assert!(
        world.rts.stocks.get(1).amount(0, good::IRON) < iron,
        "the goods were paid at the click"
    );
    let before = world
        .figures()
        .filter(|(_, f)| f.owner == 1 && matches!(f.unit_id, 1099 | 2284))
        .count();
    world.rts.take_events();
    // One tick short of the end, then the completing tick alone: the two count words are read
    // around the spawn, so no other figure's change over the countdown can move them.
    run(&mut world, db_titan.ticks() as u64 - 1);
    // RTS-01-37: the summon takes the level of the player's figure at the moment it is made.
    let avatar = world.avatar_of(1).expect("the player's figure");
    world.figure_mut(avatar).unwrap().level = 14;
    let army_before = world.army_count(1, 0);
    let workers_before = world.worker_count(1, 1);
    world.step(&mut GridPlanner);
    assert!(world.has_upgrade(1, 1), "learned when the countdown ends");
    // The tool box's event 0x2F (RTS-01-71): the completed upgrade is announced once.
    let done = world
        .rts
        .take_events()
        .into_iter()
        .filter(|e| {
            matches!(e, sf_game::rts::RtsEvent::UpgradeDone { player: 1, building, upgrade: 1 } if *building == hq)
        })
        .count();
    assert_eq!(done, 1, "one UpgradeDone for the titan");
    let after = world
        .figures()
        .filter(|(_, f)| f.owner == 1 && matches!(f.unit_id, 1099 | 2284))
        .count();
    assert_eq!(after, before + 1, "one titan stands by the headquarters");
    // RTS-01-108: the titan's spawn 0x006F6DC9 never calls the population add 0x00727F20, and the
    // add's titan test 0x006B3590 would skip it anyway: neither word takes it. Its kind is still
    // 11, the place step 0x00700C45's stamp, so `is_warrior` answers yes.
    assert_eq!(
        world.army_count(1, 0),
        army_before,
        "a summoned titan adds nothing to the side's army word"
    );
    assert_eq!(
        world.worker_count(1, 1),
        workers_before,
        "nor to the workers"
    );
    let titan_figure = world
        .figures()
        .find(|(_, f)| f.owner == 1 && matches!(f.unit_id, 1099 | 2284))
        .map(|(i, _)| i)
        .expect("the titan stands");
    assert_eq!(
        world.figure(titan_figure).unwrap().job.task,
        sf_game::figure::KIND_UNIT,
        "the created summon's kind survives spawn_summon (0x00700C45)"
    );
    assert!(
        world.is_warrior(titan_figure),
        "a kind-11 titan is a warrior for is_warrior"
    );
    // The base titan at level 14: its row armour * 90 % (its level's ArmorFactor, applied by
    // build_figure_at_level, FIG-JOB-47), then every base times (14 * 166 + 5000) / 10000
    // (0x006F6DC9, 0x00700C45).
    let titan = world.figure(titan_figure).unwrap();
    let units = world.units.clone().unwrap();
    let row = units
        .build_figure_at_level(titan.unit_id, 14, Cell::new(1, 1), 1, 0)
        .unwrap();
    let scaled = |v: u32| (v * (14 * 166 + 5000) / 10000) as u16;
    let armour = u32::from(row.stats.armor.base);
    assert_eq!(titan.level, 14);
    assert_eq!(titan.stats.armor.base, scaled(armour));
    let acbase = u32::from(units.unit(titan.unit_id).unwrap().armor_base);
    assert_eq!(armour, acbase * 90 / 100);
    assert_eq!(
        titan.stats.stamina.base,
        scaled(u32::from(row.stats.stamina.base))
    );
    assert_eq!(
        titan.stats.life.base,
        scaled(u32::from(row.stats.life.base))
    );
    assert!(titan.stats.life.base > 0);
}

/// RTS-01-37 (0x006F6DC9, 0x006793D0 -> 0x006792B0, 0x006DAEF0): the titan takes the level of
/// the player's figure when the countdown completes. Here the hero is made at level 14 from his
/// record ([`AvatarChoice::level`]), buys the titan and the world waits the whole countdown:
/// a count of `ProductionTime * 10 / 1000` ticks finishes on its T-th pass (0x006DAEF0 tests
/// below 2 before subtracting), so the titan stands at level 14.
#[test]
fn a_titan_from_a_hero_of_level_14_in_his_record_stands_at_14() {
    let Some(mut world) = greyfell_at(14) else {
        println!("skip: install or corpus absent");
        return;
    };
    let avatar = world.avatar_of(1).expect("the player's figure");
    assert_eq!(
        world.figure(avatar).unwrap().level,
        14,
        "the hero's record level"
    );
    let hq = large_hq(&mut world, Cell::new(210, 270));
    let titan = world.rts.catalog.as_ref().unwrap().upgrades[&1].clone();
    for (g, n) in &titan.cost {
        world.rts.stocks.get_mut(1).add(0, *g, u32::from(*n));
    }
    world.activate_upgrade(1, hq, 1).unwrap();
    run(&mut world, titan.ticks() as u64);
    assert!(
        world.has_upgrade(1, 1),
        "learned on the last countdown tick"
    );
    let f = world
        .figures()
        .find(|(_, f)| f.owner == 1 && f.unit_id == 1099)
        .map(|(_, f)| f.clone())
        .expect("the base titan stands");
    assert_eq!(f.level, 14, "0x006F6DC9 takes the hero's level at finish");
    assert!(f.stats.life.base > 0);
}

/// RTS-01-37 (0x006F6781, 0x006793D0 -> 0x006792B0, 0x006DAEF0): the swarm animals take the
/// level of the player's figure when the countdown completes. A hero made at level 14 from his
/// record buys the human swarm and the world waits the whole countdown: ten dogs, all level 14
/// (level 14 is below 31, so the 60 % cut does not apply yet).
#[test]
fn swarm_animals_from_a_hero_of_level_14_in_his_record_stand_at_14() {
    let Some(mut world) = greyfell_at(14) else {
        println!("skip: install or corpus absent");
        return;
    };
    let avatar = world.avatar_of(1).expect("the player's figure");
    assert_eq!(
        world.figure(avatar).unwrap().level,
        14,
        "the hero's record level"
    );
    // Building 200 is the humans' swarm hut; upgrade 40 is the humans' swarm.
    let hut = building(&mut world, 200, Cell::new(200, 280));
    let def = world.rts.catalog.as_ref().unwrap().upgrades[&40].clone();
    assert_eq!(def.building, 200);
    for (g, n) in &def.cost {
        world.rts.stocks.get_mut(1).add(0, *g, u32::from(*n));
    }
    world.activate_upgrade(1, hut, 40).unwrap();
    run(&mut world, def.ticks() as u64);
    let dogs: Vec<u8> = world
        .figures()
        .filter(|(_, f)| f.owner == 1 && f.unit_id == 2223)
        .map(|(_, f)| f.level)
        .collect();
    assert_eq!(dogs.len(), 10, "ten swarm dogs for an empty swarm");
    assert!(
        dogs.iter().all(|&level| level == 14),
        "every swarm animal stands at the hero's level 14: {dogs:?}"
    );
}

/// RTS-01-37 (0x006F7599, 0x006793D0 -> 0x006792B0, 0x006DAEF0): the building destructor takes
/// the level of the player's figure when the countdown completes. A hero made at level 14 from
/// his record buys the human destructor plan and the world waits the whole countdown: the
/// destructor stands at level 14.
#[test]
fn a_destructor_from_a_hero_of_level_14_in_his_record_stands_at_14() {
    let Some(mut world) = greyfell_at(14) else {
        println!("skip: install or corpus absent");
        return;
    };
    let avatar = world.avatar_of(1).expect("the player's figure");
    assert_eq!(
        world.figure(avatar).unwrap().level,
        14,
        "the hero's record level"
    );
    let cat = world.rts.catalog.clone().unwrap();
    let def = cat.upgrades[&49].clone();
    let hut_def = cat.buildings[&def.building].clone();
    assert_eq!(hut_def.race, 1, "49 is the humans' destructor plan");
    // The plan's hut needs the medium headquarters, which needs the small one.
    let (small, medium, _large) = cat.headquarters(hut_def.race).unwrap();
    let hut = building_with(
        &mut world,
        def.building,
        Cell::new(200, 280),
        &[small, medium],
    );
    let side = side_of_race(hut_def.race);
    for (g, n) in &def.cost {
        world.rts.stocks.get_mut(1).add(side, *g, u32::from(*n));
    }
    world.activate_upgrade(1, hut, 49).unwrap();
    run(&mut world, def.ticks() as u64);
    let f = world
        .figures()
        .find(|(_, f)| f.owner == 1 && f.unit_id == 2236)
        .map(|(_, f)| f.clone())
        .expect("the human destructor stands");
    assert_eq!(f.level, 14, "0x006F7599 takes the hero's level at finish");
    assert!(f.stats.life.base > 0);
}

/// RTS-01-37: the finished titan searches the engine's spiral, not the headquarters' own cell.
/// A packed group takes the earlier qualifying cells, so the titan must take the exact next one.
#[test]
fn a_finished_titan_takes_the_first_free_spiral_cell_beside_a_packed_group() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let hq = large_hq(&mut world, Cell::new(210, 270));
    let rec = world.rts.records.get(&hq).unwrap().clone();
    let centre = rec.cell;
    let sector = world.grid.sector(centre);
    // Keep the map's population out of the placement while the one completion tick runs.
    let existing: Vec<u16> = world.figures().map(|(i, _)| i).collect();
    for index in existing {
        let f = world.figure_mut(index).unwrap();
        f.job.id = JobId::NOTHING;
        f.countdown = 1000;
    }
    let held = world.occupants(u16::MAX);
    let candidates: Vec<Cell> = sf_game::spells::spiral()
        .iter()
        .take(4 * 20 * 21 + 1)
        .filter_map(|&(dx, dy)| {
            let x = i32::from(centre.x) + i32::from(dx);
            let y = i32::from(centre.y) + i32::from(dy);
            let (Ok(x), Ok(y)) = (u16::try_from(x), u16::try_from(y)) else {
                return None;
            };
            let cell = Cell::new(x, y);
            let state = world.grid.cell(cell)?;
            let open = state.path_bits != 0
                && state.sector == sector
                && state.flags
                    & (sf_game::map::cell_flags::FIGURE | sf_game::map::cell_flags::WORK)
                    == 0;
            (open && !held.contains_key(&cell)).then_some(cell)
        })
        .collect();
    const PACKED: usize = 18;
    assert!(candidates.len() > PACKED, "enough open cells around the HQ");
    let packed = &candidates[..PACKED];
    let expected = candidates[PACKED];
    for &cell in packed {
        let figure = world.spawn_figure(476, cell, 1).unwrap();
        let f = world.figure_mut(figure).unwrap();
        f.job.id = JobId::NOTHING;
        f.countdown = 1000;
    }

    let titan = world.rts.catalog.as_ref().unwrap().upgrades[&1].clone();
    for (g, n) in &titan.cost {
        world.rts.stocks.get_mut(1).add(0, *g, u32::from(*n));
    }
    world.activate_upgrade(1, hq, 1).unwrap();
    world.rts.upgrading.get_mut(&hq).unwrap().ticks = 1;
    world.step(&mut GridPlanner);

    let titan_figure = world
        .figures()
        .find(|(_, f)| f.owner == 1 && matches!(f.unit_id, 1099 | 2284))
        .map(|(i, _)| i)
        .expect("the finished upgrade creates the titan");
    assert_eq!(world.figure(titan_figure).unwrap().cell, expected);
    assert!(
        !packed.contains(&expected),
        "the titan does not share a cell"
    );
    assert!(
        world.figures().all(|(i, f)| {
            i == titan_figure
                || f.is_free()
                || f.has_flag(sf_game::figure::figure_flags::DEAD)
                || f.cell != expected
        }),
        "no live figure holds the titan's cell"
    );
    let footprint = world.rts.footprints.as_ref().unwrap();
    let on_footprint = footprint.buildings[&rec.kind]
        .mask(rec.angle)
        .cells()
        .any(|(dx, dy, _)| {
            i32::from(centre.x) + dx == i32::from(expected.x)
                && i32::from(centre.y) + dy == i32::from(expected.y)
        });
    assert!(!on_footprint, "the titan is outside the HQ footprint");
}

/// Every race's titan is paid in the two goods its own buildings gather (RTS-01-47: the 2036
/// columns +8/+10/+12/+14/+16/+18/+20 are spent as goods 1/2/7/19/18/4/5 by 0x00726f40). With
/// the columns rotated (the lenya column charged as moonsilver 4 and so on) five of the six
/// titans need a good their race never gathers, so this test fails before that fix.
#[test]
fn every_race_pays_its_titan_in_the_goods_its_own_economy_delivers() {
    // (race, titan upgrade id, the 2036 row's cost in the record's column order)
    type TitanCost = (u8, u16, &'static [(u8, u16)]);
    const EXPECTED: [TitanCost; 6] = [
        // 1 human: 500 iron + 300 aria (mine 14, shrine 16)
        (1, 1, &[(good::IRON, 500), (good::ARIA, 300)]),
        // 2 dwarf: 500 iron + 300 moonsilver (mine 49, moonsilver mine 51)
        (2, 13, &[(good::IRON, 500), (good::MOONSILVER, 300)]),
        // 3 elf: 700 wood + 300 lenya (woodcutter 28, shrine 27)
        (3, 7, &[(good::WOOD, 700), (good::LENYA, 300)]),
        // 4 troll: 700 wood + 300 stone (woodcutter 77, quarry 78)
        (4, 25, &[(good::WOOD, 700), (good::STONE, 300)]),
        // 5 orc: 400 iron + 400 lenya (mine 67, shrine 69)
        (5, 19, &[(good::IRON, 400), (good::LENYA, 400)]),
        // 6 dark elf: 300 aria + 300 moonsilver (shrine 99, moonsilver mine 89)
        (6, 31, &[(good::ARIA, 300), (good::MOONSILVER, 300)]),
    ];
    let mut bought = 0;
    for (race, upgrade, cost) in EXPECTED {
        let Some(mut world) = greyfell() else {
            println!("skip: install or corpus absent");
            return;
        };
        let cat = world.rts.catalog.clone().unwrap();
        let (small, medium, large) = cat.headquarters(race).unwrap();
        let def = cat.upgrades.get(&upgrade).cloned().unwrap();
        assert_eq!(
            def.building, large,
            "race {race}: the titan is sold at its large HQ"
        );
        assert_eq!(
            def.cost, cost,
            "race {race}: the 2036 columns are paid as goods 1/2/7/19/18/4/5"
        );
        let hq = building_with(&mut world, large, Cell::new(210, 270), &[small, medium]);
        // The bank holds the titan's cost and nothing else.
        let side = side_of_race(race);
        *world.rts.stocks.get_mut(1) = Stock::default();
        for &(g, n) in cost {
            world.rts.stocks.get_mut(1).add(side, g, u32::from(n));
        }
        let (first_good, first_amount) = cost[0];
        world
            .rts
            .stocks
            .get_mut(1)
            .take(side, first_good, u32::from(first_amount));
        assert_eq!(
            world.activate_upgrade(1, hq, upgrade),
            Err(UpgradeError::MissingGoods),
            "race {race}: good {first_good} is part of the price"
        );
        world
            .rts
            .stocks
            .get_mut(1)
            .add(side, first_good, u32::from(first_amount));
        world
            .activate_upgrade(1, hq, upgrade)
            .unwrap_or_else(|e| panic!("race {race}: the titan is affordable: {e:?}"));
        assert!(
            world.holds_upgrade(1, upgrade),
            "race {race}: the id is pending"
        );
        bought += 1;
    }
    assert_eq!(bought, 6, "all six races' titans were bought");
}

#[test]
fn the_swarm_summon_tops_the_swarm_up_and_is_consumed() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    // Building 200 is the humans' swarm hut (chunk 2029 race 1).
    let hut = building(&mut world, 200, Cell::new(200, 280));
    let def = world.rts.catalog.as_ref().unwrap().upgrades[&40].clone();
    assert_eq!(def.building, 200);
    assert_eq!(def.ticks(), 200, "20000 ms is 200 ticks");
    for (g, n) in &def.cost {
        world.rts.stocks.get_mut(1).add(0, *g, u32::from(*n));
    }
    world.activate_upgrade(1, hut, 40).unwrap();
    run(&mut world, def.ticks() as u64 + 5);
    let dogs = world
        .figures()
        .filter(|(_, f)| f.owner == 1 && f.unit_id == 2223)
        .count();
    assert_eq!(dogs, 10, "ten swarm dogs for an empty swarm");
    assert!(
        !world.holds_upgrade(1, 40),
        "the summon consumed the purchase"
    );
    // A second purchase summons only the missing ones.
    for (g, n) in &def.cost {
        world.rts.stocks.get_mut(1).add(0, *g, u32::from(*n));
    }
    world.activate_upgrade(1, hut, 40).unwrap();
    run(&mut world, def.ticks() as u64 + 5);
    let dogs = world
        .figures()
        .filter(|(_, f)| f.owner == 1 && f.unit_id == 2223)
        .count();
    assert_eq!(dogs, 10, "a full swarm is topped up with none");
    assert!(!world.holds_upgrade(1, 40));
}

/// RTS-01-108: a finished building-destructor plan spawns its race's siege creature (0x006F7599),
/// a kind-11 warrior whose unit id 0x006B34D0 names: the side's army word takes **three** for it.
/// `spawn_summon` used to replace the whole job record, so the summon stood at kind 0 and the
/// count added nothing (and the figure still landed in the worker word).
#[test]
fn a_siege_summon_counts_three_in_the_army_and_no_worker() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let cat = world.rts.catalog.clone().unwrap();
    let def = cat.upgrades[&49].clone();
    let hut_def = cat.buildings[&def.building].clone();
    assert_eq!(
        hut_def.race, 1,
        "49 is the humans' building-destructor plan"
    );
    // The hut's `DependentBuildingID` is the medium headquarters, which itself needs the small
    // one: build the trio's first two, like `large_hq` does for the titan.
    let (small, medium, _large) = cat.headquarters(hut_def.race).unwrap();
    let hut = building_with(
        &mut world,
        def.building,
        Cell::new(200, 280),
        &[small, medium],
    );
    let side = side_of_race(hut_def.race);
    for (g, n) in &def.cost {
        world.rts.stocks.get_mut(1).add(side, *g, u32::from(*n));
    }
    let army_before = world.army_count(1, 0);
    let workers_before = world.worker_count(1, hut_def.race);
    world.activate_upgrade(1, hut, 49).unwrap();
    // Complete on the next tick: the counts are read around the spawn itself.
    world.rts.upgrading.get_mut(&hut).unwrap().ticks = 1;
    world.step(&mut GridPlanner);
    let summon = world
        .figures()
        .find(|(_, f)| f.owner == 1 && f.unit_id == 2236)
        .map(|(i, _)| i)
        .expect("the plan spawns the human siege creature");
    let f = world.figure(summon).unwrap();
    assert_eq!(f.race, 1);
    assert_eq!(
        f.job.task,
        sf_game::figure::KIND_UNIT,
        "the created figure's kind survives spawn_summon (0x00700C45)"
    );
    assert!(
        world.is_warrior(summon),
        "a kind-11 siege destructor is a warrior"
    );
    assert_eq!(
        world.army_count(1, 0),
        army_before + 3,
        "0x006B34D0 counts the six siege unit ids three"
    );
    assert_eq!(
        world.worker_count(1, hut_def.race),
        workers_before,
        "the army kind is no worker (0x00727F20)"
    );
    assert!(!world.holds_upgrade(1, 49), "the plan is consumed");
}

/// RTS-01-37, not settled: a player without a living avatar gets the summon at its creature row's
/// own level, not a dead one.
#[test]
fn a_summon_without_an_avatar_keeps_its_rows_level() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let hq = large_hq(&mut world, Cell::new(210, 270));
    let titan = world.rts.catalog.as_ref().unwrap().upgrades[&1].clone();
    for (good, n) in &titan.cost {
        world.rts.stocks.get_mut(1).add(0, *good, u32::from(*n));
    }
    world.activate_upgrade(1, hq, 1).unwrap();
    let avatar = world.avatar_of(1).expect("the player's figure");
    world.figure_mut(avatar).unwrap().flags |= sf_game::figure::figure_flags::DEAD;
    world.rts.upgrading.get_mut(&hq).unwrap().ticks = 1;
    world.step(&mut GridPlanner);
    let (_, f) = world
        .figures()
        .find(|(_, f)| f.owner == 1 && f.unit_id == 1099)
        .expect("the titan");
    assert_eq!(f.level, 25);
    assert!(f.stats.life.base > 0);
}

#[test]
fn the_titan_advancement_upgrades_the_next_titan_and_the_death_revokes() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let hq = large_hq(&mut world, Cell::new(210, 270));
    let titan = world.rts.catalog.as_ref().unwrap().upgrades[&1].clone();
    let advancement = world.rts.catalog.as_ref().unwrap().upgrades[&43].clone();
    assert_eq!(
        advancement.building, 3,
        "the advancement sits at the large HQ too"
    );
    for g in [(&titan), (&advancement)] {
        for (good, n) in &g.cost {
            world.rts.stocks.get_mut(1).add(0, *good, u32::from(*n));
        }
    }
    world.activate_upgrade(1, hq, 1).unwrap();
    run(&mut world, titan.ticks() as u64 + 5);
    world.activate_upgrade(1, hq, 43).unwrap();
    run(&mut world, advancement.ticks() as u64 + 5);
    assert!(world.has_upgrade(1, 43), "the advancement is learned");
    assert!(world.holds_upgrade(1, 1), "the titan stays while one lives");
    let titan_figure = world
        .figures()
        .find(|(_, f)| f.owner == 1 && matches!(f.unit_id, 1099 | 2284))
        .map(|(i, _)| i)
        .expect("the titan lives");
    // The titan dies: with the advancement held, its purchase is revoked (0x00726800).
    if let Some(f) = world.figure_mut(titan_figure) {
        f.flags |= sf_game::figure::figure_flags::DEAD;
    }
    world.titan_fell(titan_figure);
    assert!(
        !world.holds_upgrade(1, 1),
        "the dead titan's purchase is gone"
    );
    assert!(world.has_upgrade(1, 43), "the advancement survives it");
}

#[test]
fn the_titan_advancement_revokes_an_unheld_titan() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let hq = large_hq(&mut world, Cell::new(210, 270));
    let titan = world.rts.catalog.as_ref().unwrap().upgrades[&1].clone();
    let advancement = world.rts.catalog.as_ref().unwrap().upgrades[&43].clone();
    for g in [(&titan), (&advancement)] {
        for (good, n) in &g.cost {
            world.rts.stocks.get_mut(1).add(0, *good, u32::from(*n));
        }
    }
    // The titan purchase is learned but its figure removed: completing the advancement
    // revokes the titan (0x006d8c50's 0x00700ba6 test).
    world.activate_upgrade(1, hq, 1).unwrap();
    run(&mut world, titan.ticks() as u64 + 5);
    let titan_figure = world
        .figures()
        .find(|(_, f)| f.owner == 1 && matches!(f.unit_id, 1099 | 2284))
        .map(|(i, _)| i)
        .expect("the titan lives");
    if let Some(f) = world.figure_mut(titan_figure) {
        f.flags |= sf_game::figure::figure_flags::DEAD;
    }
    world.titan_fell(titan_figure);
    // No advancement held: the purchase stays (the engine only revokes through the rule
    // above), so learn it again by hand for the advancement's own test.
    world
        .rts
        .upgrades
        .entry(1)
        .or_default()
        .insert(1, sf_game::rts::upgrades::LEARNED);
    world.activate_upgrade(1, hq, 43).unwrap();
    run(&mut world, advancement.ticks() as u64 + 5);
    assert!(
        !world.holds_upgrade(1, 1),
        "no live titan: the purchase is revoked"
    );
    assert!(world.has_upgrade(1, 43));
}

/// RTS-01-37 r46: an advancement swaps the unit a player's order trains (0x006FA4A3 from
/// 0x006BB290), so the new figure wears the upgraded unit's own equipment (chunk 2025).
#[test]
fn a_learned_advancement_trains_the_upgraded_unit_with_its_own_equipment() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let units = world.units.clone().unwrap();
    let mut differing = 0;
    for &(from, upgrade, to) in &sf_game::rts::upgrades::UNIT_UPGRADES {
        let cat = world.rts.catalog.as_ref().unwrap();
        assert!(
            cat.army.contains_key(&from),
            "unit {from} is in the army table"
        );
        assert_eq!(
            world.upgraded_unit(1, 1, from),
            from,
            "not learned: unchanged"
        );
        world
            .rts
            .upgrades
            .entry(1)
            .or_default()
            .insert(upgrade, sf_game::rts::upgrades::LEARNED);
        assert_eq!(
            world.upgraded_unit(1, 1, from),
            to,
            "learned {upgrade}: {from} -> {to}"
        );
        assert_eq!(
            world.upgraded_unit(2, 1, from),
            from,
            "another player is unchanged"
        );
        let wear = |unit: u16| {
            let mut f = sf_game::Figure::default();
            assert!(
                units.dress_army_unit(&mut f, unit),
                "unit {unit} dresses a body"
            );
            f.equipment
        };
        let (a, b) = (wear(from), wear(to));
        if a != b {
            differing += 1;
        }
        println!("{from} -> {to}: {a:?} -> {b:?}");
        world.rts.upgrades.get_mut(&1).unwrap().remove(&upgrade);
    }
    assert!(
        differing >= 20,
        "the upgraded units look different: {differing}"
    );
}

/// The order itself: the figure is the upgraded unit's, and the cost paid is its row's.
#[test]
fn an_ordered_unit_is_the_upgraded_one_once_the_advancement_is_learned() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let monument = world.rts.monument_at(MONUMENT).unwrap();
    world.claim_monument(1, monument).unwrap();
    large_hq(&mut world, Cell::new(210, 270));
    building(&mut world, 136, Cell::new(215, 275));
    // Unit 543 (human recruit) has no advancement row; 0x21c (540) has: upgrade 2 -> 0x4c7.
    let (from, upgrade, to) = (0x21c_u16, 2_u16, 0x4c7_u16);
    let cat = world.rts.catalog.clone().unwrap();
    println!("from {:?}\nto   {:?}", cat.army[&from], cat.army.get(&to));
    for side in 0..2u8 {
        for g in 0..8u8 {
            world.rts.production_workers.insert((1, side, g), 4);
        }
    }
    for side in 0..2usize {
        for g in 0..16u8 {
            world.rts.stocks.get_mut(1).add(side, g, 5000);
        }
    }
    world
        .rts
        .upgrades
        .entry(1)
        .or_default()
        .insert(upgrade, sf_game::rts::upgrades::LEARNED);
    let before: Vec<_> = (0..16u8)
        .map(|g| world.rts.stocks.get(1).amount(0, g))
        .collect();
    let slot = world
        .queue_production(1, monument, ProductionItem::Unit(from))
        .expect("the order is accepted");
    let f = world.figure(slot).unwrap();
    assert_eq!(f.unit_id, to, "the figure is the upgraded unit");
    let after: Vec<_> = (0..16u8)
        .map(|g| world.rts.stocks.get(1).amount(0, g))
        .collect();
    let paid: Vec<u32> = before.iter().zip(&after).map(|(b, a)| b - a).collect();
    println!("paid per good {paid:?}");
    let want = cat
        .army
        .get(&to)
        .map(|d| d.cost.clone())
        .unwrap_or_default();
    for (g, n) in want.iter().take(4) {
        assert_eq!(
            paid[*g as usize],
            u32::from(*n),
            "good {g} paid at the upgraded row"
        );
    }
}

/// The player's build order on a damaged finished building is a repair, and a worker of another
/// race is refused (0x006F9CB3, RTS-01-35 and RTS-01-36).
#[test]
fn the_build_order_on_a_damaged_building_repairs_it() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let crew = workers(&mut world, 2);
    let hut = building(&mut world, 4, Cell::new(200, 280));
    world.order_build(&crew, hut);
    assert!(
        crew.iter()
            .all(|w| world.figure(*w).unwrap().job.id.0 != 17),
        "nothing to repair, nobody walks"
    );
    world.rts.records.get_mut(&hut).unwrap().health = 30;
    world.rts.stocks.get_mut(1).add(0, good::WOOD, 200);
    world.rts.stocks.get_mut(1).add(0, good::STONE, 200);
    let race = world.figure(crew[1]).unwrap().race;
    world.figure_mut(crew[1]).unwrap().race = if race == 3 { 2 } else { 3 };
    world.order_build(&crew, hut);
    assert_eq!(world.figure(crew[0]).unwrap().job.id.0, 17);
    assert_ne!(world.figure(crew[1]).unwrap().job.id.0, 17, "foreign race");
    run(&mut world, 200);
    assert!(world.rts.records.get(&hut).unwrap().health > 30);
}

/// RTS-01-37 / FIG-JOB-47: the retail saves' summon armour values for the upgraded human
/// titan 2284: 250 x ArmorFactor(42) 245 / 100 = 612, times the advancement factor
/// (42 x 183 + 5000) / 10000 = 776; at level 27: 250 x 170 / 100 = 425, times
/// (27 x 183 + 5000) / 10000 = 422. Numbers from the saves, not from build_figure.
#[test]
fn an_upgraded_titans_armour_matches_the_retail_saves() {
    for (level, armour) in [(42u8, 776u16), (27u8, 422u16)] {
        let Some(mut world) = greyfell() else {
            println!("skip: install or corpus absent");
            return;
        };
        let hq = large_hq(&mut world, Cell::new(210, 270));
        let titan = world.rts.catalog.as_ref().unwrap().upgrades[&1].clone();
        for (g, n) in &titan.cost {
            world.rts.stocks.get_mut(1).add(0, *g, u32::from(*n));
        }
        // The advancement is held: the stronger creature (2284) is summoned, factor 183.
        world
            .rts
            .upgrades
            .entry(1)
            .or_default()
            .insert(43, sf_game::rts::upgrades::LEARNED);
        let avatar = world.avatar_of(1).expect("the player's figure");
        world.figure_mut(avatar).unwrap().level = level;
        world.activate_upgrade(1, hq, 1).unwrap();
        run(&mut world, titan.ticks() as u64 + 5);
        let f = world
            .figures()
            .find(|(_, f)| f.owner == 1 && f.unit_id == 2284)
            .map(|(_, f)| f.clone())
            .expect("the upgraded titan stands");
        assert_eq!(f.level, level);
        assert_eq!(f.stats.armor.base, armour, "level {level}");
    }
}
