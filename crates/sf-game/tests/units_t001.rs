// SPDX-License-Identifier: GPL-3.0-or-later
//! Figures built from GameData for Greyfell, compared with the engine's records at T-001 tick 1
//! (FIG-STAT-T2). Skips without the install, the corpus or the trace.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::BTreeMap;

use sf_game::figure::figure_flags;
use sf_game::{AttributeId, Figure, JobTable, UnitCatalog, World};

/// The figure flags the creature row's `Flags` byte creates (FIG-STAT-06; 0x006F6082).
const CREO_FLAGS: u32 = figure_flags::FEMALE | figure_flags::UNKILLABLE;

fn catalog() -> Option<UnitCatalog> {
    let cff = common::install_root()?.join("data").join("GameData.cff");
    cff.is_file()
        .then(|| UnitCatalog::from_database(&sf_data::Database::load(&cff).unwrap()))
}

/// The engine's figures at tick 1 (the map's placements plus two script-made ones).
fn engine_tick_one() -> Option<BTreeMap<u16, Figure>> {
    let mut engine = BTreeMap::new();
    let found = common::replay_ticks("T-001", |view| {
        if view.tick == 1 {
            for (index, figure) in view.changed {
                engine.insert(*index, figure.clone());
            }
        }
    });
    found.then_some(engine)
}

#[test]
fn unit_1002_is_figure_98_with_life_15() {
    let Some(catalog) = catalog() else {
        println!("skip: no install");
        return;
    };
    // FIG-STAT confirmed vector: Units 1002 -> Creo 1070, level 1, Sta 15 -> Life base 15.
    let f = catalog
        .build_figure(1002, sf_game::Cell::new(110, 152), 0, 0)
        .unwrap();
    assert_eq!((f.level, f.race), (1, 110));
    assert_eq!(f.stats.stamina.base, 15);
    assert_eq!(f.stats.life.base, 15);
    assert_eq!(f.stats.life.max(), 15);
    assert_eq!(f.stats.life.current(), 15);
    assert_eq!(f.stats.mana.base, 10);
    assert_eq!(f.stats.agility.base, 20);
    assert_eq!(f.stats.walk_speed.base, 125);
    assert_eq!(f.stats.armor.base, 10);
    assert_eq!(f.equipment[1], 947);
    assert_eq!((f.melee.min_damage, f.melee.max_damage), (2, 4));
    assert!(catalog
        .build_figure(0, sf_game::Cell::new(0, 0), 0, 0)
        .is_none());
}

#[test]
fn a_units_record_scale_is_the_creature_rows_scaling() {
    let Some(catalog) = catalog() else {
        println!("skip: no install");
        return;
    };
    // FIG-STAT-T4 rule 6: the creature row's `Scaling` word is stored in the figure record at
    // +0x205 at creation (0x006F6082 -> 0x006B6FD0); the draw clamps it to [0.5, 2.0]
    // (0x007DA4B0). The renderer's `scale_corpus` golden values are the same word: the goblin
    // 161 is 130, the dwarf worker 394 is 80, the titan worker 1099 is 90, Gabar 1083 is 90,
    // Sartarius 1106 is 110.
    for (unit, word) in [
        (161u16, 130u16),
        (394, 80),
        (1099, 90),
        (1083, 90),
        (1106, 110),
    ] {
        let f = catalog
            .build_figure(unit, sf_game::Cell::default(), 0, 0)
            .unwrap();
        assert_eq!(f.scale, word, "unit {unit}");
    }
    // The avatar is not a unit row: the engine reads 1.0 for a figure id below 0x100
    // (0x007DA4B0) and the avatar record carries scale 100 (FIG-STAT-T5).
    let avatar = catalog.build_avatar(
        &sf_game::avatar::AvatarChoice::default(),
        &sf_game::avatar::StarterKit::default(),
        sf_game::Cell::default(),
    );
    assert_eq!(avatar.scale, 100);
}

#[test]
fn every_greyfell_placement_matches_the_engines_record() {
    let (Some(catalog), Some(engine), Some(grid)) =
        (catalog(), engine_tick_one(), common::greyfell_grid())
    else {
        println!("skip: no install, corpus or trace");
        return;
    };
    let map = common::corpus_map("map/campaign/000_Greyfell.map").unwrap();
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let mut world = World::new(grid, JobTable::from_millis(&[]));
    let placed = world.populate_from_map(&doc, &catalog);
    assert_eq!(placed.len(), doc.views.objects.len());

    // Match by unit id and cell (each pair is unique on Greyfell). The engine also holds two
    // script-made figures (unit 833, flag 0x20000) that no placement makes.
    let mut matched = 0usize;
    let mut script_made = 0usize;
    let mut fields: BTreeMap<String, usize> = BTreeMap::new();
    for (index, e) in &engine {
        let Some(o) = world
            .figures()
            .map(|(_, f)| f)
            .find(|f| f.unit_id == e.unit_id && f.cell == e.cell)
        else {
            assert_eq!(e.unit_id, 833, "engine figure {index} has no placement");
            script_made += 1;
            continue;
        };
        matched += 1;
        let mut same = |name: &str, ok: bool| {
            if ok {
                *fields.entry(name.to_string()).or_default() += 1;
            } else {
                println!("figure {index}: {name} differs");
            }
        };
        same("race", o.race == e.race);
        same("level", o.level == e.level);
        same("owner", o.owner == e.owner);
        same("npc_id", o.npc_id == e.npc_id);
        same("equipment", o.equipment == e.equipment);
        same("melee", o.melee == e.melee);
        same("ranged", o.ranged == e.ranged);
        same("creo_flags", o.flags & CREO_FLAGS == e.flags & CREO_FLAGS);
        same("scale", o.scale == e.scale);
        for id in AttributeId::ALL {
            let (a, b) = (o.stats.get(id), e.stats.get(id));
            same("block.base", a.base == b.base);
            same("block.equip", a.equip == b.equip);
            same("block.buff", a.buff == b.buff);
            same("block.type", a.kind == b.kind);
            same("block.used", a.used == b.used);
        }
    }
    println!("matched {matched}, script-made {script_made}: {fields:?}");
    assert_eq!(matched, 164);
    assert_eq!(script_made, 2);
    for name in [
        "race",
        "level",
        "owner",
        "npc_id",
        "equipment",
        "melee",
        "ranged",
        "creo_flags",
        "scale",
    ] {
        assert_eq!(fields.get(name), Some(&164), "{name}");
    }
    for name in [
        "block.base",
        "block.equip",
        "block.buff",
        "block.type",
        "block.used",
    ] {
        assert_eq!(fields.get(name), Some(&(164 * 17)), "{name}");
    }
}

/// FIG-JOB-47 on the shipped table (the owner's retail saves and the task's table): unit 2339
/// (`ACBase` 200, race 1) gives 40, 80, 140, 200, 270, 370, 700 at levels 1, 5, 10, 15, 20,
/// 30, 50; ranked dwarf unit 1238 at its creation level 7 (saved level 12 with rank 5) 110;
/// races 7 and above keep `ACBase`.
#[test]
fn the_six_races_wear_the_levels_share_of_their_armour() {
    let Some(catalog) = catalog() else {
        println!("skip: no install");
        return;
    };
    let f = catalog
        .build_figure(2339, sf_game::Cell::default(), 0, 0)
        .unwrap();
    assert!(f.race < 7);
    assert_eq!((f.level, f.stats.armor.base), (20, 270));
    for (level, base) in [
        (1u8, 40u16),
        (5, 80),
        (10, 140),
        (15, 200),
        (20, 270),
        (30, 370),
        (50, 700),
    ] {
        assert_eq!(
            catalog.placed_armor_base(2339, level, 1),
            Some(base),
            "level {level}"
        );
    }
    // Unit 1238 Dwarf Defender Upgrade: ACBase 200, creation level 7 (rank 5 -> saved 12).
    assert_eq!(catalog.unit(1238).unwrap().armor_base, 200);
    assert_eq!(catalog.placed_armor_base(1238, 7, 2), Some(110));
    assert_eq!(catalog.placed_armor_base(1238, 12, 2), Some(160));
    // Race 7 and above never scales (unit 1002, race 110, ACBase 10).
    assert_eq!(catalog.placed_armor_base(1002, 30, 110), Some(10));
}
