// SPDX-License-Identifier: GPL-3.0-or-later
//! The remaining placement words and the placement gate (Wave V).
//!
//! # The questions, and what decides them
//!
//! **`0x1E`'s `+4` word.** The key-column gap test is *blind* here: the whole run `769..=777`
//! is fully populated in **both** the `Units` and the `Objects` key columns (9 of 9 rows), so any
//! 8-value subset of it hits no gap and "0 gaps hit" cannot separate a `UnitID` from an
//! `ObjectID`. The falsifier that does decide it is a **second source plus a distribution**: the
//! eight values are exactly the `Objects` rows named `Bindstone` and the seven racial
//! `... Monument` rows, they are exactly the loader's accepted set (`0x301`, `0x303`..=`0x309`;
//! `0x302` excluded), and chunk `0x1D` — whose `+4` is an `ObjectID` — never carries one of them
//! in **432,187** records. The same eight numbers as `Units` rows are unrelated creatures (one is
//! named `DO NOT PLACE! BUG-UNIT! PLEASE REPORT!`), so the `Units` reading is refuted by meaning.
//!
//! **`0x0C`'s owner word.** `+4` is 0 for all 14,871 records and is not the owner. The first
//! tail byte (`+12`) is: **3,479** records carry a non-zero value and **all 3,479** are ids in
//! the same map's chunk-`0x2E` clan list, with **0** undeclared. A byte that was anything else
//! would land outside the list; the corpus has 27 distinct non-zero values to test with.
//!
//! # The placement gate
//!
//! `CanBePlaced` is refuted (491 of the 1,716 distinct placed unit ids carry it). The engine's
//! `0x0C` loader has a real gate, but it is a **two-conjunct loader predicate**, not a data
//! column: the `+6` unit must be known (`FUN_0066E670(+6) != 0`) and must not be one of
//! `0x339/0x33A/0x341/0x342` (`LOADER_SKIPPED_UNIT_IDS`). On the data side the necessary
//! condition a figure needs is `Units.StatsID` -> a `Creos` row: **1,716 / 1,716** placed unit
//! ids resolve it, the **85** unit rows with a dangling `StatsID` are placed **0** times, and the
//! other **816** never-placed units pass it. So placement is **authorial choice among the units
//! a map can load**, not a predicate over the row: the census prints the ceiling instead of
//! pretending to close it.
//!
//! # The `0x37` start point
//!
//! `w2` is **not** an id word: its smallest non-zero value is `27,176`, while the largest key in
//! any table is `3,269` (`Objects`), so **0 of 889** values can name a row; the leading pair is
//! the cell (`889 / 889` in-grid). Its meaning stays `unknown`.
//!
//! # Read semantics
//!
//! * maps: the 181 `.map` files under `<corpus>\map` + `<corpus>\Editor\maps`, loaded once each
//!   with [`MapDocument::load`].
//! * database: the shipped `GameData.cff`, read through `sf-io`'s container walk. Key columns are
//!   the `u16` at record `+0` (`Units` 64 B, `Creos` 47 B, `Objects` 54 B — the spans the official
//!   `SFCFF.exe` oracle settled, `docs/FORMATS.md` §4); `Units.StatsID` is `+4`, `Units.Type` is
//!   `+18`, `Units.Flags` (the old `CanBePlaced`) is `+63`.
//! * one process, one machine (win32/x86-64), **debug** profile. Both corpora skip independently
//!   when absent.
//!
//! Every number below is pinned, so the test can fall.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_io::chunkfile::ChunkFile;
use sf_map::{MapDocument, ObjectPlacement, SpecialPlacement};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// `Units` (2024): 64-byte rows. Key `UnitID` at `+0`, `CreoID` at `+4`, `Type` at `+18`,
/// `Flags` at `+63`.
const UNITS_CHUNK: u16 = 2024;
const UNITS_RECORD: usize = 64;
const UNITS_CREO_LINK: usize = 4;
const UNITS_TYPE: usize = 18;
const UNITS_FLAGS: usize = 63;
/// `Creos` (2005): 47-byte rows, key `CreoID` at `+0`.
const CREOS_CHUNK: u16 = 2005;
const CREOS_RECORD: usize = 47;
/// `Objects` (2050): 54-byte rows, key `ObjectID` at `+0`.
const OBJECTS_CHUNK: u16 = 2050;
const OBJECTS_RECORD: usize = 54;

/// The three placement chunks this census reads.
const OBJECT_CHUNK: u16 = 0x0C;
const SPECIAL_CHUNK: u16 = 0x1E;
const WORLD_OBJECT_CHUNK: u16 = 0x1D;
const WORLD_OBJECT_SIZES: [(u16, usize); 6] = [(1, 8), (2, 8), (3, 8), (4, 12), (5, 14), (6, 16)];

/// The `0x1E` word under test, the `0x0C` owner byte, and the `0x1D` object id.
const SPECIAL_OBJECT_OFFSET: usize = 4;
const OBJECT_OWNER_OFFSET: usize = 12;
const WORLD_OBJECT_ID_OFFSET: usize = 4;

/// One `Units` row, only the columns this census reads.
#[derive(Clone, Copy, Debug)]
struct UnitRow {
    creo: u16,
    kind: u8,
    flags: u8,
}

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

fn corpus_root() -> Option<PathBuf> {
    env_dir("SPELLFORCE_CORPUS")
}

fn database_path() -> Option<PathBuf> {
    let from_install = env_dir("SPELLFORCE_INSTALL").and_then(|install| {
        let p = install.join("shard0").join("data").join("GameData.cff");
        p.is_file().then_some(p)
    });
    from_install.or_else(|| {
        let direct = PathBuf::from(
            r"D:\spellforce_reconstruction\game_data\gamefiles_shard\shard0\data\GameData.cff",
        );
        direct.is_file().then_some(direct)
    })
}

fn map_files(corpus: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for rel in ["map", "Editor\\maps"] {
        let root = corpus.join(rel);
        if let Ok(census) = sf_map::census(&root) {
            files.extend(census.files.iter().map(|f| PathBuf::from(&f.path)));
        }
    }
    files.sort();
    files
}

fn chunk_payload(file: &ChunkFile, bytes: &[u8], base_id: u16) -> Option<Vec<u8>> {
    let descriptor = file.chunks().iter().find(|d| d.base_id() == base_id)?;
    file.payload(descriptor, bytes).ok()
}

/// The key column of a fixed-size chunk: the `u16` at record `+0` of every record.
fn key_column(payload: &[u8], record_size: usize) -> Option<BTreeSet<u16>> {
    if record_size == 0 || payload.is_empty() || !payload.len().is_multiple_of(record_size) {
        return None;
    }
    let mut keys = BTreeSet::new();
    for row in 0..payload.len() / record_size {
        let at = row * record_size;
        keys.insert(u16::from_le_bytes([payload[at], payload[at + 1]]));
    }
    Some(keys)
}

/// The `Units` rows this census reads, keyed by `UnitID`.
fn unit_rows(payload: &[u8]) -> Option<BTreeMap<u16, UnitRow>> {
    if !payload.len().is_multiple_of(UNITS_RECORD) {
        return None;
    }
    let mut rows = BTreeMap::new();
    for row in 0..payload.len() / UNITS_RECORD {
        let at = row * UNITS_RECORD;
        rows.insert(
            u16::from_le_bytes([payload[at], payload[at + 1]]),
            UnitRow {
                creo: u16::from_le_bytes([payload[at + UNITS_CREO_LINK], payload[at + 5]]),
                kind: payload[at + UNITS_TYPE],
                flags: payload[at + UNITS_FLAGS],
            },
        );
    }
    Some(rows)
}

/// Whether an owner byte is declared by the map's own clan list.
fn is_declared_clan(owner: u8, declared: &BTreeSet<u8>) -> bool {
    declared.contains(&owner)
}

/// One synthetic `0x1E` record carrying `object_id` at `+4`.
fn special_record(object_id: u16) -> Vec<u8> {
    let mut bytes = vec![0u8; 9];
    bytes[SPECIAL_OBJECT_OFFSET] = (object_id & 0xff) as u8;
    bytes[SPECIAL_OBJECT_OFFSET + 1] = (object_id >> 8) as u8;
    bytes
}

/// One synthetic `0x0C` record of `len` bytes with `unit_id` at `+6` and, when `len` carries a
/// tail, `owner` at `+12`.
fn object_record(unit_id: u16, len: usize, owner: Option<u8>) -> Vec<u8> {
    let mut bytes = vec![0u8; len];
    bytes[6] = (unit_id & 0xff) as u8;
    bytes[7] = (unit_id >> 8) as u8;
    if let (Some(value), Some(slot)) = (owner, bytes.get_mut(OBJECT_OWNER_OFFSET)) {
        *slot = value;
    }
    bytes
}

#[test]
fn the_new_words_are_read_from_the_right_bytes() {
    // The `0x1E` word: `+4`, through the accessor and through `parse`.
    let record = SpecialPlacement::parse(u32::from(SPECIAL_CHUNK), &special_record(773)).unwrap();
    assert_eq!(record.object_id(), 773, "the accessor reads the +4 word");
    assert_eq!(
        record.special_type, 773,
        "no byte moved for JSON compatibility"
    );
    // A value the loader excludes must not appear in the accepted set, and the set's own
    // boundary is a positive control: 0x302 is the documented exclusion, 0x30A is past the end.
    assert_eq!(sf_map::SPECIAL_OBJECT_IDS.len(), 8);
    assert!(
        !sf_map::SPECIAL_OBJECT_IDS.contains(&0x302),
        "0x302 is excluded by the loader"
    );
    assert!(!sf_map::SPECIAL_OBJECT_IDS.contains(&0x30A));
    assert!(sf_map::SPECIAL_OBJECT_IDS.contains(&773));

    // The owner byte: `+12` is the first tail byte on a 13-byte (v4) record, and the same offset
    // on a 14-byte (v5) record. A record with no tail has no owner field - `None`, not zero.
    let v4 = ObjectPlacement::parse_at(
        u32::from(OBJECT_CHUNK),
        &object_record(352, 13, Some(7)),
        0,
        13,
    )
    .unwrap();
    assert_eq!(v4.tail.len(), 1, "a v4 record carries one tail byte");
    assert_eq!(v4.owner_clan(), Some(7));
    let v5 = ObjectPlacement::parse_at(
        u32::from(OBJECT_CHUNK),
        &object_record(352, 14, Some(7)),
        0,
        14,
    )
    .unwrap();
    assert_eq!(v5.tail.len(), 2, "a v5 record carries two tail bytes");
    assert_eq!(v5.owner_clan(), Some(7));
    let no_tail = ObjectPlacement::parse_at(
        u32::from(OBJECT_CHUNK),
        &object_record(352, 12, None),
        0,
        12,
    )
    .unwrap();
    assert_eq!(no_tail.owner_clan(), None, "no byte -> no owner, not zero");

    // The gate's skip list is on the `+6` word, and its boundary is checked on both sides.
    let skipped = ObjectPlacement::parse_at(
        u32::from(OBJECT_CHUNK),
        &object_record(0x339, 13, None),
        0,
        13,
    )
    .unwrap();
    assert!(skipped.is_loader_skipped(), "0x339 is on the loader's list");
    for id in [0x33A, 0x341, 0x342] {
        assert!(ObjectPlacement::parse_at(
            u32::from(OBJECT_CHUNK),
            &object_record(id, 13, None),
            0,
            13
        )
        .unwrap()
        .is_loader_skipped());
    }
    for id in [0x338, 0x33B, 0x340, 0x343, 769, 352] {
        assert!(
            !ObjectPlacement::parse_at(
                u32::from(OBJECT_CHUNK),
                &object_record(id, 13, None),
                0,
                13
            )
            .unwrap()
            .is_loader_skipped(),
            "{id} is not on the list"
        );
    }

    // The owner classifier: a declared id is accepted, an undeclared one is not.
    let declared: BTreeSet<u8> = [1u8, 7, 9].into_iter().collect();
    assert!(is_declared_clan(7, &declared));
    assert!(!is_declared_clan(2, &declared), "2 is not declared");
    assert!(
        !is_declared_clan(0, &declared),
        "0 is 'no owner', not a clan"
    );
}

#[test]
fn the_special_word_the_owner_and_the_gate_hold_over_the_corpus() {
    let (Some(corpus), Some(database)) = (corpus_root(), database_path()) else {
        println!("skip: SPELLFORCE_CORPUS or the database absent");
        return;
    };
    let db_bytes = std::fs::read(&database).unwrap();
    let file = ChunkFile::parse(&db_bytes).unwrap();
    let units_payload = chunk_payload(&file, &db_bytes, UNITS_CHUNK).expect("Units chunk");
    let creos_payload = chunk_payload(&file, &db_bytes, CREOS_CHUNK).expect("Creos chunk");
    let objects_payload = chunk_payload(&file, &db_bytes, OBJECTS_CHUNK).expect("Objects chunk");
    let units = unit_rows(&units_payload).expect("Units closes on 64 B");
    let unit_keys = key_column(&units_payload, UNITS_RECORD).expect("Units key column");
    let creos = key_column(&creos_payload, CREOS_RECORD).expect("Creos closes on 47 B");
    let objects = key_column(&objects_payload, OBJECTS_RECORD).expect("Objects closes on 54 B");

    let files = map_files(&corpus);
    assert_eq!(files.len(), 181, "the documented map corpus");

    // --- 0x1E -----------------------------------------------------------------------------
    let mut special_values: BTreeMap<u16, u64> = BTreeMap::new();
    let mut special_records = 0u64;
    let mut special_maps = 0u64;
    let mut special_in_objects = 0u64;
    let mut special_in_units = 0u64;
    let mut special_lead_in_grid = 0u64;
    let mut special_in_world_objects = 0u64;

    // --- 0x0C owner -----------------------------------------------------------------------
    let mut owner_records = 0u64;
    let mut owner_v4 = 0u64;
    let mut owner_v5 = 0u64;
    let mut owner_distinct = BTreeSet::new();
    let mut owner_nonzero = 0u64;
    let mut owner_declared = 0u64;
    let mut owner_undeclared = 0u64;
    let mut second_owner_nonzero = 0u64;
    let mut second_owner_values = BTreeSet::new();

    // --- the gate's population ------------------------------------------------------------
    let mut placed_records = 0u64;
    let mut placed_ids: BTreeSet<u16> = BTreeSet::new();
    let mut empty_object_chunks = 0u64;
    let mut skipped_placed_records = 0u64;
    let mut world_records = 0u64;
    let mut world_ids: BTreeSet<u16> = BTreeSet::new();

    // --- 0x37, the `still open` chunk: is its `w2` an id word? --------------------------------
    let mut start_records = 0u64;
    let mut start_in_grid = 0u64;
    let mut start_min_nonzero_w2 = u32::MAX;

    for path in &files {
        let doc = MapDocument::load(path).unwrap();
        let map_size = u64::from(doc.map_size().unwrap_or(0));
        let declared: BTreeSet<u8> = doc
            .views
            .clan_ids
            .as_ref()
            .map(|c| c.bytes.iter().copied().collect())
            .unwrap_or_default();

        if doc.views.specials.is_empty() {
            // see the map-level check below: the chunk is *present* and empty, not absent
        } else {
            special_maps += 1;
        }
        for record in &doc.views.specials {
            special_records += 1;
            *special_values.entry(record.object_id()).or_insert(0) += 1;
            if objects.contains(&record.object_id()) {
                special_in_objects += 1;
            }
            if unit_keys.contains(&record.object_id()) {
                special_in_units += 1;
            }
            if u64::from(record.id_low) < map_size && u64::from(record.id_high) < map_size {
                special_lead_in_grid += 1;
            }
        }

        // The map-level candidate for the gate: is an empty unit population an absent chunk?
        // No - every one of the 10 maps with no records carries the chunk, empty.
        if doc.views.objects.is_empty() && doc.chunks_with(OBJECT_CHUNK).len() == 1 {
            empty_object_chunks += 1;
        }

        for record in &doc.views.objects {
            placed_records += 1;
            placed_ids.insert(record.unit_id());
            if record.is_loader_skipped() {
                skipped_placed_records += 1;
            }
            match record.tail.len() {
                0 => {}
                1 => owner_v4 += 1,
                _ => owner_v5 += 1,
            }
            if let Some(owner) = record.owner_clan() {
                owner_records += 1;
                if owner != 0 {
                    owner_distinct.insert(owner);
                    owner_nonzero += 1;
                    if is_declared_clan(owner, &declared) {
                        owner_declared += 1;
                    } else {
                        owner_undeclared += 1;
                    }
                }
            }
            if let Some(second) = record.tail.get(1).copied() {
                if second != 0 {
                    second_owner_nonzero += 1;
                    second_owner_values.insert(second);
                }
            }
        }

        // `0x37` start points: `w0`/`w1` are the cell; `w2` is the word Wave Q left open. It
        // cannot be a key column value: its smallest non-zero value is 27,176 and the largest key
        // in any of the four tables is 3,269 (Objects).
        for point in &doc.views.start_points {
            start_records += 1;
            if u64::from(point.w0) < map_size && u64::from(point.w1) < map_size {
                start_in_grid += 1;
            }
            if point.w2 != 0 {
                start_min_nonzero_w2 = start_min_nonzero_w2.min(point.w2);
            }
        }

        // The 0x1D leg, decoded at the size its own version selects (the same raw decode the
        // reference census uses; the reader's projection agrees since Wave R).
        for chunk in doc
            .chunks
            .iter()
            .filter(|c| c.base_id == WORLD_OBJECT_CHUNK)
        {
            let Some(size) = WORLD_OBJECT_SIZES
                .iter()
                .find(|(version, _)| *version == chunk.version)
                .map(|(_, size)| *size)
            else {
                continue;
            };
            let mut at = 0usize;
            while at + size <= chunk.payload.len() {
                if size >= WORLD_OBJECT_ID_OFFSET + 2 {
                    let id = u16::from_le_bytes([
                        chunk.payload[at + WORLD_OBJECT_ID_OFFSET],
                        chunk.payload[at + WORLD_OBJECT_ID_OFFSET + 1],
                    ]);
                    world_records += 1;
                    world_ids.insert(id);
                    if sf_map::SPECIAL_OBJECT_IDS.contains(&id) {
                        special_in_world_objects += 1;
                    }
                }
                at += size;
            }
        }
    }

    // --- the gate, from the unit rows ------------------------------------------------------
    let placed_unresolved = placed_ids
        .iter()
        .filter(|id| match units.get(id) {
            Some(row) => !creos.contains(&row.creo),
            None => true,
        })
        .count() as u64;
    let dangling_units = units
        .values()
        .filter(|row| !creos.contains(&row.creo))
        .count() as u64;
    let never_placed = units.keys().filter(|id| !placed_ids.contains(id)).count() as u64;
    let never_placed_with_creo = units
        .iter()
        .filter(|(id, row)| !placed_ids.contains(id) && creos.contains(&row.creo))
        .count() as u64;
    let placed_flagged = placed_ids
        .iter()
        .filter(|id| units.get(id).is_some_and(|row| row.flags != 0))
        .count() as u64;
    let mut types_total = BTreeSet::new();
    let mut types_with_placed = BTreeSet::new();
    let mut types_unplaced_rows: BTreeMap<u8, u64> = BTreeMap::new();
    for (id, row) in &units {
        types_total.insert(row.kind);
        if placed_ids.contains(id) {
            types_with_placed.insert(row.kind);
        } else {
            *types_unplaced_rows.entry(row.kind).or_insert(0) += 1;
        }
    }
    let skip_rows_in_units = sf_map::LOADER_SKIPPED_UNIT_IDS
        .iter()
        .filter(|id| units.contains_key(id))
        .count();
    // Rows of Type classes that never appear on a map at all (the class-gate candidate).
    let unplaced_class_rows: u64 = types_unplaced_rows
        .iter()
        .filter(|(kind, _)| !types_with_placed.contains(kind))
        .map(|(_, rows)| *rows)
        .sum();
    let unplaced_classes = types_unplaced_rows
        .keys()
        .filter(|kind| !types_with_placed.contains(kind))
        .count();

    // --- transcript -----------------------------------------------------------------------
    let special_set: Vec<u16> = special_values.keys().copied().collect();
    println!("[placement_gate]");
    println!(
        "  0x1E: records {special_records} on {special_maps} maps, distinct {} = {special_set:?}",
        special_set.len()
    );
    println!(
        "     in Objects {special_in_objects}/{special_records}, in Units {special_in_units}/{special_records} \
         (the gap test is blind: the run 769..=777 is fully populated in both), lead pair in-grid \
         {special_lead_in_grid}/{special_records}"
    );
    println!(
        "     accepted set == engine set: {}; corpus covers {}/8 of it; the same values are {}/{} \
         Units rows",
        special_set == sf_map::SPECIAL_OBJECT_IDS.to_vec(),
        special_values.len(),
        special_values.len(),
        unit_keys.len()
    );
    println!(
        "     0x1D: {world_records} records, {} distinct ObjectIDs, records carrying a 0x1E id \
         {special_in_world_objects}",
        world_ids.len()
    );
    println!(
        "  0x0C owner +12: records {owner_records} (v4 {owner_v4}, v5 {owner_v5}); non-zero \
         {owner_nonzero} over {} distinct values, declared by the map's 0x2E list {owner_declared}, \
         undeclared {owner_undeclared}",
        owner_distinct.len()
    );
    println!(
        "     0x0C second owner +13 (v5): non-zero {second_owner_nonzero}, values {second_owner_values:?}"
    );
    println!(
        "  gate: records {placed_records}, distinct units {}, unit ids that are not Units rows {}, \
         StatsID dangling {placed_unresolved}",
        placed_ids.len(),
        placed_ids
            .iter()
            .filter(|id| !units.contains_key(id))
            .count() as u64
    );
    println!(
        "     units {} rows: {dangling_units} dangling StatsID, {never_placed} never placed, \
         {never_placed_with_creo} of those with a resolving StatsID",
        units.len()
    );
    println!(
        "     CanBePlaced: {placed_flagged} of {} distinct placed ids; Type values {} ({} with a \
         placed id; {unplaced_classes} class(es) never placed, {unplaced_class_rows} rows)",
        placed_ids.len(),
        types_total.len(),
        types_with_placed.len()
    );
    println!(
        "     loader skip list 0x339/0x33A/0x341/0x342: {skip_rows_in_units}/4 are Units rows, \
         {skipped_placed_records} placed records carry one"
    );
    println!("     maps whose 0x0C chunk is present but empty: {empty_object_chunks}");
    println!(
        "  0x37 start points: records {start_records}, leading pair in-grid {start_in_grid}, \
         smallest non-zero w2 {start_min_nonzero_w2} (largest table key 3269)"
    );

    // --- pins -----------------------------------------------------------------------------
    // 0x1E
    assert_eq!(special_records, 1_440, "the 0x1E record count");
    assert_eq!(special_maps, 181, "0x1E is on every map");
    assert_eq!(
        special_values.len(),
        8,
        "the 0x1E accepted set is eight values"
    );
    assert_eq!(
        special_set,
        sf_map::SPECIAL_OBJECT_IDS.to_vec(),
        "the corpus values are exactly the loader's accepted set"
    );
    assert_eq!(
        special_in_objects, 1_440,
        "every 0x1E word is an Objects row"
    );
    assert_eq!(
        special_in_units, 1_440,
        "every 0x1E word is also a Units row - the gap test cannot decide this one"
    );
    assert!(
        (769..=777).all(|id| unit_keys.contains(&id) && objects.contains(&id)),
        "the run 769..=777 is fully populated in both key columns (blind gap test)"
    );
    assert!(
        !special_values.contains_key(&770),
        "0x302 is excluded from the accepted set"
    );
    assert_eq!(
        special_lead_in_grid, 1_440,
        "the leading pair is the placement's cell"
    );
    assert_eq!(
        world_records, 432_187,
        "the 0x1D record count (the reference census pins the same number)"
    );
    assert_eq!(world_ids.len(), 1_305, "distinct 0x1D ObjectIDs");
    assert_eq!(
        special_in_world_objects, 0,
        "0x1D never places a special object: the two chunks partition the catalogue"
    );
    // 0x0C owner
    assert_eq!(
        owner_records, 14_871,
        "every 0x0C record has an owner field"
    );
    assert_eq!(
        (owner_v4, owner_v5),
        (3_883, 10_988),
        "the two record versions"
    );
    assert_eq!(
        owner_nonzero, 3_479,
        "3,479 records carry a non-zero first owner byte"
    );
    assert_eq!(
        owner_declared, owner_nonzero,
        "every non-zero owner is a clan id the same map declares"
    );
    assert_eq!(owner_undeclared, 0, "no owner byte is undeclared");
    assert_eq!(
        owner_distinct.len(),
        27,
        "the test has 28 distinct non-zero values to draw from"
    );
    assert_eq!(second_owner_nonzero, 668, "second owner byte on v5");
    assert_eq!(
        second_owner_values,
        [1u8].into_iter().collect::<BTreeSet<_>>(),
        "one value is not enough to establish the +13 field"
    );
    // The gate
    assert_eq!(placed_records, 14_871, "the 0x0C record count");
    assert_eq!(placed_ids.len(), 1_716, "distinct placed unit ids");
    assert_eq!(
        placed_unresolved, 0,
        "a placed unit always reaches a Creos row"
    );
    assert_eq!(
        dangling_units, 85,
        "85 unit rows have a StatsID that names no Creos row"
    );
    assert_eq!(never_placed, 901, "901 unit rows are never placed");
    assert_eq!(
        never_placed_with_creo, 816,
        "816 never-placed units pass the only data-level gate: placement is authorial"
    );
    assert_eq!(
        placed_flagged, 491,
        "CanBePlaced explains 491 of 1,716: refuted as the gate"
    );
    assert_eq!(types_total.len(), 14, "the Units.Type values");
    assert_eq!(
        types_with_placed.len(),
        13,
        "every Type value but one appears on a map"
    );
    assert_eq!(unplaced_classes, 1, "one Type class is never placed");
    assert_eq!(
        unplaced_class_rows, 2,
        "the one unplaced Type class has two rows - not a class gate"
    );
    assert_eq!(skip_rows_in_units, 4, "all four skipped ids are Units rows");
    assert_eq!(
        skipped_placed_records, 0,
        "no map places a unit the loader refuses"
    );
    assert_eq!(
        empty_object_chunks, 10,
        "10 maps carry a present-but-empty 0x0C chunk: the unit population is authorial"
    );
    // 0x37: the open chunk's `w2` is not an id word.
    assert_eq!(start_records, 889, "the 0x37 start-point count");
    assert_eq!(
        start_in_grid, 889,
        "the start point's leading pair is its cell"
    );
    assert_eq!(
        start_min_nonzero_w2, 27_176,
        "the smallest non-zero w2 is far above every key column"
    );
    assert!(
        start_min_nonzero_w2 > 3_269,
        "no w2 value can be a row key: the largest key in any table is 3,269"
    );
}
