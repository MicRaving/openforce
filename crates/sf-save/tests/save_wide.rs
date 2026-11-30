// SPDX-License-Identifier: GPL-3.0-or-later
//! The save contract over the **wide retail population** (`docs/DECISIONS.md` D21b, D21c).
//!
//! Population: the `sfreslo` retail backup (`real_profile_backup\SAVE`, read-only, cited at
//! revision `699eb833`) — 70 map saves with a `0x2F`, of which **three** state
//! `gdX = gdY = 0` and store no display export, and 19 char saves. This is the population the
//! GD lane and unit-record waves measured; the crate's own corpus
//! (`%SPELLFORCE_INSTALL%\save`) holds two map saves and cannot see the three.
//!
//! Every test **skips with a printed reason** when the tree is absent (`AGENTS.md`, rule "Never commit game data"):
//! `%SPELLFORCE_WIDE_SAVES%` first, then the in-tree relative path, then this machine's
//! absolute one. Nothing is fetched, copied or written into the tree.
//!
//! What the tests are for:
//!
//! * **D21b** — the three `gdX = gdY = 0` saves load, and the adjusted path (two zero words and
//!   no block) survives a write/read cycle. The pre-D21b policy still refuses them
//!   ([`save_reader::an_empty_display_export_is_a_captured_no_frame_not_a_zero_block`] is the
//!   synthetic half, with a 64×64 control).
//! * **D21c** — every variable of the three files is enumerated and the count is asserted; the
//!   variables whose semantics this crate does not interpret are counted, not dropped.
//! * **Round trip** — parse → write → parse is stable, and `reseal` is byte-identical.
//! * **Teeth** — a truncated copy of a wide file is still refused, with the length named: D21c
//!   is about width, not corruption.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};

use sf_save::census::census;
use sf_save::mapinfo::{EquipmentEdit, GdGrid};
use sf_save::variables::VariableSemantics;
use sf_save::{SaveFile, SaveKind};

/// The three files D21b and D21c are about, with the variable counts this crate yields.
///
/// The counts are **chunk occurrences in the file's whole container tree** — the definition in
/// `crates/sf-save/src/variables.rs` — measured on 2026-10-20 and asserted here so a walk that
/// silently drops a chunk fails instead of reporting a smaller, happier number.
struct WideFile {
    /// Path relative to the population root.
    rel: &'static [&'static str],
    /// Variables: file chunks + every chunk of every confirmed nested container.
    variables: usize,
    /// Variables whose semantics this crate interprets.
    known: usize,
    /// Variables parsed and carried but not interpreted.
    unknown: usize,
    /// `0x24`-family chunks holding a confirmed nested container.
    containers: usize,
    /// Each container's role, in file order.
    roles: &'static [VariableSemantics],
    /// The `InventoryEquip` record count, `None` when no container decodes one.
    inventory_records: Option<usize>,
}

const WIDE_FILES: &[WideFile] = &[
    WideFile {
        // A save with no campaign path and no level name at all; its `0x24` container is a
        // player DB, so it has no map container and no GD lane.
        rel: &["Fallen Hero~.sav"],
        variables: 55,
        // The interpreted share moved in wave AK (`evidence/wave-ak-05-variables.md`): the
        // player database's named chunks — the player record `0x07D0`, the spell inventory
        // `0x07D8`, the spell book `0x07D9`, the per-character equipment `0x07DA` and
        // spell memory `0x07DB` (six slots each), the script variables `0x07F5`, the
        // merchants `0x07F9` and their goods `0x07FA` — are now named. The **total** is
        // unchanged: a variable was labelled, not dropped.
        known: 23,
        unknown: 32,
        containers: 1,
        roles: &[VariableSemantics::PlayerDbContainer],
        inventory_records: Some(0),
    },
    WideFile {
        // Campaign 1 autosave: the **map** container is in slot 0 and the player DB in slot 1 —
        // the opposite of the crate's own campaign save, which is why the role is decided on
        // the container's chunk ids rather than on the slot. Wave AN promoted its one
        // `0x0FA2` from `unknown` to the container-level `Unexplored` view (30 → 31 known);
        // wave AO promoted its one `0x1770` to `GdStateMachines` (31 → 32 known).
        rel: &["MicRaving~AUTOSAVE.sav"],
        variables: 101,
        known: 32,
        unknown: 69,
        containers: 2,
        roles: &[
            VariableSemantics::MapContainer,
            VariableSemantics::PlayerDbContainer,
        ],
        inventory_records: Some(303),
    },
    WideFile {
        // Campaign 3 autosave: DB in slot 0, map in slot 1. Wave AN promoted its one `0x0FA2`
        // (29 → 30 known); wave AO promoted its one `0x1770` (30 → 31 known).
        rel: &["CAMPAIGN3", "Test~AUTOSAVE.sav"],
        variables: 100,
        known: 31,
        unknown: 69,
        containers: 2,
        roles: &[
            VariableSemantics::PlayerDbContainer,
            VariableSemantics::MapContainer,
        ],
        inventory_records: Some(1),
    },
];

/// `%SPELLFORCE_WIDE_SAVES%`, then the in-tree retail backup, then this machine's copy of it.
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

/// One wide file's bytes, or a printed skip.
fn wide_bytes(root: &Path, file: &WideFile) -> Option<Vec<u8>> {
    let mut path = root.to_path_buf();
    for part in file.rel {
        path.push(part);
    }
    match std::fs::read(&path) {
        Ok(bytes) => Some(bytes),
        Err(e) => {
            println!(
                "skip: {} is not readable in this population: {e}",
                path.display()
            );
            None
        }
    }
}

macro_rules! needs_wide {
    () => {
        match wide_root() {
            Some(p) => p,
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
fn the_three_empty_display_export_saves_load_and_round_trip_byte_identically() {
    let root = needs_wide!();
    let mut checked = 0usize;
    for file in WIDE_FILES {
        let Some(bytes) = wide_bytes(&root, file) else {
            continue;
        };
        let save = SaveFile::parse(&bytes).unwrap_or_else(|e| {
            panic!(
                "{}: a retail save must load (D21b): {e}",
                file.rel.join("/")
            )
        });
        assert_eq!(save.kind, SaveKind::Map, "{}", file.rel.join("/"));
        let info = save.map_info().expect("the save-info view");
        assert_eq!((info.gd_x, info.gd_y), (0, 0), "{}", file.rel.join("/"));
        assert_eq!(info.gd_grid, GdGrid::Empty, "{}", file.rel.join("/"));
        assert_eq!(
            info.gd_state_at,
            info.payload_len(),
            "{}: the adjusted path ends at the two grid words",
            file.rel.join("/")
        );
        assert!(
            save.gd_state_view().is_none(),
            "{}: no block is no frame, not a zero block",
            file.rel.join("/")
        );
        assert!(
            save.display_export().expect("an export view").is_empty(),
            "{}",
            file.rel.join("/")
        );

        // Tier 3 of D13: nothing was rewritten on the way through.
        assert!(
            save.coverage_is_exact(),
            "{}: the partition still tiles every payload",
            file.rel.join("/")
        );
        let resealed = save.reseal().expect("reseal");
        assert_eq!(
            resealed,
            bytes,
            "{}: reseal is byte-identical",
            file.rel.join("/")
        );

        // Parse -> write -> parse. The equipment array is a `u16` inside the same chunk, so a
        // length-preserving edit is the strongest probe: the grid words and the empty tail sit
        // two words away from it and must stay.
        let edit = EquipmentEdit {
            slot: 3,
            item_id: 4242,
        };
        let written = save
            .write_with_equipment_item(&edit)
            .unwrap_or_else(|e| panic!("{}: the write fails: {e}", file.rel.join("/")));
        assert_eq!(
            written.len(),
            bytes.len(),
            "{}: a u16 edit keeps the file length",
            file.rel.join("/")
        );
        let after = SaveFile::parse(&written)
            .unwrap_or_else(|e| panic!("{}: the written save re-reads: {e}", file.rel.join("/")));
        let info_after = after.map_info().expect("the save-info view survives");
        assert_eq!((info_after.gd_x, info_after.gd_y), (0, 0));
        assert_eq!(info_after.gd_grid, GdGrid::Empty);
        assert_eq!(info_after.equipment_slot(3), Some(4242), "the edit landed");
        assert_eq!(
            after.reseal().expect("reseal"),
            written,
            "the written file is stable"
        );

        // The only bytes that changed are the two the edit names, in the decoded `0x2F`.
        let before_chunk = save.chunk(0x2F, 0).expect("the save-info chunk");
        let after_chunk = after.chunk(0x2F, 0).expect("the save-info chunk");
        assert_eq!(before_chunk.payload.len(), after_chunk.payload.len());
        let (at, len) = edit.touched(info.equipment_at);
        let mut diffs: Vec<usize> = Vec::new();
        for (i, (a, b)) in before_chunk
            .payload
            .iter()
            .zip(after_chunk.payload.iter())
            .enumerate()
        {
            if a != b {
                diffs.push(i);
            }
        }
        assert!(!diffs.is_empty(), "the edit must change something");
        assert!(
            diffs.iter().all(|i| *i >= at && *i < at + len),
            "every changed byte is inside the edited slot [{at}..{}): {diffs:?}",
            at + len
        );
        checked += 1;
    }
    assert!(
        checked > 0,
        "no wide file was inspected: the test would be vacuous"
    );
}

#[test]
fn every_variable_of_the_three_wide_files_is_enumerated() {
    let root = needs_wide!();
    let mut checked = 0usize;
    for file in WIDE_FILES {
        let Some(bytes) = wide_bytes(&root, file) else {
            continue;
        };
        let name = file.rel.join("/");
        let save = SaveFile::parse(&bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
        let census = save.variables();
        assert_eq!(census.total(), file.variables, "{name}: variables");
        assert_eq!(census.known(), file.known, "{name}: interpreted variables");
        assert_eq!(
            census.unknown(),
            file.unknown,
            "{name}: unknown-semantics variables"
        );
        assert_eq!(
            census.known() + census.unknown(),
            census.total(),
            "{name}: every variable is either interpreted or labelled unknown"
        );
        assert_eq!(census.containers, file.containers, "{name}: containers");
        assert_eq!(
            census.unparsed_containers, 0,
            "{name}: a container the walk cannot descend into would be a refused variable"
        );
        assert_eq!(
            census.undecoded(),
            0,
            "{name}: every payload decoded (a short stream is corruption, not width)"
        );
        let roles: Vec<VariableSemantics> = census
            .containers_by_role()
            .into_iter()
            .map(|(role, _)| role)
            .collect();
        assert_eq!(roles, file.roles, "{name}: container roles, in file order");
        // The census must cover both depths: a file whose containers were counted but whose
        // inner chunks were not would pass a `total` check by coincidence only.
        assert!(
            census
                .variables
                .iter()
                .any(|v| v.depth == sf_save::SaveDepth::Container),
            "{name}: the nested chunks are enumerated"
        );
        // Every row is a real descriptor: its id word is its own base and slot halves.
        assert!(
            census
                .variables
                .iter()
                .all(|v| v.chunk_id == (u32::from(v.slot) << 16) | u32::from(v.base_id)),
            "{name}: every variable carries a descriptor id word"
        );

        // The player DB is found by content, in whichever slot it sits.
        match file.inventory_records {
            Some(expected) => {
                let db = save
                    .player_db()
                    .unwrap_or_else(|| panic!("{name}: the DB container decodes"));
                assert_eq!(
                    db.record_count(),
                    expected,
                    "{name}: InventoryEquip records"
                );
                let role = census
                    .variables
                    .iter()
                    .find(|v| v.chunk_id == db.outer_chunk_id)
                    .map(|v| v.semantics)
                    .expect("the container row is in the census");
                assert_eq!(role, VariableSemantics::PlayerDbContainer, "{name}");
            }
            None => assert!(save.player_db().is_none(), "{name}: no decodable DB"),
        }
        checked += 1;
    }
    assert!(
        checked > 0,
        "no wide file was inspected: the test would be vacuous"
    );
}

#[test]
fn the_variable_census_is_a_walk_not_a_constant() {
    // Negative control for the counts above: take one wide save, drop one inner chunk from a
    // copy of its container, and the census must yield exactly one fewer variable. A constant
    // or a name-keyed table would not notice.
    let root = needs_wide!();
    let file = &WIDE_FILES[0];
    let Some(bytes) = wide_bytes(&root, file) else {
        println!("skip: {} absent", file.rel.join("/"));
        return;
    };
    let save = SaveFile::parse(&bytes).expect("the save loads");
    let whole = save.variables();
    assert_eq!(whole.total(), file.variables);

    // Rebuild the file with the first `0x24` container's payload truncated by one chunk:
    // drop the last inner descriptor+payload and re-emit the container container.
    let outer_index = save
        .chunks
        .iter()
        .position(|c| c.base_id == 0x24)
        .expect("a container");
    let outer = &save.chunks[outer_index];
    let nested_at = sf_io::chunkfile::nested_container_offset(&outer.payload).expect("a container");
    let inner = &outer.payload[nested_at..];
    let container = sf_io::chunkfile::ChunkFile::parse(inner).expect("the inner container");
    let keep = container.len().saturating_sub(1);
    assert!(keep > 0, "the container must hold chunks to drop one");
    let mut stored: Vec<Vec<u8>> = Vec::with_capacity(keep);
    for index in 0..keep {
        let descriptor = container.descriptor(index).expect("a descriptor");
        stored.push(
            container
                .stored_payload(descriptor, inner)
                .expect("the stored payload"),
        );
    }
    let rewritten = container.write(&stored);
    let shorter = sf_io::chunkfile::ChunkFile::parse(&rewritten).expect("the shorter container");
    assert_eq!(shorter.len(), keep, "the control dropped exactly one chunk");
    let mut new_outer = outer.payload[..nested_at].to_vec();
    new_outer.extend_from_slice(&rewritten);
    let mut outer_container =
        sf_io::chunkfile::ChunkFile::parse(&bytes).expect("the file container");
    let stored_outer = outer_container
        .set_payload(outer_index, &new_outer)
        .expect("the outer chunk re-encodes");
    let mut all: Vec<Vec<u8>> = Vec::with_capacity(save.chunks.len());
    for index in 0..save.chunks.len() {
        if index == outer_index {
            all.push(stored_outer.clone());
        } else {
            all.push(
                save.stored_payload(index)
                    .expect("a stored payload")
                    .to_vec(),
            );
        }
    }
    let mutated = outer_container.write(&all);
    let mutated_save = SaveFile::parse(&mutated).expect("the mutated file still loads");
    let fewer = mutated_save.variables();
    assert_eq!(
        fewer.total(),
        whole.total() - 1,
        "dropping one inner chunk drops exactly one variable"
    );
    assert_eq!(
        fewer.unparsed_containers, 0,
        "the container still parses; only one variable is gone"
    );
    // ... and the untouched copy still yields the full count: the control isolates the drop.
    assert_eq!(
        SaveFile::parse(&bytes).expect("reload").variables().total(),
        whole.total()
    );
}

#[test]
fn a_truncated_wide_file_is_refused_with_the_length_named() {
    let root = needs_wide!();
    let file = &WIDE_FILES[2];
    let Some(bytes) = wide_bytes(&root, file) else {
        println!("skip: {} absent", file.rel.join("/"));
        return;
    };
    let name = file.rel.join("/");
    // The control: the complete file loads. D21c is about width, and width is not a refusal.
    SaveFile::parse(&bytes).unwrap_or_else(|e| panic!("{name}: the complete file loads: {e}"));

    // One byte short: the last chunk's payload is a byte shorter than its descriptor declares,
    // and the refusal names the chunk and both numbers.
    let truncated = bytes[..bytes.len() - 1].to_vec();
    let err = SaveFile::parse(&truncated)
        .expect_err("a file that stops inside the last payload is corruption");
    let text = err.to_string();
    assert!(
        text.contains("0x00010024"),
        "{name}: the refusal names the chunk it stopped in: {text}"
    );
    assert!(
        text.contains("declares 1050260 payload bytes"),
        "{name}: the refusal names the declared length: {text}"
    );
    assert!(
        !text.contains("GD grid"),
        "{name}: the refusal is not the grid contract: {text}"
    );

    // And the adjusted path is not a corruption hatch: an empty frame with a block behind it is
    // refused by length (the synthetic half is in `save_reader`), so a truncated `0x2F` cannot
    // pass as "no frame".
    let save = SaveFile::parse(&bytes).expect("the complete file loads");
    let info = save.map_info().expect("the save-info view");
    assert_eq!(info.gd_grid, GdGrid::Empty);
    assert_eq!(info.gd_state_at, info.payload_len());
}

#[test]
fn the_wider_population_reports_its_parsed_saves_and_variables() {
    let root = needs_wide!();
    let report = census(&root).expect("the census walk completes");
    println!(
        "wide population: {} files walked, {} distinct, {} parsed, {} map, {} char, {} unknown, \
         {} resealed identical, {} variables ({} unknown), {} containers ({} unparsed), {} with a \
         frame, {} without",
        report.files_walked(),
        report.distinct_images(),
        report.ok(),
        report.map_saves(),
        report.char_saves(),
        report.unknown(),
        report.reseal_identical(),
        report.variables_total(),
        report.unknown_variables_total(),
        report.files.iter().map(|f| f.containers).sum::<usize>(),
        report.unparsed_containers_total(),
        report.files_with_a_frame(),
        report.files_without_a_frame(),
    );
    assert!(
        report.failures.is_empty(),
        "failures: {:?}",
        report.failures
    );
    assert_eq!(
        report.ok(),
        report.files_walked(),
        "every file in the population parses (D21c)"
    );
    assert_eq!(
        report.reseal_identical(),
        report.files_walked(),
        "every file re-seals byte-identically (D13 tier 3)"
    );
    // The D21b population, measured: exactly the three files that state `gdX = gdY = 0`.
    assert_eq!(report.files_without_a_frame(), 3);
    assert_eq!(report.files_with_a_frame(), 67);
    assert_eq!(
        report.files_without_a_frame() + report.files_with_a_frame(),
        report.map_saves(),
        "every map save declares one of the two legal encodings"
    );
    assert_eq!(
        report.unparsed_containers_total(),
        0,
        "no container is left unread"
    );

    // Every variable of the three files is inside these totals, and none is dropped: the
    // per-file counts sum to a number the population total must contain.
    let three: usize = WIDE_FILES.iter().map(|f| f.variables).sum();
    assert!(
        report.variables_total() > three,
        "the population's variable total ({}) exceeds the three files' {three}",
        report.variables_total()
    );
}
