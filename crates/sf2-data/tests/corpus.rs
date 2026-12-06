// SPDX-License-Identifier: GPL-3.0-or-later
//! Corpus test: the three shipped databases, when the install is present.
//!
//! Without `SPELLFORCE2_INSTALL` the test reports that it skipped. The install is opened
//! read-only and nothing is written anywhere.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};

fn install() -> Option<PathBuf> {
    let raw = std::env::var("SPELLFORCE2_INSTALL").ok()?;
    let path = PathBuf::from(raw);
    path.is_dir().then_some(path)
}

fn open(install: &Path, name: &str) -> sf2_data::Database {
    let path = install.join(name);
    let db = sf2_data::Database::open(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    eprintln!(
        "{name}: {} chunks, {} decoded, {} preserved, {} records (declared {}), {} bytes",
        db.chunks().len(),
        db.decoded().count(),
        db.preserved().count(),
        db.record_total(),
        db.declared_total(),
        db.chunks().iter().map(|c| c.raw().len()).sum::<usize>()
    );
    db
}

#[test]
fn the_three_databases_walk_and_decode() {
    let Some(install) = install() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 install folder");
        return;
    };

    let base = open(&install, "base/data/GameData.cff");
    let english = open(&install, "base/data/english.cff");
    let addon = open(&install, "addon1/data/gamedata.cff");

    // The container census measured on the retail install (docs/SF2-PORT.md §3.4).
    assert_eq!(base.chunks().len(), 27);
    assert_eq!(english.chunks().len(), 21);
    assert_eq!(addon.chunks().len(), 27);
    assert_eq!(base.declared_total(), 8_692);
    assert_eq!(english.declared_total(), 10_080);
    assert_eq!(addon.declared_total(), 4_670);

    // Every chunk either produced typed records or kept its bytes with a reason — never both,
    // never neither.
    for db in [&base, &english, &addon] {
        for chunk in db.chunks() {
            match chunk.decoded() {
                sf2_data::Decoded::Records(records) => {
                    assert_eq!(records.len() as u32, chunk.count(), "chunk {}", chunk.id());
                }
                sf2_data::Decoded::Preserved { reason } => {
                    assert!(
                        !reason.is_empty(),
                        "chunk {} preserved without a reason",
                        chunk.id()
                    );
                    assert!(chunk.records().is_none());
                }
            }
        }
    }
}

fn check(db: &sf2_data::Database, expected: &[(u16, u32)], what: &str) {
    for (id, count) in expected {
        let chunk = db
            .chunk(*id)
            .unwrap_or_else(|| panic!("{what}: chunk {id} missing"));
        assert_eq!(chunk.count(), *count, "{what}: chunk {id} record count");
        let records = chunk
            .records()
            .unwrap_or_else(|| panic!("{what}: chunk {id} preserved: {:?}", chunk.decoded()));
        assert_eq!(
            records.len() as u32,
            *count,
            "{what}: chunk {id} decoded count"
        );
    }
}

#[test]
fn every_verified_layout_closes_on_the_base_database() {
    let Some(install) = install() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 install folder");
        return;
    };
    let base = open(&install, "base/data/GameData.cff");
    let english = open(&install, "base/data/english.cff");
    let addon = open(&install, "addon1/data/gamedata.cff");

    // The layouts `docs/spec/SF2-DB.md` lists as verified, with the record counts the retail file
    // carries. A layout that only nearly fits would show up here as a preserved chunk.
    let base_expected: &[(u16, u32)] = &[
        (9001, 853),
        (9002, 307),
        (9004, 39),
        (9005, 886),
        (9006, 68),
        (9007, 25),
        (9008, 66),
        (9012, 31),
        (9013, 63),
        (9014, 1_908),
        (9015, 302),
        (9020, 9),
        (9026, 1_856),
        (9025, 598),
        (9027, 116),
        (9028, 56),
        (9029, 61),
        (9030, 241),
        (9031, 61),
        (9032, 314),
        (9033, 16),
        (9034, 253),
        (9038, 400),
        (9049, 84),
        (9054, 0),
        (9056, 0),
    ];
    check(&base, base_expected, "base");
    // Every base chunk decodes except 9000: its one loader asks for tag 3 while the shipped chunk
    // carries tag 1, so the executable never reads it (SF2-DB.md, SF2-DB-TAG).
    assert_eq!(
        base.decoded().count(),
        26,
        "only {} base chunks decoded",
        base.decoded().count()
    );
    let open: Vec<u16> = base.preserved().map(|c| c.id()).collect();
    assert_eq!(open, vec![9000], "preserved base chunks: {open:?}");

    // The language database: the two text chunks with a located reader and the nineteen shapes
    // that close without one.
    let english_expected: &[(u16, u32)] = &[
        (9003, 1_072),
        (9018, 397),
        (9035, 25),
        (9036, 64),
        (9037, 37),
        (9039, 416),
        (9040, 246),
        (9041, 87),
        (9042, 0),
        (9043, 115),
        (9044, 284),
        (9045, 70),
        (9046, 694),
        (9047, 67),
        (9048, 598),
        (9050, 4_988),
        (9051, 241),
        (9052, 366),
        (9053, 313),
        (9055, 0),
        (9057, 0),
    ];
    check(&english, english_expected, "english");
    // No language chunk stays preserved: the plan lists 9042, 9055 and 9057 since 2026-12-03, so
    // even the empty ones decode (they carry zero records).
    assert_eq!(
        english.preserved().count(),
        0,
        "english: {:?}",
        english
            .preserved()
            .map(|c| (c.id(), c.decoded().clone()))
            .collect::<Vec<_>>()
    );
    assert_eq!(english.record_total(), 10_080);

    // The addon exercises two layouts the base database cannot: 9054 has no records in the base
    // file at all, and every unit subclass appears there with more than one record.
    let addon_expected: &[(u16, u32)] = &[
        (9002, 88),
        (9005, 600),
        (9006, 31),
        (9007, 6),
        (9008, 13),
        (9013, 18),
        (9025, 338),
        (9028, 28),
        (9029, 50),
        (9049, 70),
        (9054, 10),
        (9056, 21),
    ];
    check(&addon, addon_expected, "addon");
    // 9015 in the addon file is a zero-record chunk carrying four extra zero bytes. Its opener
    // (0x007142d0) reads the count and stops, so the loader never reads those bytes; no record
    // plan can consume them either, so the chunk is kept raw and says so (SF2-DB.md, O10).
    let kept = addon.chunk(9015).expect("chunk 9015 in the addon database");
    assert!(kept.records().is_none());
    assert!(matches!(
        kept.decoded(),
        sf2_data::Decoded::Preserved { .. }
    ));

    // Two values read end to end, as shape checks. CResAbility carries both spellings of its name
    // (SF2-DB-STRING); chunk 9003's second field is the wide string (0x0059b0c0), not a byte string.
    let abilities = base.records(9038).unwrap();
    let first = &abilities[0];
    assert_eq!(first.fields[0], sf2_data::Value::U32(0x2a));
    assert_eq!(
        first.fields[2],
        sf2_data::Value::Str("Walkspeed Slow".to_string())
    );
    assert_eq!(
        first.fields[3],
        sf2_data::Value::Str("WalkspeedSlow".to_string())
    );

    let texts = english.records(9003).unwrap();
    let wide = texts
        .iter()
        .filter(|r| {
            r.fields
                .iter()
                .any(|f| matches!(f, sf2_data::Value::WStr(s) if !s.is_empty()))
        })
        .count();
    assert!(wide > 0, "no non-empty wide string in chunk 9003");

    // A language record is a key and two wide strings: 9047's first record carries an empty
    // leading string and its text second (SF2-DB-TEXT).
    let keyed = english.records(9047).unwrap();
    assert_eq!(
        keyed[0].fields,
        vec![
            sf2_data::Value::U32(0x45),
            sf2_data::Value::WStr(String::new()),
            sf2_data::Value::WStr("Craftsman".to_string()),
        ]
    );

    // A unit record's first field group is the CResUnitBase share, so the subclass part follows it
    // in the same record (SF2-DB-VERSION).
    let heroes = base.records(9049).unwrap();
    assert!(
        matches!(heroes[0].fields[0], sf2_data::Value::Group(_)),
        "9049 record 0 does not open with the unit base"
    );
    assert!(heroes[0].fields.len() > 1);

    // The pair a unit record opens with is one `CResUnitID`: an id and a category that is the
    // unit's class — 1 NPC, 2 RTS, 3 hero, 4 avatar (SF2-DB-UNITID), constant per chunk in the
    // base and the addon payloads alike.
    let unit_id = |chunk: u16| -> (u32, u32) {
        let record = base
            .records(chunk)
            .and_then(|records| records.first())
            .expect("chunk with at least one record");
        match record.fields.first() {
            Some(sf2_data::Value::Group(fields)) => match (fields.first(), fields.get(1)) {
                (Some(sf2_data::Value::U32(id)), Some(sf2_data::Value::U32(category))) => {
                    (*id, *category)
                }
                other => panic!("{chunk} record 0 does not open with two words: {other:?}"),
            },
            other => panic!("{chunk} record 0 does not open with the unit base: {other:?}"),
        }
    };
    assert_eq!(unit_id(9005), (72, 1));
    assert_eq!(unit_id(9006), (69, 2));
    assert_eq!(unit_id(9049), (6, 3));
    assert_eq!(unit_id(9028), (1, 4));

    // The addon's database is a delta loaded beside the base, not a row merge: on every chunk
    // whose records open with an id, the two files share none (SF2-DB-OVERLAY).
    let leading_key = |record: &sf2_data::Record| -> Option<u32> {
        match record.fields.first() {
            Some(sf2_data::Value::U32(id)) => Some(*id),
            Some(sf2_data::Value::Group(fields)) => match fields.first() {
                Some(sf2_data::Value::U32(id)) => Some(*id),
                _ => None,
            },
            _ => None,
        }
    };
    let keys = |database: &sf2_data::Database, chunk: u16| -> Vec<u32> {
        database
            .records(chunk)
            .unwrap_or(&[])
            .iter()
            .filter_map(leading_key)
            .collect()
    };
    for chunk in [
        9001u16, 9002, 9005, 9006, 9013, 9014, 9025, 9027, 9028, 9029, 9030, 9031, 9032, 9034,
        9038, 9049,
    ] {
        let base_keys = keys(&base, chunk);
        let addon_keys = keys(&addon, chunk);
        assert_eq!(
            base_keys.len(),
            base.count(chunk).unwrap() as usize,
            "{chunk}"
        );
        assert_eq!(
            addon_keys.len(),
            addon.count(chunk).unwrap() as usize,
            "{chunk}"
        );
        for key in &base_keys {
            assert!(
                !addon_keys.contains(key),
                "chunk {chunk}: id {key} occurs in both databases"
            );
        }
    }
}

#[test]
fn the_item_tables_name_their_models_and_a_hero_resolves_through_them() {
    use std::collections::{BTreeMap, BTreeSet};

    use sf2_data::items::{EquipmentSlot, Item};

    let Some(install) = install() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 install folder");
        return;
    };
    let base = open(&install, "base/data/GameData.cff");
    let addon = open(&install, "addon1/data/gamedata.cff");

    // Every record of both tables has the shape the typed view reads, and no id repeats within one
    // file (the two files never share an id either, SF2-DB-OVERLAY).
    let mut equipment_ids: BTreeSet<u32> = BTreeSet::new();
    let mut generic_ids: BTreeSet<u32> = BTreeSet::new();
    let mut slots: BTreeMap<u8, usize> = BTreeMap::new();
    let mut models = 0usize;
    let mut items = 0usize;
    for db in [&base, &addon] {
        for (chunk, seen) in [(9001u16, &mut equipment_ids), (9030, &mut generic_ids)] {
            let records = db.records(chunk).expect("decoded item table");
            for record in records {
                let item = if chunk == 9001 {
                    Item::equipment(record)
                } else {
                    Item::generic(record)
                };
                let item = item.unwrap_or_else(|| panic!("chunk {chunk}: record is not an item"));
                let id = item.id().expect("item id");
                assert!(seen.insert(id), "chunk {chunk}: id {id} repeats");
                assert!(
                    !item.name().unwrap_or("").is_empty(),
                    "chunk {chunk}: item {id}"
                );
                let icon = item.icon_path().unwrap_or("");
                assert!(
                    icon.starts_with("base/") || icon.starts_with("addon1/"),
                    "chunk {chunk} item {id}: icon {icon:?}"
                );
                for model in item.models() {
                    models += 1;
                    *slots.entry(model.slot).or_default() += 1;
                    assert!(
                        model.model.starts_with("base/") || model.model.starts_with("addon1/"),
                        "chunk {chunk} item {id}: model {:?}",
                        model.model
                    );
                    assert!(
                        !model.model.is_empty(),
                        "chunk {chunk} item {id}: empty model"
                    );
                }
                items += 1;
            }
        }
    }
    eprintln!(
        "{items} items, {models} models, model slots {slots:?}; 9001 ids {}.., 9030 ids {}..",
        equipment_ids.len(),
        generic_ids.len()
    );

    // The specimen SF2-DB-ITEM cites: item 9 is Bor's starting chest - class 4, two body models,
    // male (gender 0) and female (gender 1), on slot 5.
    let record = base
        .records(9001)
        .expect("9001")
        .iter()
        .find(|record| record.fields.first() == Some(&sf2_data::Value::U32(9)))
        .expect("item 9");
    let chest = Item::equipment(record).expect("an equipment record");
    assert_eq!(chest.name(), Some("Bor_Chest_Cloth_1_Fighter"));
    assert_eq!(chest.kind(), Some(4));
    let bodies = chest.models();
    assert_eq!(bodies.len(), 2);
    assert_eq!((bodies[0].slot, bodies[0].gender), (5, 0));
    assert_eq!((bodies[1].slot, bodies[1].gender), (5, 1));
    assert!(bodies[0].is_body());
    assert_eq!(
        chest.body(0).map(|model| model.model),
        Some(bodies[0].model.clone())
    );
    let generic = base
        .records(9030)
        .expect("9030")
        .iter()
        .find(|record| record.fields.first() == Some(&sf2_data::Value::U32(72)))
        .expect("generic 72");
    let knife = Item::generic(generic).expect("a generic record");
    assert_eq!(knife.name(), Some("Knife"));
    assert_eq!(knife.models()[0].slot, 8);
    // The two plans are not interchangeable: the equipment view refuses a generic record.
    assert!(Item::equipment(generic).is_none());

    // Every hero's starting equipment names an equipment item: the two files' 9001 tables answer
    // every non-zero id, and an entry with id 0 is the generated-item form instead
    // (SF2-DB-ITEM-GENERATED).
    let mut referenced: BTreeSet<u32> = BTreeSet::new();
    let mut generated = 0usize;
    let mut checked = 0usize;
    for db in [&base, &addon] {
        for hero in db.records(9049).expect("9049") {
            let Some(sf2_data::Value::List(entries)) = hero.fields.get(7) else {
                continue;
            };
            for entry in entries {
                let slot = match entry.first() {
                    Some(sf2_data::Value::U16(v)) => *v,
                    _ => panic!("a starting-equipment entry without a slot"),
                };
                assert!(
                    EquipmentSlot::from_number(slot).is_some(),
                    "unknown equipment slot {slot}"
                );
                let id = match entry.get(1) {
                    Some(sf2_data::Value::U32(v)) => *v,
                    _ => panic!("a starting-equipment entry without an id"),
                };
                checked += 1;
                if id == 0 {
                    generated += 1;
                    continue;
                }
                referenced.insert(id);
                assert!(
                    equipment_ids.contains(&id),
                    "hero item {id} is not in the equipment table"
                );
            }
        }
    }
    eprintln!(
        "{checked} starting-equipment entries, {} distinct ids, {generated} generated",
        referenced.len()
    );
    assert!(checked > 0);
}

#[test]
fn the_older_pak_copy_decodes_with_the_versions_the_loaders_still_accept() {
    use sf2_data::Value;

    let Some(install) = install() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 install folder");
        return;
    };
    // `base/pak/sf2_base01.pak` carries an older build of the base database than the loose file:
    // its equipment records are version 2 (9001), its generic items version 6 (9030) and its looks
    // version 1 (9013) - the branches the current loaders keep (SF2-DB-ITEM). Its 9029,
    // 9031 and 9032 records use versions the current loaders no longer accept, so those chunks
    // stay preserved with their reason, as does 9000 everywhere.
    //
    // The archive is opened directly on purpose: the engine never reads this copy while the loose
    // file exists (SF2-PAK-MOUNT), and the next test proves that through the mount.
    let archive = sf2_pak::Archive::open(install.join("base/pak/sf2_base01.pak"))
        .expect("sf2_base01.pak opens");
    let bytes = archive
        .read("base/data/gamedata.cff")
        .expect("the PAK copy of the base database");
    let db = sf2_data::Database::from_bytes(&bytes).expect("database");
    assert_eq!(db.chunks().len(), 25);

    check(
        &db,
        &[
            (9001, 850),
            (9002, 305),
            (9013, 63),
            (9030, 241),
            (9049, 80),
        ],
        "PAK copy",
    );

    // The version-2 equipment record still names the specimen: item 9 is Bor's chest, with the two
    // gendered body models (one field earlier than in version 3).
    let record = db
        .records(9001)
        .expect("9001")
        .iter()
        .find(|record| record.fields.first() == Some(&Value::U32(9)))
        .expect("item 9 in the PAK copy");
    assert_eq!(record.version, Some(2));
    let item = sf2_data::Item::equipment(record).expect("a version-2 equipment record");
    assert_eq!(item.name(), Some("Bor_Chest_Cloth_1_Fighter"));
    let models = item.models();
    assert_eq!(models.len(), 2);
    assert_eq!((models[0].slot, models[0].gender), (5, 0));
    assert_eq!((models[1].slot, models[1].gender), (5, 1));

    let mut kept: Vec<u16> = db.preserved().map(|chunk| chunk.id()).collect();
    kept.sort_unstable();
    assert_eq!(
        kept,
        vec![9000, 9029, 9031, 9032],
        "PAK copy preserved chunks"
    );
    for chunk in db.preserved() {
        if chunk.id() == 9000 {
            continue;
        }
        let sf2_data::Decoded::Preserved { reason } = chunk.decoded() else {
            continue;
        };
        let expected = match chunk.id() {
            // 9029's loader accepts 4 and 3; only the version-4 shape is recovered so far.
            9029 => "[04]",
            _ => "[07]",
        };
        assert!(
            reason.contains("version 0x") && reason.contains(expected),
            "chunk {}: {reason}",
            chunk.id()
        );
    }
}

#[test]
fn the_loose_database_wins_over_the_pak_copy() {
    let Some(install) = install() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 install folder");
        return;
    };
    // The engine searches the loose tree first and the archives only when no real file answers
    // (SF2-PAK-MOUNT). Both copies exist here and differ, so this is the case that decides it.
    let mut mount = sf2_pak::Mount::new();
    mount
        .mount_dir(install.join("base/pak"))
        .expect("base/pak mounts");
    mount.mount_loose(&install);

    match mount.source("base/data/gamedata.cff").expect("a source") {
        sf2_pak::Source::Loose(path) => {
            assert!(
                path.ends_with("gamedata.cff") || path.ends_with("GameData.cff"),
                "{}",
                path.display()
            );
        }
        other => panic!("the loose file lost: {other:?}"),
    }
    let loose = mount
        .read("base/data/gamedata.cff")
        .expect("the loose database");
    let archived = sf2_pak::Archive::open(install.join("base/pak/sf2_base01.pak"))
        .expect("sf2_base01.pak opens")
        .read("base/data/gamedata.cff")
        .expect("the PAK copy");
    assert_eq!(loose.len(), 252_290);
    assert_eq!(archived.len(), 248_394);
    assert_ne!(loose, archived);

    // The loose copy is the current database: 853 equipment items, not the archive's 850.
    let db = sf2_data::Database::from_bytes(&loose).expect("database");
    assert_eq!(db.count(9001), Some(853));
    assert_eq!(db.count(9049), Some(84));
}
