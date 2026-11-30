// SPDX-License-Identifier: GPL-3.0-or-later
//! The placement-reference census: which word of which placement family names a database row.
//!
//! # The question
//!
//! T9.2 asks whether a placement record names the **figure** it spawns. `crates/sf-sim`'s
//! answer was "no word is a figure id" (`evidence/wave-k-09-figure-queries.md`), measured over
//! the `0x1D`/`0x1E` `type` words and the `0x0C` words `w2` and `w5`. Wave Q re-measured the
//! whole record and found that the `0x0C` word the earlier pass did not test — `+6` (`w3`) —
//! is a **row key of the database**, so the answer was a gap in the search rather than a
//! property of the format.
//!
//! # The test that has teeth: the key column's own gaps
//!
//! "The value falls inside the id set" is a weak test: a dense id set swallows almost anything,
//! which is exactly why a naive in-range rule linked 395,778 / 411,538 placements in Wave K.
//! The decisive test is stronger and falsifiable:
//!
//! > a reference word never names a row that does not exist, so its observed value set must be
//! > a **subset** of the key column's value set — it may not land in the key column's **gaps**.
//!
//! With 265 gaps in 2,866 values the null expectation for 1,716 distinct draws is ≈159 gap
//! hits; a kind enum or a coordinate lands in them at that rate. The census below counts the
//! hits and pins them, so the claim can fall.
//!
//! # What is measured (all numbers are pinned below)
//!
//! | chunk | word | against | records | in set | gap hits | null | reading |
//! |---|---|---|---:|---|---:|---:|---|
//! | `0x0C` | `+6` (`unit_id()`) | `Units` (2024) key `UnitID` | 14,871 | 14,871 | **0** | ≈159 | **`UnitID`** |
//! | `0x0C` | `+6` (`unit_id()`) | `Creos` (2005) key `CreoID` | 14,871 | 10,817 | 143 | ≈209 | **not** a `CreoID` |
//! | `0x1D` | `+4` (`object_type`) | `Objects` (2050) key `ObjectID` | 432,187 | 432,186 | **1** | ≈643 | **`ObjectID`** |
//! | `0x0B` | `+8` (`a`) | `buildings` (2029) key `BuildingID` | 4,450 | 4,450 | **0** | ≈0 | **`BuildingID`** |
//!
//! And the hop the figure needs: `UnitID → Units.CreoID (+4) → a Creos row` resolves for
//! **14,871 / 14,871** of the placed units, so the figure (the `Creos` row) is one hop from the
//! map. `crates/sf-sim`'s `FigureDatabase::unit` already walks that hop and drops the creo id.
//!
//! # Read semantics
//!
//! * maps: the 181 `.map` files under `<corpus>\map` + `<corpus>\Editor\maps` (the same
//!   traversal `sf_map::census` uses), loaded with [`MapDocument::load`].
//! * database: the shipped `GameData.cff`, read through `sf-io`'s container walk; the key
//!   column of a chunk is its `u16` at record `+0` (`Creos` 47 B, `Units` 64 B, `Objects` 54 B,
//!   `buildings` 23 B — the spans the official `SFCFF.exe` oracle settled, `docs/FORMATS.md` §4).
//! * the `0x1D` leg decodes each `0x1D` chunk at the record size its **version** selects
//!   (8/12/14/16 B). Since Wave R the reader's own projection does the same, so `views.world_objects`
//!   and this raw decode agree; the reader's count is printed beside the raw one as a cross-check.
//!
//! Both corpora skip independently when absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_io::chunkfile::ChunkFile;
use sf_map::MapDocument;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// `Units` (2024): the unit catalogue. Key `UnitID` at `+0`, `CreoID` at `+4`.
const UNITS_CHUNK: u16 = 2024;
const UNITS_RECORD: usize = 64;
const UNITS_CREO_LINK: usize = 4;
/// `Creos` (2005): the figure's identity. Key `CreoID` at `+0`.
const CREOS_CHUNK: u16 = 2005;
const CREOS_RECORD: usize = 47;
/// `Objects` (2050): the placeable-scenery catalogue. Key `ObjectID` at `+0`.
const OBJECTS_CHUNK: u16 = 2050;
const OBJECTS_RECORD: usize = 54;
/// `buildings` (2029): the building catalogue. Key `BuildingID` at `+0`.
const BUILDINGS_CHUNK: u16 = 2029;
const BUILDINGS_RECORD: usize = 23;

/// The `0x0C` chunk and its per-version record sizes (v4 13 B, v5 14 B).
const OBJECT_CHUNK: u16 = 0x0C;
/// The `0x1D` chunk and its per-version record sizes.
const WORLD_OBJECT_CHUNK: u16 = 0x1D;
const WORLD_OBJECT_SIZES: [(u16, usize); 6] = [(1, 8), (2, 8), (3, 8), (4, 12), (5, 14), (6, 16)];
/// The `0x0C` word the reference lives in, and the `0x1D` word the object id lives in.
const OBJECT_UNIT_OFFSET: usize = 6;
const WORLD_OBJECT_ID_OFFSET: usize = 4;

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

/// The corpus root. Env-only, like `tests/map_document.rs`'s corpus leg: the 181-map walk is
/// slow and the campaign's convention is that a corpus test skips when the corpus is not named.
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

/// The map files of a corpus root, in a stable order.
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

/// The decoded payload of a chunk id, by its base id (first match).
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
        let word = u16::from_le_bytes([payload[at], payload[at + 1]]);
        keys.insert(word);
    }
    Some(keys)
}

/// `UnitID → Units.CreoID`, for the units the database carries.
fn unit_creo_links(payload: &[u8], record_size: usize, link: usize) -> BTreeMap<u16, u16> {
    let mut links = BTreeMap::new();
    if record_size == 0 || payload.len() < record_size || !payload.len().is_multiple_of(record_size)
    {
        return links;
    }
    for row in 0..payload.len() / record_size {
        let at = row * record_size;
        let id = u16::from_le_bytes([payload[at], payload[at + 1]]);
        let creo = u16::from_le_bytes([payload[at + link], payload[at + link + 1]]);
        links.insert(id, creo);
    }
    links
}

/// The census of a family's candidate reference word against a key column.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct WordCensus {
    /// How many records were read.
    records: u64,
    /// How many distinct values the word took.
    distinct: u64,
    /// How many records carried a value that is a row of the key column.
    in_set: u64,
    /// How many distinct values are **gaps** of the key column inside the observed range.
    gap_hits: u64,
    /// The key column's gaps inside the observed range (the denominator of the null).
    gaps_in_range: u64,
    /// The observed range.
    min: u16,
    max: u16,
    /// How many records resolve a further hop (only the `0x0C` leg uses it).
    resolved: u64,
}

/// Count a word's values against a key column, and count the key column's **gaps** it hit.
///
/// This is the whole test: a reference word may not name a row that does not exist. The gap
/// count is what separates a row key from a value range that merely overlaps one.
fn census_words(values: &[u16], key: &BTreeSet<u16>) -> WordCensus {
    let mut census = WordCensus {
        records: values.len() as u64,
        ..WordCensus::default()
    };
    if values.is_empty() || key.is_empty() {
        return census;
    }
    let distinct: BTreeSet<u16> = values.iter().copied().collect();
    census.distinct = distinct.len() as u64;
    census.min = *distinct.iter().next().unwrap_or(&0);
    census.max = *distinct.iter().next_back().unwrap_or(&0);
    for value in values {
        if key.contains(value) {
            census.in_set += 1;
        }
    }
    for value in census.min..=census.max {
        if !key.contains(&value) {
            census.gaps_in_range += 1;
        }
    }
    census.gap_hits = distinct.iter().filter(|v| !key.contains(v)).count() as u64;
    census
}

/// The null expectation of `gap_hits` for a uniform draw of `distinct` values from the range.
fn expected_gap_hits(census: &WordCensus) -> f64 {
    let span = f64::from(census.max) - f64::from(census.min) + 1.0;
    if span <= 0.0 {
        return 0.0;
    }
    census.distinct as f64 * (census.gaps_in_range as f64 / span)
}

/// One `0x0C` record with the given `+6` word, so a control can build a placement by hand.
fn object_record(unit_id: u16) -> Vec<u8> {
    let mut bytes = vec![0u8; 13];
    bytes[OBJECT_UNIT_OFFSET] = (unit_id & 0xff) as u8;
    bytes[OBJECT_UNIT_OFFSET + 1] = (unit_id >> 8) as u8;
    bytes
}

#[test]
fn a_placement_word_outside_the_key_column_is_not_linked() {
    // The negative control: the check must fail on a word the key column does not carry. The
    // synthetic key column has a gap at 5, exactly as the real one has 265 gaps.
    let key: BTreeSet<u16> = [1u16, 2, 3, 4, 6, 7, 8, 9, 10].into_iter().collect();
    let outside = census_words(&[5], &key);
    assert_eq!(outside.records, 1);
    assert_eq!(outside.in_set, 0, "5 is not a row");
    assert_eq!(outside.gap_hits, 1, "5 is a gap of the key column");
    let inside = census_words(&[6], &key);
    assert_eq!(inside.in_set, 1, "6 is a row");
    assert_eq!(inside.gap_hits, 0);

    // The same control through the reader's own record: a placement built with a word outside
    // the key column must be classified outside, and one inside must be classified inside.
    let record =
        sf_map::ObjectPlacement::parse_at(u32::from(OBJECT_CHUNK), &object_record(5), 0, 13)
            .unwrap();
    assert_eq!(record.unit_id(), 5, "the accessor reads the +6 word");
    assert_eq!(census_words(&[record.unit_id()], &key).in_set, 0);
    let record =
        sf_map::ObjectPlacement::parse_at(u32::from(OBJECT_CHUNK), &object_record(9), 0, 13)
            .unwrap();
    assert_eq!(census_words(&[record.unit_id()], &key).in_set, 1);
}

#[test]
fn the_gap_test_can_fail_on_a_value_range_that_only_overlaps() {
    // A positive control for the instrument itself: a word whose values are spread across the
    // range at the null rate must produce gap hits comparable to the expectation, so "0 gap
    // hits" cannot be produced by a census that counts nothing.
    let key: BTreeSet<u16> = (0u16..1000).filter(|v| v % 4 != 0).collect();
    let values: Vec<u16> = (0u16..1000).collect();
    let census = census_words(&values, &key);
    assert_eq!(census.distinct, 1000);
    assert_eq!(census.gap_hits, 250, "every fourth value is a gap");
    assert_eq!(census.gaps_in_range, 250);
    let expected = expected_gap_hits(&census);
    assert!(
        (expected - 250.0).abs() < 0.5,
        "a full sweep must hit every gap (expected {expected})"
    );
    // And a subset drawn only from rows hits none.
    let rows: Vec<u16> = (0u16..1000).filter(|v| v % 4 != 0).take(200).collect();
    assert_eq!(census_words(&rows, &key).gap_hits, 0);
}

#[test]
fn the_placement_reference_census_holds_over_the_corpus() {
    let (Some(corpus), Some(database)) = (corpus_root(), database_path()) else {
        println!("skip: SPELLFORCE_CORPUS or the database absent");
        return;
    };
    let db_bytes = std::fs::read(&database).unwrap();
    let file = ChunkFile::parse(&db_bytes).unwrap();
    let units_payload = chunk_payload(&file, &db_bytes, UNITS_CHUNK).expect("Units chunk");
    let creos_payload = chunk_payload(&file, &db_bytes, CREOS_CHUNK).expect("Creos chunk");
    let objects_payload = chunk_payload(&file, &db_bytes, OBJECTS_CHUNK).expect("Objects chunk");
    let buildings_payload =
        chunk_payload(&file, &db_bytes, BUILDINGS_CHUNK).expect("buildings chunk");
    let units = key_column(&units_payload, UNITS_RECORD).expect("Units closes on 64 B");
    let creos = key_column(&creos_payload, CREOS_RECORD).expect("Creos closes on 47 B");
    let objects = key_column(&objects_payload, OBJECTS_RECORD).expect("Objects closes on 54 B");
    let buildings =
        key_column(&buildings_payload, BUILDINGS_RECORD).expect("buildings closes on 23 B");
    let links = unit_creo_links(&units_payload, UNITS_RECORD, UNITS_CREO_LINK);

    let files = map_files(&corpus);
    assert_eq!(files.len(), 181, "the documented map corpus");

    let mut unit_words: Vec<u16> = Vec::new();
    let mut building_words: Vec<u16> = Vec::new();
    let mut world_object_words: Vec<u16> = Vec::new();
    let mut projected_world_objects = 0u64;
    let mut non_v6_world_object_chunks = 0u64;

    for path in &files {
        let doc = MapDocument::load(path).unwrap();
        for record in &doc.views.objects {
            unit_words.push(record.unit_id());
        }
        for record in &doc.views.creos {
            // The `0x0B` record's `+8` byte (the view's `a`).
            building_words.push(u16::from(record.a));
        }
        projected_world_objects += doc.views.world_objects.len() as u64;
        // The reader projects `0x1D` only when the payload closes on 16 B (v6); decode every
        // `0x1D` chunk at the size its own version selects, which is the layout the engine uses.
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
            if chunk.version != 6 {
                non_v6_world_object_chunks += 1;
            }
            let mut at = 0usize;
            while at + size <= chunk.payload.len() {
                let record = &chunk.payload[at..at + size];
                if size >= WORLD_OBJECT_ID_OFFSET + 2 {
                    world_object_words.push(u16::from_le_bytes([
                        record[WORLD_OBJECT_ID_OFFSET],
                        record[WORLD_OBJECT_ID_OFFSET + 1],
                    ]));
                }
                at += size;
            }
        }
    }

    let unit_census = census_words(&unit_words, &units);
    let creo_census = census_words(&unit_words, &creos);
    let building_census = census_words(&building_words, &buildings);
    let world_object_census = census_words(&world_object_words, &objects);

    // The hop the figure needs: UnitID -> Units.CreoID -> a Creos row.
    let resolved = unit_words
        .iter()
        .filter(|u| links.get(u).is_some_and(|creo| creos.contains(creo)))
        .count() as u64;

    println!("[placement_reference]");
    println!("  database {}", database.display());
    println!(
        "  key columns: Units {}  Creos {}  Objects {}  buildings {}",
        units.len(),
        creos.len(),
        objects.len(),
        buildings.len()
    );
    println!(
        "  0x0C +6 vs Units:  records {} distinct {} range {}..={} in-set {} gap-hits {} of {} gaps (null {:.1})",
        unit_census.records,
        unit_census.distinct,
        unit_census.min,
        unit_census.max,
        unit_census.in_set,
        unit_census.gap_hits,
        unit_census.gaps_in_range,
        expected_gap_hits(&unit_census)
    );
    println!(
        "  0x0C +6 vs Creos:  in-set {} gap-hits {} of {} gaps (null {:.1})",
        creo_census.in_set,
        creo_census.gap_hits,
        creo_census.gaps_in_range,
        expected_gap_hits(&creo_census)
    );
    println!(
        "  0x0C +6 -> Units.CreoID -> Creos row: {resolved} / {}",
        unit_words.len()
    );
    println!(
        "  0x1D +4 vs Objects: records {} distinct {} range {}..={} in-set {} gap-hits {} of {} gaps (null {:.1})",
        world_object_census.records,
        world_object_census.distinct,
        world_object_census.min,
        world_object_census.max,
        world_object_census.in_set,
        world_object_census.gap_hits,
        world_object_census.gaps_in_range,
        expected_gap_hits(&world_object_census)
    );
    println!(
        "  0x0B +8 vs buildings: records {} distinct {} in-set {} gap-hits {} of {} gaps",
        building_census.records,
        building_census.distinct,
        building_census.in_set,
        building_census.gap_hits,
        building_census.gaps_in_range
    );
    println!(
        "  (0x1D chunks whose version is not 6: {non_v6_world_object_chunks}; the reader's \
         version-correct projection yields {projected_world_objects} records)"
    );

    // --- the pinned measurements -----------------------------------------------------------
    assert_eq!(
        projected_world_objects, 432_187,
        "the reader's own 0x1D projection is version-correct and equals the raw decode"
    );
    assert_eq!(unit_census.records, 14_871, "the 0x0C record count");
    assert_eq!(unit_census.distinct, 1_716, "distinct UnitIDs placed");
    assert_eq!(
        unit_census.in_set, 14_871,
        "every placed unit id is a Units row"
    );
    assert_eq!(
        unit_census.gap_hits, 0,
        "the word must not name a unit row that does not exist"
    );
    assert!(
        unit_census.gaps_in_range >= 265,
        "the gap denominator is real: {} gaps",
        unit_census.gaps_in_range
    );
    assert!(
        expected_gap_hits(&unit_census) > 100.0,
        "the null must be large enough for 0 to mean something: {:.1}",
        expected_gap_hits(&unit_census)
    );
    assert_eq!(
        creo_census.gap_hits, 143,
        "the word is NOT a CreoID: it lands in 143 Creos gaps"
    );
    assert_eq!(resolved, 14_871, "every placed unit reaches a Creos row");
    assert_eq!(
        world_object_census.records, 432_187,
        "the 0x1D record count"
    );
    assert_eq!(
        world_object_census.gap_hits, 1,
        "the 0x1D +4 word is an ObjectID, with one exception in the corpus"
    );
    assert!(
        expected_gap_hits(&world_object_census) > 500.0,
        "the null must be large enough: {:.1}",
        expected_gap_hits(&world_object_census)
    );
    assert_eq!(building_census.records, 4_450, "the 0x0B record count");
    assert_eq!(
        building_census.in_set, 4_450,
        "every 0x0B +8 byte is a building"
    );
    assert_eq!(building_census.gap_hits, 0);
    assert!(
        unit_words.len() as u64 > 0 && creo_census.in_set < unit_census.in_set,
        "the two key columns must be different sets, or the test proves nothing"
    );
}
