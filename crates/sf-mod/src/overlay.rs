// SPDX-License-Identifier: GPL-3.0-or-later
//! T16.2 — composing a mod's `GameData` over the base database.
//!
//! # The rule, and whose it is
//!
//! `docs/FORMATS.md` §4 records the mod path as "layered load (base + mod), same parser" and
//! leaves the **mod-merge precedence** open (`WP-10`, the format register's id `E-19`). What
//! this crate implements is stated here in full, so it can be judged:
//!
//! 0. **Engine gate (measured, not ours).** The engine's mod-database loader
//!    (`Eng_DbLocal_LoadModDatabase`, `0x0064C230`) makes a fixed sequence of 25 loader calls
//!    that open 27 `(chunk id, version)` pairs ([`crate::loader::MOD_DB_LOADER_STEPS`], read out
//!    of the golden binary). A mod chunk no loader opens — `2012`, `2025` and `2026` are the
//!    shipped example's — is **ignored** and reported as such. Before this gate the overlay
//!    composed those chunks; that difference was recorded in `docs/MODS.md` §3 and is now
//!    settled in favour of the measured loader (`evidence/wave-w-16-merge.md`).
//! 1. The base `GameData.cff` is loaded first; each mod's `<Location>\data.cff` is composed over
//!    the result **in `[InstalledMods]` order** (that order is attested; see [`crate::discover`]).
//! 2. For every opened chunk a mod carries, by **chunk id**:
//!    - the base has no such chunk → the whole chunk is **appended** as a new table;
//!    - the base has it → the chunk's records are merged by the chunk's **declared first
//!      integer field** — `u16`, or `u8`/`u32` where the chunk starts with one (this is the
//!      `SpellID`/`ItemID`/`Level`/`QuestID`/… key the loaders read; the loader's own key width
//!      is in [`crate::loader`], and for every chunk in the train it is the width of the first
//!      declared field). A mod record whose key matches a base record **replaces** it; every
//!      other mod record is **appended**.
//! 3. When the base table is **not unique by that key** (a list-valued chunk such as
//!    `UnitEquipment`, or `merchant_items` where one merchant has many rows), the key is not an
//!    identity, so the mod's records are **appended** rather than replacing anything.
//! 4. A chunk whose schema has no integer first field is keyless: its records are appended.
//!
//! Consequences a reader should carry forward:
//!
//! * **The chunk set is the engine's (measured); the record identity is ours**, refined by the
//!   key widths the loaders actually read. It is measured rather than assumed — the report
//!   names, per chunk, the identity field, the base record count, how many records were
//!   replaced and how many appended, whether the key was unique in the base, and every mod
//!   chunk the engine gate ignored with its reason.
//! * **One engine key is not the first field:** the second `0x07E0` pass keys the 50-byte
//!   `handle` at offset 4 (`0x0064A760`); see [`crate::loader::LoaderKey::Handle`]. The overlay
//!   does not act on that second key, because the shipped base is not unique under
//!   `(TextID, handle)` either (39,078 distinct pairs over 176,318 rows, up to 7 repeats), so
//!   rule 3 already appends there. The finding is recorded, not silently modelled.
//! * Nothing here is byte-preserving on the *mod* side beyond the record boundaries the parser
//!   gives: a mod chunk whose payload is not a whole number of records at its stride keeps its
//!   trailing bytes, exactly as [`sf_data::Table`] does for the base.

use crate::loader;
use sf_core::hash::fnv1a64;
use sf_data::fields::{self, Kind};
use sf_data::{Database, Table};
use std::collections::HashMap;

/// The width of a chunk's declared identity field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyWidth {
    U8,
    U16,
    U32,
}

impl KeyWidth {
    /// How many bytes the key occupies at the front of a record.
    pub fn bytes(self) -> usize {
        match self {
            KeyWidth::U8 => 1,
            KeyWidth::U16 => 2,
            KeyWidth::U32 => 4,
        }
    }
}

/// One record in the merged database: its bytes and which mod (if any) contributed it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergedRecord {
    pub bytes: Vec<u8>,
    /// The mod ordinal that contributed (or last replaced) this record; `None` for base.
    pub from_mod: Option<u32>,
}

/// One composed chunk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergedTable {
    pub id: u16,
    pub name: String,
    pub record_size: usize,
    /// The chunk version read from the container.
    pub version: u16,
    /// The declared identity field, when the first schema field is an integer.
    pub identity_field: Option<&'static str>,
    pub records: Vec<MergedRecord>,
    /// Bytes beyond the whole records (chunk 2057's 3 opaque bytes).
    pub trailing: Vec<u8>,
    /// Records the base contributed.
    pub base_records: usize,
    /// Records every mod contributed (before de-duplication).
    pub mod_records: usize,
    /// Mod records that replaced a base record with the same key.
    pub replaced: usize,
    /// Mod records that were appended (no key, or no base record with that key).
    pub appended: usize,
    /// The whole chunk came from a mod (the base had no such chunk id).
    pub appended_chunk: bool,
    /// Whether the base's keys were unique for this chunk (rule step 3).
    pub base_keys_unique: bool,
    /// The mod declared a version the base does not carry.
    pub version_disagreement: bool,
}

/// What one mod contributed, measured.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModContribution {
    pub label: String,
    /// Chunks the mod container carries.
    pub chunks: usize,
    /// Chunks with a field map (the rest are carried undecoded by `sf-data`).
    pub tables: usize,
    /// Records across those chunks.
    pub records: usize,
    /// Chunks no field map covers (preserved, not composed).
    pub undecoded: usize,
    /// Chunks the engine's mod-DB loader never opens, so the overlay ignored them.
    pub ignored_chunks: usize,
    /// Records in those ignored chunks.
    pub ignored_records: usize,
    /// FNV-1a 64 of the mod's own bytes.
    pub hash: String,
    /// Bytes of the mod container.
    pub bytes: u64,
}

/// Why a mod chunk was not composed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IgnoredReason {
    /// No loader in `0x0064C230` opens this chunk id at any version.
    NotInTrain,
    /// A loader opens the id, but not at the version the mod ships.
    VersionNotOpened,
}

impl IgnoredReason {
    pub fn as_str(self) -> &'static str {
        match self {
            IgnoredReason::NotInTrain => "not-in-train",
            IgnoredReason::VersionNotOpened => "version-not-opened",
        }
    }
}

/// One mod chunk the engine gate refused, with what was given up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IgnoredChunk {
    pub id: u16,
    pub version: u16,
    /// The descriptor flags (`Table::chunk_flags`, bit 0 = zlib-compressed).
    pub flags: u16,
    /// Records in the mod chunk that were not composed.
    pub records: usize,
    pub reason: IgnoredReason,
}

/// The per-chunk delta the report lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TableDelta {
    pub id: u16,
    pub name: String,
    pub record_size: usize,
    pub identity: Option<String>,
    pub base_records: usize,
    pub mod_records: usize,
    pub replaced: usize,
    pub appended: usize,
    pub appended_chunk: bool,
    pub base_keys_unique: bool,
    pub version_disagreement: bool,
}

/// A merged database report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OverlayReport {
    pub base_label: String,
    pub base_chunks: usize,
    pub base_records: usize,
    pub mods: Vec<ModContribution>,
    /// One row per chunk a mod touched (replaced/appended/merged).
    pub touched: Vec<TableDelta>,
    /// Every mod chunk the engine gate refused, in mod then chunk order.
    pub ignored: Vec<IgnoredChunk>,
    pub merged_chunks: usize,
    pub merged_records: usize,
    pub replaced_records: usize,
    pub appended_records: usize,
    pub appended_chunks: usize,
    /// Chunks where the base key was not unique and the mod's records were appended (rule 3).
    pub list_valued_chunks: Vec<u16>,
    /// The canonical FNV-1a 64 of the merged database.
    pub merged_hash: String,
    /// The merged tables themselves, sorted by chunk id — so a caller can read what the rule
    /// actually produced rather than only its counts.
    pub merged: Vec<MergedTable>,
    /// The rule in one line, so a report never travels without it.
    pub rule: &'static str,
}

/// The rule string carried on every report (kept in one place so it cannot drift).
pub const OVERLAY_RULE: &str = "the chunk set is the engine's, measured (25 loader calls at 0x0064C230 open 27 id/version \
pairs; a mod chunk no loader opens is ignored); the record identity is ours (docs/FORMATS.md 4 leaves mod-merge \
precedence open): per opened chunk, append when the base has no such chunk; else merge records by the chunk's \
declared first integer field (u8/u16/u32, replace a matching base record, append otherwise); append when the base \
key is not unique or the chunk has no integer first field";

/// A mod database plus the label a report shows for it.
pub struct ModDatabase {
    pub label: String,
    pub database: Database,
    pub bytes: u64,
    pub hash: String,
}

/// The declared identity of a chunk id: its first schema field when that field is an integer,
/// with the width the loaders read.
pub fn identity_key(id: u16) -> Option<(&'static str, KeyWidth)> {
    let spec = fields::spec(id)?;
    let first = spec.fields.first()?;
    let width = match first.kind {
        Kind::U8 => KeyWidth::U8,
        Kind::U16 => KeyWidth::U16,
        Kind::U32 => KeyWidth::U32,
        _ => return None,
    };
    Some((first.name, width))
}

/// The declared identity field's name, when the first schema field is an integer.
pub fn identity_field(id: u16) -> Option<&'static str> {
    identity_key(id).map(|(name, _)| name)
}

/// Read a record's key from its declared identity field at offset 0, little-endian.
fn record_key(record: &[u8], width: KeyWidth) -> Option<u64> {
    let bytes = record.get(..width.bytes())?;
    let mut key = 0u64;
    for (i, byte) in bytes.iter().enumerate() {
        key |= u64::from(*byte) << (8 * i);
    }
    Some(key)
}

struct State {
    merged: Vec<MergedTable>,
    index: HashMap<u16, usize>,
    keys: Vec<HashMap<u64, usize>>,
}

/// Compose `mods` over `base` in order and return the merged report (the merged tables are
/// rebuilt from `base` and the mods, and the report's `merged_*` fields describe the result).
pub fn overlay_database(base: &Database, base_label: &str, mods: &[ModDatabase]) -> OverlayReport {
    let mut state = State {
        merged: Vec::with_capacity(base.tables.len()),
        index: HashMap::with_capacity(base.tables.len()),
        keys: Vec::with_capacity(base.tables.len()),
    };
    for table in &base.tables {
        let identity = identity_key(table.id);
        let mut records = Vec::with_capacity(table.len());
        let mut keymap: HashMap<u64, usize> = HashMap::new();
        let mut unique = true;
        for record in &table.records {
            let bytes = record.bytes().to_vec();
            if let Some((_, width)) = identity {
                if let Some(key) = record_key(&bytes, width) {
                    if keymap.insert(key, records.len()).is_some() {
                        unique = false;
                    }
                }
            }
            records.push(MergedRecord {
                bytes,
                from_mod: None,
            });
        }
        state.index.insert(table.id, state.merged.len());
        state.keys.push(keymap);
        state.merged.push(MergedTable {
            id: table.id,
            name: table.name.clone(),
            record_size: table.record_size,
            version: table.chunk_version,
            identity_field: identity.map(|(name, _)| name),
            base_records: table.len(),
            records,
            trailing: table.trailing.clone(),
            mod_records: 0,
            replaced: 0,
            appended: 0,
            appended_chunk: false,
            base_keys_unique: unique,
            version_disagreement: false,
        });
    }

    let mut contributions = Vec::with_capacity(mods.len());
    let mut touched: Vec<(u16, TableDelta)> = Vec::new();
    let mut list_valued: Vec<u16> = Vec::new();
    let mut ignored: Vec<IgnoredChunk> = Vec::new();

    for (ordinal, mdb) in mods.iter().enumerate() {
        let ordinal = ordinal as u32;
        let mut contribution = ModContribution {
            label: mdb.label.clone(),
            chunks: mdb.database.tables.len() + mdb.database.undecoded.len(),
            tables: mdb.database.tables.len(),
            records: mdb.database.total_records(),
            undecoded: mdb.database.undecoded.len(),
            ignored_chunks: 0,
            ignored_records: 0,
            hash: mdb.hash.clone(),
            bytes: mdb.bytes,
        };
        for table in &mdb.database.tables {
            // Rule 0, the measured engine gate. Precedence matches the loader: an id the train
            // never opens, then a version no step opens. The descriptor's *subtype* is not
            // modelled: `sf_data::Table` carries the flags word but not the subtype, and every
            // shipped mod chunk is subtype 0; the gap is recorded in
            // `evidence/wave-w-16-merge.md`.
            let reason = if !loader::opens_id(table.id) {
                Some(IgnoredReason::NotInTrain)
            } else if !loader::opens(table.id, table.chunk_version) {
                Some(IgnoredReason::VersionNotOpened)
            } else {
                None
            };
            if let Some(reason) = reason {
                contribution.ignored_chunks = contribution.ignored_chunks.saturating_add(1);
                contribution.ignored_records =
                    contribution.ignored_records.saturating_add(table.len());
                ignored.push(IgnoredChunk {
                    id: table.id,
                    version: table.chunk_version,
                    flags: table.chunk_flags,
                    records: table.len(),
                    reason,
                });
                continue;
            }
            apply_table(&mut state, table, ordinal);
        }
        contributions.push(contribution);
    }

    // Summarise the touched chunks from the merged state (order: ascending chunk id).
    let mut ids: Vec<u16> = state.merged.iter().map(|t| t.id).collect();
    ids.sort_unstable();
    let mut replaced_records = 0usize;
    let mut appended_records = 0usize;
    let mut appended_chunks = 0usize;
    for id in ids {
        let Some(pos) = state.index.get(&id).copied() else {
            continue;
        };
        let Some(table) = state.merged.get(pos) else {
            continue;
        };
        if table.mod_records == 0 && !table.appended_chunk {
            continue;
        }
        replaced_records = replaced_records.saturating_add(table.replaced);
        appended_records = appended_records.saturating_add(table.appended);
        if table.appended_chunk {
            appended_chunks = appended_chunks.saturating_add(1);
        }
        if table.mod_records > 0 && !table.appended_chunk && !table.base_keys_unique {
            list_valued.push(id);
        }
        touched.push((
            id,
            TableDelta {
                id: table.id,
                name: table.name.clone(),
                record_size: table.record_size,
                identity: table.identity_field.map(str::to_string),
                base_records: table.base_records,
                mod_records: table.mod_records,
                replaced: table.replaced,
                appended: table.appended,
                appended_chunk: table.appended_chunk,
                base_keys_unique: table.base_keys_unique,
                version_disagreement: table.version_disagreement,
            },
        ));
    }
    touched.sort_by_key(|(id, _)| *id);
    list_valued.sort_unstable();
    list_valued.dedup();

    let merged_records = state.merged.iter().map(|t| t.records.len()).sum::<usize>();
    let merged_hash = merged_hash(&state.merged);
    let mut merged = state.merged;
    merged.sort_by_key(|t| t.id);

    OverlayReport {
        base_label: base_label.to_string(),
        base_chunks: base.tables.len() + base.undecoded.len(),
        base_records: base.total_records(),
        mods: contributions,
        touched: touched.into_iter().map(|(_, d)| d).collect(),
        ignored,
        merged_chunks: merged.len(),
        merged_records,
        replaced_records,
        appended_records,
        appended_chunks,
        list_valued_chunks: list_valued,
        merged_hash,
        merged,
        rule: OVERLAY_RULE,
    }
}

fn apply_table(state: &mut State, table: &Table, ordinal: u32) {
    let identity = identity_key(table.id);
    match state.index.get(&table.id).copied() {
        None => {
            // Rule 2: a chunk id the base does not carry is appended whole.
            let mut records = Vec::with_capacity(table.len());
            let mut keymap: HashMap<u64, usize> = HashMap::new();
            for record in &table.records {
                let bytes = record.bytes().to_vec();
                if let Some((_, width)) = identity {
                    if let Some(key) = record_key(&bytes, width) {
                        // The last record with a repeated key stays reachable (the engine's
                        // find-or-insert also keeps the later one).
                        keymap.insert(key, records.len());
                    }
                }
                records.push(MergedRecord {
                    bytes,
                    from_mod: Some(ordinal),
                });
            }
            state.index.insert(table.id, state.merged.len());
            state.keys.push(keymap);
            state.merged.push(MergedTable {
                id: table.id,
                name: table.name.clone(),
                record_size: table.record_size,
                version: table.chunk_version,
                identity_field: identity.map(|(name, _)| name),
                base_records: 0,
                records,
                trailing: table.trailing.clone(),
                mod_records: table.len(),
                replaced: 0,
                appended: table.len(),
                appended_chunk: true,
                // There is no base record for this chunk, so there is no base key to be
                // non-unique; a later mod's records still merge against `keymap`.
                base_keys_unique: true,
                version_disagreement: false,
            });
        }
        Some(pos) => {
            let degrade_to_list = state
                .merged
                .get(pos)
                .map(|t| !t.base_keys_unique)
                .unwrap_or(true);
            let Some(merged) = state.merged.get_mut(pos) else {
                return;
            };
            if merged.version != table.chunk_version {
                merged.version_disagreement = true;
            }
            merged.mod_records = merged.mod_records.saturating_add(table.len());
            let Some(keymap) = state.keys.get_mut(pos) else {
                return;
            };
            let keyed = identity
                .map(|(_, width)| width)
                .filter(|_| !degrade_to_list);
            for record in &table.records {
                let bytes = record.bytes().to_vec();
                let key = keyed.and_then(|width| record_key(&bytes, width));
                match key.and_then(|k| keymap.get(&k).copied()) {
                    // Rule 2: a keyed record replaces the base record with the same key.
                    Some(existing) => {
                        if let Some(slot) = merged.records.get_mut(existing) {
                            *slot = MergedRecord {
                                bytes,
                                from_mod: Some(ordinal),
                            };
                            merged.replaced = merged.replaced.saturating_add(1);
                        }
                    }
                    // Rule 2/3/4: append (new key, a list-valued chunk, or no key).
                    None => {
                        if let Some(k) = key {
                            keymap.insert(k, merged.records.len());
                        }
                        merged.records.push(MergedRecord {
                            bytes,
                            from_mod: Some(ordinal),
                        });
                        merged.appended = merged.appended.saturating_add(1);
                    }
                }
            }
        }
    }
}

/// The canonical hash of a merged database: every table in ascending chunk-id order, with its
/// id, record size, version, record bytes and trailing bytes.
fn merged_hash(tables: &[MergedTable]) -> String {
    let mut ids: Vec<usize> = (0..tables.len()).collect();
    ids.sort_by_key(|i| tables.get(*i).map(|t| t.id).unwrap_or(0));
    let mut buf: Vec<u8> = Vec::new();
    for i in ids {
        let Some(table) = tables.get(i) else { continue };
        buf.extend_from_slice(&table.id.to_le_bytes());
        buf.extend_from_slice(&(table.record_size as u32).to_le_bytes());
        buf.extend_from_slice(&table.version.to_le_bytes());
        buf.extend_from_slice(&(table.records.len() as u32).to_le_bytes());
        for record in &table.records {
            buf.extend_from_slice(&(record.bytes.len() as u32).to_le_bytes());
            buf.extend_from_slice(&record.bytes);
        }
        buf.extend_from_slice(&(table.trailing.len() as u32).to_le_bytes());
        buf.extend_from_slice(&table.trailing);
    }
    format!("{:016x}", fnv1a64(&buf))
}
