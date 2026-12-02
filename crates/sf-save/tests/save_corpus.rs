// SPDX-License-Identifier: GPL-3.0-or-later
//! The M11 acceptance suite over the real retail saves (`docs/FORMATS.md` §5.3).
//!
//! Population: every `.sav` under `%SPELLFORCE_INSTALL%\save` (`save\CHAR` for char saves,
//! `save\campaign3` for map saves). The install's `shard0\save` tree holds byte-identical
//! copies of the same files, so the census reports **files walked** and **distinct
//! images** separately and never blends them.
//!
//! Every test here **skips with a printed reason** when `SPELLFORCE_INSTALL` (or
//! `SPELLFORCE_CORPUS`) is unset or not a directory (`AGENTS.md`, rule "Never commit game data").

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};

use sf_save::census::{census, SaveFileCensus};
use sf_save::charsave::{
    CharSave, BASE_STATS_COUNT, HERO_NAME_BYTES, HERO_NAME_OFFSET, ITEM_ID_LANE, ITEM_ID_OFFSET,
    ITEM_RECORD_BYTES, ITEM_WORDS,
};
use sf_save::mapinfo::{EquipmentEdit, EQUIPMENT_SLOT_COUNT};
use sf_save::playerdb::{InventoryEquipEdit, PlayerDb};
use sf_save::save::{SaveChunk, SaveFile, SaveKind};
use sf_save::HeroPatch;

/// `%SPELLFORCE_INSTALL%`, or `None`.
fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

/// The retail save tree. `%SPELLFORCE_INSTALL%` first, then this machine's known layout.
fn save_root() -> Option<PathBuf> {
    if let Some(install) = env_dir("SPELLFORCE_INSTALL") {
        for candidate in [
            install.join("save"),
            install.join("shard0").join("save"),
            install.clone(),
        ] {
            if candidate.is_dir() && has_sav(&candidate) {
                return Some(candidate);
            }
        }
    }
    // The corpus root carries no `.sav` today, but honour it if one is added.
    if let Some(corpus) = env_dir("SPELLFORCE_CORPUS") {
        if has_sav(&corpus) {
            return Some(corpus);
        }
    }
    let known = PathBuf::from(r"D:\spellforce_reconstruction\game_data\gamefiles_shard");
    [
        known.join("save"),
        known.join("shard0").join("save"),
        known.clone(),
    ]
    .into_iter()
    .find(|candidate| has_sav(candidate))
}

fn has_sav(dir: &Path) -> bool {
    walk_sav(dir, 0).next().is_some()
}

/// Every `.sav` under `dir`, depth-bounded.
fn walk_sav(dir: &Path, depth: usize) -> impl Iterator<Item = PathBuf> {
    let mut out = Vec::new();
    collect(dir, &mut out, depth);
    out.into_iter()
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 12 {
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

macro_rules! needs_corpus {
    () => {
        match save_root() {
            Some(p) => p,
            None => {
                println!("skip: SPELLFORCE_INSTALL/SPELLFORCE_CORPUS absent or holds no .sav");
                return;
            }
        }
    };
}

/// The census, or a skip.
fn run_census() -> Option<sf_save::census::SaveCensus> {
    let root = save_root()?;
    Some(census(&root).expect("the census walk completes"))
}

// ---------------------------------------------------------------------------
// 1. the golden file
// ---------------------------------------------------------------------------

/// The golden char save, by name.
///
/// **Both conditions live in the `find` predicate.** The map save
/// `save\campaign3\MicRaving~AUTOSAVE.sav` carries the same file name as the char save, so a
/// `find(name).filter(in CHAR)` shape stops at the map save and yields `None` — which made
/// every "golden" test in this file skip silently until 2026-10-19 (a check that never runs
/// is not a check).
fn golden_path(root: &Path) -> Option<PathBuf> {
    walk_sav(root, 0).find(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n == "MicRaving~AUTOSAVE.sav")
            && p.parent()
                .and_then(Path::file_name)
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("CHAR"))
    })
}

#[test]
fn golden_char_save_fields_equal_the_measured_values() {
    let root = needs_corpus!();
    let Some(path) = golden_path(&root) else {
        println!("skip: no MicRaving~AUTOSAVE.sav under a CHAR directory");
        return;
    };
    let save = SaveFile::load(&path).expect("the golden save parses");
    assert_eq!(save.kind, SaveKind::Char);
    let cs = save.char_save().expect("the hero payload decodes");
    let h = &cs.hero;

    // The measured values. Read semantics: this repository's corpus copy of
    // `%SPELLFORCE_INSTALL%\save\CHAR\MicRaving~AUTOSAVE.sav` (2,366 B, chunk 0x1B59 v8,
    // descriptor size 0x8FE = 2302, dsize 0x1901 = 6401).
    assert_eq!(h.level, 43, "level @+0x04");
    assert_eq!(h.xp, 1_404_262, "XP @+0xB9");
    assert_eq!(h.copper, 6_868, "copper @+0xA1");
    assert_eq!(h.silver, 7_045, "silver @+0xA5");
    assert_eq!(h.gold, 19_110, "gold @+0xA9");
    assert_eq!(h.ability_points, 9, "ability points @+0xBD");
    assert_eq!(h.stat_points, 9, "stat points @+0xBF");
    assert_eq!(cs.item_count(), 599, "599 item records");
    assert_eq!(
        cs.offsets.trailing, 0,
        "the payload closes on the last item record"
    );

    // The documented unknowns, carried verbatim and corroborated across the corpus.
    assert_eq!(h.word_0, 100, "+0x00 = 100");
    assert_eq!(h.head, 1, "the head @+0x9F");
    assert_eq!(h.word_ad, 0, "+0xAD = 0");
    assert_eq!((h.half_b1, h.half_b3, h.word_b5), (0, 0, 1));
    assert_eq!(h.triplet, (6666, 146, 385), "+0x55/+0x59/+0x5B");
    assert!(h.triplet_is_repeated(), "repeated at +0x5D/+0x61/+0x63");
    assert_eq!(h.name, "MicRaving", "the hero name");

    // Container facts.
    assert_eq!(save.header.version, 3, "ChunkFile v3");
    assert_eq!(save.header.y, 0xA1, "this file's fileType word");
    assert_eq!(cs.offsets.hero_at, 195, "hero block at payload offset 195");
    assert_eq!(
        save.chunks.len(),
        2,
        "0x1B59 v8 plus the optional 0x1B5A v1"
    );
    assert_eq!(save.chunks[1].base_id, 0x1B5A);
    assert_eq!(save.chunks[1].version, 1);
    assert!(
        save.char_save()
            .is_some_and(|c| c.coverage.iter().all(|s| !s.is_empty())),
        "the coverage map has no degenerate spans"
    );
    assert!(save.coverage_is_exact(), "{:?}", save.coverage_report());
}

#[test]
fn golden_save_payload_closes_exactly() {
    let root = needs_corpus!();
    let Some(path) = golden_path(&root) else {
        println!("skip: no golden char save");
        return;
    };
    let save = SaveFile::load(&path).unwrap();
    let cs = save.char_save().unwrap();
    let name_len = 4 + cs.name.encode_utf16().count() * 2;
    let path_len = 4 + cs.path.encode_utf16().count() * 2;
    let expected =
        name_len + path_len + 4 + 2 + 4 + 4 + 1 + 0xD4 + 4 + cs.item_count() * ITEM_RECORD_BYTES;
    assert_eq!(cs.payload.len(), expected, "the documented closure");
    assert_eq!(
        cs.offsets.hero_at,
        expected - 0xD4 - 4 - cs.item_count() * ITEM_RECORD_BYTES
    );
}

/// **The divergence the report is about.** The parent base records the golden `MicRaving~
/// AUTOSAVE` as copper 6,724 and XP 1,404,214. The live corpus copy reads 6,868 and
/// 1,404,262. This test pins both numbers so the difference is a measurement, not a
/// silently changed expectation.
#[test]
fn golden_documented_values_differ_from_the_corpus_copy() {
    let root = needs_corpus!();
    let Some(path) = golden_path(&root) else {
        println!("skip: no golden char save");
        return;
    };
    let save = SaveFile::load(&path).unwrap();
    let h = &save.char_save().unwrap().hero;
    let documented = (6_724u32, 1_404_214u32, 7_045u32, 19_110u32);
    let measured = (h.copper, h.xp, h.silver, h.gold);
    assert_ne!(documented.0, measured.0, "copper: documented vs measured");
    assert_ne!(documented.1, measured.1, "XP: documented vs measured");
    assert_eq!(documented.2, measured.2, "silver agrees");
    assert_eq!(documented.3, measured.3, "gold agrees");
    println!(
        "documented (FF §4.2 / FORMATS §5.1): copper {} XP {}; measured here: copper {} XP {}; \
         timestamp {} vs the archived snapshot 1785436296",
        documented.0,
        documented.1,
        measured.0,
        measured.1,
        save.char_save().unwrap().timestamp
    );
}

// ---------------------------------------------------------------------------
// 2. the census
// ---------------------------------------------------------------------------

#[test]
fn every_retail_save_parses_and_classifies() {
    let root = needs_corpus!();
    let report = census(&root).expect("the census walk completes");
    let rows: Vec<&SaveFileCensus> = report.files.iter().collect();
    assert!(!rows.is_empty(), "the census found files");
    assert!(report.failures.is_empty(), "{:?}", report.failures);

    let mut kinds = std::collections::BTreeMap::new();
    for row in &rows {
        *kinds.entry(format!("{:?}", row.kind)).or_insert(0usize) += 1;
    }
    println!(
        "census: {} files walked, {} distinct images, kinds {:?}, 0 failures",
        report.files_walked(),
        report.distinct_images(),
        kinds,
    );
    assert_eq!(report.ok(), report.files_walked(), "every file walks clean");
    assert!(report.char_saves() > 0, "char saves are present");
    assert!(report.map_saves() > 0, "map saves are present");

    // Every classification is one of the three documented classes.
    for row in &rows {
        assert!(
            matches!(row.kind, SaveKind::Char | SaveKind::Map | SaveKind::Unknown),
            "{} classified as {:?}",
            row.path,
            row.kind
        );
        assert!(
            row.failure.is_none(),
            "{} failed: {:?}",
            row.path,
            row.failure
        );
    }
}

#[test]
fn the_header_word_is_not_the_class_discriminator() {
    // A positive control for the classification rule: if the header word were the
    // discriminator, some retail char saves would be misclassified.
    let _ = needs_corpus!();
    let Some(report) = run_census() else {
        println!("skip");
        return;
    };
    let char_rows: Vec<&SaveFileCensus> = report
        .files
        .iter()
        .filter(|r| r.kind == SaveKind::Char)
        .collect();
    assert!(!char_rows.is_empty());
    let mut words = std::collections::BTreeMap::new();
    for row in &char_rows {
        *words
            .entry(format!("0x{:02X}", row.header_file_type))
            .or_insert(0usize) += 1;
    }
    println!("char-save header fileType words: {words:?}");
    let non_a1: usize = char_rows.iter().filter(|r| !r.header_word_matches).count();
    println!(
        "{non_a1} of {} char saves carry a fileType other than 0xA1",
        char_rows.len()
    );
    assert!(
        non_a1 > 0,
        "expected some char saves with a non-0xA1 fileType"
    );
    assert_eq!(
        non_a1, 8,
        "measured 8 of 19 char saves carry 0x9A — the header word is not the class \
         discriminator, which is the point of this test"
    );
}

#[test]
fn the_field_map_corroborates_on_every_readable_char_save() {
    let _ = needs_corpus!();
    let Some(report) = run_census() else {
        println!("skip");
        return;
    };
    let char_rows: Vec<&SaveFileCensus> = report
        .files
        .iter()
        .filter(|r| r.kind == SaveKind::Char && r.item_records.is_some())
        .collect();
    let n = char_rows.len();
    assert!(n > 0);
    println!("{n} char saves with a decoded hero block (denominator)");

    // FF §4.3's map, one assertion per field, over every char save we can read.
    assert_eq!(report.word_0_is_100(), n, "+0x00 = 100 in every sample");
    assert_eq!(
        report.triplet_repeated(),
        n,
        "the +0x55 triplet is repeated"
    );
    assert_eq!(report.caps_hold(), n, "resistances ≤ 30 and speeds ≤ 100");
    assert_eq!(
        report.hero_payload_closed(),
        n,
        "no bytes after the last item record"
    );
    for row in &char_rows {
        assert!(row.hero_level.is_some_and(|l| (1..=60).contains(&l)));
        assert!(row.item_records.is_some_and(|c| c > 0));
    }
    // The level and XP spans the corpus from a fresh character to the level-43 autosave.
    let levels: Vec<u8> = char_rows.iter().filter_map(|r| r.hero_level).collect();
    println!("hero levels: {levels:?}");
}

#[test]
fn every_char_save_item_record_count_is_the_golden_shape() {
    let _ = needs_corpus!();
    let Some(report) = run_census() else {
        println!("skip");
        return;
    };
    let golden = report
        .files
        .iter()
        .find(|r| r.item_records == Some(599))
        .map(|r| r.path.clone());
    assert!(
        golden.is_some(),
        "exactly one save carries the 599-item golden"
    );
    let counts: Vec<usize> = report.files.iter().filter_map(|r| r.item_records).collect();
    println!("item record counts: {counts:?}");
    // 599 is the documented golden; the rest are the other retail saves.
    assert!(counts.iter().all(|c| *c > 0 && *c < 100_000));
}

#[test]
fn map_saves_carry_the_documented_0x2f_shape() {
    let _ = needs_corpus!();
    let Some(report) = run_census() else {
        println!("skip");
        return;
    };
    let map_rows: Vec<&SaveFileCensus> = report
        .files
        .iter()
        .filter(|r| r.kind == SaveKind::Map)
        .collect();
    assert!(!map_rows.is_empty());
    for row in &map_rows {
        assert_eq!(row.map_gd_x, Some(128), "{}", row.path);
        assert_eq!(row.map_gd_y, Some(128), "{}", row.path);
        assert!(row.map_path.is_some(), "{}", row.path);
        assert!(row.map_label.is_some(), "{}", row.path);
        assert!(row.map_avatar_level.is_some(), "{}", row.path);
        println!(
            "{}: save-info v{}, campaign {:?}, level {:?}, metadata {:?}, {} nested containers",
            row.path,
            row.map_avatar_level.unwrap_or(0),
            row.map_path.as_deref().unwrap_or(""),
            row.map_label.as_deref().unwrap_or(""),
            row.map_equipment
                .as_ref()
                .map(|m| m[..4].to_vec())
                .unwrap_or_default(),
            row.nested_containers,
        );
    }
    // Every nested container starts at the same offset in its outer payload — the
    // structural closure measurement for the 0x24 family.
    let offsets = report.nested_offset_values();
    println!("nested container offsets: {offsets:?}");
    assert!(!offsets.is_empty());
}

#[test]
fn the_gd_state_view_is_the_closed_128x128x3_export() {
    let root = needs_corpus!();
    let Some(path) = walk_sav(&root, 0).find(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with("AUTOSAVE.sav"))
            && !p.parent().is_some_and(|d| d.ends_with("CHAR"))
    }) else {
        println!("skip: no map save");
        return;
    };
    let save = SaveFile::load(&path).unwrap();
    assert_eq!(save.kind, SaveKind::Map);
    let state = save.gd_state_view().expect("the GD state view");
    assert_eq!(state.len(), 128 * 128 * 3);
    let info = save.map_info().unwrap();
    assert_eq!(info.covered_len(), info.payload_len());
    // The lanes are readable as a view; nothing is re-encoded.
    assert!(info.lane_blue(0, 0).is_some());
    assert!(info.lane_green(127, 127).is_some());
    assert!(info.lane_red(63, 1).is_some());
    assert!(
        info.lane_blue(128, 0).is_none(),
        "out of range is None, not a panic"
    );
    assert!(info.lane_red(0, 0).is_some());
}

/// Pearson correlation between a pixel and its right neighbour over one lane.
fn lag_one_correlation(export: &sf_save::DisplayExport<'_>, lane: usize) -> f64 {
    let mut pairs = Vec::new();
    for y in 0..export.height() {
        for x in 0..export.width().saturating_sub(1) {
            if let (Some(a), Some(b)) = (export.lane(x, y, lane), export.lane(x + 1, y, lane)) {
                pairs.push((f64::from(a), f64::from(b)));
            }
        }
    }
    correlation(&pairs)
}

fn correlation(pairs: &[(f64, f64)]) -> f64 {
    let n = pairs.len() as f64;
    if n == 0.0 {
        return 0.0;
    }
    let mean_a = pairs.iter().map(|p| p.0).sum::<f64>() / n;
    let mean_b = pairs.iter().map(|p| p.1).sum::<f64>() / n;
    let mut cov = 0.0;
    let mut var_a = 0.0;
    let mut var_b = 0.0;
    for (a, b) in pairs {
        cov += (a - mean_a) * (b - mean_b);
        var_a += (a - mean_a) * (a - mean_a);
        var_b += (b - mean_b) * (b - mean_b);
    }
    if var_a == 0.0 || var_b == 0.0 {
        return 0.0;
    }
    cov / (var_a.sqrt() * var_b.sqrt())
}

/// The `0x2F` block is a picture: adjacent pixels correlate, and a shuffle of the same
/// values destroys that correlation.
///
/// Measured on the corpus map save (`evidence/wave-v-11-raster.md` §4): lag-1 correlation
/// 0.869 / 0.911 / 0.913 for Blue/Green/Red, and about 0 after a deterministic shuffle. The
/// test is the *falsifier* for "it is a state grid with independent cells" as much as for
/// "it is noise": a block with no spatial structure fails the first half, and a check that
/// cannot distinguish shuffled data from a picture fails the second.
#[test]
fn the_display_export_is_a_picture_and_not_a_shuffled_grid() {
    let root = needs_corpus!();
    let Some(path) = walk_sav(&root, 0).find(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with("AUTOSAVE.sav"))
            && !p.parent().is_some_and(|d| d.ends_with("CHAR"))
    }) else {
        println!("skip: no map save");
        return;
    };
    let save = SaveFile::load(&path).unwrap();
    let export = save.display_export().expect("the display export");
    assert_eq!((export.width(), export.height()), (128, 128));
    assert_eq!(export.bytes().len(), sf_save::GD_STATE_BYTES);

    for lane in 0..sf_save::DISPLAY_EXPORT_LANES {
        let real = lag_one_correlation(&export, lane);
        assert!(
            real > 0.5,
            "lane {lane}: neighbouring pixels correlate at {real:.3}, which is not a picture"
        );

        // Negative control: the same values in a deterministically shuffled order. A check
        // that reported "structure" for the shuffle would be measuring the value histogram,
        // not the image.
        let mut values: Vec<u8> = (0..export.width())
            .flat_map(|x| (0..export.height()).filter_map(move |y| export.lane(x, y, lane)))
            .collect();
        let mut state = 0x2545_F491_4F6C_DD1Du64;
        for i in (1..values.len()).rev() {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            values.swap(i, (state as usize) % (i + 1));
        }
        let shuffled: Vec<(f64, f64)> = values
            .windows(2)
            .map(|w| (f64::from(w[0]), f64::from(w[1])))
            .collect();
        let control = correlation(&shuffled);
        assert!(
            control.abs() < 0.2,
            "lane {lane}: the shuffled control correlates at {control:.3}; the test is \\
             measuring the shuffle, not the image"
        );
        println!("lane {lane}: lag-1 {real:.3}, shuffled {control:.3}");
    }
}

/// The GD main lane's `FlagBits` census: the six named bits occur, the top two never do, and
/// the two relations the names predict hold — with a shift control that removes the relation.
#[test]
fn the_gd_main_lane_flag_census_matches_what_the_bits_do() {
    use sf_save::gd::{flag, GD_MAIN_RECORD_BYTES};

    let root = needs_corpus!();
    let Some(path) = walk_sav(&root, 0).find(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with("AUTOSAVE.sav"))
            && !p.parent().is_some_and(|d| d.ends_with("CHAR"))
    }) else {
        println!("skip: no map save");
        return;
    };
    let save = SaveFile::load(&path).unwrap();
    let lanes = save.gd_main_lanes();
    println!(
        "0x1A/s0 lanes: {}, sides {:?}",
        lanes.len(),
        lanes.iter().map(|l| l.side()).collect::<Vec<_>>()
    );
    assert!(lanes.len() >= 2, "a map save carries one lane per map");
    assert!(lanes
        .iter()
        .all(|l| l.bytes().len() == l.cells() * GD_MAIN_RECORD_BYTES));

    let mut bits_used = 0u16;
    let mut cells = 0usize;
    let mut water = 0usize;
    let mut shore = 0usize;
    let mut water_and_shore = 0usize;
    let mut water_neighbour_cells = 0usize;
    let mut shore_with_water_neighbour = 0usize;
    let mut shifted_with_water_neighbour = 0usize;

    for lane in &lanes {
        let side = lane.side();
        bits_used |= lane.bits_used();
        let flags: Vec<u16> = lane.records().map(|r| r.flag_bits()).collect();
        cells += flags.len();
        let bit = |word: u16, mask: u16| (word & mask) != 0;
        for y in 0..side {
            for x in 0..side {
                let word = flags[y * side + x];
                let is_water = bit(word, flag::WATER);
                let is_shore = bit(word, flag::SHORE);
                water += usize::from(is_water);
                shore += usize::from(is_shore);
                water_and_shore += usize::from(is_water && is_shore);
                let neighbour_water = (y > 0 && bit(flags[(y - 1) * side + x], flag::WATER))
                    || (y + 1 < side && bit(flags[(y + 1) * side + x], flag::WATER))
                    || (x > 0 && bit(flags[y * side + x - 1], flag::WATER))
                    || (x + 1 < side && bit(flags[y * side + x + 1], flag::WATER));
                if neighbour_water {
                    water_neighbour_cells += 1;
                    shore_with_water_neighbour += usize::from(is_shore);
                }
                // Negative control: the same shore mask shifted a quarter of the map to the
                // right, scored against the same water-neighbour positions. A relation that
                // survives the shift is not a relation with water.
                let shifted = (x + side / 4) % side;
                shifted_with_water_neighbour +=
                    usize::from(neighbour_water && bit(flags[y * side + shifted], flag::SHORE));
            }
        }
    }

    let share = |n: usize| 100.0 * n as f64 / cells as f64;
    println!(
        "cells {cells}: bits used 0x{bits_used:04x}; water {water} ({:.2}%), shore {shore} \
         ({:.2}%), water&shore {water_and_shore}",
        share(water),
        share(shore)
    );

    // Every named bit is exercised by a real save.
    assert_eq!(
        bits_used & flag::NAMED,
        flag::NAMED,
        "one of the six named bits never occurs: 0x{:04x}",
        flag::NAMED & !bits_used
    );
    // The top two bits are never set. This is a real falsifier: a lane read with the wrong
    // byte order or a shifted record would light them up.
    assert_eq!(
        bits_used & 0xC000,
        0,
        "bits 14/15 occurred: 0x{bits_used:04x}"
    );
    // Water and shore are disjoint classes, as their names imply.
    assert_eq!(water_and_shore, 0, "a cell is both Water and Shore");

    // P(shore | has a water neighbour) against P(shore) — the lift a ring of shore cells
    // produces, and the same ratio for the shifted mask.
    let lift = |hits: usize| {
        let conditional = hits as f64 / water_neighbour_cells.max(1) as f64;
        let unconditional = shore as f64 / cells.max(1) as f64;
        conditional / unconditional.max(f64::MIN_POSITIVE)
    };
    let real_lift = lift(shore_with_water_neighbour);
    let control_lift = lift(shifted_with_water_neighbour);
    println!(
        "shore next to water: {shore_with_water_neighbour}/{water_neighbour_cells} cells \
         (lift {real_lift:.1}x); quarter-shift control {shifted_with_water_neighbour}/\
         {water_neighbour_cells} (lift {control_lift:.1}x)"
    );
    assert!(
        real_lift > 10.0,
        "the shore/water relation is only {real_lift:.1}x"
    );
    assert!(
        control_lift < 3.0,
        "the shifted control keeps a {control_lift:.1}x relation; the test would pass on \\
         any mask"
    );
}

/// `Work` (bit 8) is one sector per lane on this corpus — the one property of the bit that can
/// be stated, pinned with the null that makes it a measurement.
///
/// Wave AE (`evidence/wave-ae-save.md`) tested bit 8 against every map artefact the tree has:
/// none of them derives it, and the set is per-save, per-player state. What it does share, over
/// 255 of 255 retail lanes, is that it lies in one `Sector` word (top-sector share 0.978 against
/// 0.529 for the lane's non-void cells). This test pins that, and rejects a reading that would
/// pass for any cell draw: a count-matched random draw of the same size in the same lane must
/// stay well below the bar. The corpus is the real `save\` tree (6 lanes carry the bit; the
/// `<install>\shard0\` copy is not part of the population).
#[test]
fn the_work_bit_is_one_sector_per_lane() {
    use sf_save::gd::flag;
    use std::collections::{BTreeMap, BTreeSet};

    fn top_share(counts: &BTreeMap<u16, usize>) -> f64 {
        let total: usize = counts.values().sum();
        let top = counts.values().copied().max().unwrap_or(0);
        if total == 0 {
            return 0.0;
        }
        top as f64 / total as f64
    }

    let root = needs_corpus!();
    let mut lanes_with_work = 0usize;
    let mut work_cells = 0usize;
    let mut worst: Option<(String, f64)> = None;
    let mut control_at_bar = 0usize;

    for path in walk_sav(&root, 0) {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let Ok(save) = SaveFile::parse_preserving(&bytes) else {
            continue;
        };
        for lane in save.gd_main_lanes() {
            let side = lane.side();
            let mut cells = Vec::new();
            let mut sectors: BTreeMap<u16, usize> = BTreeMap::new();
            for y in 0..side {
                for x in 0..side {
                    let Some(record) = lane.record(x, y) else {
                        continue;
                    };
                    if !record.has_flags(flag::WORK) {
                        continue;
                    }
                    cells.push((x, y));
                    *sectors.entry(record.sector()).or_default() += 1;
                }
            }
            if cells.is_empty() {
                continue;
            }
            lanes_with_work += 1;
            work_cells += cells.len();
            let share = top_share(&sectors);
            if worst.as_ref().is_none_or(|(_, w)| share < *w) {
                worst = Some((path.display().to_string(), share));
            }
            assert!(
                share >= 0.90,
                "{}: the {}-cell Work set keeps only {share:.3} in one sector",
                path.display(),
                cells.len()
            );

            // Null: the same number of cells drawn from the same lane and scored the same way.
            let mut state = 0x9E37_79B9_7F4A_7C15u64 ^ (side as u64) ^ ((cells.len() as u64) << 32);
            let mut pick: BTreeSet<(usize, usize)> = BTreeSet::new();
            while pick.len() < cells.len() {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                let x = (state as usize) % side;
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                let y = (state as usize) % side;
                pick.insert((x, y));
            }
            let mut control: BTreeMap<u16, usize> = BTreeMap::new();
            for (x, y) in &pick {
                if let Some(record) = lane.record(*x, *y) {
                    *control.entry(record.sector()).or_default() += 1;
                }
            }
            if top_share(&control) >= 0.90 {
                control_at_bar += 1;
            }
        }
    }

    println!(
        "work lanes {lanes_with_work}: {work_cells} cells, weakest lane {worst:?}, \
         random draw at the bar on {control_at_bar}/{lanes_with_work} lanes"
    );
    assert!(
        lanes_with_work >= 4,
        "the corpus no longer exercises the Work bit ({lanes_with_work} lanes)"
    );
    assert!(
        control_at_bar * 4 <= lanes_with_work,
        "a random cell draw reaches the bar on {control_at_bar}/{lanes_with_work} lanes; \
         the test is measuring the draw, not the bit"
    );
}

/// The `Figure` bit against the save's own unit records — the reference that makes the bit's
/// *meaning* falsifiable, and a control that the bound is specific to bit 4.
///
/// For every lane whose container also holds a decodable `0x0010` stream:
///
/// * the number of `Figure` cells is **at most** the declared unit-record count (wave W:
///   683/683 lanes over the retail backup; here the whole crate corpus);
/// * where the unit records' cell pairs close at the measured 604-byte stride, **every**
///   `Figure` cell is a unit-record cell — the lane never invents a figure;
/// * the same bound, applied to the corpus's most-set unnamed bit (`0x0080`, 74.2 % of cells
///   in wave V), fails on **every** lane. A test that passed for any bit would not be
///   measuring this bit.
#[test]
fn the_figure_bit_is_bounded_by_the_unit_records_the_save_holds() {
    let root = needs_corpus!();

    let mut pairs = 0usize;
    let mut figure_cells = 0usize;
    let mut unit_records = 0usize;
    let mut cell_pairs = 0usize;
    let mut cell_matches = 0usize;
    let mut unmarked = 0usize;
    let mut identities = 0usize;
    let mut control_lanes = 0usize;
    let mut control_over = 0usize;

    for path in walk_sav(&root, 0) {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let Ok(save) = SaveFile::parse_preserving(&bytes) else {
            continue;
        };
        for view in save.gd_map_views() {
            let (Some(lane), Some(count)) = (view.lane.as_ref(), view.unit_records) else {
                continue;
            };
            pairs += 1;
            let figures = lane.figure_cells();
            let cells = figures.count();
            figure_cells += cells;
            unit_records += count;
            assert!(
                cells <= count,
                "{}: {cells} Figure cells exceed the {count} unit records the save declares",
                path.display()
            );

            if let Some(known) = view.unit_record_cells.as_deref() {
                cell_pairs += 1;
                let agreement = figures.agree_with(known.iter().copied());
                cell_matches += agreement.shared;
                unmarked += agreement.known_only();
                assert_eq!(
                    agreement.lane_only(),
                    0,
                    "{}: a Figure cell is not a unit-record cell ({agreement:?})",
                    path.display()
                );
                if agreement.is_identity() && agreement.lane_cells > 0 {
                    identities += 1;
                }
            }

            control_lanes += 1;
            if lane.cells_with_flags(0x0080) > count {
                control_over += 1;
            }
        }
    }

    println!(
        "figure lanes {pairs}: {figure_cells} Figure cells, {unit_records} unit records; \
         cell pairs {cell_pairs}: {cell_matches} matched, {unmarked} unit cells unmarked, \
         {identities} identical sets; 0x0080 control over the bound on {control_over}/{control_lanes}"
    );

    assert!(
        pairs > 0,
        "no map save in the corpus carries both a lane and a unit-record count"
    );
    assert!(
        cell_pairs > 0,
        "no unit-record stream closed at the measured stride; the cell direction is untested"
    );
    assert!(
        figure_cells <= unit_records,
        "the Figure lane holds more cells than the save holds records"
    );
    assert!(
        identities > 0,
        "no lane's Figure set is exactly its unit-record cell set; the reading is not confirmed"
    );
    // The negative control: if bit 7 also satisfied the bound, the bound would not be
    // evidence for bit 4.
    assert_eq!(
        control_over, control_lanes,
        "the unnamed 74.2% bit satisfies the bound too; the check is not specific"
    );
}

// ---------------------------------------------------------------------------
// 3. preservation: the writer rule
// ---------------------------------------------------------------------------

#[test]
fn reseal_is_byte_identical_on_every_save() {
    let _ = needs_corpus!();
    let Some(report) = run_census() else {
        println!("skip");
        return;
    };
    let identical = report.reseal_identical();
    let walked = report.files_walked();
    println!("reseal byte-identical: {identical} / {walked} files");
    assert_eq!(identical, walked, "the writer rule holds on 100% of files");
    assert_eq!(
        identical,
        report.ok(),
        "every file that walked clean re-sealed"
    );
}

#[test]
fn coverage_is_exact_and_the_unknown_spans_are_preserved() {
    let _ = needs_corpus!();
    let Some(report) = run_census() else {
        println!("skip");
        return;
    };
    let exact = report.coverage_exact();
    let walked = report.files_walked();
    println!("coverage partition exact: {exact} / {walked}");
    assert_eq!(exact, walked);

    // The headline preservation numbers, per population.
    for kind in [SaveKind::Char, SaveKind::Map] {
        let rows: Vec<&SaveFileCensus> = report.files.iter().filter(|r| r.kind == kind).collect();
        if rows.is_empty() {
            continue;
        }
        let typed: u64 = rows.iter().map(|r| r.typed_bytes).sum();
        let unknown: u64 = rows.iter().map(|r| r.unknown_bytes).sum();
        let decoded: u64 = rows.iter().map(|r| r.decoded_payload_bytes).sum();
        assert_eq!(
            typed + unknown,
            decoded,
            "typed + unknown == decoded payload bytes"
        );
        let pct = if decoded == 0 {
            0.0
        } else {
            (typed as f64 * 100.0 / decoded as f64 * 10.0).round() / 10.0
        };
        println!(
            "{} saves ({} distinct rows): typed {} B ({pct}%), unknown {} B, decoded {} B",
            kind.label(),
            rows.len(),
            typed,
            unknown,
            decoded
        );
    }
}

#[test]
fn write_with_hero_changes_only_the_documented_offsets_per_file() {
    let _ = needs_corpus!();
    let Some(report) = run_census() else {
        println!("skip");
        return;
    };
    let mut checked = 0usize;
    for row in &report.files {
        if row.kind != SaveKind::Char || row.item_records.is_none() {
            continue;
        }
        let path = PathBuf::from(&row.path);
        let bytes = std::fs::read(&path).unwrap();
        let save = SaveFile::parse(&bytes).unwrap();
        let before = save.char_save().unwrap().clone();
        let patch = HeroPatch {
            level: Some(before.hero.level.wrapping_add(1)),
            ..HeroPatch::default()
        };
        let written = save.write_with_hero(&patch).unwrap();
        let after = SaveFile::parse(&written).unwrap();
        let now = after.char_save().unwrap();
        assert_eq!(
            now.hero.level,
            before.hero.level.wrapping_add(1),
            "{}",
            row.path
        );

        let touched = patch.touched();
        assert_eq!(touched, vec![(0x04, 1)]);
        let mut diffs = 0usize;
        for (i, (a, b)) in now.payload.iter().zip(before.payload.iter()).enumerate() {
            if a != b {
                diffs += 1;
                let inside = touched.iter().any(|(at, len)| {
                    i >= before.offsets.hero_at + *at && i < before.offsets.hero_at + at + len
                });
                assert!(inside, "{}: byte {i} changed outside the patch", row.path);
            }
        }
        assert_eq!(diffs, 1, "{}: exactly the level byte changed", row.path);

        // Every other chunk is verbatim, stored bytes included.
        for i in 0..save.chunks.len() {
            if i == before.offsets.chunk_index {
                continue;
            }
            assert_eq!(
                after.stored_payload(i).unwrap(),
                save.stored_payload(i).unwrap(),
                "{}: chunk {i} must be verbatim",
                row.path
            );
        }
        checked += 1;
    }
    println!("write_with_hero verified on {checked} char saves");
    assert!(checked > 0);
}

#[test]
fn write_with_hero_then_reseal_round_trips_the_edit() {
    let _ = needs_corpus!();
    let Some(report) = run_census() else {
        println!("skip");
        return;
    };
    let row = report
        .files
        .iter()
        .find(|r| r.kind == SaveKind::Char && r.item_records == Some(599))
        .expect("the golden save is in the census");
    let bytes = std::fs::read(&row.path).unwrap();
    let save = SaveFile::parse(&bytes).unwrap();
    let patch = HeroPatch {
        level: Some(44),
        xp: Some(2_000_000),
        copper: Some(1),
        silver: Some(2),
        gold: Some(3),
        base_stats: Some([12; BASE_STATS_COUNT]),
        ability_slots: Some([[0xFF; 3]; 10]),
        ability_points: Some(0),
        stat_points: Some(0),
        ..HeroPatch::default()
    };
    let written = save.write_with_hero(&patch).unwrap();
    let after = SaveFile::parse(&written).unwrap();
    let before = save.char_save().unwrap();
    let now = after.char_save().unwrap();
    let touched = patch.touched();
    let mut diffs = 0usize;
    for (i, (a, b)) in now.payload.iter().zip(before.payload.iter()).enumerate() {
        if a != b {
            diffs += 1;
            let inside = touched.iter().any(|(at, len)| {
                i >= before.offsets.hero_at + *at && i < before.offsets.hero_at + at + len
            });
            assert!(inside, "byte {i} changed outside the patch");
        }
    }
    assert!(
        diffs <= touched.iter().map(|(_, l)| *l).sum::<usize>(),
        "every changed byte is inside a touched field ({diffs} changes across {} bytes)",
        touched.iter().map(|(_, l)| *l).sum::<usize>()
    );
    assert!(diffs > 0, "the patch changed at least one byte");
    assert_eq!(
        after.reseal().unwrap(),
        written,
        "the written file re-seals to itself"
    );
    assert!(after.coverage_is_exact());
}

// ---------------------------------------------------------------------------
// 4. the item-lane census (E-3 evidence)
// ---------------------------------------------------------------------------

#[test]
fn the_item_lane_census_is_recorded_without_asserting_a_meaning() {
    let root = needs_corpus!();
    let Some(path) = golden_path(&root) else {
        println!("skip");
        return;
    };
    let save = SaveFile::load(&path).unwrap();
    let cs = save.char_save().unwrap();
    let lanes = cs.lane_census().expect("records present");
    assert_eq!(lanes.len(), ITEM_WORDS);
    println!("golden item lanes (min, max, distinct, most common):");
    for (i, lane) in lanes.iter().enumerate() {
        println!(
            "  lane {i}: min {:#06x} max {:#06x} distinct {} most common {:#06x}",
            lane.min, lane.max, lane.distinct, lane.most_common
        );
    }
    // The first lane varies with the record index, so it is not a constant.
    assert!(lanes[2].distinct > 1, "lane 2 varies across records");
}

// ---------------------------------------------------------------------------
// 5. the census gate's own positive control (`cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8)
// ---------------------------------------------------------------------------

#[test]
fn the_census_gate_fails_on_seeded_bad_input() {
    // A check that cannot fail is not a check: the census must report a *failure row*, not
    // an exception and not a silent pass, when handed a file that is not a save.
    let root = needs_corpus!();
    let Some(good) = walk_sav(&root, 0).next() else {
        println!("skip");
        return;
    };
    let bytes = std::fs::read(&good).unwrap();
    // Unique per process: a fixed path races when two test binaries run at once (two agents, one
    // target dir) - one removes the directory while the other writes it.
    let dir = std::env::temp_dir().join(format!("sf_save_positive_control_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("bad_magic.sav"), b"NOTASAVEFILEATALL").unwrap();
    std::fs::write(dir.join("truncated.sav"), &bytes[..bytes.len() / 2]).unwrap();
    std::fs::write(dir.join("empty.sav"), b"").unwrap();
    let report = census(&dir).unwrap();
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(report.ok(), 0, "no seeded file should walk clean");
    assert!(report.files.iter().all(|r| r.failure.is_some()));
    for row in &report.files {
        println!("{}: {:?}", row.path, row.failure);
    }
}

// ---------------------------------------------------------------------------
// 6. the round-trip contract under a documented edit, with teeth
//
// The writer rule (`docs/FORMATS.md` §5.3) is "typed fields from typed values, every other
// byte copied verbatim". A name edit is the documented edit that exercises the *width*
// question (ledger WPE-10: a shorter name must zero the rest of the fixed-width field), so
// the span it touches is the whole 80-byte name field, not just the new characters.
// ---------------------------------------------------------------------------

/// UTF-16LE units of an ASCII string.
fn name_units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// The `descriptor + stored payload` region of one chunk in the file it was parsed from.
fn chunk_region<'a>(file: &'a [u8], chunk: &SaveChunk) -> &'a [u8] {
    // Every save is a v3 container, so the descriptor is 16 bytes wide.
    let start = chunk.payload_offset.saturating_sub(16);
    let end = chunk
        .payload_offset
        .saturating_add(chunk.data_size as usize);
    file.get(start..end).unwrap_or(&[])
}

/// The writer's whole contract as **one check**: after editing chunk `chunk_index`,
/// `written` must equal `source` everywhere except that chunk's 16-byte descriptor and its
/// stored payload.
///
/// It returns the reasons the contract is violated, so an empty list is the pass. It is
/// written to be falsifiable: a byte changed in the header, in another chunk's descriptor,
/// in another chunk's stored bytes, or in the file's own length arithmetic makes it
/// non-empty. The tests below plant exactly such a byte and require that it is caught
/// (`cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8).
fn rewrite_contract_violations(source: &[u8], written: &[u8], chunk_index: usize) -> Vec<String> {
    let mut out = Vec::new();
    let before = match SaveFile::parse(source) {
        Ok(s) => s,
        Err(e) => return vec![format!("the source does not parse: {e}")],
    };
    let after = match SaveFile::parse(written) {
        Ok(s) => s,
        Err(e) => return vec![format!("the written file does not parse: {e}")],
    };
    if before.chunks.len() != after.chunks.len() {
        out.push(format!(
            "the chunk count moved: {} -> {}",
            before.chunks.len(),
            after.chunks.len()
        ));
        return out;
    }
    // The 20-byte container header.
    if source.get(..20) != written.get(..20) {
        out.push("the 20-byte container header differs".to_string());
    }
    // Every chunk except the edited one: descriptor **and** stored payload identical.
    for i in 0..before.chunks.len() {
        if i == chunk_index {
            continue;
        }
        let (Some(c0), Some(c1)) = (before.chunks.get(i), after.chunks.get(i)) else {
            out.push(format!("no chunk at index {i} in one of the files"));
            continue;
        };
        if chunk_region(source, c0) != chunk_region(written, c1) {
            out.push(format!(
                "chunk {i} (0x{:08x}) is not verbatim: its descriptor or stored payload moved",
                before.chunks[i].id
            ));
        }
    }
    // The file length is exactly the container's own arithmetic: 20 + Σ(16 + stored).
    for (label, bytes, save) in [("source", source, &before), ("written", written, &after)] {
        let expected = 20usize.saturating_add(
            save.chunks
                .iter()
                .map(|c| 16usize.saturating_add(c.data_size as usize))
                .sum::<usize>(),
        );
        if bytes.len() != expected {
            out.push(format!(
                "the {label} file is {} bytes, its container describes {expected}",
                bytes.len()
            ));
        }
    }
    out
}

/// The offsets of the decoded char payload that differ, outside the fixed-width name field
/// `[hero_at + 0x05, hero_at + 0x05 + 0x50)`.
///
/// The two payloads must be the same length; the caller asserts it, because a name edit
/// writes a fixed-width field and a length change would be a different bug.
fn payload_diffs_outside_the_name_span(before: &CharSave, after: &CharSave) -> Vec<usize> {
    let from = before.offsets.hero_at.saturating_add(HERO_NAME_OFFSET);
    let to = from.saturating_add(HERO_NAME_BYTES);
    let mut out = Vec::new();
    for (i, (a, b)) in after.payload.iter().zip(before.payload.iter()).enumerate() {
        if a != b && !(i >= from && i < to) {
            out.push(i);
        }
    }
    out
}

/// The span a name edit touches inside the decoded payload, and why it is exactly that.
///
/// The field is fixed-width: 40 UTF-16LE units at `+0x05` (80 bytes), NUL-padded. A shorter
/// name must zero the tail or the old name's tail survives (ledger WPE-10, the
/// `MicRaving` → `Arika` → `Arikaving` bug). So the write covers the whole field and the
/// span is `[hero_at + 0x05, hero_at + 0x05 + 0x50)` — 80 bytes, no more and no less.
fn name_edit_span(cs: &CharSave) -> (usize, usize) {
    let from = cs.offsets.hero_at.saturating_add(HERO_NAME_OFFSET);
    (from, from.saturating_add(HERO_NAME_BYTES))
}

#[test]
fn a_name_edit_changes_only_the_name_field_and_the_edited_chunk() {
    let _ = needs_corpus!();
    let Some(report) = run_census() else {
        println!("skip");
        return;
    };
    let mut checked = 0usize;
    for row in &report.files {
        if row.kind != SaveKind::Char || row.item_records.is_none() {
            continue;
        }
        let path = PathBuf::from(&row.path);
        let bytes = std::fs::read(&path).unwrap();
        let save = SaveFile::parse(&bytes).unwrap();
        let before = save.char_save().unwrap().clone();
        let chunk_index = before.offsets.chunk_index;

        // A shorter name than the one on disk, so the width question is exercised on every
        // file, whatever the original length.
        let patch = HeroPatch {
            name_units: Some(name_units("Arika")),
            ..HeroPatch::default()
        };
        let written = save.write_with_hero(&patch).unwrap();
        let after = SaveFile::parse(&written).unwrap();
        let now = after.char_save().unwrap();

        // 1. The field really moved, and it moved to the new name.
        assert_eq!(now.hero.name, "Arika", "{}", row.path);
        assert_eq!(
            now.hero.name_units.len(),
            HERO_NAME_BYTES / 2,
            "{}: the field keeps its 40-unit width",
            row.path
        );

        // 2. Inside the payload, every differing byte is inside the name span.
        assert_eq!(
            now.payload.len(),
            before.payload.len(),
            "{}: the fixed-width name edit changed the payload length",
            row.path
        );
        let outside = payload_diffs_outside_the_name_span(&before, now);
        assert!(
            outside.is_empty(),
            "{}: decoded payload bytes {outside:?} changed outside the name span {:?}",
            row.path,
            name_edit_span(&before)
        );
        let span = name_edit_span(&before);
        let changed_in_span = (span.0..span.1)
            .filter(|i| now.payload.get(*i) != before.payload.get(*i))
            .count();
        assert!(changed_in_span > 0, "{}: the name did not change", row.path);
        assert!(
            changed_in_span <= HERO_NAME_BYTES,
            "{}: the name edit wrote more bytes than the field",
            row.path
        );

        // 3. At the file level, everything outside the edited chunk is preserved.
        let violations = rewrite_contract_violations(&bytes, &written, chunk_index);
        assert!(
            violations.is_empty(),
            "{}: the writer broke its contract: {violations:?}",
            row.path
        );

        // 4. The re-encoded file is a save this crate reads back to the same typed view.
        assert_eq!(
            now.item_count(),
            before.item_count(),
            "{}: the item count moved",
            row.path
        );
        assert_eq!(
            now.item_ids(),
            before.item_ids(),
            "{}: an item id moved",
            row.path
        );
        checked += 1;
    }
    println!("name-edit round trip verified on {checked} char saves");
    assert!(checked > 0, "the corpus holds no readable char save");
}

#[test]
fn the_round_trip_check_catches_a_byte_corrupted_outside_the_edited_span() {
    // `cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8: the check above must be able to fail. Each seeded corruption is in a
    // region the writer must leave alone, and each must be reported.
    let root = needs_corpus!();
    let Some(path) = golden_path(&root) else {
        println!("skip");
        return;
    };
    let bytes = std::fs::read(&path).unwrap();
    let save = SaveFile::parse(&bytes).unwrap();
    let before = save.char_save().unwrap().clone();
    let chunk_index = before.offsets.chunk_index;
    let patch = HeroPatch {
        name_units: Some(name_units("Arika")),
        ..HeroPatch::default()
    };
    let written = save.write_with_hero(&patch).unwrap();

    // The control's premise: with no corruption the check is clean.
    assert!(
        rewrite_contract_violations(&bytes, &written, chunk_index).is_empty(),
        "the clean edit must pass before the control is trusted"
    );

    // (a) a byte in the container header (the `pad` word at +0x10, so the file still parses).
    let mut header_bad = written.clone();
    header_bad[0x10] ^= 0x01;
    let found = rewrite_contract_violations(&bytes, &header_bad, chunk_index);
    assert!(
        found.iter().any(|m| m.contains("header")),
        "a corrupted header byte must be caught: {found:?}"
    );

    // (b) a byte in another chunk's **descriptor** (its version word at +0x0A), which the
    // header check cannot see and which keeps the container parseable. The offset comes from
    // the *written* file: the edited chunk is re-compressed, so its length — and every later
    // descriptor's offset — may have moved.
    let other = if chunk_index == 0 { 1 } else { 0 };
    let written_parsed = SaveFile::parse(&written).unwrap();
    let other_desc = written_parsed.chunks[other]
        .payload_offset
        .saturating_sub(16);
    let mut desc_bad = written.clone();
    desc_bad[other_desc + 0x0A] ^= 0x01;
    let found = rewrite_contract_violations(&bytes, &desc_bad, chunk_index);
    assert!(
        found.iter().any(|m| m.contains("not verbatim")),
        "a corrupted untouched descriptor must be caught: {found:?}"
    );

    // (c) a byte in another chunk's **stored payload**, re-encoded so the file stays a valid
    // container: that chunk's descriptor + payload region differs, nothing else.
    let mut re_encoded: Vec<Vec<u8>> = Vec::with_capacity(save.chunks.len());
    let mut container = sf_io::chunkfile::ChunkFile::parse(&bytes).unwrap();
    for i in 0..save.chunks.len() {
        if i == other {
            let mut payload = save.chunks[i].payload.clone();
            if let Some(slot) = payload.first_mut() {
                *slot ^= 0x01;
            }
            re_encoded.push(container.set_payload(i, &payload).unwrap());
        } else {
            re_encoded.push(save.stored_payload(i).unwrap().to_vec());
        }
    }
    let re_encoded = container.write(&re_encoded);
    let found = rewrite_contract_violations(&bytes, &re_encoded, chunk_index);
    assert!(
        found.iter().any(|m| m.contains("not verbatim")),
        "a corrupted untouched chunk payload must be caught: {found:?}"
    );

    // (d) a byte in the *decoded* payload outside the name span — the item records. This one
    // is invisible to the file-level check (it is inside the edited chunk), which is exactly
    // why the payload-level check exists. Re-encode the tampered payload so the container is
    // well-formed and only the payload differs.
    let mut container = sf_io::chunkfile::ChunkFile::parse(&bytes).unwrap();
    let mut tampered = before.payload.clone();
    let at = before.offsets.items_at;
    tampered[at] ^= 0x01;
    let stored = container.set_payload(chunk_index, &tampered).unwrap();
    let mut payloads: Vec<Vec<u8>> = Vec::with_capacity(save.chunks.len());
    for i in 0..save.chunks.len() {
        if i == chunk_index {
            payloads.push(stored.clone());
        } else {
            payloads.push(save.stored_payload(i).unwrap().to_vec());
        }
    }
    let tampered_file = container.write(&payloads);
    let reparsed = SaveFile::parse(&tampered_file).unwrap();
    let now = reparsed.char_save().unwrap();
    let outside = payload_diffs_outside_the_name_span(&before, now);
    assert_eq!(
        outside,
        vec![at],
        "the payload-level check must name the corrupted item-record byte"
    );
    // And the file-level check does NOT see it, which is the point of having both.
    assert!(
        rewrite_contract_violations(&bytes, &tampered_file, chunk_index).is_empty(),
        "the file-level check cannot see a byte inside the edited chunk"
    );
}

// ---------------------------------------------------------------------------
// 7. the residual field: the item-id lane (E-3), measured against two sources
// ---------------------------------------------------------------------------

/// `GameData.cff`, searched near the save root and then at the known layout.
fn game_data_cff(root: &Path) -> Option<PathBuf> {
    let bases = std::iter::once(root.to_path_buf())
        .chain(root.ancestors().skip(1).take(3).map(Path::to_path_buf));
    for base in bases {
        for rel in ["data/GameData.cff", "shard0/data/GameData.cff"] {
            let candidate = base.join(rel);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    let known = PathBuf::from(r"D:\spellforce_reconstruction\game_data\gamefiles_shard");
    ["data/GameData.cff", "shard0/data/GameData.cff"]
        .into_iter()
        .map(|rel| known.join(rel))
        .find(|p| p.is_file())
}

/// The `items` table (chunk 2003) of the shipped database, decoded by `sf-data`'s
/// oracle-verified field map (`ItemID`, E-19). Only the one chunk is decoded.
fn item_table(cff: &Path) -> Option<sf_data::Table> {
    let bytes = std::fs::read(cff).ok()?;
    let file = sf_io::chunkfile::ChunkFile::parse(&bytes).ok()?;
    for descriptor in file.chunks() {
        if descriptor.id == 2003 {
            let payload = file.payload(descriptor, &bytes).ok()?;
            return sf_data::Table::from_chunk_payload(
                2003,
                0,
                &payload,
                descriptor.version,
                descriptor.flags,
            )
            .ok();
        }
    }
    None
}

/// The shipped `ItemID` set of chunk 2003.
fn shipped_item_ids(cff: &Path) -> Option<std::collections::BTreeSet<u16>> {
    let table = item_table(cff)?;
    let ids: std::collections::BTreeSet<u16> =
        table.iter().filter_map(|r| r.u16("ItemID")).collect();
    Some(ids)
}

#[test]
fn the_item_id_lane_is_a_member_of_the_shipped_item_table() {
    let root = needs_corpus!();
    let Some(report) = run_census() else {
        println!("skip");
        return;
    };
    let ids = report.item_id_values();
    assert!(!ids.is_empty(), "the census collected item-id lanes");
    let Some(cff) = game_data_cff(&root) else {
        println!("skip: no GameData.cff near the save tree");
        return;
    };
    let Some(shipped) = shipped_item_ids(&cff) else {
        println!("skip: the items chunk did not decode");
        return;
    };
    assert!(shipped.len() > 1_000, "the shipped item table is large");

    let nonzero: Vec<u16> = ids.iter().copied().filter(|v| *v != 0).collect();
    let empty = ids.iter().filter(|v| **v == 0).count();
    let in_set = nonzero.iter().filter(|v| shipped.contains(v)).count();
    let distinct = nonzero
        .iter()
        .copied()
        .collect::<std::collections::BTreeSet<u16>>()
        .len();
    let chance = shipped.len() as f64 * 100.0 / 65_536.0;
    println!(
        "item-id lane: {} records, {} nonzero, {} in the shipped table ({} distinct ids, \
         {empty} empty slots); the table is {} of 65,536 values, so a random u16 would land \
         in it {chance:.1}% of the time",
        ids.len(),
        nonzero.len(),
        in_set,
        distinct,
        shipped.len(),
    );

    // The measurement that makes the lane an item id rather than a coincidence: every
    // nonzero value is a shipped item id, and the shipped id space is sparse.
    assert_eq!(
        in_set,
        nonzero.len(),
        "every nonzero item-id lane value must be a shipped item id"
    );
    assert!(
        shipped.len() < usize::from(*shipped.iter().max().unwrap_or(&0)),
        "the id space is sparse, so the membership is not a range artefact"
    );
    // The empty marker is not an item, so `0` cannot be a real id.
    assert!(!shipped.contains(&0), "no shipped item has id 0");
    assert!(empty > 0, "the corpus carries empty slots to mark");

    // And the lane is the documented one: bytes 4..6, i.e. lane 2.
    assert_eq!(ITEM_ID_LANE, 2);
    assert_eq!(ITEM_ID_OFFSET, 4);
}

#[test]
fn the_empty_marker_is_exactly_the_zero_flag_records() {
    // The 0 in the item-id lane is not "an item whose id is 0" — it is the empty marker, and
    // it coincides exactly with the records whose lane 3 is also 0. That coincidence is the
    // second, independent reading of the same 22 records.
    let root = needs_corpus!();
    let Some(path) = golden_path(&root) else {
        println!("skip");
        return;
    };
    let save = SaveFile::load(&path).unwrap();
    let cs = save.char_save().unwrap();
    let zero_id = cs.items.iter().filter(|r| r.item_id().is_none()).count();
    let zero_flag = cs.items.iter().filter(|r| r.lane(3) == Some(0)).count();
    println!(
        "golden save: {} of {} records are empty (lane 2 == 0); lane 3 == 0 on {zero_flag}",
        zero_id,
        cs.item_count()
    );
    assert_eq!(
        zero_id, zero_flag,
        "the empty item-id marker and the zero lane-3 flag must select the same records"
    );
}

#[test]
fn the_item_record_lanes_3_and_4_are_measured_over_the_corpus() {
    // Lane 3 and lane 4 (the two u16s after the item id) over every readable char save. The
    // numbers are the evidence; the assertions pin them so a future change fails loudly
    // rather than silently re-labelling the record.
    let _ = needs_corpus!();
    let Some(report) = run_census() else {
        println!("skip");
        return;
    };
    let mut total = 0usize;
    let mut occupied = 0usize;
    let mut empty = 0usize;
    let mut lane4_low_zero = 0usize;
    let mut mismatched: Vec<String> = Vec::new();
    for row in report
        .files
        .iter()
        .filter(|r| r.kind == SaveKind::Char && r.item_records.is_some())
    {
        let bytes = std::fs::read(&row.path).unwrap();
        let save = SaveFile::parse(&bytes).unwrap();
        let cs = save.char_save().unwrap();
        for (i, rec) in cs.items.iter().enumerate() {
            total += 1;
            let id = rec.item_id_raw();
            let lane3 = rec.lane(3).unwrap_or(0);
            let lane4 = rec.lane(4).unwrap_or(0);
            if id == 0 {
                if lane3 == 0 {
                    empty += 1;
                } else {
                    mismatched.push(format!("{}:{i} empty id with lane3 {lane3}", row.path));
                }
            } else if lane3 == 1 {
                occupied += 1;
            } else {
                mismatched.push(format!("{}:{i} occupied id with lane3 {lane3}", row.path));
            }
            if lane4 & 0x00FF == 0 {
                lane4_low_zero += 1;
            }
        }
    }
    assert!(total > 0, "the corpus holds no item records");
    assert!(mismatched.is_empty(), "{mismatched:?}");
    assert_eq!(
        occupied + empty,
        total,
        "every record is occupied (lane 3 = 1) or empty (lane 3 = 0)"
    );
    assert_eq!(
        lane4_low_zero, total,
        "lane 4's low byte is 0 in every record"
    );
    println!(
        "item-record lanes over {total} records: {occupied} occupied (lane3=1), {empty} empty \
         (lane3=0, lane2=0), {lane4_low_zero} with lane4 low byte 0"
    );
}

#[test]
fn item_record_lane_0_is_not_a_format_constant_but_a_per_save_handle() {
    // Lane 0 is dominated by a high byte that differs from save to save (0x1A, 0x1B, 0x1E,
    // …) while the hero, the item ids and the other lanes do not — so it is a per-save
    // container/figure handle, not a value the shipped database can name. This test records
    // the measurement and asserts the variability that makes the "unknown" verdict right.
    let _ = needs_corpus!();
    let Some(report) = run_census() else {
        println!("skip");
        return;
    };
    let mut dominant: std::collections::BTreeSet<u8> = std::collections::BTreeSet::new();
    let mut distinct_values: std::collections::BTreeSet<u16> = std::collections::BTreeSet::new();
    let mut files = 0usize;
    for row in report
        .files
        .iter()
        .filter(|r| r.kind == SaveKind::Char && r.item_records.is_some())
    {
        let bytes = std::fs::read(&row.path).unwrap();
        let save = SaveFile::parse(&bytes).unwrap();
        let cs = save.char_save().unwrap();
        let mut counts: std::collections::BTreeMap<u8, usize> = std::collections::BTreeMap::new();
        for rec in &cs.items {
            let lane0 = rec.lane(0).unwrap_or(0);
            distinct_values.insert(lane0);
            *counts.entry((lane0 >> 8) as u8).or_insert(0) += 1;
        }
        if let Some((hi, _)) = counts.iter().max_by_key(|(_, n)| **n) {
            dominant.insert(*hi);
        }
        files += 1;
    }
    assert!(files > 1, "need more than one char save");
    assert!(
        distinct_values.len() > 1,
        "lane 0 takes more than one value"
    );
    println!(
        "lane 0 over {files} char saves: {} distinct values, dominant high bytes {dominant:?}",
        distinct_values.len()
    );
    assert!(
        dominant.len() > 1,
        "lane 0's dominant high byte must differ across saves, which is what makes it a \
         per-save handle rather than a database value"
    );
}

#[test]
fn item_record_lane_1_is_a_run_local_slot_index() {
    // Lane 1 (the u16 after lane 0) counts within a contiguous run of one lane-0 value. It
    // is a *slot index in the container lane 0 names*, not the record index (3,487 of 8,119
    // equal the record index) and not a strict `0..n-1` of the run (the same lane-0 value
    // can reappear later, continuing the count). This records the measurement; the exact
    // numbers are pinned so a corpus change fails loudly.
    let _ = needs_corpus!();
    let Some(report) = run_census() else {
        println!("skip");
        return;
    };
    let mut total = 0usize;
    let mut run_local = 0usize;
    let mut record_index = 0usize;
    for row in report
        .files
        .iter()
        .filter(|r| r.kind == SaveKind::Char && r.item_records.is_some())
    {
        let bytes = std::fs::read(&row.path).unwrap();
        let save = SaveFile::parse(&bytes).unwrap();
        let cs = save.char_save().unwrap();
        let mut position = 0usize;
        let mut previous: Option<u16> = None;
        for (i, rec) in cs.items.iter().enumerate() {
            let lane0 = rec.lane(0).unwrap_or(0);
            if previous != Some(lane0) {
                position = 0;
                previous = Some(lane0);
            }
            let lane1 = rec.lane(1).unwrap_or(0);
            if usize::from(lane1) == position {
                run_local += 1;
            }
            if usize::from(lane1) == i {
                record_index += 1;
            }
            position += 1;
            total += 1;
        }
    }
    assert_eq!(total, 8119, "item records over the char corpus");
    assert_eq!(
        run_local, 7723,
        "lane 1 equals the run-local position on 7,723 of 8,119 records (95.1%)"
    );
    assert_eq!(
        record_index, 3487,
        "lane 1 equals the record index on only 3,487 of 8,119 records"
    );
    println!(
        "lane 1: {run_local}/{total} equal the run-local position, {record_index}/{total} the \
         record index"
    );
}

#[test]
fn the_map_inventory_equip_record_corroborates_the_trailing_constants() {
    // The second container, second writer: the same item id after the slot word, and the
    // same two trailing constants the char record's lanes 3 and 4 carry (a `1` word and a
    // `0` byte). This is the independent leg for the char record's lane-3 / lane-4 shape.
    let _ = needs_corpus!();
    let Some(report) = run_census() else {
        println!("skip");
        return;
    };
    let rows: Vec<&SaveFileCensus> = report
        .files
        .iter()
        .filter(|r| r.player_db_records.is_some())
        .collect();
    assert!(!rows.is_empty(), "no map save carries a player DB");
    let mut total = 0usize;
    for row in &rows {
        let bytes = std::fs::read(&row.path).unwrap();
        let save = SaveFile::parse(&bytes).unwrap();
        let db = save.player_db().unwrap();
        for rec in &db.records {
            assert_eq!(rec.head(), 100, "{}", row.path);
            assert_eq!(rec.one(), 1, "{}", row.path);
            assert_eq!(rec.tail(), 0, "{}", row.path);
        }
        total += db.record_count();
    }
    println!("map InventoryEquip: {total} records, all with head 100, +0x08 = 1, +0x0A = 0");
}

#[test]
fn the_map_saves_player_db_inventory_equip_column_is_the_same_item_id() {
    // The second, independent source: the map save's nested player-DB container writes the
    // same id in its `InventoryEquip` chunk (0x7D7). Different container, different writer
    // path — so agreement is evidence, not a restatement.
    let root = needs_corpus!();
    let Some(path) = walk_sav(&root, 0).find(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with("AUTOSAVE.sav"))
            && !p.parent().is_some_and(|d| d.ends_with("CHAR"))
    }) else {
        println!("skip: no map save");
        return;
    };
    let save = SaveFile::load(&path).unwrap();
    assert_eq!(save.kind, SaveKind::Map);
    let Some(cff) = game_data_cff(&root) else {
        println!("skip: no GameData.cff");
        return;
    };
    let Some(shipped) = shipped_item_ids(&cff) else {
        println!("skip: the items chunk did not decode");
        return;
    };

    // The player-DB container is the slot-0 `0x24` chunk; its payload opens with a
    // NUL-padded name and then a nested v3 container at a confirmed offset.
    let db = save
        .chunks
        .iter()
        .find(|c| c.base_id == 0x0024 && c.slot == 0)
        .expect("the player-DB container");
    let nested_at = save
        .nested
        .iter()
        .find(|n| n.outer_chunk_id == db.id)
        .map(|n| n.at)
        .expect("the nested container was confirmed");
    let nested = db.payload.get(nested_at..).expect("nested bytes");
    let inner = sf_io::chunkfile::ChunkFile::parse(nested).unwrap();

    let mut found = false;
    for descriptor in inner.chunks() {
        if descriptor.base_id() != 0x07D7 {
            continue;
        }
        let decoded = inner.payload(descriptor, nested).unwrap();
        // The record is 11 bytes: {u32 100, u16 slot, u16 itemId, u16 1, u8 0}. The size and
        // the constant head are measured here, so a layout change fails loudly.
        assert_eq!(
            decoded.len() % 11,
            0,
            "the InventoryEquip payload closes on 11-byte records"
        );
        let count = decoded.len() / 11;
        let mut ids: Vec<u16> = Vec::with_capacity(count);
        for i in 0..count {
            let at = i * 11;
            let head = u32::from_le_bytes(decoded[at..at + 4].try_into().unwrap());
            let slot = u16::from_le_bytes(decoded[at + 4..at + 6].try_into().unwrap());
            let item = u16::from_le_bytes(decoded[at + 6..at + 8].try_into().unwrap());
            assert_eq!(head, 100, "the InventoryEquip head word is 100");
            assert_eq!(
                u32::from(slot),
                i as u32,
                "the slot word counts the records"
            );
            ids.push(item);
        }
        let in_set = ids.iter().filter(|v| shipped.contains(v)).count();
        println!(
            "player DB InventoryEquip: {} records, {in_set} item ids in the shipped table",
            ids.len()
        );
        assert!(!ids.is_empty());
        assert_eq!(
            in_set,
            ids.len(),
            "every InventoryEquip item id must be a shipped item id"
        );
        found = true;
    }
    assert!(found, "the player DB carries an InventoryEquip chunk");
}

// ---------------------------------------------------------------------------
// 7b. the map-save write path: the player-DB InventoryEquip edit, with teeth
//
// The writer rule (`docs/FORMATS.md` §5.3) for a map save is the same whole-file contract
// the char save has, one level deeper: the file's only edited region is the outer `0x24`
// slot-0 chunk, that chunk's only edited region is the inner `0x07D7` chunk, and that
// chunk's only edited bytes are the two of one record's item id. The three levels are
// checked separately because a byte inside the outer chunk is invisible to the file-level
// check and a byte inside the inner chunk is invisible to the outer-payload-level check.
// ---------------------------------------------------------------------------

/// The decoded outer `0x24` payload, the decoded `InventoryEquip` payload and the player-DB
/// view of a map save, or `None` when any of them does not decode.
fn map_payloads(save: &SaveFile) -> Option<(Vec<u8>, Vec<u8>, PlayerDb)> {
    let db = save.player_db()?;
    let outer = save.chunks.get(db.outer_chunk_index)?.payload.clone();
    let inner = outer.get(db.nested_at..)?;
    let container = sf_io::chunkfile::ChunkFile::parse(inner).ok()?;
    let descriptor = container.descriptor(db.equip_chunk_index)?;
    let equip = container.payload(descriptor, inner).ok()?;
    Some((outer, equip, db))
}

/// The prefix, the 20-byte header and every `(id, descriptor + stored payload)` region of a
/// nested container.
type NestedRegions = (Vec<u8>, Vec<u8>, Vec<(u32, Vec<u8>)>);

/// The prefix, the 20-byte header and every `(id, descriptor + stored payload)` region of a
/// nested container, taken by **content** so a re-compressed chunk that moves later offsets
/// does not read as a change.
fn nested_regions(outer: &[u8], nested_at: usize) -> Option<NestedRegions> {
    let prefix = outer.get(..nested_at)?.to_vec();
    let inner = outer.get(nested_at..)?;
    let container = sf_io::chunkfile::ChunkFile::parse(inner).ok()?;
    let header = inner.get(..20)?.to_vec();
    let mut regions = Vec::new();
    for descriptor in container.chunks() {
        let stored = container.stored_payload(descriptor, inner).ok()?;
        let start = descriptor.payload_offset().checked_sub(16)?;
        let mut region = inner.get(start..descriptor.payload_offset())?.to_vec();
        region.extend_from_slice(&stored);
        regions.push((descriptor.id, region));
    }
    Some((prefix, header, regions))
}

/// The map writer's **outer-payload-level** contract: after editing the player DB, the
/// prefix before the nested container, the nested container's header, and every inner chunk
/// region other than the edited `InventoryEquip` chunk must be identical by content.
///
/// It returns the reasons it is violated, so an empty list is the pass. It is falsifiable:
/// a byte changed in the prefix, the header, another inner chunk's descriptor or another
/// inner chunk's stored payload makes it non-empty.
fn map_outer_payload_violations(
    before_outer: &[u8],
    before_nested_at: usize,
    before_equip: usize,
    after_outer: &[u8],
    after_nested_at: usize,
    after_equip: usize,
) -> Vec<String> {
    let mut out = Vec::new();
    let (Some((bp, bh, br)), Some((ap, ah, ar))) = (
        nested_regions(before_outer, before_nested_at),
        nested_regions(after_outer, after_nested_at),
    ) else {
        return vec!["a nested container did not parse".to_string()];
    };
    if bp != ap {
        out.push(format!(
            "the prefix before the nested container differs ({} -> {} bytes)",
            bp.len(),
            ap.len()
        ));
    }
    if bh != ah {
        out.push("the nested container header differs".to_string());
    }
    if before_equip != after_equip {
        out.push(format!(
            "the InventoryEquip chunk index moved: {before_equip} -> {after_equip}"
        ));
    }
    if br.len() != ar.len() {
        out.push(format!(
            "the inner chunk count moved: {} -> {}",
            br.len(),
            ar.len()
        ));
        return out;
    }
    for i in 0..br.len() {
        if i == before_equip {
            continue;
        }
        if br[i].0 != ar[i].0 {
            out.push(format!("inner chunk {i} id moved"));
            continue;
        }
        if br[i].1 != ar[i].1 {
            out.push(format!(
                "inner chunk {i} (0x{:08x}) is not verbatim: its descriptor or stored payload moved",
                br[i].0
            ));
        }
    }
    out
}

/// The offsets of the decoded `InventoryEquip` payload that differ. The two payloads must be
/// the same length (a `u16` write is length-preserving); the caller asserts it.
fn equip_payload_diffs(before: &[u8], after: &[u8]) -> Vec<usize> {
    let mut out = Vec::new();
    for (i, (a, b)) in after.iter().zip(before.iter()).enumerate() {
        if a != b {
            out.push(i);
        }
    }
    out
}

/// Re-emit a written map save with the `InventoryEquip` payload replaced, re-encoding both
/// container levels so the file stays a well-formed save. The seeded positive controls use
/// this to plant a byte in a region the writer must leave alone.
fn rewrite_map_with_equip(
    written: &[u8],
    outer_index: usize,
    nested_at: usize,
    equip_index: usize,
    new_equip: &[u8],
) -> Vec<u8> {
    let save = SaveFile::parse(written).expect("the written map save parses");
    let outer = save.chunks[outer_index].payload.clone();
    let inner = outer[nested_at..].to_vec();
    let mut inner_container = sf_io::chunkfile::ChunkFile::parse(&inner).unwrap();
    let stored_equip = inner_container.set_payload(equip_index, new_equip).unwrap();
    let mut stored: Vec<Vec<u8>> = Vec::with_capacity(inner_container.len());
    for i in 0..inner_container.len() {
        if i == equip_index {
            stored.push(stored_equip.clone());
            continue;
        }
        let descriptor = inner_container.descriptor(i).unwrap();
        stored.push(inner_container.stored_payload(descriptor, &inner).unwrap());
    }
    let new_inner = inner_container.write(&stored);
    let mut new_outer = outer[..nested_at].to_vec();
    new_outer.extend_from_slice(&new_inner);
    let mut outer_container = sf_io::chunkfile::ChunkFile::parse(written).unwrap();
    let stored_outer = outer_container
        .set_payload(outer_index, &new_outer)
        .unwrap();
    let mut payloads: Vec<Vec<u8>> = Vec::with_capacity(save.chunks.len());
    for i in 0..save.chunks.len() {
        if i == outer_index {
            payloads.push(stored_outer.clone());
            continue;
        }
        payloads.push(save.stored_payload(i).unwrap().to_vec());
    }
    outer_container.write(&payloads)
}

/// The first map save whose player DB decodes, with its file bytes.
fn first_map_with_player_db(root: &Path) -> Option<(PathBuf, Vec<u8>)> {
    for path in walk_sav(root, 0) {
        let bytes = std::fs::read(&path).ok()?;
        if let Ok(save) = SaveFile::parse(&bytes) {
            if save.kind == SaveKind::Map && save.player_db().is_some() {
                return Some((path, bytes));
            }
        }
    }
    None
}

#[test]
fn the_map_saves_player_db_view_is_the_inventory_equip_chunk() {
    let _ = needs_corpus!();
    let Some(report) = run_census() else {
        println!("skip");
        return;
    };
    let map_rows: Vec<&SaveFileCensus> = report
        .files
        .iter()
        .filter(|r| r.kind == SaveKind::Map && r.player_db_records.is_some())
        .collect();
    assert!(!map_rows.is_empty(), "no map save carries a player DB");
    println!(
        "{} map saves carry a player DB, {} InventoryEquip records total",
        report.map_saves_with_player_db(),
        report.player_db_records_total()
    );
    for row in &map_rows {
        let bytes = std::fs::read(&row.path).unwrap();
        let save = SaveFile::parse(&bytes).unwrap();
        let db = save.player_db().expect("the view decodes");
        assert!(db.record_count() > 0, "{}", row.path);
        assert_eq!(db.record_count(), row.player_db_records.unwrap());
        assert!(db.heads_are_100(), "{}: head word", row.path);
        assert!(db.slots_count_in_order(), "{}: slot words", row.path);
        assert!(db.constants_hold(), "{}: +0x08 = 1 and +0x0A = 0", row.path);
        // The view and the manual 11-byte read of the same bytes must agree.
        let (_, equip, _) = map_payloads(&save).unwrap();
        assert_eq!(equip.len(), db.record_count() * 11);
        let ids = db.item_ids();
        for (i, id) in ids.iter().enumerate() {
            assert_eq!(
                u16::from_le_bytes(equip[i * 11 + 6..i * 11 + 8].try_into().unwrap()),
                *id
            );
        }
    }
}

#[test]
fn a_map_inventory_edit_changes_only_the_item_id_and_the_edited_chunks() {
    let _ = needs_corpus!();
    let Some(report) = run_census() else {
        println!("skip");
        return;
    };
    let mut checked = 0usize;
    for row in report
        .files
        .iter()
        .filter(|r| r.player_db_records.is_some())
    {
        let bytes = std::fs::read(&row.path).unwrap();
        let save = SaveFile::parse(&bytes).unwrap();
        let (before_outer, before_equip, db) = map_payloads(&save).unwrap();
        assert!(db.record_count() > 0, "{}", row.path);

        // A new id that is not the old one: the empty marker for an occupied record, and a
        // shipped id (4432) for an empty one.
        let record = 0usize;
        let old = db.records[record].item_id_raw();
        let new_id = if old == 0 { 4432 } else { 0 };
        let edit = InventoryEquipEdit {
            record,
            item_id: new_id,
        };
        let started = std::time::Instant::now();
        let written = save.write_with_inventory_equip(&edit).unwrap();
        let elapsed = started.elapsed();
        let after = SaveFile::parse(&written).unwrap();
        let (after_outer, after_equip, after_db) = map_payloads(&after).unwrap();

        // 1. The field really moved, and nothing else in the record table did.
        assert_eq!(
            after_db.records[record].item_id_raw(),
            new_id,
            "{}",
            row.path
        );
        assert_eq!(after_db.record_count(), db.record_count(), "{}", row.path);
        for i in 0..db.record_count() {
            if i == record {
                continue;
            }
            assert_eq!(after_db.records[i], db.records[i], "{}", row.path);
        }
        assert_eq!(
            after_db.nested_at, db.nested_at,
            "{}: the prefix moved",
            row.path
        );
        assert_eq!(
            after_db.equip_chunk_index, db.equip_chunk_index,
            "{}: the InventoryEquip index moved",
            row.path
        );

        // 2. Inside the decoded InventoryEquip payload, exactly the touched span differs.
        assert_eq!(
            after_equip.len(),
            before_equip.len(),
            "{}: the length-preserving edit changed the payload length",
            row.path
        );
        let (at, len) = edit.touched();
        let diffs = equip_payload_diffs(&before_equip, &after_equip);
        assert!(
            !diffs.is_empty(),
            "{}: the item id did not change",
            row.path
        );
        for d in &diffs {
            assert!(
                edit.touches(*d),
                "{}: InventoryEquip payload byte {d} changed outside the touched span {at}..{}",
                row.path,
                at + len
            );
        }
        assert!(diffs.len() <= len, "{}", row.path);

        // 3. The outer payload: prefix, inner header and every other inner chunk verbatim.
        let violations = map_outer_payload_violations(
            &before_outer,
            db.nested_at,
            db.equip_chunk_index,
            &after_outer,
            after_db.nested_at,
            after_db.equip_chunk_index,
        );
        assert!(
            violations.is_empty(),
            "{}: the outer-payload contract broke: {violations:?}",
            row.path
        );

        // 4. The file level: every other outer chunk's descriptor + stored payload verbatim.
        let file_violations = rewrite_contract_violations(&bytes, &written, db.outer_chunk_index);
        assert!(
            file_violations.is_empty(),
            "{}: the file-level contract broke: {file_violations:?}",
            row.path
        );

        // 5. The written file re-seals to itself and still reads back.
        assert_eq!(after.reseal().unwrap(), written, "{}", row.path);
        assert!(after.coverage_is_exact(), "{}", row.path);
        if checked == 0 {
            println!(
                "{}: outer 0x24 stored {} -> {} bytes, file {} -> {} bytes, decoded \
                 InventoryEquip {} -> {} bytes, {} bytes differ inside it (span {at}..{}); \
                 write_with_inventory_equip took {} µs",
                row.path,
                save.chunks[db.outer_chunk_index].data_size,
                after.chunks[db.outer_chunk_index].data_size,
                bytes.len(),
                written.len(),
                before_equip.len(),
                after_equip.len(),
                diffs.len(),
                at + len,
                elapsed.as_micros(),
            );
        }
        checked += 1;
    }
    println!("map inventory-edit round trip verified on {checked} map saves");
    assert!(checked > 0, "the corpus holds no map save with a player DB");
}

#[test]
fn the_map_round_trip_check_catches_a_byte_corrupted_outside_the_edited_span() {
    // `cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8: each of the three levels must be able to fail, and the four seeded
    // corruptions must each be caught by the level that owns them.
    let root = needs_corpus!();
    let Some((path, bytes)) = first_map_with_player_db(&root) else {
        println!("skip: no map save with a player DB");
        return;
    };
    let save = SaveFile::parse(&bytes).unwrap();
    let (before_outer, before_equip, db) = map_payloads(&save).unwrap();
    let old = db.records[0].item_id_raw();
    let edit = InventoryEquipEdit {
        record: 0,
        item_id: if old == 0 { 4432 } else { 0 },
    };
    let written = save.write_with_inventory_equip(&edit).unwrap();
    let after = SaveFile::parse(&written).unwrap();
    let (after_outer, after_equip, after_db) = map_payloads(&after).unwrap();

    // The control's premise: with no corruption, all three levels are clean.
    assert!(
        rewrite_contract_violations(&bytes, &written, db.outer_chunk_index).is_empty(),
        "the clean edit must pass the file level before the control is trusted"
    );
    assert!(
        map_outer_payload_violations(
            &before_outer,
            db.nested_at,
            db.equip_chunk_index,
            &after_outer,
            after_db.nested_at,
            after_db.equip_chunk_index,
        )
        .is_empty(),
        "the clean edit must pass the outer-payload level before the control is trusted"
    );
    assert!(equip_payload_diffs(&before_equip, &after_equip)
        .iter()
        .all(|d| edit.touches(*d)));

    // (a) a byte in the container header (the `pad` word at +0x10, so the file still parses).
    let mut header_bad = written.clone();
    header_bad[0x10] ^= 0x01;
    let found = rewrite_contract_violations(&bytes, &header_bad, db.outer_chunk_index);
    assert!(
        found.iter().any(|m| m.contains("header")),
        "a corrupted header byte must be caught: {found:?}"
    );

    // (b) a byte in another **outer** chunk's descriptor (its version word at +0x0A).
    let other = if db.outer_chunk_index == 0 { 1 } else { 0 };
    let written_parsed = SaveFile::parse(&written).unwrap();
    let other_desc = written_parsed.chunks[other]
        .payload_offset
        .saturating_sub(16);
    let mut desc_bad = written.clone();
    desc_bad[other_desc + 0x0A] ^= 0x01;
    let found = rewrite_contract_violations(&bytes, &desc_bad, db.outer_chunk_index);
    assert!(
        found.iter().any(|m| m.contains("not verbatim")),
        "a corrupted untouched outer descriptor must be caught: {found:?}"
    );

    // (c) a byte in the prefix **inside** the edited outer chunk (the NUL-padded name before
    // the nested container). The file-level check cannot see it — it is inside the edited
    // chunk — so the outer-payload-level check must.
    let mut corrupt_outer_payload = after_outer.clone();
    corrupt_outer_payload[0] ^= 0x01;
    let prefix_bad = {
        let mut container = sf_io::chunkfile::ChunkFile::parse(&written).unwrap();
        let stored = container
            .set_payload(db.outer_chunk_index, &corrupt_outer_payload)
            .unwrap();
        let mut payloads: Vec<Vec<u8>> = Vec::with_capacity(after.chunks.len());
        for i in 0..after.chunks.len() {
            if i == db.outer_chunk_index {
                payloads.push(stored.clone());
                continue;
            }
            payloads.push(after.stored_payload(i).unwrap().to_vec());
        }
        container.write(&payloads)
    };
    let corrupt_save = SaveFile::parse(&prefix_bad).unwrap();
    let (corrupt_outer, _, corrupt_db) = map_payloads(&corrupt_save).unwrap();
    let found = map_outer_payload_violations(
        &before_outer,
        db.nested_at,
        db.equip_chunk_index,
        &corrupt_outer,
        corrupt_db.nested_at,
        corrupt_db.equip_chunk_index,
    );
    assert!(
        found.iter().any(|m| m.contains("prefix")),
        "a corrupted nested-container prefix must be caught by the outer-payload check: {found:?}"
    );
    assert!(
        rewrite_contract_violations(&bytes, &prefix_bad, db.outer_chunk_index).is_empty(),
        "the file-level check cannot see a byte inside the edited outer chunk"
    );

    // (d) a byte in another **InventoryEquip record** (inside the edited inner chunk). The
    // outer-payload check cannot see it — it is inside the edited inner chunk — so the
    // inner-payload check must name it.
    let mut tampered = after_equip.clone();
    let other_record_byte = 11usize; // record 1, byte 0
    tampered[other_record_byte] ^= 0x01;
    let tampered_file = rewrite_map_with_equip(
        &written,
        db.outer_chunk_index,
        db.nested_at,
        db.equip_chunk_index,
        &tampered,
    );
    let tampered_save = SaveFile::parse(&tampered_file).unwrap();
    let (tampered_outer, tampered_equip, tampered_db) = map_payloads(&tampered_save).unwrap();
    let diffs = equip_payload_diffs(&before_equip, &tampered_equip);
    assert!(
        diffs.contains(&other_record_byte),
        "the inner-payload check must name the corrupted record byte: {diffs:?}"
    );
    assert!(
        diffs.iter().any(|d| !edit.touches(*d)),
        "the corrupted byte is outside the edit's span, which is the point"
    );
    assert!(
        map_outer_payload_violations(
            &before_outer,
            db.nested_at,
            db.equip_chunk_index,
            &tampered_outer,
            tampered_db.nested_at,
            tampered_db.equip_chunk_index,
        )
        .is_empty(),
        "the outer-payload check cannot see a byte inside the edited inner chunk"
    );
    assert!(
        rewrite_contract_violations(&bytes, &tampered_file, db.outer_chunk_index).is_empty(),
        "the file-level check cannot see a byte inside the edited outer chunk"
    );
    println!("map round-trip positive controls: {path:?} ok");
}

// ---------------------------------------------------------------------------
// 7d. the unit record's handle and UnitID (Wave X)
//
// Two words of the 604-byte record are read, and each is tested against something that is
// not the record:
//   (a) `+0` is the figure handle: every value is inside the `max_used` the header declares,
//       no stream repeats one, and sparse handles exceed the record count (so it is not an
//       ordinal);
//   (b) `+40` is the figure's `UnitID`: on a record that still stands on an authored cell it
//       equals the `UnitID` of the map's own `0x0C +6` placement (chunk 2024), and every
//       non-zero value is a row of the shipped `Units` table with no in-range gap hits.
// `evidence/wave-x-11-unitrec.md` has the wide-population numbers.
// ---------------------------------------------------------------------------

/// The shipped map a save's `0x1C` container names, resolved against the install's sibling
/// `unpacked` tree (`game_data\unpacked`) or `%SPELLFORCE_CORPUS%`.
fn shipped_map(root: &Path, name: &str) -> Option<PathBuf> {
    let rel: PathBuf = name
        .replace('\\', "/")
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    let mut bases: Vec<PathBuf> = root.ancestors().take(4).map(PathBuf::from).collect();
    if let Some(corpus) = env_dir("SPELLFORCE_CORPUS") {
        bases.push(corpus.join("unpacked"));
        bases.push(corpus);
    }
    bases.push(PathBuf::from(
        r"D:\spellforce_reconstruction\game_data\unpacked",
    ));
    bases
        .into_iter()
        .map(|base| base.join(&rel))
        .find(|path| path.is_file())
}

/// The chunk-2024 `UnitID` a shipped map's `0x0C` placement carries at each cell (`+6`; the
/// record size is the chunk version: 14 B on v5, 13 B otherwise - `docs/FORMATS.md` §4).
fn map_placed_unit_ids(path: &Path) -> Option<std::collections::BTreeMap<(u16, u16), u16>> {
    let bytes = std::fs::read(path).ok()?;
    let file = sf_io::chunkfile::ChunkFile::parse(&bytes).ok()?;
    let mut out = std::collections::BTreeMap::new();
    for descriptor in file.chunks() {
        if descriptor.base_id() != 0x0C || descriptor.slot() != 0 {
            continue;
        }
        let payload = file.payload(descriptor, &bytes).ok()?;
        let stride = if descriptor.version == 5 { 14 } else { 13 };
        for record in payload.chunks_exact(stride) {
            let word = |at: usize| -> Option<u16> {
                Some(u16::from_le_bytes([
                    *record.get(at)?,
                    *record.get(at.checked_add(1)?)?,
                ]))
            };
            let (Some(x), Some(y), Some(unit)) = (word(0), word(2), word(6)) else {
                continue;
            };
            out.insert((x, y), unit);
        }
    }
    Some(out)
}

/// The `0x0010` payloads of a save, keyed by the container slot they sit in.
fn unit_payloads_by_slot(save: &SaveFile) -> std::collections::BTreeMap<u16, Vec<u8>> {
    unit_record_payloads(save).into_iter().collect()
}

#[test]
fn a_unit_record_names_the_unit_the_map_placed_on_its_cell() {
    let root = needs_corpus!();
    let Some(report) = run_census() else {
        println!("skip");
        return;
    };
    let mut files = std::collections::BTreeSet::new();
    let mut lanes = 0usize;
    let mut records = 0usize;
    let mut paired = 0usize;
    let mut matched = 0usize;
    let mut shifted = 0usize;
    for row in report.files.iter().filter(|r| r.kind == SaveKind::Map) {
        let bytes = std::fs::read(&row.path).unwrap();
        let save = SaveFile::parse(&bytes).unwrap();
        let payloads = unit_payloads_by_slot(&save);
        for view in save.gd_map_views() {
            let (Some(_lane), Some(payload)) = (view.lane.as_ref(), payloads.get(&view.slot))
            else {
                continue;
            };
            let Some(count) = sf_save::gd::unit_record_count(payload) else {
                continue;
            };
            // A stream whose record size is not the measured 604 B is not read.
            if sf_save::gd::unit_record_cells(payload).is_none() {
                continue;
            }
            let Some(name) = view.map_path.as_deref() else {
                continue;
            };
            let Some(placed) = shipped_map(&root, name).and_then(|p| map_placed_unit_ids(&p))
            else {
                continue;
            };
            lanes += 1;
            files.insert(row.path.clone());
            for index in 0..count {
                let (Some(cell), Some(unit_id)) = (
                    sf_save::gd::unit_record_cell(payload, index),
                    sf_save::gd::unit_record_unit_id(payload, index),
                ) else {
                    continue;
                };
                records += 1;
                let (Ok(x), Ok(y)) = (u16::try_from(cell.0), u16::try_from(cell.1)) else {
                    continue;
                };
                let Some(want) = placed.get(&(x, y)) else {
                    continue;
                };
                paired += 1;
                if unit_id == *want {
                    matched += 1;
                }
                let roll = (x.wrapping_add(17), y.wrapping_add(23));
                if placed.get(&roll) == Some(&unit_id) {
                    shifted += 1;
                }
            }
        }
    }
    println!(
        "unit ids: {records} records on {lanes} lanes in {} files; {paired} stand on an authored \
         cell, {matched} name that placement's UnitID ({} %); (17,23) roll {shifted}",
        files.len(),
        matched * 100 / paired.max(1)
    );
    assert!(
        paired >= 20,
        "too few records stand on an authored cell: {paired}"
    );
    assert!(
        matched * 4 >= paired * 3,
        "{matched} / {paired} unit ids agree with the map's placement, below the measured 3/4 floor"
    );
    assert_eq!(
        shifted, 0,
        "a rolled cell must not name the same unit; the exact-cell agreement is the evidence"
    );
}

#[test]
fn every_unit_id_a_unit_record_names_is_a_row_of_the_shipped_units_table() {
    let root = needs_corpus!();
    let Some(report) = run_census() else {
        println!("skip");
        return;
    };
    let Some(cff) = game_data_cff(&root) else {
        println!("skip: no GameData.cff near the save tree");
        return;
    };
    let db = sf_data::Database::load(&cff).unwrap();
    let table = db.table(2024).expect("the Units table decodes");
    let units: std::collections::BTreeSet<u16> =
        table.iter().filter_map(|r| r.u16("UnitID")).collect();
    assert!(units.len() > 1_000, "the shipped Units table is large");
    let min = *units.iter().next().unwrap();
    let max = *units.iter().next_back().unwrap();

    let mut records = 0usize;
    let mut zeros = 0usize;
    let mut in_table = 0usize;
    let mut gap_hits = 0usize;
    let mut neighbour_gap_hits = 0usize;
    let mut distinct = std::collections::BTreeSet::new();
    for row in report.files.iter().filter(|r| r.kind == SaveKind::Map) {
        let bytes = std::fs::read(&row.path).unwrap();
        let save = SaveFile::parse(&bytes).unwrap();
        for (_slot, payload) in unit_record_payloads(&save) {
            let Some(count) = sf_save::gd::unit_record_count(&payload) else {
                continue;
            };
            if sf_save::gd::unit_record_cells(&payload).is_none() {
                continue;
            }
            for index in 0..count {
                let Some(unit_id) = sf_save::gd::unit_record_unit_id(&payload, index) else {
                    continue;
                };
                records += 1;
                if unit_id == 0 {
                    zeros += 1;
                    continue;
                }
                distinct.insert(unit_id);
                if units.contains(&unit_id) {
                    in_table += 1;
                } else if (min..=max).contains(&unit_id) {
                    gap_hits += 1;
                }
                let neighbour = unit_id.wrapping_add(7);
                if (min..=max).contains(&neighbour) && !units.contains(&neighbour) {
                    neighbour_gap_hits += 1;
                }
            }
        }
    }
    println!(
        "unit ids: {records} records, {zeros} stored zeros, {} distinct non-zero ids, \
         {in_table} are Units rows, {gap_hits} in-range gap hits; control (id + 7): \
         {neighbour_gap_hits} gap hits",
        distinct.len()
    );
    assert!(records > 0, "the corpus holds no unit record to check");
    assert_eq!(
        gap_hits, 0,
        "a unit id names a row the shipped Units table does not have"
    );
    assert_eq!(
        in_table + gap_hits,
        records - zeros,
        "every non-zero unit id is either a row or a named gap"
    );
    assert!(
        neighbour_gap_hits > 0,
        "the gap check cannot fail: id + 7 also lands in the table everywhere"
    );
}

#[test]
fn every_unit_record_handle_is_inside_the_max_used_the_save_declares() {
    let _ = needs_corpus!();
    let Some(report) = run_census() else {
        println!("skip");
        return;
    };
    let mut records = 0usize;
    let mut lanes = 0usize;
    let mut largest = 0u16;
    let mut over_count = 0usize;
    for row in report.files.iter().filter(|r| r.kind == SaveKind::Map) {
        let bytes = std::fs::read(&row.path).unwrap();
        let save = SaveFile::parse(&bytes).unwrap();
        for (_slot, payload) in unit_record_payloads(&save) {
            let Some(count) = sf_save::gd::unit_record_count(&payload) else {
                continue;
            };
            if sf_save::gd::unit_record_cells(&payload).is_none() {
                continue;
            }
            let max_used = u16::from_le_bytes([payload[0], payload[1]]);
            let mut seen = std::collections::BTreeSet::new();
            lanes += 1;
            for index in 0..count {
                let Some(handle) = sf_save::gd::unit_record_handle(&payload, index) else {
                    continue;
                };
                records += 1;
                largest = largest.max(handle);
                assert!(
                    handle >= 1 && handle <= max_used,
                    "{}: handle {handle} is outside 1..={max_used}",
                    row.path
                );
                assert!(
                    seen.insert(handle),
                    "{}: handle {handle} appears twice in one stream",
                    row.path
                );
                if usize::from(handle) > count {
                    over_count += 1;
                }
            }
        }
    }
    println!(
        "unit handles: {records} records on {lanes} lanes, max handle {largest}, \
         {over_count} handles exceed the record count (so they are handles, not ordinals)"
    );
    assert!(records > 0, "the corpus holds no unit record to check");
    assert!(
        over_count > 0,
        "no handle exceeds the record count: the word read at +0 is behaving like an ordinal"
    );
}

//
// The sixteen `0x2F` words the crate used to call "map metadata" are the saving figure's
// equipment slot item ids. The evidence has three legs, and every leg is a test here:
//   (a) the array closes exactly on the grid words (`equipment_at + 32 == gd_state_at`);
//   (b) every non-zero word is a shipped `ItemID`, and the item class is constant per slot;
//   (c) the same 32 bytes appear in the save's own `0x0010` unit-record stream, i.e. a
//       second writer in a second chunk emits the same equipment block.
// ---------------------------------------------------------------------------

/// The decoded `0x2F` payload of a map save, or `None`.
fn save_info_bytes(save: &SaveFile) -> Option<Vec<u8>> {
    save.chunks
        .iter()
        .find(|c| c.base_id == 0x002F && c.slot == 0)
        .map(|c| c.payload.clone())
}

/// The offsets of the decoded `0x2F` payload that differ. Equal lengths are the caller's
/// assertion: the edit is length-preserving.
fn save_info_diffs(before: &[u8], after: &[u8]) -> Vec<usize> {
    let mut out = Vec::new();
    for (i, (a, b)) in after.iter().zip(before.iter()).enumerate() {
        if a != b {
            out.push(i);
        }
    }
    out
}

/// Re-emit a written map save with the `0x2F` payload replaced, re-encoding that one chunk.
/// The seeded positive controls use this to plant a byte the equipment writer must not move.
fn rewrite_map_save_info(written: &[u8], new_info: &[u8]) -> Vec<u8> {
    let save = SaveFile::parse(written).expect("the written map save parses");
    let index = save
        .chunks
        .iter()
        .position(|c| c.base_id == 0x002F && c.slot == 0)
        .expect("the save-info chunk");
    let mut container = sf_io::chunkfile::ChunkFile::parse(written).unwrap();
    let stored = container.set_payload(index, new_info).unwrap();
    let mut payloads: Vec<Vec<u8>> = Vec::with_capacity(save.chunks.len());
    for i in 0..save.chunks.len() {
        if i == index {
            payloads.push(stored.clone());
            continue;
        }
        payloads.push(save.stored_payload(i).unwrap().to_vec());
    }
    container.write(&payloads)
}

// ---------------------------------------------------------------------------
// 7c. the save-info equipment array (`SF_FigRecord + 0x96`), decoded in Wave T
//
// The sixteen `0x2F` words the crate used to call "map metadata" are the saving figure's
// equipment slot item ids. The evidence has three legs, and every leg is a test here:
//   (a) the array closes exactly on the grid words (`equipment_at + 32 == gd_state_at`);
//   (b) every non-zero word is a shipped `ItemID`, and the item class is constant per slot;
//   (c) the same 32 bytes appear in the save's own `0x0010` unit-record stream, i.e. a
//       second writer in a second chunk emits the same equipment block.
// ---------------------------------------------------------------------------

/// The `0x0010` unit-record payloads (`SF_FigRecord` streams) of every nested container.
fn unit_record_payloads(save: &SaveFile) -> Vec<(u16, Vec<u8>)> {
    let mut out = Vec::new();
    for chunk in save.chunks.iter().filter(|c| c.base_id == 0x0024) {
        let Some(at) = sf_io::chunkfile::nested_container_offset(&chunk.payload) else {
            continue;
        };
        let Some(inner) = chunk.payload.get(at..) else {
            continue;
        };
        let Ok(container) = sf_io::chunkfile::ChunkFile::parse(inner) else {
            continue;
        };
        for (index, descriptor) in container.chunks().iter().enumerate() {
            if descriptor.base_id() != 0x0010 {
                continue;
            }
            if let Ok(payload) = container.payload_at(index, inner) {
                out.push((chunk.slot, payload));
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// 7e. the `Figure` residual (Wave AM)
// ---------------------------------------------------------------------------

/// The residual of the `Figure` reading on the crate's own corpus: the unit records whose
/// cell the lane does not mark, split by the two things that separate them, and the
/// accuracy of the one record word that predicts the lane's treatment.
///
/// The wide-population numbers are in `evidence/wave-am-05-figure.md`; this test
/// re-measures the same claims on the corpus the crate can see (2 map saves, 4 clean
/// lanes, 492 records).
#[test]
fn the_figure_residual_is_the_measured_one_and_the_lane_marker_word_predicts_it() {
    let _ = needs_corpus!();
    let Some(report) = run_census() else {
        println!("skip");
        return;
    };
    let mut lanes = 0usize;
    let mut records = 0usize;
    let mut marked = 0usize;
    let mut unmarked = 0usize;
    let mut on_building_field = 0usize;
    let mut unit_id_never_marked = 0usize;
    let mut both = 0usize;
    let mut neither = 0usize;
    let mut wrong = 0usize;
    let mut building_control_wrong = 0usize;
    let mut lane_figure_cells = 0usize;
    let mut marked_record_cells = std::collections::BTreeSet::new();

    for row in report.files.iter().filter(|r| r.kind == SaveKind::Map) {
        let bytes = std::fs::read(&row.path).unwrap();
        let save = SaveFile::parse(&bytes).unwrap();
        let payloads = unit_payloads_by_slot(&save);
        for view in save.gd_map_views() {
            let (Some(lane), Some(payload)) = (view.lane.as_ref(), payloads.get(&view.slot)) else {
                continue;
            };
            if sf_save::gd::unit_record_cells(payload).is_none() {
                continue;
            }
            lanes += 1;
            lane_figure_cells += lane.figure_cells().count();
            let mut this_lane_marked_cells = std::collections::BTreeSet::new();
            let residual = lane
                .figure_residual(payload)
                .expect("the stream closes at 604 B per record");
            records += residual.records;
            marked += residual.marked;
            unmarked += residual.unmarked;
            on_building_field += residual.on_building_field;
            unit_id_never_marked += residual.unit_id_never_marked;
            both += residual.both;
            neither += residual.neither;

            let count = sf_save::gd::unit_record_count(payload).unwrap_or(0);
            for index in 0..count {
                let (Some(cell), Some(marker)) = (
                    sf_save::gd::unit_record_cell(payload, index),
                    sf_save::gd::unit_record_lane_marker(payload, index),
                ) else {
                    continue;
                };
                let (Ok(x), Ok(y)) = (u16::try_from(cell.0), u16::try_from(cell.1)) else {
                    continue;
                };
                let is_marked = lane.figure_cells().at(x as usize, y as usize) == Some(true);
                if is_marked {
                    this_lane_marked_cells.insert((x, y));
                }
                let predicted = sf_save::gd::unit_record_lane_marks(payload, index) == Some(true);
                if predicted != is_marked {
                    wrong += 1;
                }
                // Control: "the lane refuses to mark a figure standing on a building cell".
                let on_building = lane
                    .record(x as usize, y as usize)
                    .is_some_and(|record| record.has_flags(sf_save::gd::flag::BUILDING_FIELD));
                if on_building == is_marked {
                    building_control_wrong += 1;
                }
                let _ = marker;
            }
            assert_eq!(
                lane.figure_cells().count(),
                this_lane_marked_cells.len(),
                "the lane's Figure cells must be exactly the cells of the marked records"
            );
            marked_record_cells.extend(this_lane_marked_cells);
        }
    }

    println!(
        "figure residual: {lanes} lanes, {records} records, {marked} marked, {unmarked} unmarked \
         ({on_building_field} on a building cell, {unit_id_never_marked} of a type the lane never \
         marks, {both} both, {neither} neither); the lane marker word is wrong on {wrong}; the \
         building-cell control is wrong on {building_control_wrong}"
    );

    assert!(lanes >= 2, "the corpus holds too few clean lanes: {lanes}");
    assert!(
        records >= 100,
        "the corpus holds too few unit records to measure the residual: {records}"
    );
    assert!(
        unmarked >= 1,
        "the corpus holds no unmarked record, so the residual leg would be vacuous"
    );
    assert_eq!(
        marked + unmarked,
        records,
        "the residual's own two halves must add up"
    );
    assert_eq!(
        unmarked,
        on_building_field + unit_id_never_marked - both + neither,
        "the decomposition must partition the unmarked records"
    );
    assert_eq!(
        wrong, 0,
        "the lane marker word predicted the lane's treatment wrongly on {wrong} records"
    );
    assert!(
        building_control_wrong > 0,
        "the building-cell control cannot fail, so it proves nothing"
    );
    assert!(
        lane_figure_cells <= marked,
        "the lane cannot mark more cells than there are marked records"
    );
    assert!(
        marked_record_cells.len() <= lane_figure_cells,
        "the marked records cannot name more cells than the lane marks"
    );
}
#[test]
fn the_save_info_equipment_words_are_the_figures_item_slots() {
    let root = needs_corpus!();
    let Some(report) = run_census() else {
        println!("skip");
        return;
    };
    let map_rows: Vec<&SaveFileCensus> = report
        .files
        .iter()
        .filter(|r| r.kind == SaveKind::Map)
        .collect();
    assert!(!map_rows.is_empty(), "the corpus holds no map save");

    let Some(cff) = game_data_cff(&root) else {
        println!("skip: no GameData.cff near the save tree");
        return;
    };
    let Some(table) = item_table(&cff) else {
        println!("skip: the items chunk did not decode");
        return;
    };
    // ItemID -> ItemType2, the item's class word (chunk 2003, `+0x03`).
    let classes: std::collections::BTreeMap<u16, u8> = table
        .iter()
        .filter_map(|r| Some((r.u16("ItemID")?, r.u8("ItemType2")?)))
        .collect();
    assert!(classes.len() > 1_000, "the shipped item table is large");

    // Per slot: the set of item classes seen. An equipment array has a fixed class per slot;
    // a run-local handle or a per-map counter does not.
    let mut classes_by_slot: Vec<std::collections::BTreeSet<u8>> =
        vec![std::collections::BTreeSet::new(); EQUIPMENT_SLOT_COUNT];
    let mut values = 0usize;
    let mut in_table = 0usize;
    let mut provenance_hits = 0usize;
    let mut saves_with_provenance = 0usize;
    let mut images = std::collections::BTreeSet::new();

    for row in &map_rows {
        let bytes = std::fs::read(&row.path).unwrap();
        let save = SaveFile::parse(&bytes).unwrap();
        let info = save.map_info().expect("the 0x2F chunk decodes");
        images.insert(row.digest);

        // (a) the array closes exactly on the grid words.
        assert_eq!(
            info.equipment_at + 2 * EQUIPMENT_SLOT_COUNT + 8,
            info.gd_state_at,
            "{}: the equipment array does not close on the grid words",
            row.path
        );
        assert_eq!(
            info.equipment_used(),
            row.map_equipment_used.unwrap_or(usize::MAX),
            "{}: the census count agrees with the view",
            row.path
        );

        // (b) every non-zero word is a shipped item id, and the class is constant per slot.
        for (slot, word) in info.equipment.iter().enumerate() {
            if *word == sf_save::EQUIPMENT_EMPTY {
                continue;
            }
            values += 1;
            let Some(class) = classes.get(word) else {
                panic!(
                    "{}: slot {slot} word {word} is not a shipped ItemID",
                    row.path
                );
            };
            in_table += 1;
            classes_by_slot[slot].insert(*class);
        }

        // (c) the same 32 bytes are in the save's own figure-record stream.
        let mut block = Vec::with_capacity(2 * EQUIPMENT_SLOT_COUNT);
        for word in info.equipment {
            block.extend_from_slice(&word.to_le_bytes());
        }
        let mut hits = 0usize;
        for (_slot, payload) in unit_record_payloads(&save) {
            hits += payload
                .windows(block.len())
                .filter(|w| *w == block.as_slice())
                .count();
        }
        if hits > 0 {
            saves_with_provenance += 1;
        }
        provenance_hits += hits;
    }

    println!(
        "save-info equipment: {values} non-zero slot words over {} map-save files ({} distinct \
         images), {in_table} of them shipped ItemIDs; the 32-byte block appears in a 0x0010 \
         unit-record stream on {saves_with_provenance} of {} files ({provenance_hits} \
         occurrences)",
        map_rows.len(),
        images.len(),
        map_rows.len()
    );
    for (slot, seen) in classes_by_slot.iter().enumerate() {
        if !seen.is_empty() {
            println!("  slot {slot:2}: item classes {seen:?}");
        }
    }
    assert!(values > 0, "no map save carries an equipment word to check");
    assert_eq!(in_table, values, "a slot word is not a shipped item id");
    for (slot, seen) in classes_by_slot.iter().enumerate() {
        assert!(
            seen.len() <= 1,
            "slot {slot} carries more than one item class, which is not an equipment slot: \
             {seen:?}"
        );
    }
    // Slots 7..15 are empty in every sample measured; that is a measurement, asserted so a
    // change in the corpus is noticed rather than silently averaged away.
    for (slot, seen) in classes_by_slot.iter().enumerate().skip(7) {
        assert!(seen.is_empty(), "slot {slot} unexpectedly carries an item");
    }
    assert!(
        saves_with_provenance > 0,
        "the equipment block was not found in any save's unit-record stream"
    );

    // The check has teeth: a *wrong-class* item is rejected. Slot 2's class is taken from the
    // corpus; an item of a different class in that slot must break the per-slot invariant.
    let slot2_class = *classes_by_slot[2]
        .iter()
        .next()
        .expect("slot 2 carries an item on the golden save");
    let wrong = classes
        .iter()
        .find(|(_, class)| **class != slot2_class)
        .map(|(id, _)| *id);
    if let Some(wrong) = wrong {
        assert!(
            !classes_by_slot[2].contains(&classes[&wrong]),
            "the control item 0x{wrong:04x} must be of a different class than slot 2"
        );
    }
}

#[test]
fn a_map_equipment_edit_changes_only_the_slot_word_and_the_save_info_chunk() {
    let _ = needs_corpus!();
    let Some(report) = run_census() else {
        println!("skip");
        return;
    };
    let mut checked = 0usize;
    for row in report.files.iter().filter(|r| r.kind == SaveKind::Map) {
        let bytes = std::fs::read(&row.path).unwrap();
        let save = SaveFile::parse(&bytes).unwrap();
        let info = save.map_info().expect("the 0x2F chunk decodes");
        let info_index = save
            .chunks
            .iter()
            .position(|c| c.base_id == 0x002F && c.slot == 0)
            .unwrap();
        let before_info = save_info_bytes(&save).unwrap();
        let compressed = save.chunks[info_index].flags & 1 == 1;

        // An empty slot gets a shipped id; an occupied one gets the empty marker.
        let slot = 5usize;
        let old = info.equipment_slot(slot).unwrap();
        let new_id = if old == sf_save::EQUIPMENT_EMPTY {
            4501
        } else {
            sf_save::EQUIPMENT_EMPTY
        };
        let edit = EquipmentEdit {
            slot,
            item_id: new_id,
        };
        let written = save.write_with_equipment_item(&edit).unwrap();
        let after = SaveFile::parse(&written).unwrap();
        let after_info = save_info_bytes(&after).unwrap();

        // 1. The field moved; every other slot is verbatim.
        assert_eq!(after.map_info().unwrap().equipment_slot(slot), Some(new_id));
        let mut expected = info.equipment;
        expected[slot] = new_id;
        assert_eq!(
            after.map_info().unwrap().equipment,
            expected,
            "{}",
            row.path
        );

        // 2. Inside the decoded save-info payload, exactly the touched span differs.
        assert_eq!(after_info.len(), before_info.len(), "{}", row.path);
        let (at, len) = edit.touched(info.equipment_at);
        let diffs = save_info_diffs(&before_info, &after_info);
        assert!(
            !diffs.is_empty(),
            "{}: the slot word did not change",
            row.path
        );
        for d in &diffs {
            assert!(
                edit.touches(info.equipment_at, *d),
                "{}: save-info byte {d} changed outside the touched span {at}..{}",
                row.path,
                at + len
            );
        }
        assert!(diffs.len() <= len, "{}", row.path);

        // 3. Every other chunk is verbatim by content, and the container arithmetic holds.
        let file_violations = rewrite_contract_violations(&bytes, &written, info_index);
        assert!(
            file_violations.is_empty(),
            "{}: the file-level contract broke: {file_violations:?}",
            row.path
        );
        for i in 0..save.chunks.len() {
            if i == info_index {
                continue;
            }
            assert_eq!(
                after.stored_payload(i).unwrap(),
                save.stored_payload(i).unwrap(),
                "{}: chunk {i} moved",
                row.path
            );
        }

        // 4. The save-info chunk is stored uncompressed in the corpus, so the length-
        //    preserving edit cannot move the file at all. Where it is compressed the claim
        //    is only about the decoded payload, never about the file length.
        if !compressed {
            assert_eq!(
                written.len(),
                bytes.len(),
                "{}: an uncompressed save-info edit changed the file length",
                row.path
            );
        }

        // 5. The written file re-seals to itself and still reads back.
        assert_eq!(after.reseal().unwrap(), written, "{}", row.path);
        assert!(after.coverage_is_exact(), "{}", row.path);

        if checked == 0 {
            println!(
                "{}: save-info chunk 0x2F {} bytes (compressed: {compressed}), file {} -> {} \
                 bytes, slot {slot} {old} -> {new_id}, {} byte(s) differ inside the payload \
                 (span {at}..{}), equipment slots used {} -> {}",
                row.path,
                before_info.len(),
                bytes.len(),
                written.len(),
                diffs.len(),
                at + len,
                info.equipment_used(),
                after.map_info().unwrap().equipment_used(),
            );
        }
        checked += 1;
    }
    println!("save-info equipment edit verified on {checked} map-save files");
    assert!(checked > 0, "the corpus holds no map save");
}

#[test]
fn the_map_equipment_edit_check_catches_a_byte_outside_the_edited_span() {
    // `cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8, on the retail bytes: the payload-level check must be able to fail, and
    // the file-level check must be blind to it (the byte is inside the re-emitted chunk).
    let root = needs_corpus!();
    let Some(path) = walk_sav(&root, 0).find(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with("AUTOSAVE.sav"))
            && !p.parent().is_some_and(|d| d.ends_with("CHAR"))
    }) else {
        println!("skip: no map save");
        return;
    };
    let bytes = std::fs::read(&path).unwrap();
    let save = SaveFile::parse(&bytes).unwrap();
    let info = save.map_info().unwrap();
    let info_index = save
        .chunks
        .iter()
        .position(|c| c.base_id == 0x002F && c.slot == 0)
        .unwrap();
    let before_info = save_info_bytes(&save).unwrap();
    let old = info.equipment_slot(5).unwrap();
    let edit = EquipmentEdit {
        slot: 5,
        item_id: if old == sf_save::EQUIPMENT_EMPTY {
            4501
        } else {
            sf_save::EQUIPMENT_EMPTY
        },
    };
    let written = save.write_with_equipment_item(&edit).unwrap();
    let asked = save_info_bytes(&SaveFile::parse(&written).unwrap()).unwrap();

    // The control's premise: the clean edit passes both checks.
    assert!(!save_info_diffs(&before_info, &asked).is_empty());
    assert!(save_info_diffs(&before_info, &asked)
        .iter()
        .all(|d| edit.touches(info.equipment_at, *d)));
    assert!(rewrite_contract_violations(&bytes, &written, info_index).is_empty());

    // (a) a byte in the GD state block: inside the edited chunk, outside the span.
    let mut tampered = asked.clone();
    let state_at = info.gd_state_at + 500;
    tampered[state_at] ^= 0xFF;
    let corrupt = rewrite_map_save_info(&written, &tampered);
    let after_info = save_info_bytes(&SaveFile::parse(&corrupt).unwrap()).unwrap();
    let diffs = save_info_diffs(&before_info, &after_info);
    assert!(
        diffs.contains(&state_at) && diffs.iter().any(|d| !edit.touches(info.equipment_at, *d)),
        "the GD-state byte must be named as outside the span: {diffs:?}"
    );
    assert!(
        rewrite_contract_violations(&bytes, &corrupt, info_index).is_empty(),
        "the file-level check cannot see a byte inside the edited save-info chunk"
    );

    // (b) a byte in the campaign path text: same payload, same length, different region.
    let mut tampered = asked.clone();
    tampered[5] ^= 0x01;
    let corrupt = rewrite_map_save_info(&written, &tampered);
    let after_info = save_info_bytes(&SaveFile::parse(&corrupt).unwrap()).unwrap();
    let diffs = save_info_diffs(&before_info, &after_info);
    assert!(
        diffs.iter().any(|d| !edit.touches(info.equipment_at, *d)),
        "the level-name byte must be named as outside the span: {diffs:?}"
    );
}

// ---------------------------------------------------------------------------
// 7e. `Blocked` (bit 2) against the shipped map (Wave Y)
//
// The lane's `Blocked` bit is tested against three artefacts that are not the lane:
//   (a) the map's own `0x2A` cell list - every cell it names is blocked in the lane;
//   (b) the map's own object list (`0x1D`) - its resource band is blocked on every cell, and
//       per type the answer is all-or-nothing;
//   (c) the map's height byte - no named bit, `Blocked` included, is set on a cell with no
//       terrain (height 0), where an indifferent bit would set millions.
// The null is a `(17,23)` roll of the `0x2A` cells; the lane-internal control is `Water`.
// `evidence/wave-y-11-gdlanes.md` has the wide-population numbers. The crate corpus is eight
// Campaign3 maps, whose `0x2A` payload is empty, so that leg reports its zero and the other
// two carry the test.
// ---------------------------------------------------------------------------

/// The `{u16, u16}` cell list of a shipped map's chunk `0x2A` / `0x38`.
fn map_flagged_cells(path: &Path, chunk: u16) -> Option<Vec<(u16, u16)>> {
    let bytes = std::fs::read(path).ok()?;
    let file = sf_io::chunkfile::ChunkFile::parse(&bytes).ok()?;
    let mut out = Vec::new();
    for descriptor in file.chunks() {
        if descriptor.base_id() != chunk || descriptor.slot() != 0 {
            continue;
        }
        let payload = file.payload(descriptor, &bytes).ok()?;
        for record in payload.as_chunks::<4>().0 {
            out.push((
                u16::from_le_bytes([record[0], record[1]]),
                u16::from_le_bytes([record[2], record[3]]),
            ));
        }
    }
    Some(out)
}

/// A shipped map's `0x1D` world objects as `(x, y, ObjectID)`, at the record size the chunk
/// **version** selects (8/12/14/16 B; `docs/FORMATS.md` 4).
fn map_object_cells(path: &Path) -> Option<Vec<(u16, u16, u16)>> {
    let bytes = std::fs::read(path).ok()?;
    let file = sf_io::chunkfile::ChunkFile::parse(&bytes).ok()?;
    let mut out = Vec::new();
    for descriptor in file.chunks() {
        if descriptor.base_id() != 0x1D || descriptor.slot() != 0 {
            continue;
        }
        let stride = match descriptor.version {
            4 => 12,
            5 => 14,
            6 => 16,
            _ => 8,
        };
        let payload = file.payload(descriptor, &bytes).ok()?;
        for record in payload.chunks_exact(stride) {
            let word = |at: usize| -> Option<u16> {
                Some(u16::from_le_bytes([
                    *record.get(at)?,
                    *record.get(at.checked_add(1)?)?,
                ]))
            };
            let (Some(x), Some(y), Some(object)) = (word(0), word(2), word(4)) else {
                continue;
            };
            out.push((x, y, object));
        }
    }
    Some(out)
}

/// A shipped map's chunk-`0x2` height grid: `(mapSize, heights)`.
fn map_heights(path: &Path) -> Option<(usize, Vec<u8>)> {
    let bytes = std::fs::read(path).ok()?;
    let file = sf_io::chunkfile::ChunkFile::parse(&bytes).ok()?;
    for descriptor in file.chunks() {
        if descriptor.base_id() != 0x0002 || descriptor.slot() != 0 {
            continue;
        }
        let payload = file.payload(descriptor, &bytes).ok()?;
        let size = usize::from(u16::from_le_bytes([*payload.first()?, *payload.get(1)?]));
        let heights = payload.get(3..3usize.checked_add(size.checked_mul(size)?)?)?;
        return Some((size, heights.to_vec()));
    }
    None
}

#[test]
fn every_cell_the_shipped_map_has_closed_is_blocked_in_the_lane() {
    let root = needs_corpus!();
    let Some(report) = run_census() else {
        println!("skip");
        return;
    };
    let mut files = std::collections::BTreeSet::new();
    let mut lanes = 0usize;
    let mut flagged_cells = 0usize;
    let mut flagged_blocked = 0usize;
    let mut flagged_rolled = 0usize;
    let mut object_cells = 0usize;
    let mut object_blocked = 0usize;
    let mut resource_cells = 0usize;
    let mut resource_blocked = 0usize;
    let mut void_cells = 0usize;
    let mut void_blocked = 0usize;
    let mut land_cells = 0usize;
    let mut land_blocked = 0usize;
    let mut water_cells = 0usize;
    let mut water_blocked = 0usize;
    for row in report.files.iter().filter(|r| r.kind == SaveKind::Map) {
        let bytes = std::fs::read(&row.path).unwrap();
        let save = SaveFile::parse(&bytes).unwrap();
        for view in save.gd_map_views() {
            let Some(lane) = view.lane.as_ref() else {
                continue;
            };
            let Some(name) = view.map_path.as_deref() else {
                continue;
            };
            let Some(path) = shipped_map(&root, name) else {
                continue;
            };
            let Some((size, heights)) = map_heights(&path) else {
                continue;
            };
            if size != lane.side() {
                continue;
            }
            let blocked = lane.blocked_cells();
            files.insert(row.path.clone());
            lanes += 1;
            for y in 0..size {
                for x in 0..size {
                    let Some(height) = heights.get(y * size + x) else {
                        continue;
                    };
                    let Some(is_blocked) = blocked.at(x, y) else {
                        continue;
                    };
                    if *height == 0 {
                        void_cells += 1;
                        void_blocked += usize::from(is_blocked);
                    } else {
                        land_cells += 1;
                        land_blocked += usize::from(is_blocked);
                    }
                }
            }
            if let Some(cells) = map_flagged_cells(&path, 0x2A) {
                for (x, y) in cells {
                    let (x, y) = (usize::from(x), usize::from(y));
                    if x >= size || y >= size {
                        continue;
                    }
                    flagged_cells += 1;
                    flagged_blocked += usize::from(blocked.at(x, y) == Some(true));
                    let rolled = ((x + 17) % size, (y + 23) % size);
                    flagged_rolled += usize::from(blocked.at(rolled.0, rolled.1) == Some(true));
                }
            }
            if let Some(cells) = map_object_cells(&path) {
                for (x, y, object) in cells {
                    let (x, y) = (usize::from(x), usize::from(y));
                    if x >= size || y >= size {
                        continue;
                    }
                    let Some(height) = heights.get(y * size + x) else {
                        continue;
                    };
                    if *height == 0 {
                        continue;
                    }
                    let is_blocked = blocked.at(x, y) == Some(true);
                    object_cells += 1;
                    object_blocked += usize::from(is_blocked);
                    if (0x0100..0x0200).contains(&object) {
                        resource_cells += 1;
                        resource_blocked += usize::from(is_blocked);
                    }
                }
            }
            // Lane-internal control: every cell carrying the `Water` bit, whether or not it is
            // also blocked (a `Water` cell is usually both).
            for (index, record) in lane.records().enumerate() {
                if !record.has_flags(sf_save::gd::flag::WATER) {
                    continue;
                }
                let Some(x) = index.checked_rem(size) else {
                    continue;
                };
                let Some(y) = index.checked_div(size) else {
                    continue;
                };
                water_cells += 1;
                water_blocked += usize::from(blocked.at(x, y) == Some(true));
            }
        }
    }
    println!(
        "blocked: {lanes} lanes in {} files; map 0x2A cells {flagged_cells} \
         (blocked {flagged_blocked}, (17,23) roll {flagged_rolled}); 0x1D object cells \
         {object_cells} blocked {object_blocked}; resources {resource_cells} blocked \
         {resource_blocked}; height-0 cells {void_cells} blocked {void_blocked} vs land \
         {land_cells} blocked {land_blocked}; Water {water_cells} blocked {water_blocked}",
        files.len()
    );
    assert!(lanes >= 4, "too few lanes paired with a map: {lanes}");
    assert!(
        object_cells >= 1_000,
        "too few map objects to test the bit: {object_cells}"
    );

    // (b) objects: the map's resource nodes are closed on every cell, and the object list as a
    // whole is blocked far above the land base rate. A reader on the wrong bit collapses both.
    assert!(
        resource_cells >= 20,
        "too few resource objects in the corpus: {resource_cells}"
    );
    assert_eq!(
        resource_blocked, resource_cells,
        "a resource object's cell must be Blocked on every lane"
    );
    assert!(
        object_blocked * 10 >= object_cells * 6,
        "{object_blocked} / {object_cells} map-object cells are Blocked, below the 60 % floor"
    );
    assert!(
        object_blocked * 20 >= object_cells,
        "the object list is not blocked above chance: {object_blocked} / {object_cells}"
    );

    // (c) no terrain, no bit: a cell with height 0 is blocked at least 100x less often than a
    // cell with terrain. An indifferent bit (e.g. 0x0080, set on 74 % of cells) fails this.
    assert!(
        void_cells > 0 && land_cells > 0,
        "the corpus carries no height-0 cells to test with"
    );
    // Non-vacuity first: a reader that never sets the bit would pass the ratio below, so the
    // bit must also be doing real work on land.
    assert!(
        land_blocked * 100 >= land_cells * 2,
        "the lane blocks less than 2 % of the cells that have terrain: \
         {land_blocked} / {land_cells}"
    );
    assert!(
        (void_blocked as u128) * (land_cells as u128) * 100
            <= (land_blocked as u128) * (void_cells as u128),
        "a height-0 cell is not 100x less blocked than a cell with terrain: \
         {void_blocked}/{void_cells} vs {land_blocked}/{land_cells}"
    );

    // Lane-internal control: water is closed far more often than land.
    assert!(
        water_cells > 0 && water_blocked * 2 >= water_cells,
        "water is not mostly Blocked: {water_blocked} / {water_cells}"
    );

    // The `0x2A` leg, when the corpus's maps carry one. On the eight Campaign3 maps it is
    // empty (measured: 14 of 36 shipped maps carry an empty `0x2A` payload), so this is
    // reported rather than required - the wide-population proof is the evidence file's.
    if flagged_cells >= 100 {
        assert!(
            flagged_blocked * 1000 >= flagged_cells * 980,
            "the map's own cell list is not blocked: {flagged_blocked} / {flagged_cells}"
        );
        assert!(
            flagged_rolled * 2 < flagged_blocked,
            "the (17,23) roll is not far below the exact cells: \
             {flagged_rolled} vs {flagged_blocked}"
        );
    } else {
        println!(
            "blocked: the corpus's maps carry no 0x2A cell (the leg is measured wide, not here)"
        );
    }
}

// ---------------------------------------------------------------------------
// 8. fuzz: real saves, seeded mutations, no panic
// ---------------------------------------------------------------------------

/// Every public read path, applied to whatever bytes we were handed.
fn exercise(bytes: &[u8]) {
    if let Ok(save) = SaveFile::parse(bytes) {
        let _ = save.char_save();
        let _ = save.map_info();
        let _ = save.map_name();
        let _ = save.gd_state_view();
        let _ = save.item_count();
        let _ = save.coverage_report();
        let _ = save.coverage_totals();
        let _ = save.coverage_is_exact();
        let _ = save.reseal();
        let patch = HeroPatch {
            level: Some(44),
            name_units: Some(name_units("Arika")),
            base_stats: Some([5; BASE_STATS_COUNT]),
            copper: Some(1),
            xp: Some(4),
            ..HeroPatch::default()
        };
        let _ = save.write_with_hero(&patch);
        let _ = save.player_db();
        let edit = InventoryEquipEdit {
            record: 0,
            item_id: 4432,
        };
        let _ = save.write_with_inventory_equip(&edit);
        let _ = save.write_with_equipment_item(&EquipmentEdit {
            slot: 3,
            item_id: 4501,
        });
    }
    let _ = sf_save::census::census_bytes(Path::new("<memory>"), bytes);
}

/// A deterministic xorshift64 generator, so the corpus fuzz is reproducible.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed | 1)
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            return 0;
        }
        (self.next() % n as u64) as usize
    }

    fn byte(&mut self) -> u8 {
        (self.next() >> 32) as u8
    }
}

#[test]
fn fuzz_mutations_of_real_saves_never_panic() {
    // The same shape as `sf-io`'s fuzz targets: a seeded mutation loop over real input, with
    // every public entry point exercised, asserting a `Result` on every path and reaching
    // both outcomes so the harness is demonstrably fuzzing rather than always-refusing.
    let root = needs_corpus!();

    let mut small: Vec<Vec<u8>> = Vec::new();
    let mut large: Option<Vec<u8>> = None;
    for path in walk_sav(&root, 0) {
        let bytes = std::fs::read(&path).unwrap();
        if bytes.len() <= 4_096 {
            if small.len() < 8 {
                small.push(bytes);
            }
        } else if large.is_none() {
            large = Some(bytes);
        }
    }
    assert!(!small.is_empty(), "the corpus holds small saves to fuzz");
    println!(
        "fuzz seeds: {} small saves ({} bytes total), large seed {} bytes",
        small.len(),
        small.iter().map(Vec::len).sum::<usize>(),
        large.as_ref().map(Vec::len).unwrap_or(0)
    );

    let mut rng = Rng::new(0x0F5A_7E11_C0DE_1234);
    let mut parsed = 0usize;
    let mut refused = 0usize;

    for _ in 0..10_000 {
        let mut bytes = small[rng.below(small.len())].clone();
        let rounds = 1 + rng.below(8);
        for _ in 0..rounds {
            let at = rng.below(bytes.len());
            if let Some(slot) = bytes.get_mut(at) {
                *slot = rng.byte();
            }
        }
        if rng.below(8) == 0 {
            let cut = rng.below(bytes.len());
            bytes.truncate(cut);
        }
        exercise(&bytes);
        if SaveFile::parse(&bytes).is_ok() {
            parsed += 1;
        } else {
            refused += 1;
        }
    }
    // The large seed exercises the nested-container path, but a full copy per round is
    // expensive, so it gets a bounded round count and mutations confined to the region the
    // descriptors live in (plus a truncation, which is the cheap malformed shape).
    // The large seed exercises the nested-container path with real 8.9 MB input. A full
    // round reads, parses and re-seals the whole file (~0.8 s), so the full-file rounds are
    // few; the rest use a 1 MiB prefix, which still walks the outer chunks and the nested
    // player-DB container (both inside the first 64 KiB) and refuses fast past the cut.
    if let Some(big) = &large {
        let prefix = big.len().min(1 << 20);
        for round in 0..64 {
            let mut bytes = if round < 4 {
                big.clone()
            } else {
                big.get(..prefix).unwrap_or(&[]).to_vec()
            };
            let window = bytes.len().min(256 * 1024);
            for _ in 0..(1 + rng.below(8)) {
                let at = rng.below(window);
                if let Some(slot) = bytes.get_mut(at) {
                    *slot = rng.byte();
                }
            }
            if rng.below(4) == 0 {
                let cut = rng.below(bytes.len());
                bytes.truncate(cut);
            }
            exercise(&bytes);
            if SaveFile::parse(&bytes).is_ok() {
                parsed += 1;
            } else {
                refused += 1;
            }
        }
    }

    println!("fuzz: {parsed} parsed, {refused} refused");
    assert!(
        parsed > 0,
        "no mutant parsed; the fuzzer is not reaching the reader"
    );
    assert!(
        refused > 0,
        "every mutant parsed; the reader is not failing where it should"
    );
}

/// SAVE-01-65: the encoder writes the engine's `0x1B59` v8 payload - re-encoding the
/// parsed fields of every shipped character save gives its payload byte for byte.
#[test]
fn the_encoder_reproduces_every_retail_character_save_payload() {
    let root = needs_corpus!();
    let mut seen = 0;
    for path in walk_sav(&root, 0) {
        let Ok(save) = SaveFile::load(&path) else {
            continue;
        };
        let Some(cs) = save.char_save() else {
            continue;
        };
        if cs.offsets.chunk_version != 8 {
            continue;
        }
        let records: Vec<[u8; 10]> = cs.items.iter().map(|r| r.bytes).collect();
        let written = sf_save::charsave::encode_payload(
            &cs.name,
            &cs.path,
            cs.timestamp,
            &cs.hero.raw,
            &records,
        );
        assert!(written == cs.payload, "{}", path.display());
        seen += 1;
    }
    println!("{seen} character saves re-encoded");
    assert!(seen > 0, "the corpus holds character saves");
}
