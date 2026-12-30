// SPDX-License-Identifier: GPL-3.0-or-later
//! The midnight list (WORLD-01-5, UPGRADE-DEATH): the upgraded necromancer's return and the
//! upgraded warlock's Death Spider.
//!
//! This file replaced its predecessor's assertion openly (r27): the old test pinned
//! WORLD-01-5's "no filler exists" - the reading that nothing ever appends to a player's
//! midnight list in play. That reading was wrong: the death tail of `deal_damage` (0x006F4A57)
//! appends the upgraded necromancer (unit `0x50F`) to his owner's list through 0x006A1FB0 ->
//! 0x006A5600, and the midnight pass (0x0070116A, gate 0x006ACEB0) brings him back; the
//! upgraded warlock (`0x512`) leaves a Death Spider (`0x503`) at his death cell at once. The
//! half that still holds is kept: a world whose lists are empty spawns nothing at midnight -
//! the visible respawns of a map belong to its scripts (`GdsRespawnSystem.lua`, SCRIPT-01-85)
//! and spawners. Skips when the corpus or the install is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use sf_game::midnight::{MidnightRecord, NECROMANCER, WARLOCK};
use sf_game::units::UnitCatalog;
use sf_game::{Cell, Figure, GridPlanner, World};

fn greyfell_world() -> Option<(World, std::path::PathBuf)> {
    let grid = common::greyfell_grid()?;
    let install = common::install_root()?;
    Some((World::new(grid, common::job_table(&install)), install))
}

#[test]
fn no_figure_appears_from_a_respawn_list_at_the_first_midnight() {
    let Some((mut world, install)) = greyfell_world() else {
        println!("skip: corpus absent");
        return;
    };
    let _ = install;
    // A monster at a start cell: no upgrade learned, no list entry anywhere.
    let mut monster = Figure {
        cell: Cell::new(62, 173),
        ..Figure::default()
    };
    monster.unit_id = 0x2C1;
    monster.stats.life.base = 120;
    world.insert(7, monster);
    let before: Vec<(u16, u16)> = world.figures().map(|(i, f)| (i, f.unit_id)).collect();
    assert_eq!(before, vec![(7, 0x2C1)]);
    // The first midnight is tick 0x27D8 (the day is 0x3840 ticks with tick 0 at 07:00); the
    // pass's own gate closes at 0x27D9.
    world.tick = 0x27D7;
    let mut planner = GridPlanner;
    for _ in 0..3 {
        world.step(&mut planner);
    }
    assert_eq!(world.tick, 0x27DA);
    let after: Vec<(u16, u16)> = world.figures().map(|(i, f)| (i, f.unit_id)).collect();
    assert_eq!(
        after, before,
        "an empty midnight list spawns nothing at the first midnight"
    );
}

/// The dark races' worker rune creature: the body a monument production of player 1's upgraded
/// necromancer is made from (the record's second word, the figure's `+0x208`).
fn dark_rune_creature(cat: &sf_game::rts::RtsCatalog) -> Option<(u16, u8, u8)> {
    let creo = *cat.worker_runes.get(&6)?; // engine race 6: dark elf
    let (level, race) = cat.creatures.get(&creo).copied()?;
    Some((creo, level, race))
}

/// The upgraded necromancer (unit 0x50F, upgrade 0x22 learned) joins his owner's list on death
/// and comes back once at the midnight gate: a fresh figure built from the **creature row** his
/// record carries (the row's level and race, full life from the row's bases), dressed with his
/// unit id's armour and equipment, his owner's, near his death cell, and the entry consumed.
#[test]
fn a_dead_upgraded_necromancer_comes_back_at_midnight() {
    let Some((mut world, install)) = greyfell_world() else {
        println!("skip: corpus absent");
        return;
    };
    let cff = install.join("data").join("GameData.cff");
    let db = sf_data::Database::load(&cff).unwrap();
    let units = UnitCatalog::from_database(&db);
    let cat = sf_game::rts::RtsCatalog::from_database(&db);
    let Some((creo, level, race)) = dark_rune_creature(&cat) else {
        panic!("the catalog has no dark worker rune creature");
    };
    world.rts.catalog = Some(std::sync::Arc::new(cat));
    world.units = Some(std::sync::Arc::new(units));
    // The necromancer of player 1, built from the rune creature (the figure's +0x208 carries
    // it, 0x006B25A0).
    let slot = world.free_slot().unwrap();
    let mut f = Figure {
        cell: Cell::new(62, 173),
        ..Figure::default()
    };
    f.unit_id = NECROMANCER;
    f.owner = 1;
    f.race = race;
    f.creature = creo;
    world.insert(slot, f);
    world.deal_damage(0, slot, 0x7FFF);
    // The death appended him (0x006F4A57 -> 0x006A1FB0 -> 0x006A5600) with the body's creature
    // row, not the unit id: {0x50F, creo, x, y}.
    assert_eq!(
        world.rts.midnight.get(&1).map(Vec::as_slice),
        Some(
            &[MidnightRecord {
                unit: NECROMANCER,
                creature: creo,
                cell: Cell::new(62, 173),
            }][..]
        ),
        "the upgraded necromancer's death fills his owner's list"
    );
    // Across the midnight: he is back near his death cell, fresh, and the entry is used up.
    world.tick = 0x27D7;
    let mut planner = GridPlanner;
    for _ in 0..3 {
        world.step(&mut planner);
    }
    assert!(world.rts.midnight.is_empty(), "the entry was consumed");
    // The corpse carries the same unit id - the returned figure is a live one.
    let back = world
        .figures()
        .find(|(_, f)| {
            f.unit_id == NECROMANCER
                && f.owner == 1
                && !f.has_flag(sf_game::figure::figure_flags::DEAD)
        })
        .map(|(i, f)| {
            (
                i,
                f.cell,
                f.stats.life.current() as i64,
                i64::from(f.stats.life.max()),
                f.level,
                f.race,
                f.equipment,
            )
        });
    let Some((new_slot, cell, life, life_max, back_level, back_race, equipment)) = back else {
        panic!("no necromancer returned at midnight");
    };
    assert_ne!(
        new_slot, slot,
        "a new figure in a fresh slot, not the corpse"
    );
    let dx = i32::from(cell.x) - 62;
    let dy = i32::from(cell.y) - 173;
    assert!(
        dx * dx + dy * dy <= 200,
        "the return searches the spiral ring {{0, 10}} around the death cell, found at {cell:?}"
    );
    assert_eq!(life, life_max, "the returned figure is fresh (full life)");
    assert_eq!(
        back_level, level,
        "the creature row's level, not the unit row's"
    );
    assert_eq!(back_race, race, "the creature row's race");
    // The necromancer's own equipment (the unit row 0x50F's, the 0x00700C45 dress).
    let expected = world
        .units
        .as_ref()
        .unwrap()
        .unit(NECROMANCER)
        .map(|d| d.equipment.clone())
        .unwrap_or_default();
    assert!(
        !expected.is_empty(),
        "the shipped necromancer row wears equipment"
    );
    for &(at, item) in &expected {
        assert_eq!(
            equipment[usize::from(at)],
            item,
            "slot {at} carries the unit row's item"
        );
    }
}

/// The base necromancer (upgrade not learned) does not return: only the upgraded unit id fills
/// the list.
#[test]
fn a_base_necromancer_stays_dead() {
    let Some((mut world, install)) = greyfell_world() else {
        println!("skip: corpus absent");
        return;
    };
    let cff = install.join("data").join("GameData.cff");
    let units = UnitCatalog::from_database(&sf_data::Database::load(&cff).unwrap());
    world.units = Some(std::sync::Arc::new(units));
    let slot = world.free_slot().unwrap();
    let mut f = Figure {
        cell: Cell::new(62, 173),
        ..Figure::default()
    };
    f.unit_id = 0x236;
    f.owner = 1;
    f.race = 2;
    world.insert(slot, f);
    world.deal_damage(0, slot, 0x7FFF);
    assert!(world.rts.midnight.is_empty(), "no upgrade, no list entry");
    world.tick = 0x27D7;
    let mut planner = GridPlanner;
    for _ in 0..3 {
        world.step(&mut planner);
    }
    assert!(
        world.figures().all(|(i, f)| i == slot
            || f.unit_id != 0x236
            || f.has_flag(sf_game::figure::figure_flags::DEAD)),
        "no necromancer came back"
    );
}

/// The upgraded warlock (unit 0x512, upgrade 0x24 learned) leaves a Death Spider (0x503, the
/// data's name; the game's text says a poison spider) at his death cell at once - a fresh army
/// figure of his owner, with the materialise effect - and never joins the list. The spider's
/// level and attribute bases are the creature row of the warlock's `+0x208` (0x006686F0), not
/// the warlock's own bases: anything that changed since his creation does not carry over.
#[test]
fn a_dead_warlock_leaves_the_data_spider() {
    let Some((mut world, install)) = greyfell_world() else {
        println!("skip: corpus absent");
        return;
    };
    let cff = install.join("data").join("GameData.cff");
    let db = sf_data::Database::load(&cff).unwrap();
    let units = UnitCatalog::from_database(&db);
    let cat = sf_game::rts::RtsCatalog::from_database(&db);
    let Some((creo, level, race)) = dark_rune_creature(&cat) else {
        panic!("the catalog has no dark worker rune creature");
    };
    let row_stamina = cat
        .creature_bases
        .get(&creo)
        .map(|b| b[sf_game::stats::AttributeId::Stamina as usize])
        .expect("the creature row's bases");
    world.rts.catalog = Some(std::sync::Arc::new(cat));
    world.units = Some(std::sync::Arc::new(units));
    let slot = world.free_slot().unwrap();
    let mut f = Figure {
        cell: Cell::new(62, 173),
        ..Figure::default()
    };
    f.unit_id = WARLOCK;
    f.owner = 1;
    f.race = race;
    f.creature = creo;
    world.insert(slot, f);
    // Something changed the warlock since his creation (a blessing's base raise): the spider
    // takes the row, not this.
    if let Some(f) = world.figure_mut(slot) {
        f.stats.get_mut(sf_game::stats::AttributeId::Stamina).base += 37;
    }
    world.deal_damage(0, slot, 0x7FFF);
    assert!(
        world.rts.midnight.is_empty(),
        "the warlock never joins the list"
    );
    let spider = world
        .figures()
        .find(|(_, f)| f.unit_id == 0x503)
        .map(|(i, f)| (i, f.owner, f.cell, f.race, f.level, f.stats.stamina.base));
    assert_eq!(
        spider.map(|(_, owner, cell, _, _, _)| (owner, cell)),
        Some((1, Cell::new(62, 173))),
        "the Death Spider stands where the warlock fell"
    );
    let (_, _, _, spider_race, spider_level, spider_stamina) = spider.expect("spider");
    assert_eq!(
        spider_race, race,
        "the spider carries the creature row's race"
    );
    assert_eq!(spider_level, level, "the creature row's level");
    assert_eq!(
        spider_stamina, row_stamina,
        "the creature row's stamina base, not the dying warlock's raised one"
    );
    assert!(
        world
            .figure(slot)
            .is_some_and(|f| f.has_flag(sf_game::figure::figure_flags::DEAD)),
        "the warlock's corpse stays"
    ); // The materialise effect (8, 0x14 ticks) plays on the spider (Eng_Figure_Spell's argument).
    let spider_slot = world
        .figures()
        .find(|(_, f)| f.unit_id == 0x503)
        .map(|(i, _)| i)
        .expect("spider");
    let (_, record) = world
        .visual_effects
        .iter()
        .find(|(_, r)| r.kind == sf_game::effects::kind::WORKER_APPEARS)
        .expect("the spider's materialise record");
    assert_eq!(
        record.target,
        sf_game::effects::EffectAt::Figure(spider_slot)
    );
    assert_eq!(record.length, 0x14);
}

/// A pending entry rides in the player record of chunk `0x15` (writer 0x006A4720, reader
/// 0x006A2F40) and comes back with the save. An original-layout record
/// `{0x50F, <creature id>, x, y}` loaded from the chunk returns with that creature's level and
/// life and the necromancer's equipment and body, and the save bytes hold the creature id.
#[test]
fn a_pending_midnight_entry_survives_a_save_and_load() {
    let Some((mut world, install)) = greyfell_world() else {
        println!("skip: corpus absent");
        return;
    };
    let cff = install.join("data").join("GameData.cff");
    let db = sf_data::Database::load(&cff).unwrap();
    let cat = sf_game::rts::RtsCatalog::from_database(&db);
    let Some((creo, level, race)) = dark_rune_creature(&cat) else {
        panic!("the catalog has no dark worker rune creature");
    };
    let entry = MidnightRecord {
        unit: NECROMANCER,
        creature: creo,
        cell: Cell::new(62, 173),
    };
    world.rts.midnight.insert(1, vec![entry]);
    // The save: the players' chunk, then the world's patch of it.
    let fresh = sf_gamesave::rtssave::new_player_chunk_for(&world, 100, "HERO", 7);
    let payload = sf_gamesave::rtssave::patch_players(&fresh, &world).unwrap();
    // The save bytes hold the creature id in the record's second word.
    assert!(
        payload.windows(8).any(|w| w == entry.to_bytes()),
        "the 8-byte record {{0x50F, {creo:#x}, x, y}} is in the chunk's bytes"
    );
    let lists = sf_gamesave::rtssave::read_midnight_lists(&payload).unwrap();
    assert_eq!(
        lists.get(&1).map(Vec::as_slice),
        Some(&[entry][..]),
        "the pending entry is in the save"
    );
    // Loading it into a fresh world restores the list (the reader of record, 0x006A2F40's rule),
    // and the midnight pass builds the figure from the record's creature row.
    let (grid, _) = greyfell_world().map(|(w, i)| (w.grid.clone(), i)).unwrap();
    let mut loaded = World::new(grid, common::job_table(&install));
    loaded.rts.catalog = Some(std::sync::Arc::new(cat));
    loaded.units = Some(std::sync::Arc::new(UnitCatalog::from_database(&db)));
    let dump = sf_save::Dump {
        outer_index: 0,
        file_name: "midnight_test.sav".to_string(),
        chunks: vec![sf_save::SaveChunk {
            id: 0x15u32,
            slot: 0,
            base_id: 0x15,
            flags: 0,
            data_size: payload.len() as u32,
            version: 23,
            decompressed_size: 0,
            payload_offset: 0,
            payload: payload.clone(),
        }],
    };
    let problems = sf_gamesave::rtssave::apply_collecting(&dump, &mut loaded);
    assert!(
        problems.iter().all(|p| !p.contains("midnight")),
        "the midnight list loaded with problems: {problems:?}"
    );
    assert_eq!(
        loaded.rts.midnight.get(&1).map(Vec::as_slice),
        Some(&[entry][..]),
        "the pending entry comes back with the load"
    );
    // Across the midnight of the loaded world: the creature row's level and race, full life
    // from the row, the necromancer's equipment.
    loaded.tick = 0x27D7;
    let mut planner = GridPlanner;
    for _ in 0..3 {
        loaded.step(&mut planner);
    }
    let back = loaded
        .figures()
        .find(|(_, f)| {
            f.unit_id == NECROMANCER
                && f.owner == 1
                && !f.has_flag(sf_game::figure::figure_flags::DEAD)
        })
        .map(|(i, f)| {
            (
                i,
                f.level,
                f.race,
                f.stats.life.current(),
                f.stats.life.max(),
                f.equipment,
            )
        });
    let Some((_, back_level, back_race, life, life_max, equipment)) = back else {
        panic!("no necromancer returned from the loaded record");
    };
    assert_eq!(back_level, level, "the creature row's level");
    assert_eq!(back_race, race, "the creature row's race");
    assert_eq!(i64::from(life), i64::from(life_max), "full life");
    let expected = loaded
        .units
        .as_ref()
        .unwrap()
        .unit(NECROMANCER)
        .map(|d| d.equipment.clone())
        .unwrap_or_default();
    for &(at, item) in &expected {
        assert_eq!(equipment[usize::from(at)], item, "slot {at}");
    }
}

/// The return never looks up the player's current rune: a record whose creature row differs from
/// the player's rune creature comes back with the record's row (the body he was created with).
#[test]
fn a_rune_change_between_death_and_midnight_changes_nothing() {
    let Some((mut world, install)) = greyfell_world() else {
        println!("skip: corpus absent");
        return;
    };
    let cff = install.join("data").join("GameData.cff");
    let db = sf_data::Database::load(&cff).unwrap();
    let cat = sf_game::rts::RtsCatalog::from_database(&db);
    let Some((rune, _, _)) = dark_rune_creature(&cat) else {
        panic!("the catalog has no dark worker rune creature");
    };
    // Another creature row of the same race, with another level than the rune's.
    let other = cat
        .creatures
        .iter()
        .find(|&(id, &(_, race))| id != &rune && race == cat.creatures[&rune].1)
        .map(|(id, _)| *id)
        .expect("a second creature row of the rune's race");
    world.rts.catalog = Some(std::sync::Arc::new(cat));
    world.units = Some(std::sync::Arc::new(UnitCatalog::from_database(&db)));
    // A record naming the other row sits in the player's list; the player's rune creature (the
    // worker rune) is still the board's - and the spawn ignores it.
    world.rts.midnight.insert(
        1,
        vec![MidnightRecord {
            unit: NECROMANCER,
            creature: other,
            cell: Cell::new(62, 173),
        }],
    );
    world.tick = 0x27D7;
    let mut planner = GridPlanner;
    for _ in 0..3 {
        world.step(&mut planner);
    }
    let back = world
        .figures()
        .find(|(_, f)| f.unit_id == NECROMANCER && f.owner == 1)
        .map(|(_, f)| (f.level, f.race));
    let Some((got_level, got_race)) = back else {
        panic!("no figure returned");
    };
    let (want_level, want_race) = world
        .rts
        .catalog
        .as_ref()
        .unwrap()
        .creatures
        .get(&other)
        .copied()
        .unwrap();
    assert_eq!(
        (got_level, got_race),
        (want_level, want_race),
        "the record's creature row, not the player's current rune"
    );
}
