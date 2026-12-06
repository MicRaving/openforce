// SPDX-License-Identifier: GPL-3.0-or-later
//! Corpus test: the typed tables decode every record of every shipped layer, and the field names
//! this crate gives them hold on the bytes.
//!
//! Without the installs the test reports that it skipped. The installs are opened read-only and
//! nothing is written anywhere.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use sf2_data::items::Item;
use sf2_data::tables::{
    Ability, Avatar, BuildingRts, Hero, NpcUnit, ObjectRecord, PlayerTemplate, Quest,
    ResourceRecord, RtsUnit, Skill, Spell, UnitCategory, XpRow,
};
use sf2_data::{Database, Value};

fn install_dir(variable: &str) -> Option<PathBuf> {
    let raw = std::env::var(variable).ok()?;
    let path = PathBuf::from(raw);
    path.is_dir().then_some(path)
}

fn open(install: &Path, relative: &str) -> Database {
    let path = install.join(relative);
    Database::open(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Every table this module types, with the record count each layer carries.
type Counts = &'static [(u16, u32)];

const GOLD_BASE: Counts = &[
    (9002, 307),
    (9005, 886),
    (9006, 68),
    (9008, 66),
    (9012, 31),
    (9014, 1908),
    (9015, 302),
    (9025, 598),
    (9027, 116),
    (9028, 56),
    (9029, 61),
    (9038, 400),
    (9049, 84),
];

const GOLD_ADDON1: Counts = &[
    (9002, 88),
    (9005, 600),
    (9006, 31),
    (9008, 13),
    (9012, 31),
    (9014, 414),
    (9025, 338),
    (9027, 22),
    (9028, 28),
    (9029, 50),
    (9038, 60),
    (9049, 70),
];

const FID_ADDON2: Counts = &[
    (9002, 404),
    (9005, 117),
    (9006, 17),
    (9008, 10),
    (9012, 31),
    (9014, 63),
    (9025, 88),
    (9027, 138),
    (9028, 3),
    (9029, 17),
    (9038, 1),
    (9049, 20),
];

const DOTP_ADDON2: Counts = &[
    (9002, 403),
    (9005, 117),
    (9006, 17),
    (9008, 10),
    (9012, 31),
    (9014, 63),
    (9025, 88),
    (9027, 138),
    (9028, 3),
    (9029, 17),
    (9038, 1),
    (9049, 20),
];

const DOTP_ADDON3: Counts = &[
    (9002, 5),
    (9005, 202),
    (9006, 0),
    (9008, 0),
    (9012, 31),
    (9014, 62),
    (9025, 308),
    (9027, 0),
    (9028, 2),
    (9029, 2),
    (9038, 0),
    (9049, 22),
];

const DLC: Counts = &[
    (9002, 9),
    (9005, 59),
    (9006, 0),
    (9008, 0),
    (9012, 31),
    (9014, 2),
    (9025, 134),
    (9027, 0),
    (9028, 4),
    (9029, 3),
    (9038, 0),
    (9049, 5),
];

/// The view of one record of a typed chunk, or `false` when it does not decode.
fn decodes(chunk: u16, record: &sf2_data::Record) -> bool {
    match chunk {
        9002 => Spell::of(record).is_some(),
        9005 => NpcUnit::of(record).is_some(),
        9006 => RtsUnit::of(record).is_some(),
        9008 => BuildingRts::of(record).is_some(),
        9012 => XpRow::of(record).is_some(),
        9014 => ObjectRecord::of(record).is_some(),
        9015 => ResourceRecord::of(record).is_some(),
        9025 => Quest::of(record).is_some(),
        9027 => Skill::of(record).is_some(),
        9028 => Avatar::of(record).is_some(),
        9029 => PlayerTemplate::of(record).is_some(),
        9038 => Ability::of(record).is_some(),
        9049 => Hero::of(record).is_some(),
        _ => panic!("chunk {chunk} has no typed view"),
    }
}

fn check_layer(db: &Database, expected: Counts, what: &str) {
    for (chunk, count) in expected {
        let declared = db
            .count(*chunk)
            .unwrap_or_else(|| panic!("{what}: chunk {chunk} missing"));
        assert_eq!(declared, *count, "{what}: chunk {chunk} declared count");
        let records = db
            .records(*chunk)
            .unwrap_or_else(|| panic!("{what}: chunk {chunk} did not decode"));
        assert_eq!(
            records.len() as u32,
            *count,
            "{what}: chunk {chunk} decoded"
        );
        for record in records {
            assert!(
                decodes(*chunk, record),
                "{what}: chunk {chunk} record {} does not decode into its typed view",
                record.index
            );
        }
    }
}

#[test]
fn every_layer_decodes_every_record_of_every_typed_table() {
    if let Some(install) = install_dir("SPELLFORCE2_INSTALL") {
        let base = open(&install, "base/data/GameData.cff");
        let addon = open(&install, "addon1/data/gamedata.cff");
        check_layer(&base, GOLD_BASE, "gold base");
        check_layer(&addon, GOLD_ADDON1, "gold addon1");
    } else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold Edition folder");
    }

    if let Some(install) = install_dir("SPELLFORCE2_FID") {
        for (relative, expected, what) in [
            ("base/data/GameData.cff", GOLD_BASE, "fid base"),
            ("addon1/data/GameData.cff", GOLD_ADDON1, "fid addon1"),
            ("addon2/data/GameData.cff", FID_ADDON2, "fid addon2"),
            ("dlc/data/GameData.cff", DLC, "fid dlc"),
        ] {
            let db = open(&install, relative);
            check_layer(&db, expected, what);
        }
    } else {
        eprintln!("skipped: set SPELLFORCE2_FID to the Faith in Destiny folder");
    }

    if let Some(install) = install_dir("SPELLFORCE2_DOTP") {
        for (relative, expected, what) in [
            ("base/data/GameData.cff", GOLD_BASE, "dotp base"),
            ("addon1/data/GameData.cff", GOLD_ADDON1, "dotp addon1"),
            ("addon2/data/GameData.cff", DOTP_ADDON2, "dotp addon2"),
            ("addon3/data/GameData.cff", DOTP_ADDON3, "dotp addon3"),
            ("dlc/data/GameData.cff", DLC, "dotp dlc"),
        ] {
            let db = open(&install, relative);
            check_layer(&db, expected, what);
        }
    } else {
        eprintln!("skipped: set SPELLFORCE2_DOTP to the Demons of the Past folder");
    }
}

fn find(records: &[sf2_data::Record], chunk: u16, id: u32) -> &sf2_data::Record {
    records
        .iter()
        .find(|record| match record.fields.first() {
            Some(Value::U32(first)) => *first == id,
            Some(Value::Group(share)) => share.first() == Some(&Value::U32(id)),
            _ => false,
        })
        .unwrap_or_else(|| panic!("chunk {chunk}: no record with id {id}"))
}

#[test]
fn the_named_fields_hold_the_specimens() {
    let Some(install) = install_dir("SPELLFORCE2_INSTALL") else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold Edition folder");
        return;
    };
    let base = open(&install, "base/data/GameData.cff");

    // NPC 72 "Nightfall Scout": the share's names and the NPC's attack (SF2-DB-UNITLAYOUT).
    let record = find(base.records(9005).unwrap(), 9005, 72);
    let npc = NpcUnit::of(record).expect("an NPC record");
    let share = npc.share();
    assert_eq!(share.category(), Some(UnitCategory::Npc));
    assert_eq!(share.health(), Some(180));
    assert_eq!(share.mana(), Some(220));
    assert_eq!(share.armor_class(), Some(7));
    assert_eq!(share.race(), Some(4));
    assert_eq!(share.flags(), Some(4));
    assert_eq!(share.body_dimension(), Some(2));
    assert_eq!(share.size_class(), Some(1));
    assert_eq!(share.angle_degrees(), Some(600));
    assert_eq!(share.unknown_0x54(), Some(1.0));
    assert_eq!(share.unknown_0x60(), Some(47));
    assert_eq!(
        share.figure_path(),
        Some("base/gfx/figures/fraction_3/figure_darkelf_shadowblade")
    );
    assert_eq!(
        share.sound_set(),
        Some("base/sound/figure_darkelf_shadowblade.xml")
    );
    assert_eq!(share.display_name(), Some("Nightfall Scout\r\n"));
    assert_eq!(share.category_text(), Some("Pact - Darkelf"));
    assert_eq!(share.subgroup(), Some("Generic - Base"));
    let attachments: Vec<u8> = share.attachments().iter().map(|a| a.slot).collect();
    assert_eq!(attachments, vec![5, 7, 8]);
    assert_eq!(npc.version(), Some(1));
    let attacks = npc.attacks().expect("an attack list");
    let entries = attacks.entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].duration_ms(), Some(1500));
    assert_eq!(entries[0].kind(), Some(1));
    let damage = entries[0].damage();
    assert_eq!(damage.len(), 1);
    assert_eq!(damage[0].kind, 1);
    assert_eq!(damage[0].min, 6.0);
    assert_eq!(damage[0].max, 24.0);

    // Spell 23 "Benefactions": the named parameter ids and kinds (SF2-DB.md, sf2rules 2.4).
    let record = find(base.records(9002).unwrap(), 9002, 23);
    let spell = Spell::of(record).expect("a spell record");
    assert_eq!(
        spell.parameter(sf2_data::tables::spell::PARAM_MANA_COST),
        Some(150)
    );
    assert_eq!(
        spell.parameter(sf2_data::tables::spell::PARAM_CAST_TIME_MS),
        Some(1000)
    );
    assert_eq!(
        spell.parameter(sf2_data::tables::spell::PARAM_RECAST_MS),
        Some(60000)
    );
    assert_eq!(
        spell.parameter(sf2_data::tables::spell::PARAM_STRENGTH),
        Some(50)
    );
    let effects = spell.effects();
    assert_eq!(effects.len(), 3);
    assert!(effects[0].effect_path.ends_with("_Cast.xml"));

    // The XP table: levels 1…31 in order, the xp column rising, 270,000 at level 30.
    let rows: Vec<XpRow> = base
        .records(9012)
        .unwrap()
        .iter()
        .map(|record| XpRow::of(record).expect("an XP row"))
        .collect();
    assert_eq!(rows.len(), 31);
    for (index, row) in rows.iter().enumerate() {
        assert_eq!(row.level as usize, index + 1);
        if index > 0 {
            assert!(
                rows[index - 1].xp < row.xp,
                "the xp column is not rising at level {}",
                row.level
            );
        }
    }
    assert_eq!(rows[29].xp, 270_000);
    assert_eq!(rows[30].xp, 430_000_000);

    // Skill 9: its prerequisite is skill 8, it gives health and mana but no armour, and the fourth
    // `u16` is the number of other learned nodes the node asks for (it is the field FiD/DotP's
    // addon2 layer rebalances 3 -> 6).
    let record = find(base.records(9027).unwrap(), 9027, 9);
    let skill = Skill::of(record).expect("a skill record");
    assert_eq!(skill.prerequisite_id(), Some(8));
    assert_eq!(skill.name(), Some("Heavy Combat Arts Apprentice"));
    assert_eq!(skill.armour(), Some(0));
    assert_eq!(skill.health(), Some(240));
    assert_eq!(skill.mana(), Some(160));
    assert_eq!(skill.required_learned_nodes(), Some(3));

    // Ability 42 carries both spellings of its name (SF2-DB-STRING).
    let record = find(base.records(9038).unwrap(), 9038, 42);
    let ability = Ability::of(record).expect("an ability record");
    assert_eq!(ability.display_name(), Some("Walkspeed Slow"));
    assert_eq!(ability.internal_name(), Some("WalkspeedSlow"));

    // Hero 8 "Bor": the look, the points it adds and no companion mark; the template key, the
    // default name and two starting items - the chest and the main hand.
    let record = find(base.records(9049).unwrap(), 9049, 8);
    let hero = Hero::of(record).expect("a hero record");
    assert_eq!(hero.share().category(), Some(UnitCategory::Hero));
    assert_eq!(hero.version(), Some(4));
    assert_eq!(hero.look(), Some(66));
    assert_eq!(hero.starting_skill_points(), Some(0));
    assert_eq!(hero.companion_mark(), Some(0));
    assert_eq!(hero.template(), Some("HeroBor"));
    assert_eq!(hero.name(), Some("Bor"));
    let items = hero.starting_equipment();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].slot, 7);
    assert_eq!(items[0].item, 9);
    assert_eq!(items[1].slot, 6);
    assert_eq!(items[1].item, 257);
    let rows = hero.skill_rows();
    assert_eq!(rows.len(), 24);
    assert_eq!((rows[0].order, rows[0].skill, rows[0].automatic), (1, 5, 1));
    assert_eq!((rows[3].order, rows[3].skill, rows[3].automatic), (4, 8, 1));
    assert!(rows.iter().all(|row| row.automatic <= 1));

    // Item 173, the new campaign avatar's chest: 10 armour / 100 health / 100 mana, the first
    // three `u16` after the id and the class byte (SF2-HEROES-A-EQUIP).
    let record = find(base.records(9001).unwrap(), 9001, 173);
    let item = sf2_data::items::Item::equipment(record).expect("an equipment record");
    assert_eq!(item.pool_values(), Some((10, 100, 100)));
    let record = find(base.records(9001).unwrap(), 9001, 172);
    let item = sf2_data::items::Item::equipment(record).expect("an equipment record");
    assert_eq!(item.pool_values(), Some((0, 10, 10)));
    // Generic base 172 carries the same three bases as floats (health, mana, armour).
    let record = find(base.records(9030).unwrap(), 9030, 172);
    let item = sf2_data::items::Item::generic(record).expect("a generic record");
    let pools = item.generic_pools().expect("generic pools");
    assert!((pools.health - 10.0).abs() < 0.001);
    assert!((pools.mana - 10.0).abs() < 0.001);
    assert!(pools.armour.abs() < 0.001);

    // Quest 15 is the prologue: its tag is `Prolog` (SF2-DB-FIELD).
    let record = find(base.records(9025).unwrap(), 9025, 15);
    let quest = Quest::of(record).expect("a quest record");
    assert_eq!(quest.tag(), Some("Prolog"));

    // Template 2 "TestMatz" starts with avatar 1 and four heroes.
    let record = find(base.records(9029).unwrap(), 9029, 2);
    let template = PlayerTemplate::of(record).expect("a template record");
    assert_eq!(template.avatar_id(), Some(1));
    assert_eq!(template.name(), Some("TestMatz"));
    assert_eq!(template.heroes(), vec![6, 8, 9, 10]);
    let buildings = template.buildings();
    assert_eq!(buildings[0].building, 115);
    assert_eq!(buildings[0].upgrade, 0);
    assert_eq!(buildings[5].building, 0);
    assert_eq!(buildings[5].upgrade, 6);

    // Object 8 "treasure_crystal_medium": the flag byte, the category pair and the model path a
    // map's object `kind` resolves to (SF2-DB-FIELD-9014, SF2-MAP M25).
    let record = find(base.records(9014).unwrap(), 9014, 8);
    let object = ObjectRecord::of(record).expect("an object record");
    assert_eq!(object.version(), 3);
    assert_eq!(object.flags(), Some(8));
    assert_eq!(object.unknown_0x06(), Some(1));
    assert_eq!(object.name(), Some("treasure_crystal_medium"));
    assert_eq!(object.category(), Some("prop"));
    assert_eq!(object.subcategory(), Some("treasure_chest"));
    assert_eq!(
        object.model_paths(),
        vec!["base/gfx/objects/rock/crystal/object_prop_rock_crystal_loot01"]
    );
    // Object 6 is the editor's test row: its category is the editor marker `!TEST`.
    let record = find(base.records(9014).unwrap(), 9014, 6);
    let object = ObjectRecord::of(record).expect("the test object");
    assert_eq!(object.name(), Some("test"));
    assert_eq!(object.category(), Some("!TEST"));
    assert_eq!(
        object.model_paths(),
        vec!["base/gfx/objects/editor_replacement_dummy"]
    );

    // Resource 6 "stone 1000": goods 1 (stone), amount 1000, the two unnamed floats and six
    // model parts (SF2-DB-FIELD-9015).
    let record = find(base.records(9015).unwrap(), 9015, 6);
    let resource = ResourceRecord::of(record).expect("a resource record");
    assert_eq!(resource.id(), Some(6));
    assert_eq!(resource.goods(), Some(1));
    assert_eq!(resource.amount(), Some(1000));
    assert_eq!(resource.unknown_0x07(), Some(0.5));
    assert_eq!(resource.unknown_0x0b(), Some(1.0));
    assert_eq!(resource.name(), Some("stone 1000"));
    assert_eq!(resource.unknown_string_second(), Some("Stein 1000"));
    assert_eq!(resource.category(), Some("stone"));
    assert_eq!(resource.subcategory(), Some(""));
    assert_eq!(resource.parts().len(), 6);
    assert_eq!(
        resource.model_paths()[0],
        "base/gfx/objects/object_resource_stone1"
    );

    // The one ability record of the FiD/DotP addon2 layer: the typed view still decodes it.
    if let Some(fid) = install_dir("SPELLFORCE2_FID") {
        let addon2 = open(&fid, "addon2/data/GameData.cff");
        let record = addon2.records(9038).and_then(|records| records.first());
        if let Some(record) = record {
            assert!(Ability::of(record).is_some());
        }
        // The rebalance the field-name section cites: skill 9's required-node count is 6 in addon2.
        let record = find(addon2.records(9027).unwrap(), 9027, 9);
        let skill = Skill::of(record).expect("a re-listed skill record");
        assert_eq!(skill.required_learned_nodes(), Some(6));
    }
}

/// Every id a named reference field holds resolves in the table it points at.
#[test]
fn the_named_references_resolve_within_their_tables() {
    let Some(install) = install_dir("SPELLFORCE2_INSTALL") else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold Edition folder");
        return;
    };
    let base = open(&install, "base/data/GameData.cff");
    let addon = open(&install, "addon1/data/gamedata.cff");

    let mut skill_ids: BTreeSet<u32> = BTreeSet::new();
    let mut ability_ids: BTreeSet<u32> = BTreeSet::new();
    let mut hero_ids: BTreeSet<u32> = BTreeSet::new();
    let mut npc_ids: BTreeSet<u32> = BTreeSet::new();
    let mut rts_ids: BTreeSet<u32> = BTreeSet::new();
    let mut avatar_ids: BTreeSet<u32> = BTreeSet::new();
    let mut building_ids: BTreeSet<u32> = BTreeSet::new();
    let mut equipment_ids: BTreeSet<u32> = BTreeSet::new();
    let mut xp_values: BTreeSet<u32> = BTreeSet::new();

    for db in [&base, &addon] {
        for record in db.records(9001).unwrap() {
            if let Some(Value::U32(id)) = record.fields.first() {
                equipment_ids.insert(*id);
            }
        }
        for record in db.records(9012).unwrap() {
            xp_values.insert(XpRow::of(record).expect("an XP row").xp);
        }
        for record in db.records(9027).unwrap() {
            skill_ids.insert(Skill::of(record).expect("a skill").id().unwrap());
        }
        for record in db.records(9038).unwrap() {
            ability_ids.insert(Ability::of(record).expect("an ability").id().unwrap());
        }
        for record in db.records(9049).unwrap() {
            hero_ids.insert(Hero::of(record).expect("a hero").share().id().unwrap());
        }
        for record in db.records(9005).unwrap() {
            npc_ids.insert(NpcUnit::of(record).expect("an NPC").share().id().unwrap());
        }
        for record in db.records(9006).unwrap() {
            rts_ids.insert(
                RtsUnit::of(record)
                    .expect("an RTS unit")
                    .share()
                    .id()
                    .unwrap(),
            );
        }
        for record in db.records(9028).unwrap() {
            avatar_ids.insert(Avatar::of(record).expect("an avatar").share().id().unwrap());
        }
        for record in db.records(9008).unwrap() {
            let building = BuildingRts::of(record).expect("an RTS building");
            building_ids.insert(u32::from(building.share().id().unwrap()));
        }
    }

    let mut checked_references = 0usize;
    for db in [&base, &addon] {
        for record in db.records(9027).unwrap() {
            let skill = Skill::of(record).expect("a skill");
            let prerequisite = skill.prerequisite_id().unwrap();
            assert!(
                prerequisite == 0 || skill_ids.contains(&prerequisite),
                "skill {:?}: prerequisite {prerequisite} is not a skill",
                skill.id()
            );
            for ability in skill.ability_ids() {
                assert!(
                    ability_ids.contains(&ability),
                    "skill {:?}: ability {ability} is not in chunk 9038",
                    skill.id()
                );
                checked_references += 1;
            }
        }
        for record in db.records(9029).unwrap() {
            let template = PlayerTemplate::of(record).expect("a template");
            for hero in template.heroes() {
                assert!(
                    hero_ids.contains(&hero),
                    "template {:?}: hero {hero} is not in chunk 9049",
                    template.id()
                );
                checked_references += 1;
            }
        }
        for record in db.records(9006).unwrap() {
            let unit = RtsUnit::of(record).expect("an RTS unit");
            for building in unit.building_ids() {
                assert!(
                    building_ids.contains(&u32::from(building)),
                    "RTS unit {:?}: building {building} is not in chunk 9008",
                    unit.share().id()
                );
                checked_references += 1;
            }
        }
        for record in db.records(9025).unwrap() {
            let quest = Quest::of(record).expect("a quest");
            for reference in quest.unit_references() {
                let known = match reference.category {
                    UnitCategory::Npc => npc_ids.contains(&reference.id),
                    UnitCategory::Rts => rts_ids.contains(&reference.id),
                    UnitCategory::Hero => hero_ids.contains(&reference.id),
                    UnitCategory::Avatar => avatar_ids.contains(&reference.id),
                    UnitCategory::Other(_) => false,
                };
                assert!(
                    known,
                    "quest {:?}: unit {} ({:?}) is not in its class's chunk",
                    quest.id(),
                    reference.id,
                    reference.category
                );
                checked_references += 1;
            }
        }
        for chunk in [9049u16, 9028] {
            for record in db.records(chunk).unwrap() {
                let (equipment, character) = if chunk == 9049 {
                    let hero = Hero::of(record).expect("a hero");
                    (hero.starting_equipment(), hero.share().id())
                } else {
                    let avatar = Avatar::of(record).expect("an avatar");
                    (avatar.starting_equipment(), avatar.share().id())
                };
                let _ = character;
                for entry in equipment {
                    assert_eq!(
                        entry.spec.len(),
                        14,
                        "chunk {chunk}: an entry's spec is 14 bytes"
                    );
                    assert!(
                        (1..=7).contains(&entry.slot),
                        "chunk {chunk}: equipment slot {} is outside 1…7",
                        entry.slot
                    );
                    assert!(
                        entry.item == 0 || equipment_ids.contains(&entry.item),
                        "chunk {chunk}: item {} is not in chunk 9001 and is not generated",
                        entry.item
                    );
                    checked_references += 1;
                }
            }
        }
    }
    assert!(!xp_values.is_empty(), "the XP table carries rows");
    eprintln!("{checked_references} named references checked");
    assert!(checked_references > 1_000);
}

/// The record shapes are what the plan says: no typed view is handed a record of another chunk.
/// The RTS names of `SF2-RTS-FIELDS` against the measurements `SF2-RTS` states for the base
/// database (population costs, limits, upgrade entries, cost kinds).
#[test]
fn the_rts_economy_fields_hold_the_measurements() {
    let Some(install) = install_dir("SPELLFORCE2_INSTALL") else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold Edition folder");
        return;
    };
    let base = open(&install, "base/data/GameData.cff");

    // Units: population cost {0: 8, 1: 35, 2: 14, 3: 8, 5: 3}; costs are silver (4) and lenya (5).
    let mut by_pop = std::collections::BTreeMap::<u8, usize>::new();
    for record in base.records(9006).unwrap() {
        let unit = RtsUnit::of(record).expect("an RTS unit");
        *by_pop.entry(unit.pop_cost().unwrap()).or_default() += 1;
        for (kind, _) in unit.costs() {
            assert!(matches!(kind, 4 | 5), "unit costs are silver or lenya");
        }
        // Every unit that costs goods trains for 4 to 75 seconds (the unpriced test row does not).
        if !unit.costs().is_empty() {
            assert!((4000..=75_000).contains(&unit.build_time_ms().unwrap()));
        }
    }
    assert_eq!(by_pop.get(&5), Some(&3), "the three Titans cost 5");
    assert_eq!(by_pop.get(&1), Some(&35));

    // Buildings: the headquarters hold 10 and three 30 s upgrades of 300 stone.
    let mut headquarters = 0;
    for record in base.records(9008).unwrap() {
        let building = BuildingRts::of(record).expect("an RTS building");
        let name = building.share().name().unwrap();
        if name.ends_with("Headquarter") {
            headquarters += 1;
            assert_eq!(building.unit_limit(), Some(10), "{name}");
            let upgrades = building.upgrades();
            let ids: Vec<_> = upgrades.iter().filter_map(|u| u.upgrade_id()).collect();
            // Three levels; the Realm ones are 11, 12, 13 and the Titan rows of the unit table
            // name the same ids per faction (Pact 28, 30, 32; Clans 29, 31, 33).
            assert_eq!(ids.len(), 3, "{name}");
            if name.starts_with("Realm") {
                assert_eq!(ids, vec![11, 12, 13], "{name}");
            }
            for upgrade in upgrades {
                assert_eq!(upgrade.build_time_ms(), Some(30_000), "{name}");
                // Realm 300 stone a level (Pact 200, Clans 400): stone only, one entry.
                assert_eq!(upgrade.costs().len(), 1, "{name}");
                assert_eq!(upgrade.costs()[0].0, 1, "{name}");
                if name.starts_with("Realm") {
                    assert_eq!(upgrade.costs(), vec![(1, 300)], "{name}");
                }
            }
        }
        let (a, b) = building.share().footprint().unwrap();
        assert!(a.is_finite() && b.is_finite());
        // A building's own cost list names each goods kind once: the repeated kinds an early probe
        // saw were its upgrade entries' lists, read after its own.
        let own = building.costs();
        let kinds: std::collections::BTreeSet<u8> = own.iter().map(|(kind, _)| *kind).collect();
        assert_eq!(kinds.len(), own.len(), "{name}: {own:?}");
        if name.ends_with("Headquarter") {
            assert!(own.iter().all(|(kind, _)| *kind == 1), "{name}: stone only");
        }
    }
    assert!(headquarters >= 1, "the base database has headquarters");
}

#[test]
fn a_typed_view_refuses_another_chunks_record() {
    let Some(install) = install_dir("SPELLFORCE2_INSTALL") else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold Edition folder");
        return;
    };
    let base = open(&install, "base/data/GameData.cff");
    for (chunk, source) in [
        (9002u16, 9005u16),
        (9014, 9002),
        (9015, 9014),
        (9025, 9027),
        (9029, 9038),
    ] {
        let record = &base.records(source).unwrap()[0];
        assert!(
            !decodes(chunk, record),
            "chunk {chunk}'s view accepted a record of chunk {source}"
        );
    }
}

/// The resource table's addon payloads carry no record: `u32 count = 0`, and four extra bytes the
/// loader never reads in some layers (SF2-DB O10). Such a chunk either stays preserved (the
/// exact-fit rule) or, when the payload ends after the count, decodes as zero records - never as a
/// row.
#[test]
fn every_addon_layer_ships_an_empty_resource_chunk() {
    let mut checked = 0usize;
    for (variable, layers) in [
        ("SPELLFORCE2_INSTALL", &["addon1/data/gamedata.cff"][..]),
        (
            "SPELLFORCE2_FID",
            &[
                "addon1/data/gamedata.cff",
                "addon2/data/GameData.cff",
                "dlc/data/GameData.cff",
            ][..],
        ),
        (
            "SPELLFORCE2_DOTP",
            &[
                "addon1/data/gamedata.cff",
                "addon2/data/GameData.cff",
                "addon3/data/GameData.cff",
                "dlc/data/GameData.cff",
            ][..],
        ),
    ] {
        let Some(install) = install_dir(variable) else {
            eprintln!("skipped: {variable} is not set");
            continue;
        };
        for relative in layers {
            let path = install.join(relative);
            if !path.is_file() {
                continue;
            }
            let db = open(&install, relative);
            assert_eq!(
                db.count(9015),
                Some(0),
                "{relative}: the resource chunk declares no record"
            );
            if let Some(records) = db.records(9015) {
                assert!(
                    records.is_empty(),
                    "{relative}: the empty resource payload decoded into a row"
                );
            }
            checked += 1;
        }
    }
    eprintln!("{checked} addon layers carry the empty 9015 payload");
}

/// The measured shape of the two tables over every shipped layer: ids unique per layer, every row
/// decoded into its typed view, a non-empty model path per part, the goods range of 9015 and the
/// part counts `SF2-DB-FIELD-9014/9015` state.
#[test]
fn the_object_and_resource_fields_hold_the_census() {
    // Measured per layer: base 1,908 records / 2,167 parts and addon1 414 / 487 in every install,
    // addon2 63 / 70 (FiD and DotP), addon3 62 / 87 (DotP), dlc 2 / 5 (FiD and DotP). Each
    // install holds 302 resource records / 386 parts.
    for (variable, objects, parts) in [
        ("SPELLFORCE2_INSTALL", 2_322, 2_654),
        ("SPELLFORCE2_FID", 2_387, 2_729),
        ("SPELLFORCE2_DOTP", 2_449, 2_816),
    ] {
        let Some(install) = install_dir(variable) else {
            eprintln!("skipped: {variable} is not set to an install folder");
            continue;
        };
        let mut object_records = 0usize;
        let mut object_parts = 0usize;
        let mut resource_records = 0usize;
        let mut resource_parts = 0usize;
        for relative in [
            "base/data/GameData.cff",
            "addon1/data/gamedata.cff",
            "addon2/data/GameData.cff",
            "addon3/data/GameData.cff",
            "dlc/data/GameData.cff",
        ] {
            if !install.join(relative).is_file() {
                continue;
            }
            let db = open(&install, relative);
            let Some(records) = db.records(9014) else {
                panic!("{variable} {relative}: 9014 did not decode");
            };
            let mut ids = BTreeSet::new();
            for record in records {
                let object = ObjectRecord::of(record).unwrap_or_else(|| {
                    panic!(
                        "{variable} {relative}: 9014 record {} does not decode",
                        record.index
                    )
                });
                assert_eq!(object.version(), 3, "{variable} {relative}");
                let id = object.id().unwrap_or_else(|| {
                    panic!(
                        "{variable} {relative}: 9014 record {} has no id",
                        record.index
                    )
                });
                assert!(
                    ids.insert(id),
                    "{variable} {relative}: 9014 carries the id {id} twice"
                );
                for part in object.parts() {
                    assert!(
                        !part.path.is_empty(),
                        "{variable} {relative}: object {id} has a part without a model path"
                    );
                    assert_eq!(part.unknown_0x05, 0, "{variable} {relative}: object {id}");
                    object_parts += 1;
                }
                object_records += 1;
            }
            // The resource table decodes only where it has rows; its empty addon payload is the
            // preserved chunk the test above pins down.
            if let Some(records) = db.records(9015) {
                let mut ids = BTreeSet::new();
                for record in records {
                    let resource = ResourceRecord::of(record).unwrap_or_else(|| {
                        panic!(
                            "{variable} {relative}: 9015 record {} does not decode",
                            record.index
                        )
                    });
                    let id = resource.id().unwrap();
                    assert!(
                        ids.insert(id),
                        "{variable} {relative}: 9015 carries the id {id} twice"
                    );
                    let goods = resource.goods().unwrap();
                    assert!(
                        (1..=5).contains(&goods),
                        "{variable} {relative}: resource {id} has goods {goods}"
                    );
                    assert!(
                        resource.amount().unwrap() > 0,
                        "{variable} {relative}: resource {id} has no amount"
                    );
                    assert_eq!(resource.unknown_0x07(), Some(0.5), "{variable} {relative}");
                    for part in resource.parts() {
                        assert!(
                            !part.path.is_empty(),
                            "{variable} {relative}: resource {id}"
                        );
                        resource_parts += 1;
                    }
                    resource_records += 1;
                }
            }
        }
        eprintln!(
            "{variable}: 9014: {object_records} records / {object_parts} parts; 9015: \
             {resource_records} records / {resource_parts} parts"
        );
        assert_eq!(object_records, objects, "{variable}: 9014 census");
        assert_eq!(object_parts, parts, "{variable}: 9014 part census");
        assert_eq!(resource_records, 302, "{variable}: 9015 census");
        assert_eq!(resource_parts, 386, "{variable}: 9015 part census");
    }
}

/// Every map's object and object-resource `kind` is an id of its database table (`SF2-MAP` M25):
/// `1001` → 9014 and `1003` → 9015 over all 112 Gold maps.
#[test]
fn every_map_object_and_resource_kind_is_a_database_id() {
    let Some(install) = install_dir("SPELLFORCE2_INSTALL") else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold Edition folder");
        return;
    };
    let base = open(&install, "base/data/GameData.cff");
    let addon = open(&install, "addon1/data/gamedata.cff");
    let mut object_ids = BTreeSet::new();
    for db in [&base, &addon] {
        for record in db.records(9014).unwrap() {
            object_ids.insert(
                ObjectRecord::of(record)
                    .expect("an object record")
                    .id()
                    .unwrap(),
            );
        }
    }
    let mut resource_ids = BTreeSet::new();
    for record in base.records(9015).unwrap() {
        resource_ids.insert(
            ResourceRecord::of(record)
                .expect("a resource record")
                .id()
                .unwrap(),
        );
    }

    let mut mount = sf2_pak::Mount::new();
    for dir in ["base/pak", "addon1/pak", "addon2/pak", "pak"] {
        let path = install.join(dir);
        if path.is_dir() {
            mount
                .mount_dir(&path)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        }
    }
    let keys: Vec<&str> = mount
        .keys()
        .into_iter()
        .filter(|key| key.to_ascii_lowercase().ends_with(".map"))
        .collect();
    assert_eq!(keys.len(), 112, "the Gold install ships 112 distinct maps");

    let mut objects = 0usize;
    let mut resources = 0usize;
    let mut object_kinds = BTreeSet::new();
    let mut resource_kinds = BTreeSet::new();
    for key in &keys {
        let image = mount.read(key).unwrap_or_else(|e| panic!("{key}: {e}"));
        let map = sf2_map::Map::parse(&image).unwrap_or_else(|e| panic!("{key}: {e}"));
        if let Some(chunk) = map.chunk(1001) {
            let parsed = sf2_map::Objects::parse(chunk.raw())
                .unwrap_or_else(|e| panic!("{key}: chunk 1001: {e}"));
            for object in parsed.objects() {
                let kind = object.kind();
                assert!(
                    object_ids.contains(&kind),
                    "{key}: object kind {kind} is not an id of chunk 9014"
                );
                object_kinds.insert(kind);
                objects += 1;
            }
        }
        if let Some(chunk) = map.chunk(1003) {
            let parsed = sf2_map::ObjectResources::parse(chunk.raw())
                .unwrap_or_else(|e| panic!("{key}: chunk 1003: {e}"));
            for resource in parsed.resources() {
                let kind = resource.kind();
                assert!(
                    resource_ids.contains(&kind),
                    "{key}: resource kind {kind} is not an id of chunk 9015"
                );
                resource_kinds.insert(kind);
                resources += 1;
            }
        }
    }
    eprintln!(
        "{objects} objects / {} kinds, {resources} resources / {} kinds over {} maps",
        object_kinds.len(),
        resource_kinds.len(),
        keys.len()
    );
    assert_eq!(objects, 245_076, "the object records over the 112 maps");
    assert_eq!(
        resources, 61_866,
        "the object-resource records over the 112 maps"
    );
    assert_eq!(object_kinds.len(), 1_894, "distinct object kinds");
    assert_eq!(resource_kinds.len(), 276, "distinct resource kinds");
}

/// The measured ranges of the fields the hero, avatar, skill and item views name, over every layer
/// of the Gold, FiD and DotP stacks (`SF2-DB-FIELD-9001`, `-9027`, `-9028`, `-9029`, `-9030`,
/// `-9049`), and the ids they hold must resolve inside their own stack.
///
/// The ranges are the shipped extremes: a 9027 node's armour is 0 in every record, health and mana
/// are at most 500, and the required-node count is at most 26; an avatar's level is 1..30, its
/// skill points at most 100 and its xp at most the last row of chunk 9012 (430,000,000); a hero's
/// starting points are 0..5, its companion mark 0..1 and its skill rows' automatic word 0..1.
/// Six chunk-9008 building ids that three editor test templates name (`114`, `117`, `132`, `135`,
/// `148`, `151`) have no row in the base table; every other building and every upgrade resolves.
#[test]
fn the_hero_skill_and_item_fields_hold_the_census() {
    let mut layers = 0usize;
    let mut skill_rows = 0usize;
    let mut avatars = 0usize;
    let mut heroes = 0usize;
    let mut templates = 0usize;
    let mut building_refs = 0usize;
    let mut dangling = BTreeSet::new();
    let mut equipment_rows = 0usize;
    let mut generic_rows = 0usize;

    for (variable, files) in [
        (
            "SPELLFORCE2_INSTALL",
            &["base/data/GameData.cff", "addon1/data/gamedata.cff"][..],
        ),
        (
            "SPELLFORCE2_FID",
            &[
                "base/data/GameData.cff",
                "addon1/data/GameData.cff",
                "addon2/data/GameData.cff",
                "dlc/data/GameData.cff",
            ][..],
        ),
        (
            "SPELLFORCE2_DOTP",
            &[
                "base/data/GameData.cff",
                "addon1/data/GameData.cff",
                "addon2/data/GameData.cff",
                "addon3/data/GameData.cff",
                "dlc/data/GameData.cff",
            ][..],
        ),
    ] {
        let Some(install) = install_dir(variable) else {
            eprintln!("skipped: {variable} is not set");
            continue;
        };
        let databases: Vec<(&str, Database)> = files
            .iter()
            .filter(|relative| install.join(*relative).is_file())
            .map(|relative| (*relative, open(&install, relative)))
            .collect();

        // The ids the whole stack resolves against.
        let mut look_ids = BTreeSet::new();
        let mut skill_ids = BTreeSet::new();
        let mut avatar_ids = BTreeSet::new();
        let mut hero_ids = BTreeSet::new();
        let mut building_ids = BTreeSet::new();
        let mut upgrade_ids = BTreeSet::new();
        let mut equipment_ids = BTreeSet::new();
        let mut generic_ids = BTreeSet::new();
        for (_, db) in &databases {
            if let Some(records) = db.records(9013) {
                for record in records {
                    if let Some(Value::U32(id)) = record.fields.first() {
                        look_ids.insert(*id);
                    }
                }
            }
            if let Some(records) = db.records(9027) {
                for record in records {
                    if let Some(id) = Skill::of(record).and_then(|s| s.id()) {
                        skill_ids.insert(id);
                    }
                }
            }
            if let Some(records) = db.records(9028) {
                for record in records {
                    if let Some(id) = Avatar::of(record).and_then(|a| a.share().id()) {
                        avatar_ids.insert(id);
                    }
                }
            }
            if let Some(records) = db.records(9049) {
                for record in records {
                    if let Some(id) = Hero::of(record).and_then(|h| h.share().id()) {
                        hero_ids.insert(id);
                    }
                }
            }
            if let Some(records) = db.records(9008) {
                for record in records {
                    let building = BuildingRts::of(record).expect("an RTS building");
                    building_ids.insert(u32::from(building.share().id().unwrap()));
                    for upgrade in building.upgrades() {
                        if let Some(id) = upgrade.upgrade_id() {
                            upgrade_ids.insert(u32::from(id));
                        }
                    }
                }
            }
            if let Some(records) = db.records(9001) {
                for record in records {
                    if let Some(Value::U32(id)) = record.fields.first() {
                        equipment_ids.insert(*id);
                    }
                }
            }
            if let Some(records) = db.records(9030) {
                for record in records {
                    if let Some(Value::U32(id)) = record.fields.first() {
                        generic_ids.insert(*id);
                    }
                }
            }
        }

        for (relative, db) in &databases {
            layers += 1;
            let what = format!("{variable} {relative}");

            if let Some(records) = db.records(9027) {
                for record in records {
                    let skill = Skill::of(record).expect("a skill record");
                    let id = skill.id().unwrap();
                    assert_eq!(skill.armour(), Some(0), "{what}: skill {id} armour");
                    let health = skill.health().unwrap();
                    let mana = skill.mana().unwrap();
                    assert!(health <= 500, "{what}: skill {id} health {health}");
                    assert!(mana <= 500, "{what}: skill {id} mana {mana}");
                    let required = skill.required_learned_nodes().unwrap();
                    assert!(required <= 26, "{what}: skill {id} required {required}");
                    skill_rows += 1;
                }
            }

            if let Some(records) = db.records(9028) {
                for record in records {
                    let avatar = Avatar::of(record).expect("an avatar record");
                    let id = avatar.share().id().unwrap();
                    let look = avatar.look().unwrap();
                    assert!(
                        look_ids.contains(&u32::from(look)),
                        "{what}: avatar {id} look {look}"
                    );
                    let level = avatar.level().unwrap();
                    assert!(
                        (1..=30).contains(&level),
                        "{what}: avatar {id} level {level}"
                    );
                    assert!(
                        avatar.skill_points().unwrap() <= 100,
                        "{what}: avatar {id} points"
                    );
                    assert!(
                        avatar.xp().unwrap() <= 430_000_000,
                        "{what}: avatar {id} xp"
                    );
                    for skill in avatar.learned_skills() {
                        assert!(
                            skill_ids.contains(&skill),
                            "{what}: avatar {id} learned {skill}"
                        );
                    }
                    avatars += 1;
                }
            }

            if let Some(records) = db.records(9049) {
                for record in records {
                    let hero = Hero::of(record).expect("a hero record");
                    let id = hero.share().id().unwrap();
                    let look = hero.look().unwrap();
                    assert!(
                        look_ids.contains(&u32::from(look)),
                        "{what}: hero {id} look {look}"
                    );
                    assert!(
                        hero.starting_skill_points().unwrap() <= 5,
                        "{what}: hero {id} points"
                    );
                    assert!(
                        hero.companion_mark().unwrap() <= 1,
                        "{what}: hero {id} companion"
                    );
                    for row in hero.skill_rows() {
                        assert!(
                            row.automatic <= 1,
                            "{what}: hero {id} automatic {}",
                            row.automatic
                        );
                        assert!(
                            skill_ids.contains(&row.skill),
                            "{what}: hero {id} skill {}",
                            row.skill
                        );
                    }
                    heroes += 1;
                }
            }

            if let Some(records) = db.records(9029) {
                for record in records {
                    let template = PlayerTemplate::of(record).expect("a template record");
                    let id = template.id().unwrap();
                    let avatar = template.avatar_id().unwrap();
                    assert!(
                        avatar_ids.contains(&avatar),
                        "{what}: template {id} avatar {avatar}"
                    );
                    for building in template.buildings() {
                        assert!(
                            (building.building != 0) ^ (building.upgrade != 0),
                            "{what}: template {id} names both or neither id"
                        );
                        if building.upgrade != 0 {
                            assert!(
                                upgrade_ids.contains(&building.upgrade),
                                "{what}: template {id} upgrade {}",
                                building.upgrade
                            );
                        } else if !building_ids.contains(&u32::from(building.building)) {
                            dangling.insert(building.building);
                        }
                        building_refs += 1;
                    }
                    for hero in template.heroes() {
                        assert!(
                            hero_ids.contains(&hero),
                            "{what}: template {id} hero {hero}"
                        );
                    }
                    templates += 1;
                }
            }

            if let Some(records) = db.records(9001) {
                for record in records {
                    let item = Item::equipment(record).expect("an equipment record");
                    let (armour, health, mana) = item.pool_values().expect("an item's pools");
                    assert!(
                        armour <= 30_000,
                        "{what}: item {} armour",
                        item.id().unwrap()
                    );
                    assert!(
                        health <= 30_000,
                        "{what}: item {} health",
                        item.id().unwrap()
                    );
                    assert!(mana <= 30_000, "{what}: item {} mana", item.id().unwrap());
                    equipment_rows += 1;
                }
            }
            if let Some(records) = db.records(9030) {
                for record in records {
                    let item = Item::generic(record).expect("a generic record");
                    let pools = item.generic_pools().expect("generic pools");
                    for (name, value) in [
                        ("armour", pools.armour),
                        ("health", pools.health),
                        ("mana", pools.mana),
                    ] {
                        assert!(
                            value.is_finite(),
                            "{what}: generic {} {name}",
                            item.id().unwrap()
                        );
                        assert!(
                            (0.0..=10_000.0).contains(&value),
                            "{what}: generic {} {name} {value}",
                            item.id().unwrap()
                        );
                    }
                    generic_rows += 1;
                }
            }
        }
    }

    // The six ids three editor test templates name, and no base table carries (measured on all
    // three installs); no campaign or PvP template references one.
    eprintln!(
        "{layers} layers: {skill_rows} skills, {avatars} avatars, {heroes} heroes, {templates} \
         templates / {building_refs} building refs, {equipment_rows} equipment items, \
         {generic_rows} generic items"
    );
    if layers > 0 {
        assert_eq!(
            dangling,
            BTreeSet::from([114, 117, 132, 135, 148, 151]),
            "the building ids that resolve to nothing"
        );
        assert!(skill_rows > 0 && avatars > 0 && heroes > 0 && templates > 0);
        assert!(equipment_rows > 0 && generic_rows > 0);
    }
}
