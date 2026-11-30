// SPDX-License-Identifier: GPL-3.0-or-later
//! Wave AO: the `0x1770` GD state-machine table's record layout, closed over the corpus.
//!
//! Population: the `sfreslo` retail backup (`real_profile_backup\SAVE`, read-only, cited at
//! revision `699eb833`) — **89 files**, 70 map saves and 19 char saves — plus the crate's own
//! corpus (`%SPELLFORCE_INSTALL%\save`) for the parse-only half. Every test **skips with a
//! printed reason** when the tree is absent (`AGENTS.md`, rule "Never commit game data").
//!
//! The claims this file makes checkable:
//!
//! * **Closure** — a version-13 `0x1770` payload decodes **to exactly its last byte**, on
//!   every one of the 681 version-13 chunks of the population, and the typed view re-encodes
//!   byte-identically. That is the test the old `0x07F5` reading failed.
//! * **The two version-7 chunks are refused by name**, not silently reported as parsed.
//! * **Teeth** — a payload shifted by one byte, a corrupted count and a corrupted string
//!   length each fail; a truncated payload is refused with the chunk named.
//! * **The census moves honestly** — 681 variables move from `unknown` to
//!   `GdStateMachines`, the two version-7 chunks stay `unknown`, and the total stays 35,230.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};

use sf_io::chunkfile::{nested_container_offset, ChunkFile};
use sf_save::census::census;
use sf_save::gdstates::{
    GdStateMachineTable, GD_STATE_MACHINES_CHUNK_ID, GD_STATE_MACHINES_VERSION,
};
use sf_save::variables::VariableSemantics;
use sf_save::{SaveDepth, SaveFile};

/// The wide population's shape, measured by wave AL and re-measured here.
const WIDE_FILES: usize = 89;
const WIDE_STATE_CHUNKS: usize = 683;
const WIDE_V13_CHUNKS: usize = 681;
const WIDE_V7_CHUNKS: usize = 2;

/// The census after this wave: 681 promoted, 2 version-7 chunks left `unknown`.
const TOTAL_VARIABLES: usize = 35_230;
const UNKNOWN_BEFORE: usize = 28_196;
const KNOWN_BEFORE: usize = 7_034;
const PROMOTED: usize = 681;
const UNKNOWN_AFTER: usize = UNKNOWN_BEFORE - PROMOTED;
const KNOWN_AFTER: usize = KNOWN_BEFORE + PROMOTED;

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

/// Every `.sav` under `root`, recursively, in a deterministic order.
fn saves(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut here: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        here.sort();
        for path in here {
            if path.is_dir() {
                stack.push(path);
            } else if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("sav"))
            {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// One `0x1770` chunk of a map container: its version and its decoded payload.
fn state_payload(save: &SaveFile, chunk_id: u32) -> Option<(u16, Vec<u8>)> {
    let chunk = save
        .chunks
        .iter()
        .find(|c| c.id == chunk_id && c.base_id == 0x24)?;
    let at = nested_container_offset(&chunk.payload)?;
    let inner = chunk.payload.get(at..)?;
    let container = ChunkFile::parse(inner).ok()?;
    let index = container
        .chunks()
        .iter()
        .position(|d| d.base_id() == GD_STATE_MACHINES_CHUNK_ID)?;
    let version = container.chunks().get(index)?.version;
    let payload = container.payload_at(index, inner).ok()?;
    Some((version, payload))
}

#[test]
fn the_state_machine_table_closes_on_every_version_13_container() {
    let root = needs_wide!();
    let mut files = 0usize;
    let mut chunks = 0usize;
    let mut decoded = 0usize;
    let mut refused_v7 = 0usize;
    let mut other_failures: Vec<String> = Vec::new();
    let mut entries = 0usize;
    let mut states = 0usize;
    let mut transitions = 0usize;
    let mut conditions = 0usize;
    let mut actions = 0usize;
    let mut bytes = 0usize;
    let mut names = 0usize;
    let mut reencoded = 0usize;

    for path in saves(&root) {
        files += 1;
        let Ok(bytes_in) = std::fs::read(&path) else {
            continue;
        };
        let Ok(save) = SaveFile::parse(&bytes_in) else {
            other_failures.push(format!("{}: the save does not parse", path.display()));
            continue;
        };
        let name = path.display().to_string();
        for chunk in save.chunks.iter().filter(|c| c.base_id == 0x24) {
            let Some((version, payload)) = state_payload(&save, chunk.id) else {
                continue;
            };
            chunks += 1;
            bytes += payload.len();
            match GdStateMachineTable::decode(&payload, version) {
                Ok(table) => {
                    decoded += 1;
                    entries += table.entry_count();
                    states += table.state_count();
                    transitions += table.transition_count();
                    conditions += table.condition_count();
                    actions += table.action_count();
                    names += table.text_count();
                    if table.encode() == payload {
                        reencoded += 1;
                    } else {
                        other_failures.push(format!(
                            "{name}: a decoded table at {} does not re-encode identically",
                            chunk.id
                        ));
                    }
                }
                Err(error) => {
                    let text = error.to_string();
                    if version == 7 && text.contains("chunk version 7") {
                        refused_v7 += 1;
                    } else {
                        other_failures.push(format!(
                            "{name}: chunk {:#010x} version {version} did not close: {text}",
                            chunk.id
                        ));
                    }
                }
            }
        }
    }

    println!(
        "state machines: {files} files, {chunks} chunks, {decoded} closed at their last byte, \
         {refused_v7} refused as version 7, {bytes} bytes, {entries} entries, {states} states, \
         {transitions} transitions, {conditions} conditions, {actions} actions, {names} \
         `wstr` strings, {reencoded} re-encoded byte-identically"
    );
    if !other_failures.is_empty() {
        println!(
            "first failures: {:?}",
            &other_failures[..other_failures.len().min(3)]
        );
    }
    assert_eq!(
        files, WIDE_FILES,
        "the wide population holds {WIDE_FILES} files"
    );
    assert_eq!(
        chunks, WIDE_STATE_CHUNKS,
        "every map container carries one `0x1770`"
    );
    assert_eq!(
        decoded, WIDE_V13_CHUNKS,
        "the version-13 layout closes on {WIDE_V13_CHUNKS} of {WIDE_STATE_CHUNKS} containers"
    );
    assert_eq!(
        refused_v7, WIDE_V7_CHUNKS,
        "the two version-7 chunks are refused by version, not claimed"
    );
    assert_eq!(
        decoded + refused_v7,
        chunks,
        "every chunk is either decoded to its last byte or refused by name"
    );
    assert_eq!(
        reencoded, decoded,
        "every decoded table re-encodes byte-identically"
    );
    assert!(
        other_failures.is_empty(),
        "no other container failed, by name: {other_failures:?}"
    );
    assert!(
        entries > 0 && states > entries && transitions > 0 && conditions > 0 && actions > 0,
        "the typed view is not empty"
    );
}

#[test]
fn a_planted_wrong_field_offset_is_refused() {
    let root = needs_wide!();
    let mut payload = None;
    for path in saves(&root) {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let Ok(save) = SaveFile::parse(&bytes) else {
            continue;
        };
        for chunk in save.chunks.iter().filter(|c| c.base_id == 0x24) {
            if let Some((version, bytes)) = state_payload(&save, chunk.id) {
                if version == GD_STATE_MACHINES_VERSION {
                    payload = Some(bytes);
                    break;
                }
            }
        }
        if payload.is_some() {
            break;
        }
    }
    let payload = payload.expect("a version-13 payload in the population");
    GdStateMachineTable::decode(&payload, GD_STATE_MACHINES_VERSION).expect("the control decodes");

    // Control 1: shift the stream by one byte. Every field after the first is off by one.
    let shifted = payload.get(1..).expect("one byte");
    assert!(
        GdStateMachineTable::decode(shifted, GD_STATE_MACHINES_VERSION).is_err(),
        "a payload shifted one byte must not close"
    );

    // Control 2: the entry count is a field at offset 0; make it impossible.
    let mut wrong_count = payload.clone();
    wrong_count[0..4].copy_from_slice(&u32::MAX.to_le_bytes());
    let error = GdStateMachineTable::decode(&wrong_count, GD_STATE_MACHINES_VERSION)
        .expect_err("an impossible entry count is refused");
    assert!(
        error.to_string().contains("ceiling"),
        "the refusal names the bound: {error}"
    );

    // Control 3: the first state-machine name's length word. The entry is at least 24 bytes
    // in, so a huge length there must run past the payload.
    let mut wrong_name = payload.clone();
    let name_at = 4 + 4 + 12;
    wrong_name[name_at..name_at + 4].copy_from_slice(&0x00FF_FFFFu32.to_le_bytes());
    assert!(
        GdStateMachineTable::decode(&wrong_name, GD_STATE_MACHINES_VERSION).is_err(),
        "a name length past the payload must not close"
    );
}

#[test]
fn a_state_name_round_trips_through_the_typed_view() {
    let root = needs_wide!();
    let mut found = None;
    for path in saves(&root) {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let Ok(save) = SaveFile::parse(&bytes) else {
            continue;
        };
        for chunk in save.chunks.iter().filter(|c| c.base_id == 0x24) {
            let Some((version, payload)) = state_payload(&save, chunk.id) else {
                continue;
            };
            if version != GD_STATE_MACHINES_VERSION {
                continue;
            }
            let Ok(table) = GdStateMachineTable::decode(&payload, version) else {
                continue;
            };
            if table.entries.iter().any(|e| !e.machine.states.is_empty()) {
                found = Some((payload, table));
                break;
            }
        }
        if found.is_some() {
            break;
        }
    }
    let (payload, mut table) = found.expect("a version-13 table with states");
    assert_eq!(table.encode(), payload, "the untouched table round-trips");

    // The names are the engine's own: the first machine of a measured container is `_NPC_0`
    // and its first state `_INIT` (wave AL saw both). The assertion is on *some* machine, so
    // it does not depend on which container the walk reaches first.
    let machine_names: Vec<String> = table
        .entries
        .iter()
        .map(|e| e.machine.name.text())
        .collect();
    assert!(
        machine_names.iter().any(|n| n.starts_with("_NPC_")),
        "the table names state machines, not variables: {machine_names:?}"
    );
    let state_names = table.state_names();
    assert!(
        state_names.iter().any(|n| n == "_INIT" || n == "_IDLE"),
        "the table names states: {state_names:?}"
    );

    // Edit one state name through the typed view and read it back.
    let replacement = sf_save::wstr::WStr {
        units: "RENAMED_BY_THE_ROUND_TRIP"
            .encode_utf16()
            .collect::<Vec<u16>>(),
        had_unpaired: false,
    };
    let entry_index = table
        .entries
        .iter()
        .position(|e| !e.machine.states.is_empty())
        .expect("a machine with a state");
    let before = table.entries[entry_index].machine.states[0].name.clone();
    table.entries[entry_index].machine.states[0].name = replacement.clone();
    let edited = table.encode();
    let reread = GdStateMachineTable::decode(&edited, GD_STATE_MACHINES_VERSION)
        .expect("an edited table re-reads");
    let reread_name = reread.entries[entry_index].machine.states[0].name.clone();
    assert_eq!(reread_name, replacement, "the state name round-trips");
    table.entries[entry_index].machine.states[0].name = before;
    assert_eq!(
        table.encode(),
        payload,
        "restoring the name restores the bytes"
    );
}

#[test]
fn a_truncated_payload_is_refused_by_name() {
    let root = needs_wide!();
    let mut payload = None;
    for path in saves(&root) {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let Ok(save) = SaveFile::parse(&bytes) else {
            continue;
        };
        for chunk in save.chunks.iter().filter(|c| c.base_id == 0x24) {
            let Some((version, bytes)) = state_payload(&save, chunk.id) else {
                continue;
            };
            if version == GD_STATE_MACHINES_VERSION {
                payload = Some((chunk.id, bytes));
                break;
            }
        }
        if payload.is_some() {
            break;
        }
    }
    let (chunk_id, payload) = payload.expect("a version-13 payload");
    GdStateMachineTable::decode(&payload, GD_STATE_MACHINES_VERSION).expect("the control decodes");

    let error =
        GdStateMachineTable::decode(&payload[..payload.len() - 1], GD_STATE_MACHINES_VERSION)
            .expect_err("one byte short must be refused");
    let text = error.to_string();
    assert!(
        text.contains("0x1770"),
        "the refusal names the chunk: {text}"
    );
    assert!(
        text.contains("state-machine"),
        "the refusal names the structure: {text}"
    );
    assert!(chunk_id != 0, "the container id is carried for the message");
}

#[test]
fn fuzz_the_state_machine_parser_over_random_and_mutated_payloads() {
    // The parser is fuzz-shaped from the day it lands (`AGENTS.md`, rule "No panics on input"): random bytes
    // and mutations of a real payload must either decode or return an error — never panic.
    let root = needs_wide!();
    let mut seed_payload = None;
    for path in saves(&root) {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let Ok(save) = SaveFile::parse(&bytes) else {
            continue;
        };
        for chunk in save.chunks.iter().filter(|c| c.base_id == 0x24) {
            let Some((version, payload)) = state_payload(&save, chunk.id) else {
                continue;
            };
            if version == GD_STATE_MACHINES_VERSION {
                seed_payload = Some(payload);
                break;
            }
        }
        if seed_payload.is_some() {
            break;
        }
    }
    let seed_payload = seed_payload.expect("a version-13 payload");
    let mut rng = Rng::new(0x5EED_A051_1234_5678);
    let mut refused = 0usize;
    let mut accepted = 0usize;
    // 2,000 random buffers up to 4 KiB.
    for _ in 0..2_000 {
        let len = rng.below(4_096);
        let mut bytes = vec![0u8; len];
        for slot in bytes.iter_mut() {
            *slot = rng.byte();
        }
        match GdStateMachineTable::decode(&bytes, GD_STATE_MACHINES_VERSION) {
            Ok(table) => {
                accepted += 1;
                // Whatever closed must re-encode to exactly what it read.
                assert_eq!(table.encode(), bytes);
            }
            Err(_) => refused += 1,
        }
    }
    // 2,000 single-byte mutations of a real table.
    let head = seed_payload
        .get(..seed_payload.len().min(65_536))
        .expect("a prefix");
    for _ in 0..2_000 {
        let mut bytes = head.to_vec();
        let at = rng.below(bytes.len());
        bytes[at] = rng.byte();
        match GdStateMachineTable::decode(&bytes, GD_STATE_MACHINES_VERSION) {
            Ok(table) => {
                accepted += 1;
                assert_eq!(table.encode(), bytes);
            }
            Err(_) => refused += 1,
        }
    }
    println!("fuzz: {accepted} accepted, {refused} refused, no panic");
    assert!(
        accepted < 4_000,
        "the controls must not accept everything: {accepted} of 4,000"
    );
}

/// A tiny deterministic xorshift, so the fuzz is reproducible.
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

    fn below(&mut self, bound: usize) -> usize {
        if bound == 0 {
            0
        } else {
            usize::try_from(self.next() % bound as u64).unwrap_or(0)
        }
    }

    fn byte(&mut self) -> u8 {
        (self.next() & 0xFF) as u8
    }
}

#[test]
fn the_census_moves_by_exactly_the_promoted_state_machines() {
    let root = needs_wide!();
    let report = census(&root).expect("the census walk completes");
    assert!(
        report.failures.is_empty(),
        "the population walks clean: {:?}",
        report.failures
    );
    assert_eq!(
        report.variables_total(),
        TOTAL_VARIABLES,
        "the total stays {TOTAL_VARIABLES}"
    );
    assert_eq!(
        report.unknown_variables_total(),
        UNKNOWN_AFTER,
        "{UNKNOWN_BEFORE} - {PROMOTED} = {UNKNOWN_AFTER} unknown"
    );
    assert_eq!(
        report.variables_total() - report.unknown_variables_total(),
        KNOWN_AFTER,
        "{KNOWN_BEFORE} + {PROMOTED} = {KNOWN_AFTER} interpreted"
    );

    // The `0x1770` group: one row per map container, and exactly the two version-7 chunks
    // still unknown. That is the honest split — a promoted count, not a padded one.
    let mut state_groups = 0usize;
    let mut state_unknown = 0usize;
    for file in &report.files {
        let Ok(bytes) = std::fs::read(&file.path) else {
            continue;
        };
        let Ok(save) = SaveFile::parse(&bytes) else {
            continue;
        };
        for group in save.variables().groups() {
            if group.base_id == GD_STATE_MACHINES_CHUNK_ID
                && group.role == sf_save::VariableGroupRole::Map
            {
                state_groups += group.variables;
                state_unknown += group.unknown;
            }
        }
    }
    assert_eq!(
        state_groups, WIDE_STATE_CHUNKS,
        "the `0x1770` group holds one variable per map container"
    );
    assert_eq!(
        state_unknown, WIDE_V7_CHUNKS,
        "exactly the version-7 chunks stay `unknown`"
    );

    // And the label is the one this wave added.
    let mut labelled = 0usize;
    for path in saves(&root) {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let Ok(save) = SaveFile::parse(&bytes) else {
            continue;
        };
        for variable in save.variables().variables {
            if variable.depth == SaveDepth::Container
                && variable.base_id == GD_STATE_MACHINES_CHUNK_ID
                && variable.semantics == VariableSemantics::GdStateMachines
            {
                labelled += 1;
            }
        }
    }
    assert_eq!(
        labelled, PROMOTED,
        "the label lands on the {PROMOTED} version-13 chunks"
    );
}
