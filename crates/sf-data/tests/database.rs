// SPDX-License-Identifier: GPL-3.0-or-later
//! The M4 acceptance suite: the real `GameData.cff` decoded with every closure asserted,
//! the refuted goldens replaced by the measured bytes, and positive/negative controls for
//! every behaviour.
//!
//! Corpus tests skip when `SPELLFORCE_INSTALL` / `SPELLFORCE_CORPUS` are unset or not
//! directories — the rest of the suite runs without a corpus.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_data::database::resolve_variant;
use sf_data::dump::{census, dump_string, from_dump};
use sf_data::{Database, Table};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

/// The canonical database: the doubled shard tree holds two identical copies; take shard0's.
fn game_data() -> Option<PathBuf> {
    let install = env_dir("SPELLFORCE_INSTALL")?;
    let shard = install.join("shard0").join("data").join("GameData.cff");
    if shard.is_file() {
        return Some(shard);
    }
    let direct = install.join("data").join("GameData.cff");
    direct.is_file().then_some(direct)
}

/// Where `game_data` lives (for the mod example, which is not inside the shard tree).
fn game_data_root() -> Option<PathBuf> {
    let install = env_dir("SPELLFORCE_INSTALL")?;
    install.parent().map(|p| p.to_path_buf())
}

fn db() -> Database {
    let path = game_data().expect("corpus present");
    Database::load(&path).expect("database parses")
}

macro_rules! needs_corpus {
    () => {
        match game_data() {
            Some(p) => p,
            None => {
                println!("skip: corpus absent");
                return;
            }
        }
    };
}

#[test]
fn golden_header_and_container_facts() {
    let path = needs_corpus!();
    let db = Database::load(&path).unwrap();
    assert_eq!(db.header_x, 2, "header X verbatim");
    assert_eq!(db.header_y, 1, "header Y verbatim");
    assert_eq!(db.chunk_order.len(), 49, "49 descriptors");
    assert!(
        db.tables.iter().all(|t| t.chunk_flags == 0),
        "no zlib anywhere"
    );
    assert!(
        db.undecoded.is_empty(),
        "every shipped chunk has a field map"
    );
    for gap in sf_data::fields::GAP_IDS
        .iter()
        .chain(sf_data::fields::OUR_GAP_TABLES)
    {
        assert!(db.table(*gap).is_none(), "gap id {gap} must not be present");
    }
}

/// The gap lists say **whose** each id is: the original's free ids, this project's faction
/// extension tables, and 2037, which is no game-data gap at all (the player database's
/// script-variable page in a save, DATA-01-23; this project's race-extension table in a mod's
/// `GameData.cff`).
#[test]
fn the_gap_ids_are_split_from_the_tables_this_project_defines() {
    for id in sf_data::fields::GAP_IDS {
        assert!(
            !sf_data::fields::OUR_GAP_TABLES.contains(id),
            "{id} is in both gap lists"
        );
        assert!(
            sf_data::fields::spec(*id).is_none(),
            "gap id {id} must have no table spec"
        );
    }
    for id in sf_data::fields::OUR_GAP_TABLES {
        assert!(
            sf_data::fields::spec(*id).is_some(),
            "our gap {id} must have a table spec"
        );
    }
    assert_eq!(
        sf_data::fields::spec(2033).map(|s| s.name),
        Some("building_extension")
    );
    assert_eq!(
        sf_data::fields::spec(2034).map(|s| s.name),
        Some("unit_extension")
    );
    assert_eq!(
        sf_data::fields::spec(2035).map(|s| s.name),
        Some("upgrade_extension")
    );
    // 2037 is a table of ours, never a gap a parser may ignore.
    assert!(!sf_data::fields::GAP_IDS.contains(&2037));
    assert_eq!(
        sf_data::fields::spec(2037).map(|s| s.name),
        Some("race_extension")
    );
}

#[test]
fn every_table_closes_with_the_measured_closure() {
    let path = needs_corpus!();
    let db = Database::load(&path).unwrap();
    // The whole 49-chunk census. Rows the knowledge base supplies are the assertion; rows
    // it does not are measured by this session against the bytes and pinned here
    // (read semantics: shard0's copy; `records × size + remainder == payload bytes` — except
    // the two variable-length outline chunks 2030/2057, where `size` is the 5-byte header and
    // `5·records + 4·points == payload`, asserted in `outline_chunks_read_the_oracles_split`).
    let expected: &[(u16, usize, usize, u64)] = &[
        (2001, 43, 5, 215),
        (2002, 3456, 76, 262_656),
        (2003, 7101, 22, 156_222),
        (2004, 635, 36, 22_860),
        (2005, 2536, 47, 119_192),
        (2006, 1374, 5, 6870),
        (2012, 8311, 69, 573_459),
        (2013, 2426, 4, 9704),
        (2014, 4030, 5, 20_150),
        (2015, 721, 16, 11_536),
        (2016, 176_318, 566, 99_795_988),
        (2017, 4105, 6, 24_630),
        (2018, 1918, 4, 7672),
        (2022, 129, 27, 3483),
        (2023, 1024, 3, 3072),
        (2024, 2617, 64, 167_488),
        (2025, 5905, 5, 29_525),
        (2026, 792, 5, 3960),
        (2028, 128, 4, 512),
        (2029, 207, 23, 4761),
        (2030, 232, 5, 11_428),
        (2031, 166, 5, 830),
        (2032, 120, 4, 480),
        (2036, 54, 90, 4860),
        (2039, 48, 4, 192),
        (2040, 1360, 11, 14_960),
        (2041, 192, 4, 768),
        (2042, 5454, 6, 32_724),
        (2044, 14, 3, 42),
        (2047, 505, 5, 2525),
        (2048, 51, 15, 765),
        (2049, 32, 2, 64),
        (2050, 1658, 54, 89_532),
        (2051, 9433, 6, 56_598),
        (2052, 104, 71, 7384),
        (2053, 195, 13, 2535),
        (2054, 236, 75, 17_700),
        (2055, 2, 3, 6),
        (2056, 2, 6, 12),
        (2057, 55, 5, 2463),
        (2058, 1329, 4, 5316),
        (2059, 501, 6, 3006),
        (2061, 1040, 17, 17_680),
        (2062, 140, 9, 1260),
        (2063, 21, 5, 105),
        (2064, 7, 4, 28),
        (2065, 2053, 11, 22_583),
        (2067, 356, 5, 1780),
        (2072, 19, 4, 76),
    ];
    assert_eq!(db.tables.len(), expected.len(), "the chunk count");
    for (id, records, size, total) in expected {
        let table = db
            .table(*id)
            .unwrap_or_else(|| panic!("chunk {id} must exist"));
        assert_eq!(table.len(), *records, "chunk {id} record count");
        assert_eq!(table.record_size, *size, "chunk {id} record size");
        assert_eq!(
            table.raw_payload().len() as u64,
            *total,
            "chunk {id} payload bytes"
        );
    }
    let c = census(&db);
    assert!(c.is_ok(), "census failure: {:?}", c.failure);
    let blessed = c.rows.iter().filter(|r| r.remainder > 0).count();
    assert_eq!(
        blessed, 0,
        "no chunk may carry a remainder now that 2057's was refuted as an artefact of the old \
         fixed split (E-19)"
    );
    assert_eq!(c.records, db.total_records());
    println!(
        "census: {} chunks, {} records, {} tables, {} undecoded",
        c.chunks, c.records, c.tables, c.undecoded
    );
}

/// The old "3-byte remainder" of chunk 2057 was an artefact of the refuted fixed 4-byte split
/// (E-19). With the variable-length split there is no remainder: 55 records consume all 2,463
/// bytes. (Replaces `chunk_2057_remainder_is_preserved_not_rejected`, whose subject — a
/// remainder — no longer exists; the check is not weakened, the 55 records are asserted and the
/// old 3-byte remainder is asserted **gone**.)
#[test]
fn chunk_2057_no_longer_carries_a_remainder() {
    needs_corpus!();
    let db = db();
    let t = db.table(2057).expect("2057 exists");
    assert_eq!(t.len(), 55, "the oracle's record count");
    assert_eq!(t.record_size, 5, "the 5-byte header");
    assert!(
        t.trailing.is_empty(),
        "the refuted 3-byte remainder must be gone, was {} bytes",
        t.trailing.len()
    );
    assert_eq!(t.raw_payload().len(), 2463, "nothing is dropped");
    let first = t.record(0).expect("first record");
    assert_eq!(first.u16("ObjectID"), Some(769));
    assert_eq!(first.u8("OutlineID"), Some(1));
    assert_eq!(first.u8("bCastShadow"), Some(1));
    assert_eq!(first.u8("Count"), Some(6));
    assert_eq!(first.points().len(), 6, "Count says six points");
}

/// Chunks 2030 and 2057 are **variable-length** (E-19): a 5-byte header
/// `{ID u16, OutlineID u8, bCastShadow u8, Count u8}` then `Count × {X i16, Y i16}`. The oracle
/// reads 232 / 55 records and 2,567 / 547 points, and the arithmetic closes both payloads
/// exactly. Read semantics: `shard0\data\GameData.cff`; the bbox is the measured min/max of the
/// decoded points (a golden — a wrong split lands outside it).
#[test]
fn outline_chunks_read_the_oracles_split() {
    needs_corpus!();
    let db = db();
    // id, oracle records, oracle points, payload, bbox (min_x, max_x, min_y, max_y),
    // first record (ID, OutlineID, bCastShadow, Count).
    type Expect = (
        u16,
        usize,
        usize,
        u64,
        (i16, i16, i16, i16),
        (u16, u8, u8, u8),
    );
    let expected: &[Expect] = &[
        (
            2030,
            232,
            2_567,
            11_428,
            (-860, 1_110, -902, 1_039),
            (1, 1, 1, 10),
        ),
        (
            2057,
            55,
            547,
            2_463,
            (-2_270, 1_220, -1_380, 2_590),
            (769, 1, 1, 6),
        ),
    ];
    for (id, records, points, payload, bbox, first) in expected {
        let t = db
            .table(*id)
            .unwrap_or_else(|| panic!("chunk {id} must exist"));
        assert_eq!(t.record_size, 5, "chunk {id}: the header is 5 bytes");
        assert_eq!(t.len(), *records, "chunk {id}: the oracle's record count");
        assert!(t.trailing.is_empty(), "chunk {id}: no remainder");
        assert_eq!(
            t.raw_payload().len() as u64,
            *payload,
            "chunk {id}: payload bytes"
        );

        // Every record's own Count gives its points, and the header's Count agrees with them.
        let mut total_points = 0usize;
        let (mut min_x, mut max_x, mut min_y, mut max_y) = (i16::MAX, i16::MIN, i16::MAX, i16::MIN);
        for r in t.iter() {
            let count = usize::from(r.u8("Count").expect("a Count byte"));
            let pts = r.points();
            assert_eq!(
                pts.len(),
                count,
                "chunk {id} record {}: Count vs points",
                r.index
            );
            assert_eq!(
                r.bytes().len(),
                5 + 4 * count,
                "chunk {id} record {}: 5 + 4·Count bytes",
                r.index
            );
            total_points += pts.len();
            for (x, y) in pts {
                assert!(
                    bbox.0 <= x && x <= bbox.1 && bbox.2 <= y && y <= bbox.3,
                    "chunk {id}: point ({x},{y}) outside the measured bbox {bbox:?}"
                );
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
        assert_eq!(
            total_points, *points,
            "chunk {id}: the oracle's point count"
        );
        assert_eq!(
            (min_x, max_x, min_y, max_y),
            *bbox,
            "chunk {id}: the decoded points' bbox"
        );
        // The oracle's own arithmetic, re-derived from our records.
        assert_eq!(
            5 * t.len() + 4 * total_points,
            *payload as usize,
            "chunk {id}: the split closes on the byte count"
        );

        // The first record's header, field for field.
        let first_rec = t.record(0).expect("a first record");
        let id_name = if *id == 2030 {
            "BuildingID"
        } else {
            "ObjectID"
        };
        assert_eq!(
            (
                first_rec.u16(id_name).expect("an id"),
                first_rec.u8("OutlineID").expect("OutlineID"),
                first_rec.u8("bCastShadow").expect("bCastShadow"),
                first_rec.u8("Count").expect("Count"),
            ),
            *first
        );
    }
}

/// A check that cannot fail is not a check: an outline record whose `Count` overruns the payload
/// must be **refused** with the bytes named, never silently truncated into a partial record.
#[test]
fn an_outline_record_whose_count_overruns_is_refused() {
    // One whole record: header Count 2, two points -> 5 + 8 = 13 bytes.
    let mut whole = vec![0u8; 13];
    whole[4] = 2;
    let t = Table::from_chunk_payload(2030, 0, &whole, 2, 0).expect("a whole record decodes");
    assert_eq!(t.len(), 1);
    assert_eq!(t.record(0).expect("a record").points().len(), 2);

    // The same bytes with a planted `Count` of 3: the third point is missing -> refusal.
    let mut overrun = whole.clone();
    overrun[4] = 3;
    let err = Table::from_chunk_payload(2030, 0, &overrun, 2, 0)
        .expect_err("Count 3 overruns a 13-byte payload");
    let text = format!("{err}");
    assert!(
        text.contains("chunk 2030"),
        "the refusal names the chunk: {text}"
    );
    assert!(
        text.contains("Count 3"),
        "the refusal names the count: {text}"
    );

    // A truncated header (4 bytes) is refused too, and names the header.
    let short = vec![0u8; 4];
    let err = Table::from_chunk_payload(2057, 0, &short, 2, 0)
        .expect_err("a 4-byte payload cannot hold a 5-byte header");
    assert!(
        format!("{err}").contains("truncated 5-byte header"),
        "{err}"
    );

    // A second record truncated after a whole first one is refused at the second record.
    let mut two = whole.clone();
    two.extend_from_slice(&[0, 0, 0, 0, 9]); // a second header claiming 9 points, none present
    let err = Table::from_chunk_payload(2030, 0, &two, 2, 0)
        .expect_err("the second record's Count 9 overruns");
    let text = format!("{err}");
    assert!(
        text.contains("record 1"),
        "the refusal names the record: {text}"
    );
}

/// The outline decoder is a parser of original data, so it is fuzzed from the day it lands: a
/// mutated or truncated payload may decode or refuse, but must never panic and must never lose a
/// byte (every decoded record plus any trailing byte equals the payload).
#[test]
fn fuzz_mutating_an_outline_chunk_never_panics_and_conserves_bytes() {
    needs_corpus!();
    let db = db();
    for id in [2030u16, 2057] {
        let original = db.table(id).unwrap().raw_payload();
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15 ^ u64::from(id);
        for _ in 0..5_000 {
            let mut payload = original.clone();
            let rounds = 1 + (next(&mut state) % 4);
            for _ in 0..rounds {
                let idx = (next(&mut state) as usize) % payload.len().max(1);
                if let Some(b) = payload.get_mut(idx) {
                    *b ^= (next(&mut state) & 0xff) as u8;
                }
            }
            if next(&mut state).is_multiple_of(8) {
                let cut = (next(&mut state) as usize) % payload.len().max(1);
                payload.truncate(cut);
            }
            if let Ok(table) = Table::from_chunk_payload(id, 0, &payload, 1, 0) {
                let total: usize = table
                    .records
                    .iter()
                    .map(|r| r.bytes().len())
                    .sum::<usize>()
                    .saturating_add(table.trailing.len());
                assert_eq!(total, payload.len(), "bytes are conserved");
            }
            // A refusal (`Err`) is the correct outcome for a malformed payload.
        }
    }
}

#[test]
fn spells_golden_uses_the_corrected_bytes() {
    needs_corpus!();
    let db = db();
    let spells = db.table(2002).expect("spells");
    // The refuted SpellID-3553 sample lives in the mod database (see mod_database...); the
    // full retail DB's spell golden is structural: every declared field decodes in range
    // and the unattested spans stay raw and round-trip.
    let first = spells.record(0).expect("a spell record");
    assert!(first.u16("SpellID").is_some());
    assert!(first.u16("SpellLineID").is_some());
    let mana = first.u16("ManaCost").unwrap_or(0);
    assert!(mana < 10_000, "implausible ManaCost {mana}");
    assert_eq!(first.raw_field("SkillReq").map(<[u8]>::len), Some(12));
    assert_eq!(first.raw_field("Params").map(<[u8]>::len), Some(40));
    // And spell ids are unique across the table (the id is the join key).
    let mut ids: Vec<u16> = spells.iter().filter_map(|r| r.u16("SpellID")).collect();
    let total = ids.len();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), total, "SpellID is unique across {total} records");
}

#[test]
fn factions_aggro_is_asymmetric_and_signed() {
    needs_corpus!();
    let db = db();
    let t = db.table(2023).expect("factions aggro");
    assert_eq!(t.len(), 1024);
    let value = |src: u8, dst: u8| -> Option<i8> {
        t.iter()
            .find(|r| r.u8("FactionSource") == Some(src) && r.u8("FactionTarget") == Some(dst))
            .and_then(|r| r.i8("AggressionValue"))
    };
    assert_eq!(value(2, 28), Some(100), "2→28 is +100");
    assert_eq!(
        value(28, 2),
        Some(0),
        "28→2 is 0 — the matrix is asymmetric"
    );
    let negatives = t
        .iter()
        .filter(|r| r.i8("AggressionValue") == Some(-100))
        .count();
    assert_eq!(negatives, 547, "0x9c is signed -100, not +156");
}

#[test]
fn localisation_chain_resolves() {
    needs_corpus!();
    let db = db();
    let chain = db.localisation_chain();
    let texts: Vec<&str> = chain.iter().map(|(_, _, c)| c.as_str()).collect();
    assert!(texts.contains(&"Player data is invalid"), "{texts:?}");
    assert!(texts.contains(&"Error loading"), "{texts:?}");
    let items = db.table(2003).expect("items");
    let name_id = items.iter().next().unwrap().u16("NameID").unwrap();
    assert!(
        db.text(name_id, 1).is_some(),
        "item NameID {name_id} must resolve"
    );
}

#[test]
fn fields_cover_every_record_exactly() {
    needs_corpus!();
    let db = db();
    for t in &db.tables {
        let r = match t.record(0) {
            Some(r) => r,
            None => continue,
        };
        assert_eq!(
            r.covered_len(),
            r.bytes().len(),
            "chunk {} ({}) fields must cover the record exactly",
            t.id,
            t.name
        );
    }
}

#[test]
fn dump_is_deterministic_and_round_trips_through_reload() {
    let path = needs_corpus!();
    let db = Database::load(&path).unwrap();
    let first = dump_string(&db);
    let second = dump_string(&db);
    assert_eq!(first, second, "two dumps must be byte-identical");
    assert!(first.len() > 1_000_000, "a real dump, not an empty object");

    let value: serde_json::Value = serde_json::from_str(&first).unwrap();
    let reloaded = from_dump(&value).expect("reload from dump");
    let third = dump_string(&reloaded);
    assert_eq!(first, third, "dump → reload → dump must be identical");
    assert_eq!(reloaded.total_records(), db.total_records());
}

#[test]
fn schema_resolution_is_by_exact_division() {
    // Chunk 2016: 566 divides → primary (Text); 66 divides → alternate (Strings).
    assert_eq!(resolve_variant(2016, 566), Some(0));
    assert_eq!(resolve_variant(2016, 66 * 2), Some(1));
    // Neither divides → primary with a preserved remainder (the census names it).
    assert_eq!(resolve_variant(2016, 600), Some(0));
    assert_eq!(resolve_variant(2003, 22 * 10), Some(0));
    assert_eq!(resolve_variant(2003, 23), Some(0));
    // Unknown chunk id → no spec.
    assert_eq!(resolve_variant(2019, 5), None);
}

#[test]
fn alternate_strings_schema_decodes_its_fields() {
    let mut payload = vec![0u8; 66 * 2];
    for (i, b) in payload.iter_mut().enumerate() {
        *b = i as u8;
    }
    let t = Table::from_chunk_payload(2016, 1, &payload, 1, 0).unwrap();
    assert_eq!(t.record_size, 66);
    assert_eq!(t.len(), 2);
    let names = t.record(0).unwrap().field_names();
    assert_eq!(names, vec!["StringID", "Text"]);
}

#[test]
fn a_remainder_that_is_not_the_2057_case_is_preserved_and_named() {
    // Authored: a 22-B record chunk with a 3-byte remainder decodes 1 record + keeps the
    // remainder verbatim (nothing is dropped), and the census names the unexpected remainder.
    let mut payload: Vec<u8> = (0..25u8).collect();
    let table = Table::from_chunk_payload(2003, 0, &payload, 1, 0).unwrap();
    assert_eq!(table.len(), 1);
    assert_eq!(table.trailing.len(), 3);
    assert_eq!(table.raw_payload().len(), 25, "nothing is dropped");
    payload.truncate(21);
    let short = Table::from_chunk_payload(2003, 0, &payload, 1, 0).unwrap();
    assert_eq!(short.len(), 0, "no record without a full 22 bytes");
    assert_eq!(
        short.trailing.len(),
        21,
        "the whole payload is the remainder"
    );
}

#[test]
fn mod_database_loads_and_reports_its_schema() {
    let Some(root) = game_data_root() else {
        println!("skip: corpus absent");
        return;
    };
    let mod_cff = root
        .join("mods")
        .join("examples")
        .join("dwarf_tower")
        .join("dwarf_tower_dependency.cff");
    if !mod_cff.is_file() {
        println!("skip: mod example absent");
        return;
    }
    let db = Database::load(&mod_cff).expect("mod database parses");
    let text = db.text_table().expect("a text/strings chunk exists");
    assert!(
        text.record_size == 566 || text.record_size == 66,
        "the resolved schema must be one of the known sizes, was {}",
        text.record_size
    );
    // The refuted-Spells golden lives in the mod sample: 3553 reads 100/500/0/20 there.
    let spells = db.table(2002).expect("the mod sample carries spells");
    let rec = spells
        .find_u16("SpellID", 3553)
        .into_iter()
        .next()
        .expect("SpellID 3553 exists in the mod sample");
    assert_eq!(rec.u16("SpellLineID"), Some(249));
    assert_eq!(rec.u32("CastTime"), Some(100));
    assert_eq!(rec.u32("RecastTime"), Some(500));
    assert_eq!(rec.u16("MinRange"), Some(0));
    assert_eq!(rec.u16("MaxRange"), Some(20));
}

#[test]
fn fuzz_mutating_a_real_chunk_never_panics() {
    needs_corpus!();
    let db = db();
    let items = db.table(2003).unwrap().raw_payload();
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    for _ in 0..10_000 {
        let mut payload = items.clone();
        let rounds = 1 + (next(&mut state) % 4);
        for _ in 0..rounds {
            let idx = (next(&mut state) as usize) % payload.len().max(1);
            if let Some(b) = payload.get_mut(idx) {
                *b ^= (next(&mut state) & 0xff) as u8;
            }
        }
        if next(&mut state).is_multiple_of(8) {
            let cut = (next(&mut state) as usize) % payload.len().max(1);
            payload.truncate(cut);
        }
        let table = Table::from_chunk_payload(2003, 0, &payload, 1, 0).unwrap();
        let total: usize = table
            .records
            .iter()
            .map(|r| r.bytes().len())
            .sum::<usize>()
            .saturating_add(table.trailing.len());
        assert_eq!(total, payload.len(), "bytes are conserved");
    }
}

/// Chunk 2016's text is **not** uniformly Windows-1252 (E-19 §6.3, `reported`). The shipped chunk
/// carries seven `Language` values, and the official tool decoded language-5 rows from **CP1251**
/// and language-6 rows from **CP1250**.
///
/// **Not changed, and the reason is not the round-trip.** This test measures that the whole span
/// inverts under each row's measured code page (`not_invertible` is empty), so a per-row code page
/// *would* keep `dump → reload → dump` byte-exact. It is still deferred, because the code page per
/// language is `reported` — the engine's own decode is unobserved (`AGENTS.md` section 1, "Original first") — and a
/// per-language map in `Record::string` would make a `reported` fact load-bearing in shipped code
/// and change what the dump's `String` field means per row. The raw bytes are retained, so nothing
/// is lost; the finding, its byte evidence and the recommended shape of a future fix are recorded
/// in `evidence/wave-o-2030-2057.md`.
///
/// The measurement below is **oracle-free**: a raw `String` byte ≥ 0x80 in a row of that language.
#[test]
fn chunk_2016_language_rows_are_not_uniformly_cp1252() {
    needs_corpus!();
    let db = db();
    let text = db.table(2016).expect("the text chunk");
    let mut rows: BTreeMap<u8, usize> = BTreeMap::new();
    let mut high: BTreeMap<u8, usize> = BTreeMap::new();
    // Rows where a decode of the whole span with that row's measured code page does not
    // re-encode to the same bytes — the round-trip guard for a per-row code page.
    let mut not_invertible: BTreeMap<u8, usize> = BTreeMap::new();
    for r in text.iter() {
        let lang = r.u8("Language").unwrap_or(0);
        *rows.entry(lang).or_default() += 1;
        let Some(span) = r.raw_field("String") else {
            continue;
        };
        if span.iter().any(|b| *b >= 0x80) {
            *high.entry(lang).or_default() += 1;
        }
        let enc = match lang {
            5 => encoding_rs::WINDOWS_1251,
            6 => encoding_rs::WINDOWS_1250,
            _ => encoding_rs::WINDOWS_1252,
        };
        let (cow, _, _) = enc.decode(span);
        let (back, _, _) = enc.encode(&cow);
        if back.as_ref() != span {
            *not_invertible.entry(lang).or_default() += 1;
        }
    }
    // Seven languages, exactly as E-19 measured.
    assert_eq!(
        rows.keys().copied().collect::<Vec<_>>(),
        vec![0u8, 1, 2, 3, 4, 5, 6],
        "the chunk carries languages 0..=6"
    );
    let expected_high: &[(u8, usize)] = &[
        (0, 16_727),
        (1, 367),
        (2, 14_885),
        (3, 12_793),
        (4, 3_696),
        (5, 24_631),
        (6, 19_147),
    ];
    for (lang, want) in expected_high {
        assert_eq!(
            high.get(lang).copied().unwrap_or(0),
            *want,
            "language {lang}: rows with a non-ASCII String byte (E-19 §6.3)"
        );
    }
    // The measured round-trip guard: every row's whole span inverts under its measured code page,
    // so a per-row code page is *possible* — its deferral is an evidence decision, not this.
    assert!(
        not_invertible.is_empty(),
        "a per-row code page must invert the whole span before it could be adopted: {not_invertible:?}"
    );
}

fn next(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    let s = *state;
    s.wrapping_mul(0x2545_F491_4F6C_DD1D)
}
