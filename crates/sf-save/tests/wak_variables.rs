// SPDX-License-Identifier: GPL-3.0-or-later
//! Wave AK · the save variables: what the 32,188 `unknown`s are, and where the value is.
//!
//! Population: the `sfreslo` retail backup (`real_profile_backup\SAVE`, read-only, cited at
//! revision `699eb833`) — the same 89-file population `evidence/wave-ai-05-savecontract.md`
//! measured. Every test **skips with a printed reason** when the tree is absent
//! (`AGENTS.md`, rule "Never commit game data").
//!
//! What the tests are for:
//!
//! * **the ranking** — the unknowns grouped by container role and chunk id, with the sizes
//!   quoted in `evidence/wave-ak-05-variables.md`;
//! * **the top group's structure** — the map container's `0x34` region tree, decoded with
//!   its field offsets and widths, closed on every container, and checked against a value
//!   the lane owns independently (the `Sector` word of the `0x1A/s0` cell);
//! * **the teeth** — the same records read one byte off must *not* agree, so the check
//!   cannot pass by accident;
//! * **the control** — the variable total stays **35,230** and the `unknown` count falls by
//!   exactly the number of variables labelled: wave AK's 3,309 plus wave AN's 683 `0x0FA2`
//!   promotions (`3,992` in all).
//!
//! The whole population is walked **once**: the summary is computed into a [`OnceLock`] and
//! every test reads it, so the numbers cannot disagree with each other.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use sf_io::chunkfile::{nested_container_offset, ChunkFile};
use sf_save::gdoffsets::{GdOffsetsLane, GD_OFFSETS_SECTOR_OFFSET};
use sf_save::variables::{SaveDepth, VariableGroupRole, VariableSemantics};
use sf_save::SaveFile;

/// The number of variables the wide retail population holds. It must not move: this wave
/// labels variables, it does not drop any.
const TOTAL_VARIABLES: usize = 35_230;

/// The `unknown` count before this wave labelled anything.
const UNKNOWN_BEFORE: usize = 32_188;

/// The `unknown` count after wave AK's labels, wave AN's `0x0FA2` promotion and wave AO's
/// version-13 `0x1770` promotion.
const UNKNOWN_AFTER: usize = 27_515;

/// How many variables moved from `unknown` to a named semantic: wave AK's 3,309, wave AN's
/// 683 `0x0FA2` variables (one per map container) and wave AO's 681 `0x1770` tables.
const LABELLED: usize = UNKNOWN_BEFORE - UNKNOWN_AFTER;

/// One group's measured numbers.
#[derive(Clone, Copy, Debug, Default)]
struct GroupStat {
    variables: usize,
    unknown: usize,
    decoded_bytes: u64,
}

/// Everything the wave measured, in one pass over the population.
#[derive(Debug, Default)]
struct Summary {
    files: usize,
    total: usize,
    known: usize,
    unknown: usize,
    containers: usize,
    map_containers: usize,
    player_db_containers: usize,
    groups: BTreeMap<(VariableGroupRole, u32), GroupStat>,
    // The `0x34` region tree.
    offsets_containers: usize,
    offsets_records: usize,
    offsets_closed: usize,
    offsets_power_of_two: usize,
    offsets_zero_size: usize,
    offsets_child_out_of_range: usize,
    offsets_adjacency_out_of_range: usize,
    offsets_tile_out_of_range: usize,
    /// Leaf records whose recorded sector is greater than one.
    offsets_leaf_checked: usize,
    /// Of those, the ones whose sector equals the lane cell's own `Sector` word.
    offsets_leaf_agree: usize,
    /// The same records read **one byte off** the sector field.
    offsets_leaf_wrong_agree: usize,
    /// The number of map containers that hold a `0x34` lane at all.
    offsets_lanes: usize,
    // The player database.
    script_var_tables: usize,
    script_var_rows: usize,
    script_var_names: BTreeSet<String>,
    player_main_records: usize,
    player_main_head_100: usize,
    player_main_v5: usize,
    player_main_v8: usize,
    player_main_levels: BTreeSet<u8>,
    /// How many player databases decode at all.
    player_dbs: usize,
}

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
            collect(&path, out, depth.saturating_add(1));
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("sav"))
        {
            out.push(path);
        }
    }
}

/// Walk the population once and measure everything.
fn measure() -> Option<Summary> {
    let root = wide_root()?;
    let mut paths = Vec::new();
    collect(&root, &mut paths, 0);
    paths.sort();
    let mut summary = Summary {
        files: paths.len(),
        ..Summary::default()
    };
    for path in &paths {
        let bytes = std::fs::read(path).expect("read");
        let save = SaveFile::parse(&bytes).expect("parse");
        let census = save.variables();
        summary.total += census.total();
        summary.known += census.known();
        summary.unknown += census.unknown();
        for group in census.groups() {
            let entry = summary
                .groups
                .entry((group.role, group.chunk_id))
                .or_default();
            entry.variables += group.variables;
            entry.unknown += group.unknown;
            entry.decoded_bytes += group.decoded_bytes;
        }
        for variable in &census.variables {
            if variable.depth != SaveDepth::File || variable.base_id != 0x24 {
                continue;
            }
            summary.containers += 1;
            match variable.semantics {
                VariableSemantics::MapContainer => summary.map_containers += 1,
                VariableSemantics::PlayerDbContainer => summary.player_db_containers += 1,
                _ => {}
            }
        }
        measure_map_container(&save, &mut summary);
        measure_player_db(&save, &mut summary);
    }
    Some(summary)
}

/// The map container: the `0x34` region tree and its agreement with the lane.
fn measure_map_container(save: &SaveFile, summary: &mut Summary) {
    for view in save.gd_map_views() {
        let Some(chunk) = save
            .chunks
            .iter()
            .find(|c| c.id == view.chunk_id && c.base_id == 0x24)
        else {
            continue;
        };
        let Some(at) = nested_container_offset(&chunk.payload) else {
            continue;
        };
        let Some(inner) = chunk.payload.get(at..) else {
            continue;
        };
        let Ok(container) = ChunkFile::parse(inner) else {
            continue;
        };
        let Some(lane) = view.lane.as_ref() else {
            continue;
        };
        let Some(index) = container
            .chunks()
            .iter()
            .position(|d| d.base_id() == 0x0034)
        else {
            continue;
        };
        let Ok(payload) = container.payload_at(index, inner) else {
            continue;
        };
        let Ok(tree) = GdOffsetsLane::decode(&payload) else {
            continue;
        };
        summary.offsets_lanes += 1;
        summary.offsets_containers += 1;
        summary.offsets_records += tree.records.len();
        if tree.closes_exactly() {
            summary.offsets_closed += 1;
        }
        summary.offsets_power_of_two += tree.power_of_two_sizes();
        summary.offsets_zero_size += tree.records.iter().filter(|r| r.node_size == 0).count();
        let record_count = tree.records.len() as u32;
        for record in &tree.records {
            for child in record.children {
                if child >= record_count {
                    summary.offsets_child_out_of_range += 1;
                }
            }
            if record.adjacency.len() as u32 >= record_count && record_count > 0 {
                summary.offsets_adjacency_out_of_range += 1;
            }
            if record.node_size > 2 {
                continue;
            }
            let x = usize::from(record.tile_x);
            let y = usize::from(record.tile_y);
            let Some(cell) = lane.record(x, y) else {
                summary.offsets_tile_out_of_range += 1;
                continue;
            };
            if record.sector <= 1 {
                continue;
            }
            summary.offsets_leaf_checked += 1;
            if cell.sector() == record.sector {
                summary.offsets_leaf_agree += 1;
            }
            // The control: the same record read one byte off the sector field.
            let wrong_at = record.at + GD_OFFSETS_SECTOR_OFFSET + 1;
            let wrong = payload
                .get(wrong_at..wrong_at.saturating_add(2))
                .and_then(|b| <[u8; 2]>::try_from(b).ok())
                .map(u16::from_le_bytes)
                .unwrap_or(0);
            if cell.sector() == wrong {
                summary.offsets_leaf_wrong_agree += 1;
            }
        }
    }
}

/// The player database: the player record and the script-variable table.
fn measure_player_db(save: &SaveFile, summary: &mut Summary) {
    let Some(db) = save.player_db() else {
        return;
    };
    summary.player_dbs += 1;
    if let Some(hero) = db.player_main.as_ref() {
        summary.player_main_records += 1;
        if hero.word_0 == 100 {
            summary.player_main_head_100 += 1;
        }
        summary.player_main_levels.insert(hero.level);
    }
    match db.player_main_bytes {
        Some(210) => summary.player_main_v5 += 1,
        Some(212) => summary.player_main_v8 += 1,
        _ => {}
    }
    if let Some(table) = db.script_vars.as_ref() {
        summary.script_var_tables += 1;
        summary.script_var_rows += table.row_count();
        for row in &table.rows {
            summary.script_var_names.insert(row.name.clone());
        }
    }
}

/// The one walk, shared by every test.
fn summary() -> Option<&'static Summary> {
    static SUMMARY: OnceLock<Option<Summary>> = OnceLock::new();
    SUMMARY.get_or_init(measure).as_ref()
}

/// Skip with a printed reason when the population is absent.
macro_rules! needs_population {
    () => {
        match summary() {
            Some(s) => s,
            None => {
                println!(
                    "skip: SPELLFORCE_WIDE_SAVES absent and the retail backup is not on this machine"
                );
                return;
            }
        }
    };
}

#[test]
fn the_unknowns_are_ranked_by_container_role_and_chunk() {
    let s = needs_population!();
    assert_eq!(s.files, 89, "the wide retail population is 89 files");
    assert_eq!(s.total, TOTAL_VARIABLES, "the variable total must not move");
    assert_eq!(s.known + s.unknown, s.total, "known + unknown == total");
    assert_eq!(
        s.unknown, UNKNOWN_AFTER,
        "the unknown count after this wave"
    );

    // The ranking, by role: the map container holds the bulk of the unknowns.
    let mut by_role: BTreeMap<VariableGroupRole, (usize, usize)> = BTreeMap::new();
    for (role, _) in s.groups.keys() {
        by_role.entry(*role).or_default();
    }
    for ((role, _), stat) in &s.groups {
        let entry = by_role.entry(*role).or_default();
        entry.0 += stat.variables;
        entry.1 += stat.unknown;
    }
    assert_eq!(
        by_role.get(&VariableGroupRole::Map).copied(),
        Some((30_739, 25_277)),
        "the map container holds the bulk of the unknowns (wave AN promoted 683 `0x0FA2` and \
         wave AO promoted 681 `0x1770`)"
    );
    assert_eq!(
        by_role.get(&VariableGroupRole::PlayerDb).copied(),
        Some((3_568, 2_238)),
        "the player database is the second group"
    );
    assert_eq!(
        by_role.get(&VariableGroupRole::File).copied(),
        Some((923, 0)),
        "the file's own chunks are all interpreted"
    );
    let role_total: usize = by_role.values().map(|(v, _)| v).sum();
    assert_eq!(
        role_total, TOTAL_VARIABLES,
        "the roles partition the variables"
    );
    let role_unknown: usize = by_role.values().map(|(_, u)| u).sum();
    assert_eq!(
        role_unknown, UNKNOWN_AFTER,
        "the roles partition the unknowns"
    );

    // The containers: 683 map containers and 70 player databases, 753 in all.
    assert_eq!(s.containers, 753, "every `0x24` chunk is a container");
    assert_eq!(s.map_containers, 683);
    assert_eq!(s.player_db_containers, 70);

    // The biggest group inside the map container by bytes is the `0x34` region tree, which
    // this wave labels; `0x0FA2` (wave AN's container-level view) is the biggest group of all.
    let map = |id: u32| -> GroupStat {
        s.groups
            .get(&(VariableGroupRole::Map, id))
            .copied()
            .unwrap_or_default()
    };
    assert_eq!(
        map(0x0034).variables,
        683,
        "the region tree is in every map container"
    );
    assert_eq!(map(0x0034).unknown, 0, "the region tree is labelled");
    assert_eq!(
        map(0x0fa2).variables,
        683,
        "the fog overlay is in every map container"
    );
    assert_eq!(
        map(0x0fa2).unknown,
        0,
        "`0x0FA2` is promoted to the container-level `Unexplored` label (wave AN)"
    );
    assert!(
        map(0x0fa2).decoded_bytes > map(0x0034).decoded_bytes,
        "`0x0FA2` holds more bytes than the region tree: it is the biggest group"
    );
    assert!(map(0x0013).unknown == 0, "the quest chunk is labelled");
    assert!(
        map(0x0001001a).unknown == 0,
        "the sector allocator is labelled"
    );
    assert!(
        map(0x0010).unknown == 0,
        "the unit-record stream was already labelled"
    );
    assert!(
        map(0x001a).unknown == 0,
        "the main lane was already labelled"
    );
}

#[test]
fn the_region_tree_closes_on_every_map_container() {
    let s = needs_population!();
    assert_eq!(
        s.offsets_lanes, 683,
        "every map container holds a region tree"
    );
    assert_eq!(
        s.offsets_closed, 683,
        "every region tree uses every byte of its payload"
    );
    assert_eq!(s.offsets_containers, 683);
    assert_eq!(
        s.offsets_records, 36_743_199,
        "the number of nodes across the population"
    );
    assert_eq!(
        s.offsets_power_of_two + s.offsets_zero_size,
        s.offsets_records,
        "every node size is a power of two (the degenerate nodes read 0)"
    );
    assert_eq!(s.offsets_zero_size, 897_768, "the degenerate nodes");
    assert_eq!(
        s.offsets_child_out_of_range, 0,
        "every child id is below the record count"
    );
    assert_eq!(
        s.offsets_adjacency_out_of_range, 0,
        "every adjacency list is shorter than the record count"
    );
    assert_eq!(
        s.offsets_tile_out_of_range, 0,
        "every node's tile is inside the map's grid"
    );
}

#[test]
fn the_region_tree_sector_agrees_with_the_lane_and_a_wrong_offset_does_not() {
    let s = needs_population!();
    assert!(
        s.offsets_leaf_checked > 200_000,
        "the population must exercise the check: {} records",
        s.offsets_leaf_checked
    );
    let agree = s.offsets_leaf_agree as f64 / s.offsets_leaf_checked as f64;
    assert!(
        agree >= 0.999,
        "the node's sector must equal the lane cell's own sector: {agree} over {} records",
        s.offsets_leaf_checked
    );
    // The teeth: the same records, read one byte off the sector field, must not agree.
    let wrong = s.offsets_leaf_wrong_agree as f64 / s.offsets_leaf_checked as f64;
    assert!(
        wrong <= 0.05,
        "a planted wrong offset must fail: {wrong} of {} records still agreed",
        s.offsets_leaf_checked
    );
    println!(
        "region tree: {} nodes over {} containers, all closed; sector agrees {}/{} = {:.5}; \
         one byte off agrees {}/{} = {:.5}",
        s.offsets_records,
        s.offsets_containers,
        s.offsets_leaf_agree,
        s.offsets_leaf_checked,
        agree,
        s.offsets_leaf_wrong_agree,
        s.offsets_leaf_checked,
        wrong
    );
}

#[test]
fn the_player_database_carries_the_player_record_and_the_script_variables() {
    let s = needs_population!();
    assert_eq!(s.player_dbs, 70, "every player database decodes");
    assert_eq!(
        s.player_main_records, 69,
        "69 of the 70 player databases carry a player record; the 70th's `0x07D0` chunk is \
         empty"
    );
    assert_eq!(
        s.player_main_head_100, 69,
        "the player record's head word is 100 in every sample"
    );
    assert!(
        s.player_main_levels.len() > 1,
        "the player record's level is not a constant: {:?}",
        s.player_main_levels
    );
    assert!(
        s.player_main_levels.iter().all(|l| *l > 0 && *l < 100),
        "the player record's level is a plausible level: {:?}",
        s.player_main_levels
    );
    assert_eq!(
        s.player_main_v5 + s.player_main_v8,
        69,
        "every player record is the v5 (210 B) or the v8 (212 B) form"
    );
    println!(
        "player record: {} v5 (210 B), {} v8 (212 B), levels {:?}",
        s.player_main_v5, s.player_main_v8, s.player_main_levels
    );
    assert_eq!(
        s.script_var_tables, 70,
        "every player database carries the script-variable table"
    );
    assert_eq!(
        s.script_var_rows, 266_304,
        "the number of script-variable rows"
    );
    assert!(
        s.script_var_names.len() > 1_000,
        "the script variables carry the game's own names: {} distinct",
        s.script_var_names.len()
    );
    assert!(
        s.script_var_names.iter().all(|n| !n.is_empty()),
        "no script-variable name is empty"
    );
}

#[test]
fn the_unknown_count_falls_by_exactly_the_number_labelled() {
    let s = needs_population!();
    // The control: nothing was silently lost. The total is the same 35,230 variables, and
    // the unknowns are exactly the old ones minus the ones this wave named.
    assert_eq!(s.total, TOTAL_VARIABLES, "no variable was dropped");
    assert_eq!(
        s.known + s.unknown,
        s.total,
        "every variable is one or the other"
    );
    assert_eq!(s.unknown, UNKNOWN_AFTER);
    assert_eq!(
        UNKNOWN_BEFORE - s.unknown,
        LABELLED,
        "the unknowns fell by exactly the number of variables this wave labelled"
    );
    assert_eq!(
        LABELLED, 4_673,
        "wave AK labelled 3,309; wave AN promoted 683 `0x0FA2` variables; wave AO promoted \
         681 `0x1770` tables"
    );
    // And the labelled ones are named, not blank:
    let named = s
        .groups
        .values()
        .map(|g| g.variables - g.unknown)
        .sum::<usize>();
    assert_eq!(
        named, s.known,
        "the named variables are the interpreted ones"
    );
    assert!(
        s.groups.values().any(|g| g.unknown > 0),
        "the census must still carry unknowns: this wave labels, it does not claim to know"
    );
    println!(
        "population: {} files, {} variables, {} interpreted, {} unknown (was {}), {} labelled",
        s.files, s.total, s.known, s.unknown, UNKNOWN_BEFORE, LABELLED
    );
}
