// SPDX-License-Identifier: GPL-3.0-or-later
//! Wave AN · the domain of the unit record's word at `+498`, measured.
//!
//! The word predicts the lane's `Figure` mark at **99.987 %** but its meaning is `unknown`.
//! This file answers the questions a name needs and that the data can answer:
//!
//! * **how many values**: **27** over the 15,980 records of the 373 clean lanes;
//! * **how they partition marked vs unmarked**: **22 marked-only**, **3 unmarked-only**
//!   (`41, 137, 142`) and **2 mixed** (`105`, `124`, one marked record each — the two
//!   exceptions to the predictor); unmarked records take five values: `41` (42 records),
//!   `105` (456), `124` (85), `137` (41), `142` (376);
//! * **type**: not a type label — `42` alone spans **487** `UnitID`s, while the unmarked-only
//!   values are type-narrow (`41` is one `UnitID`, `142` ten, `137` four); **441 of 539**
//!   `UnitID`s carry exactly one value, so the word is coarser than the type;
//! * **owner**: null — the values recur across the population's **three player names** and
//!   across 59 files (`42` alone in 59 files, 346 lanes);
//! * **lane**: null — `42` is in **346 of 373** lanes and 109 lanes use a single value, so it
//!   is neither a lane id nor a per-lane position;
//! * **state**: `+36 == 0` is necessary for an unmarked record (**1,000 / 1,000**) but not
//!   sufficient (**6,337 marked** records have it too). The unmarked-only value `142` is the
//!   building group: **352 / 376** on a `BuildingField` cell, 300 `Blocked`.
//!
//! **No name is assigned.** A predictor is not the engine's rule, and none of these
//! correlations is an identity. `evidence/wave-an-05-fog.md` records the nulls.
//!
//! Population: the `sfreslo` retail backup, read-only, revision `699eb833`. The test skips
//! with a printed reason naming the environment variable when the tree is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use sf_io::chunkfile::{nested_container_offset, ChunkFile};
use sf_save::gd::{self, flag, GdMainLane};
use sf_save::SaveFile;

/// The clean lanes (a `0x0010` stream that closes at 604 B per record).
const CLEAN_LANES: usize = 373;
/// The records those lanes hold.
const RECORDS: usize = 15_980;
/// The records whose cell the lane marks `Figure`.
const MARKED: usize = 14_980;
/// The records it does not mark.
const UNMARKED: usize = 1_000;
/// The distinct values of the word over the population.
const DISTINCT_VALUES: usize = 27;
/// The two records the word predicts wrongly (both one map, one type).
const PREDICTOR_WRONG: usize = 2;

/// `%SPELLFORCE_WIDE_SAVES%`, then the in-tree retail backup, then this machine's copy.
fn wide_root() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("SPELLFORCE_WIDE_SAVES")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
    {
        return Some(dir);
    }
    let in_tree = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../rewrite/build/shard-evidence/fog_shard6_evidence/real_profile_backup/SAVE");
    if in_tree.is_dir() {
        return Some(in_tree);
    }
    let known = PathBuf::from(
        r"D:\spellforce_reconstruction\rewrite\build\shard-evidence\fog_shard6_evidence\real_profile_backup\SAVE",
    );
    known.is_dir().then_some(known)
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 16 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, out, depth + 1);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("sav"))
        {
            out.push(path);
        }
    }
}

#[derive(Default)]
struct ValueStat {
    marked: usize,
    unmarked: usize,
    unit_ids: BTreeSet<u16>,
    lanes: BTreeSet<usize>,
    files: BTreeSet<String>,
    on_building_field: usize,
    blocked: usize,
}

#[derive(Default)]
struct Summary {
    lanes: usize,
    records: usize,
    marked: usize,
    unmarked: usize,
    values: BTreeMap<u16, ValueStat>,
    unit_ids: BTreeSet<u16>,
    unit_ids_with_one_value: usize,
    unit_ids_with_many_values: usize,
    lanes_with_one_value: usize,
    lanes_with_a_pure_set: usize,
    /// Every lane's value set, so "pure" is decided on the population's per-value split.
    lane_value_sets: Vec<BTreeSet<u16>>,
    predictor_wrong: usize,
    /// The marked records whose value is otherwise an unmarked value: (file, value, UnitID).
    marked_exceptions: Vec<(String, u16, u16)>,
    unmarked_on_building_field: usize,
    unmarked_blocked: usize,
    /// Records with `+36 == 0`, split by the lane's treatment (measured per record).
    unmarked_word_36_zero: usize,
    marked_word_36_zero: usize,
}

fn measure() -> Option<Summary> {
    let root = wide_root()?;
    let mut paths = Vec::new();
    collect(&root, &mut paths, 0);
    paths.sort();
    let mut summary = Summary::default();
    let mut unit_to_values: BTreeMap<u16, BTreeSet<u16>> = BTreeMap::new();
    let mut lane_id = 0usize;

    for path in &paths {
        let file_name = path
            .strip_prefix(&root)
            .unwrap_or(path.as_path())
            .to_string_lossy()
            .into_owned();
        let bytes = std::fs::read(path).expect("read");
        let save = SaveFile::parse(&bytes).expect("parse");
        for chunk in save.chunks.iter().filter(|c| c.base_id == 0x24) {
            let Some(at) = nested_container_offset(&chunk.payload) else {
                continue;
            };
            let Some(inner) = chunk.payload.get(at..) else {
                continue;
            };
            let Ok(container) = ChunkFile::parse(inner) else {
                continue;
            };
            let lane_payload = container
                .chunks()
                .iter()
                .find(|d| d.base_id() == 0x001A && d.slot() == 0)
                .and_then(|d| container.payload(d, inner).ok());
            let unit_payload = container
                .chunks()
                .iter()
                .find(|d| d.base_id() == 0x0010)
                .and_then(|d| container.payload(d, inner).ok());
            let (Some(lane_bytes), Some(units)) = (lane_payload, unit_payload) else {
                continue;
            };
            if gd::unit_record_cells(&units).is_none() {
                continue;
            }
            let side = (lane_bytes.len() / 5).isqrt();
            let Ok(lane) = GdMainLane::with_side(side, lane_bytes) else {
                continue;
            };
            let count = gd::unit_record_count(&units).unwrap_or(0);
            lane_id += 1;
            summary.lanes += 1;
            let mut lane_values = BTreeSet::new();

            for index in 0..count {
                let (Some(value), Some(unit_id), Some((x, y))) = (
                    gd::unit_record_lane_marker(&units, index),
                    gd::unit_record_unit_id(&units, index),
                    gd::unit_record_cell(&units, index),
                ) else {
                    continue;
                };
                let is_marked = lane.figure_cells().at(x, y) == Some(true);
                let predicted = gd::unit_record_lane_marks(&units, index) == Some(true);
                if predicted != is_marked {
                    summary.predictor_wrong += 1;
                }
                let cell = lane.record(x, y);
                let on_building = cell.is_some_and(|r| r.has_flags(flag::BUILDING_FIELD));
                let blocked = cell.is_some_and(|r| r.has_flags(flag::BLOCKED));
                // `+36` is not a typed field of this crate. It is read here, in the test,
                // as the state word the residual decomposition measured; no offset is added
                // to the crate's public surface for it.
                let record = &units[6 + index * 604..6 + (index + 1) * 604];
                let word_36 = u16::from_le_bytes([record[36], record[37]]);

                summary.records += 1;
                let stat = summary.values.entry(value).or_default();
                if is_marked {
                    summary.marked += 1;
                    stat.marked += 1;
                    if word_36 == 0 {
                        summary.marked_word_36_zero += 1;
                    }
                } else {
                    summary.unmarked += 1;
                    stat.unmarked += 1;
                    if on_building {
                        summary.unmarked_on_building_field += 1;
                    }
                    if blocked {
                        summary.unmarked_blocked += 1;
                    }
                    if on_building {
                        stat.on_building_field += 1;
                    }
                    if blocked {
                        stat.blocked += 1;
                    }
                    if word_36 == 0 {
                        summary.unmarked_word_36_zero += 1;
                    }
                }
                stat.unit_ids.insert(unit_id);
                stat.lanes.insert(lane_id);
                stat.files.insert(file_name.clone());
                summary.unit_ids.insert(unit_id);
                unit_to_values.entry(unit_id).or_default().insert(value);
                lane_values.insert(value);

                // The two records the predictor gets wrong are the only marked records whose
                // value is an otherwise-unmarked one; keep them for the assertion.
                if is_marked && matches!(value, 41 | 105 | 124 | 137 | 142) {
                    summary
                        .marked_exceptions
                        .push((file_name.clone(), value, unit_id));
                }
            }

            if lane_values.len() == 1 {
                summary.lanes_with_one_value += 1;
            }
            summary.lane_value_sets.push(lane_values);
        }
    }

    for values in unit_to_values.values() {
        if values.len() == 1 {
            summary.unit_ids_with_one_value += 1;
        } else {
            summary.unit_ids_with_many_values += 1;
        }
    }
    // A lane's set is "pure" when every value in it is, over the whole population, either
    // marked-only or unmarked-only. This is the lane-level view of the global partition, not
    // a per-lane coincidence.
    let pure_lanes = summary
        .lane_value_sets
        .iter()
        .filter(|set| {
            set.iter().all(|value| {
                let stat = &summary.values[value];
                stat.marked == 0 || stat.unmarked == 0
            })
        })
        .count();
    summary.lanes_with_a_pure_set = pure_lanes;
    Some(summary)
}

#[test]
fn the_plus_498_word_has_a_measured_domain_and_no_name() {
    let Some(s) = measure() else {
        println!(
            "skip: SPELLFORCE_WIDE_SAVES is absent and the retail backup is not on this machine"
        );
        return;
    };

    // The population and the partition.
    assert_eq!(s.lanes, CLEAN_LANES, "the clean lanes");
    assert_eq!(s.records, RECORDS, "the records of the clean lanes");
    assert_eq!(s.marked, MARKED, "the records the lane marks");
    assert_eq!(s.unmarked, UNMARKED, "the records it does not mark");
    assert_eq!(s.marked + s.unmarked, s.records);
    assert_eq!(
        s.values.len(),
        DISTINCT_VALUES,
        "the word's distinct values over the population: {:?}",
        s.values.keys().copied().collect::<Vec<_>>()
    );

    // The five values the unmarked records take, and their counts.
    let unmarked_values = [41u16, 105, 124, 137, 142];
    for value in unmarked_values {
        assert!(
            s.values.contains_key(&value),
            "the unmarked value {value} is missing"
        );
    }
    let unmarked_counts: Vec<(u16, usize)> = unmarked_values
        .iter()
        .map(|value| (*value, s.values[value].unmarked))
        .collect();
    assert_eq!(
        unmarked_counts,
        vec![(41, 42), (105, 456), (124, 85), (137, 41), (142, 376)],
        "the unmarked records, by value"
    );
    assert_eq!(
        unmarked_values
            .iter()
            .map(|v| s.values[v].unmarked)
            .sum::<usize>(),
        UNMARKED,
        "the five values account for every unmarked record"
    );

    // The partition: 22 marked-only, 3 unmarked-only, 2 mixed.
    let marked_only = s
        .values
        .values()
        .filter(|v| v.marked > 0 && v.unmarked == 0)
        .count();
    let unmarked_only = s
        .values
        .values()
        .filter(|v| v.marked == 0 && v.unmarked > 0)
        .count();
    let mixed: Vec<u16> = s
        .values
        .iter()
        .filter(|(_, v)| v.marked > 0 && v.unmarked > 0)
        .map(|(value, _)| *value)
        .collect();
    assert_eq!(marked_only, 22, "values only marked records take");
    assert_eq!(unmarked_only, 3, "values only unmarked records take");
    assert_eq!(mixed, vec![105, 124], "the two mixed values");

    // The predictor, restated as the first test with teeth: two wrong of 15,980.
    assert_eq!(
        s.predictor_wrong, PREDICTOR_WRONG,
        "the predictor over the word is wrong on {PREDICTOR_WRONG} records"
    );
    assert_eq!(
        s.marked_exceptions.len(),
        PREDICTOR_WRONG,
        "the two exceptions are the only marked records whose value is an unmarked one"
    );
    let exception_files: BTreeSet<&str> = s
        .marked_exceptions
        .iter()
        .map(|(file, _, _)| file.as_str())
        .collect();
    assert_eq!(exception_files.len(), 1, "both exceptions are on one map");
    assert!(
        exception_files
            .iter()
            .all(|file| file.contains("P202_City_Of_Souls_2")),
        "the exceptions are on P202_City_Of_Souls_2: {exception_files:?}"
    );
    assert!(
        s.marked_exceptions
            .iter()
            .all(|(_, _, unit_id)| *unit_id == 2123),
        "both exceptions are the same UnitID: {:?}",
        s.marked_exceptions
    );

    // Type: the word is coarser than the UnitID, and the unmarked-only values are narrow.
    assert_eq!(s.unit_ids.len(), 539, "distinct UnitIDs");
    assert_eq!(
        s.unit_ids_with_one_value, 441,
        "441 of 539 UnitIDs carry exactly one value"
    );
    assert_eq!(s.unit_ids_with_many_values, 98);
    assert_eq!(
        s.values[&42].unit_ids.len(),
        487,
        "value 42 spans 487 UnitIDs"
    );
    assert_eq!(s.values[&38].unit_ids.len(), 71);
    assert_eq!(s.values[&41].unit_ids.len(), 1, "41 is one UnitID");
    assert!(s.values[&41].unit_ids.contains(&1329));
    assert_eq!(s.values[&137].unit_ids.len(), 4);
    assert_eq!(s.values[&142].unit_ids.len(), 10);
    assert_eq!(s.values[&105].unit_ids.len(), 56);
    assert_eq!(s.values[&124].unit_ids.len(), 13);

    // Owner: null. The same value recurs across all three player names and many saves.
    let files_of_42: Vec<&String> = s.values[&42].files.iter().collect();
    assert_eq!(files_of_42.len(), 59, "value 42 appears in 59 save files");
    for player in ["MicRaving", "Test", "udo"] {
        assert!(
            files_of_42.iter().any(|file| file.contains(player)),
            "value 42 appears in a save of player {player}"
        );
    }
    assert!(
        s.values[&42].lanes.len() > 300,
        "value 42 is in {} of {} lanes, so it is not a lane id",
        s.values[&42].lanes.len(),
        s.lanes
    );

    // Lane: null. 42 in 346 of 373 lanes; 12 values in one lane; 109 lanes are single-valued.
    assert_eq!(s.values[&42].lanes.len(), 346);
    assert_eq!(s.values[&105].lanes.len(), 144);
    let one_lane_values = s.values.values().filter(|v| v.lanes.len() == 1).count();
    assert_eq!(one_lane_values, 12, "12 values occur on a single lane");
    assert_eq!(s.lanes_with_one_value, 109);
    assert_eq!(s.lanes_with_a_pure_set, 215);

    // State: `+36 == 0` is necessary for unmarked, not sufficient.
    assert_eq!(
        s.unmarked_word_36_zero, UNMARKED,
        "every unmarked record has `+36 == 0`"
    );
    assert_eq!(
        s.marked_word_36_zero, 6_337,
        "but so do 6,337 marked records: the word is not the unmarked condition"
    );

    // The cell state the unmarked records sit on: the building group is value 142.
    assert_eq!(
        s.unmarked_on_building_field, 367,
        "the unmarked records on a `BuildingField` cell"
    );
    assert_eq!(s.values[&142].on_building_field, 352);
    assert_eq!(s.values[&124].on_building_field, 15);
    assert_eq!(
        s.unmarked_blocked, 300,
        "the unmarked records on `Blocked` cells"
    );

    println!(
        "word at +498: {} values over {} records ({} marked, {} unmarked); unmarked values \
         {:?}; value 42 spans {} UnitIDs / {} lanes / {} files; predictor wrong on {}; \
         `+36 == 0` on {} unmarked and {} marked; building {} (142: 352), blocked {}",
        s.values.len(),
        s.records,
        s.marked,
        s.unmarked,
        unmarked_counts,
        s.values[&42].unit_ids.len(),
        s.values[&42].lanes.len(),
        s.values[&42].files.len(),
        s.predictor_wrong,
        s.unmarked_word_36_zero,
        s.marked_word_36_zero,
        s.unmarked_on_building_field,
        s.unmarked_blocked,
    );
}
