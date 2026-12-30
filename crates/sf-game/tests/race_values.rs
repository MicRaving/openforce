// SPDX-License-Identifier: GPL-3.0-or-later
//! The race values (GameData chunk 2022) and the rules they drive (RACE-01), against the real
//! `GameData.cff`: the row fields, the physical damage sensitivity (RACE-01-02) and the human
//! daylight hit-chance scale (RACE-01-03). Skips when the install is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use common::install_root;
use sf_game::combat::{hit_chance, hit_chance_light, physical_damage, DamageModifiers};
use sf_game::units::UnitCatalog;
use sf_game::{BattleRules, Figure, HUMAN_RACE};

fn database() -> Option<sf_data::Database> {
    let install = install_root()?;
    let cff = install.join("data").join("GameData.cff");
    cff.is_file()
        .then(|| sf_data::Database::load(&cff).expect("the database parses"))
}

/// The race rows the shipped data carries (chunk 2022), pinned where a sensitivity is not 100.
#[test]
fn the_race_rows_pin_the_player_races_and_the_non_neutral_sensitivities() {
    let Some(db) = database() else {
        println!("skip: install absent");
        return;
    };
    let table = db.table(2022).expect("chunk 2022");
    let row = |race: u8| {
        table
            .iter()
            .find(|r| r.u8("CreoID") == Some(race))
            .unwrap_or_else(|| panic!("race {race} has a row"))
    };
    // The avatar's row and the six player races exist with neutral sensitivities.
    for race in 0..=6u8 {
        let r = row(race);
        assert_eq!(
            (r.u8("SensitivityVSBlunt"), r.u8("SensitivityVSSlash")),
            (Some(100), Some(100)),
            "player race {race} is neutral"
        );
    }
    // The non-100 sensitivities the shipped data carries (RACE-01-02).
    let cases: [(u8, u8, u8); 6] = [
        (114, 100, 50), // Race Skeleton: resists slashing
        (117, 60, 60),  // Race Spectre
        (122, 50, 100), // Race Basilisk: resists blunt
        (199, 19, 19),  // Race Mummy AO2: resists both
        (218, 100, 1),  // Race GargoyleCoSSpecial2
        (151, 100, 85), // Race Friendly Dragon
    ];
    for (race, blunt, slash) in cases {
        let r = row(race);
        assert_eq!(
            (r.u8("SensitivityVSBlunt"), r.u8("SensitivityVSSlash")),
            (Some(blunt), Some(slash)),
            "race {race}"
        );
    }
    // The group and fight columns exist for every row (the accessors the AI reads).
    assert!(table.iter().all(|r| r.u8("FightSpeed").is_some()));
}

/// RACE-01-10 bit 5 (r48): the enemy-building pass of the battle check (`0x0066dac0` reads
/// `(Flags >> 5) & 1`). The six player races carry the bit; race 109 does not.
#[test]
fn the_attack_buildings_flag_is_read_from_the_race_flags_byte() {
    let Some(db) = database() else {
        println!("skip: install absent");
        return;
    };
    let catalog = UnitCatalog::from_database(&db);
    for race in 1..=6u8 {
        assert_eq!(
            catalog.race_flags(race) & sf_game::race::flags::ATTACKS_BUILDINGS,
            sf_game::race::flags::ATTACKS_BUILDINGS,
            "player race {race} carries the enemy-building bit (flags {})",
            catalog.race_flags(race)
        );
    }
    // A race whose Flags lacks the bit: the pass does not run for it.
    assert_eq!(
        catalog.race_flags(109) & sf_game::race::flags::ATTACKS_BUILDINGS,
        0,
        "race 109 does not attack buildings (flags {})",
        catalog.race_flags(109)
    );
}

/// EFFECT-02-09 / RACE-01-10 bit 6: red blood. `0x007D9660` sprays `BloodRed` (2002) on the figure
/// that took a blow when the victim's race carries the bit and `BloodBlack` (2006) when it does
/// not.
#[test]
fn the_red_blood_flag_is_the_player_races_and_not_the_undead() {
    let Some(db) = database() else {
        println!("skip: install absent");
        return;
    };
    let catalog = UnitCatalog::from_database(&db);
    // The races whose row carries the bit (the shipped table: every living creature race; the
    // undead and the stone creatures do not).
    for race in 1..=6u8 {
        assert_eq!(
            catalog.race_flags(race) & sf_game::race::flags::RED_BLOOD,
            sf_game::race::flags::RED_BLOOD,
            "player race {race} bleeds red (flags {:#04x})",
            catalog.race_flags(race)
        );
    }
    for race in [122u8, 151] {
        assert_eq!(
            catalog.race_flags(race) & sf_game::race::flags::RED_BLOOD,
            sf_game::race::flags::RED_BLOOD,
            "a living monster race {race} bleeds red (flags {:#04x})",
            catalog.race_flags(race)
        );
    }
    for race in [114u8, 117, 199, 218] {
        assert_eq!(
            catalog.race_flags(race) & sf_game::race::flags::RED_BLOOD,
            0,
            "race {race} bleeds black (flags {:#04x})",
            catalog.race_flags(race)
        );
    }
}

/// RACE-01-12 / RACE-01-11 / RACE-01-13 (r49): the fields the open item named. `AggressionAdaptation`
/// is parsed into `BattleRules` and drives the hero's adoption of a friend's enemy; `Morale`,
/// `GroupSizeMin` and `GroupFormationType` are read by no engine rule (the accessor sweep), so the
/// data is pinned as it ships: `GroupSizeMin` is 1 and `GroupFormationType` is 0 for every row.
#[test]
fn the_aggression_adaptation_is_read_and_the_dead_fields_are_pinned() {
    let Some(db) = database() else {
        println!("skip: install absent");
        return;
    };
    let rules = BattleRules::from_database(&db);
    // The six player races and the avatar (0): the shipped `AggressionAdaptation` percents.
    for (race, adaptation) in [
        (0u8, 50u8),
        (1, 50),
        (2, 60),
        (3, 100),
        (4, 20),
        (5, 50),
        (6, 30),
    ] {
        assert_eq!(
            rules.race(race).map(|r| r.aggression_adaptation),
            Some(adaptation),
            "race {race}"
        );
    }
    let table = db.table(2022).expect("chunk 2022");
    assert!(
        table.iter().all(|r| r.u8("GroupSizeMin") == Some(1)),
        "GroupSizeMin is 1 for every shipped row (no engine reader)"
    );
    assert!(
        table.iter().all(|r| r.u8("GroupFormationType") == Some(0)),
        "GroupFormationType is 0 for every shipped row (no engine reader)"
    );
    assert!(
        table.iter().all(|r| r.u8("Morale").is_some()),
        "Morale is present for every row (no engine reader)"
    );
}

/// RACE-01-02: `BattleRules` reads the blunt/slash sensitivities; a race with no row is neutral.
#[test]
fn the_battle_rules_read_the_race_sensitivities() {
    let Some(db) = database() else {
        println!("skip: install absent");
        return;
    };
    let rules = BattleRules::from_database(&db);
    assert_eq!(rules.sensitivity(0), (100, 100));
    assert_eq!(rules.sensitivity(114), (100, 50));
    assert_eq!(rules.sensitivity(122), (50, 100));
    assert_eq!(rules.sensitivity(199), (19, 19));
    // A race with no row reads neutral.
    assert_eq!(rules.sensitivity(250), (100, 100));
}

/// RACE-01-02: the weapon sharpness comes from chunk 2063.
#[test]
fn the_weapon_sharpness_comes_from_the_weapon_type_table() {
    let Some(db) = database() else {
        println!("skip: install absent");
        return;
    };
    let catalog = UnitCatalog::from_database(&db);
    // The values chunk 2063 carries: type 2 (the hero's dagger) 0, type 3 100, type 1 50.
    assert_eq!(catalog.weapon_sharpness(2), 0);
    assert_eq!(catalog.weapon_sharpness(3), 100);
    assert_eq!(catalog.weapon_sharpness(1), 50);
    assert_eq!(catalog.weapon_sharpness(14), 90);
    // A type with no row is 0 (no sharpness), which is neutral when blunt == slash.
    assert_eq!(catalog.weapon_sharpness(9999), 0);
}

/// RACE-01-02: a sharp weapon is blunted by a low-slash race and a blunt weapon by a low-blunt
/// race, exactly as the sensitivity term states.
#[test]
fn the_sensitivity_term_splits_the_blow_by_the_weapon_sharpness() {
    let Some(db) = database() else {
        println!("skip: install absent");
        return;
    };
    let rules = BattleRules::from_database(&db);
    let hit = |race: u8, sharpness: u8| {
        let (blunt, slash) = rules.sensitivity(race);
        physical_damage(
            25,
            1,
            1000,
            10,
            DamageModifiers {
                sharpness,
                blunt,
                slash,
            },
            false,
        )
    };
    // A sharp weapon (sharpness 100): the skeleton (slash 50) takes about half the neutral blow.
    let near_half = |value: u16, whole: u16| {
        let half = i64::from(whole) / 2;
        (i64::from(value) - half).abs() <= 1
    };
    let neutral_sharp = hit(0, 100);
    let skeleton_sharp = hit(114, 100);
    assert!(
        near_half(skeleton_sharp, neutral_sharp),
        "skeleton {skeleton_sharp} is about half of {neutral_sharp}"
    );
    // A blunt weapon (sharpness 0): the skeleton's slash sensitivity does not matter.
    assert_eq!(hit(114, 0), hit(0, 0));
    // The basilisk (blunt 50) is the mirror: blunt is halved, a sharp blow is not.
    let neutral_blunt = hit(0, 0);
    let basilisk_blunt = hit(122, 0);
    assert!(
        near_half(basilisk_blunt, neutral_blunt),
        "basilisk {basilisk_blunt} is about half of {neutral_blunt}"
    );
    assert_eq!(hit(122, 100), hit(0, 100));
    // A race with blunt == slash ignores the sharpness entirely.
    assert_eq!(hit(117, 0), hit(117, 100));
}

/// RACE-01-03: the human hit chance is scaled by the daylight; every other race is not, and the
/// full-day value is the trace replay's `hit_chance`.
#[test]
fn the_human_race_loses_hit_chance_at_night() {
    let hero = |race: u8| Figure {
        race,
        level: 1,
        ..Figure::default()
    };
    let mut attacker = hero(HUMAN_RACE);
    attacker.stats.dexterity.base = 25;
    let mut target = Figure::default();
    target.stats.agility.base = 25;

    let day = hit_chance_light(&attacker, &target, 0, 256);
    let night = hit_chance_light(&attacker, &target, 0, 0);
    assert_eq!(
        day,
        hit_chance(&attacker, &target, 0),
        "full day is the identity"
    );
    assert_eq!(day, 60, "the neutral vector");
    assert_eq!(night, 60 * 70 / 100, "70 % at night");
    assert!(night < day);

    // A non-human race ignores the daylight.
    let mut wolf = attacker.clone();
    wolf.race = 130;
    assert_eq!(
        hit_chance_light(&wolf, &target, 0, 0),
        hit_chance_light(&wolf, &target, 0, 256)
    );
}

/// RACE-01-02 end to end: the world joins the attacker's weapon sharpness and the target race's
/// sensitivities.
#[test]
fn the_world_builds_the_damage_modifiers_from_the_data() {
    let Some(db) = database() else {
        println!("skip: install absent");
        return;
    };
    let mut world = sf_game::World::new(
        sf_game::MapGrid::flat(16),
        sf_game::JobTable::from_millis(&[]),
    );
    world.set_battle_rules(BattleRules::from_database(&db));
    world.units = Some(Arc::new(UnitCatalog::from_database(&db)));

    let attacker = Figure {
        race: 0,
        melee: sf_game::figure::Weapon {
            kind: 3, // sharpness 100
            ..Default::default()
        },
        ..Figure::default()
    };
    // A neutral target: the modifiers carry the weapon's sharpness and 100/100.
    assert_eq!(
        world.damage_modifiers(&attacker, 0, false),
        DamageModifiers {
            sharpness: 100,
            blunt: 100,
            slash: 100
        }
    );
    // A skeleton: slash 50 from the race row.
    assert_eq!(
        world.damage_modifiers(&attacker, 114, false),
        DamageModifiers {
            sharpness: 100,
            blunt: 100,
            slash: 50
        }
    );
    // The melee block is used for a blow, the ranged block for a shot.
    let mut archer = attacker.clone();
    archer.ranged = sf_game::figure::Weapon {
        kind: 2, // sharpness 0
        max_damage: 10,
        ..Default::default()
    };
    assert_eq!(world.damage_modifiers(&archer, 0, true).sharpness, 0);
    assert_eq!(world.damage_modifiers(&archer, 0, false).sharpness, 100);
}

/// RACE-01-17: a race whose `Flags` bit 0 is set makes its figures UNDEAD at creation.
#[test]
fn the_race_flags_bit_zero_makes_its_figures_undead() {
    let Some(db) = database() else {
        println!("skip: install absent");
        return;
    };
    let catalog = UnitCatalog::from_database(&db);
    // Race 114 (Skeleton) and 117 (Spectre) carry Flags bit 0; race 130 (Animal Wolf) does not.
    assert_eq!(catalog.race_flags(114) & 1, 1);
    assert_eq!(catalog.race_flags(117) & 1, 1);
    assert_eq!(catalog.race_flags(130) & 1, 0);
    let find_unit = |race: u8| {
        catalog.unit_ids().find(|id| {
            catalog
                .unit(*id)
                .is_some_and(|d| d.race == race && d.creo_id != 0)
        })
    };
    let skeleton = find_unit(114).expect("a skeleton unit");
    let wolf = find_unit(130).expect("a wolf unit");
    let undead = catalog
        .build_figure(skeleton, sf_game::Cell::default(), 0, 0)
        .expect("the skeleton builds");
    let beast = catalog
        .build_figure(wolf, sf_game::Cell::default(), 0, 0)
        .expect("the wolf builds");
    assert!(undead.has_flag(sf_game::figure::figure_flags::UNDEAD));
    assert!(!beast.has_flag(sf_game::figure::figure_flags::UNDEAD));
}

/// RACE-01-18: the world's difficulty drives the hit context and the monster damage bonus.
#[test]
fn the_world_difficulty_drives_the_hit_context_and_the_monster_bonus() {
    let mut world = sf_game::World::new(
        sf_game::MapGrid::flat(16),
        sf_game::JobTable::from_millis(&[]),
    );
    // A player-owned figure (owner 1) and an NPC figure (owner 0).
    let mut owned = Figure {
        owner: 1,
        level: 1,
        ..Figure::default()
    };
    owned.stats.dexterity.base = 25;
    world.insert(1, owned);
    world.insert(2, Figure::default());

    assert_eq!(world.hit_context(1).difficulty, 0);
    world.set_difficulty(1);
    assert_eq!(world.hit_context(1).difficulty, 1);
    // The player-owned figure's base rises; the NPC figure's does not.
    let target = Figure::default();
    let player_owned = world.figure(1).cloned().expect("figure 1");
    let easy = sf_game::combat::hit_chance_ctx(&player_owned, &target, world.hit_context(1));
    assert!(
        easy > sf_game::combat::hit_chance(&player_owned, &target, 0),
        "{easy}"
    );
    // The difficulty-2 monster bonus only hits an owner-0 attacker.
    assert!(!world.monster_damage_bonus(&player_owned));
    world.set_difficulty(2);
    assert!(
        !world.monster_damage_bonus(&player_owned),
        "a player-owned figure is unaffected"
    );
    let npc = world.figure(2).cloned().expect("figure 2");
    assert!(world.monster_damage_bonus(&npc));
}

/// RACE-01-19: the Ghost of the Forest — a race-3 (elf) figure of a hero-like job kind (9..=12)
/// with ten trees within fifteen cells carries FOREST_SPIRIT, and a figure under it, whatever its
/// unit, takes three quarters of any damage, a spell's included (0x006F4A57).
#[test]
fn the_ghost_of_the_forest_needs_ten_trees() {
    let mut world = sf_game::World::new(
        sf_game::MapGrid::flat(64),
        sf_game::JobTable::from_millis(&[]),
    );
    let elf = Figure {
        race: sf_game::race::ELF_RACE,
        unit_id: 546, // Druide
        cell: sf_game::Cell::new(20, 20),
        // The pass covers only hero-like job kinds 9..=12 (0x005C1510) — a summoned druid is 12.
        job: sf_game::JobRecord {
            task: 12,
            ..sf_game::JobRecord::default()
        },
        ..Figure::default()
    };
    world.insert(1, elf);
    let tree = |x, y| {
        sf_game::rts::objects::ResourceObject::placed(0x205, sf_game::Cell::new(x, y), 0, 80)
    };
    // Nine trees: no forest spirit.
    for i in 0..9u16 {
        world.rts.objects.resources.insert(i + 1, tree(18 + i, 20));
    }
    world.forest_spirit_pass();
    let mut f = world.figure(1).cloned().unwrap();
    assert!(!f.has_flag(sf_game::figure::figure_flags::FOREST_SPIRIT));
    // The tenth tree: the flag comes on, and every damage is cut to 75 %.
    world.rts.objects.resources.insert(20, tree(30, 25));
    world.forest_spirit_pass();
    f = world.figure(1).cloned().unwrap();
    assert!(f.has_flag(sf_game::figure::figure_flags::FOREST_SPIRIT));
    assert_eq!(world.forest_spirit_damage(&f, 100), 75);
    // An elf outside the six units of the mana rule, hit by a spell and by a blow.
    if let Some(elf) = world.figure_mut(1) {
        elf.unit_id = 10;
        elf.stats.life.base = 1000;
    }
    world.deal_spell_damage(0, 1, 100, false);
    assert_eq!(world.figure(1).unwrap().stats.life.used, 75);
    world.deal_damage(0, 1, 100);
    assert_eq!(world.figure(1).unwrap().stats.life.used, 150);
    // A tree beyond the radius does not count: remove one inside and the flag drops.
    world.rts.objects.resources.remove(&20);
    world.rts.objects.resources.insert(21, tree(60, 60));
    world.forest_spirit_pass();
    f = world.figure(1).cloned().unwrap();
    assert!(!f.has_flag(sf_game::figure::figure_flags::FOREST_SPIRIT));
    // Without the flag nothing is taken off.
    assert_eq!(world.forest_spirit_damage(&f, 100), 100);
}

/// RACE-01-24: the orcs' drummers (units 553 and 1249) carry War Cry (spell 1607, line 148) in
/// their spell list; the data row is a group ability that scales the blows of the friends it
/// reaches.
#[test]
fn the_orc_drummers_carry_war_cry() {
    let Some(db) = database() else {
        println!("skip: install absent");
        return;
    };
    let catalog = sf_game::spells::SpellCatalog::from_database(&db);
    for unit in [553u16, 1249] {
        assert!(catalog.unit_spells(unit).contains(&1607), "unit {unit}");
    }
    let row = catalog.row(1607).expect("spell 1607");
    assert_eq!(row.line, 148);
    println!(
        "war cry 1607: relation {} params {:?}",
        row.relation, row.params
    );
    // Duration, blow percent, friends and radius are all set.
    assert!(row.param(0) > 0 && row.param(1) > 100 && row.param(2) > 0 && row.param(3) > 0);
}
