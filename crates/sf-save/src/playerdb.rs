// SPDX-License-Identifier: GPL-3.0-or-later
//! The map save's nested player-DB container and its `InventoryEquip` chunk
//! (`docs/FORMATS.md` §5).
//!
//! A map save's `0x24` chunk with **slot 0** is the player database: a NUL-padded name,
//! then a whole nested ChunkFile ([`crate::save::NestedContainer`] records where that
//! container starts). One of that inner container's chunks is `0x07D7`, the engine's
//! `InventoryEquip` table (the CFF id table names `0x07D7 = 2007 InventoryEquip`), and its
//! payload is a flat list of **11-byte** records:
//!
//! ```text
//! +0x00  u32  head     = 100 in every record measured
//! +0x04  u16  slot     0, 1, 2, … in record order
//! +0x06  u16  item id  a GameData.cff chunk-2003 `ItemID`
//! +0x08  u16  one      = 1 in every record measured
//! +0x0A  u8   tail     = 0 in every record measured
//! ```
//!
//! Only the **item id** is a decoded, load-bearing field, and it is the same field the
//! character save's 10-byte record carries at bytes `4..6` (`charsave::ITEM_ID_LANE`); the
//! two writers agree, which is what makes that lane `verified` (`evidence/wave-p-11-saves.md`
//! §2). The other four fields are exposed as *views* with their measured constants and no
//! meaning asserted.
//!
//! # Why this is a view, not a coverage change
//!
//! [`SaveFile::coverage`](crate::SaveFile::coverage) keeps the whole `0x24` payload as one
//! opaque span. This module decodes the player-DB inventory on demand — like
//! `RawRecord::item_id` decodes one lane of the character save's item record without the
//! coverage map claiming it — so the F-axis preservation numbers do not move. The writer's
//! contract for an edit is proven by the region-by-content check in the corpus test, not by
//! the coverage map.
//!
//! # The one edit this module supports
//!
//! [`InventoryEquipEdit`] rewrites the **item id** of one record. The span it touches inside
//! the decoded `0x7D7` payload is exactly the two bytes `[record × 11 + 6, record × 11 + 8)`:
//! the field is a `u16`, so a write is length-preserving and no other byte of the record, of
//! the record table, or of the container moves. (Contrast the character-save name edit,
//! whose fixed-width field must zero its tail — `charsave::HeroPatch`.)

use sf_core::error::{Error, ErrorKind, R};
use sf_io::chunkfile::{nested_container_offset, ChunkFile};

/// The chunk id of the engine's `PlayerMain` table (`0x07D0 = 2000`), the player-DB container's
/// owner record. A container that holds it (or `0x07D7`) is the player database.
pub const CHUNK_PLAYER_MAIN: u16 = 0x07D0;
/// The chunk id of the engine's `InventoryEquip` table (`0x07D7 = 2007`).
pub const CHUNK_INVENTORY_EQUIP: u16 = 0x07D7;
/// The chunk id of the engine's `InventorySpell` table (`0x07D8 = 2008`).
pub const CHUNK_INVENTORY_SPELL: u16 = 0x07D8;
/// The chunk id of the engine's `InventorySpellBook` table (`0x07D9 = 2009`).
pub const CHUNK_INVENTORY_SPELL_BOOK: u16 = 0x07D9;
/// The chunk id of the engine's `EquipChar` table (`0x07DA = 2010`), one chunk per character
/// slot.
pub const CHUNK_EQUIP_CHAR: u16 = 0x07DA;
/// The chunk id of the engine's `SpellMemory` table (`0x07DB = 2011`), one chunk per character
/// slot.
pub const CHUNK_SPELL_MEMORY: u16 = 0x07DB;
/// The chunk id of the engine's `Merchants` table (`0x07F9 = 2041`).
pub const CHUNK_MERCHANTS: u16 = 0x07F9;
/// The chunk id of the engine's `MerchantItems` table (`0x07FA = 2042`).
pub const CHUNK_MERCHANT_ITEMS: u16 = 0x07FA;
/// The chunk id of the player database's script-variable table (`0x07F5`).
pub const CHUNK_SCRIPT_VARS: u16 = 0x07F5;
/// One `InventoryEquip` record: 11 bytes.
pub const INVENTORY_RECORD_BYTES: usize = 11;
/// `+0x00` the `u32` head word (100 in every record measured).
pub const INV_HEAD_OFFSET: usize = 0;
/// `+0x04` the `u16` slot word.
pub const INV_SLOT_OFFSET: usize = 4;
/// `+0x06` the `u16` item id — the decoded field.
pub const INV_ITEM_ID_OFFSET: usize = 6;
/// `+0x08` the `u16` that reads 1 in every record measured.
pub const INV_ONE_OFFSET: usize = 8;
/// `+0x0A` the `u8` that reads 0 in every record measured.
pub const INV_TAIL_OFFSET: usize = 10;
/// The value the head word carries in every record measured.
pub const INV_HEAD_MEASURED: u32 = 100;
/// The value the `+0x08` word carries in every record measured.
pub const INV_ONE_MEASURED: u16 = 1;
/// The value the `+0x0A` byte carries in every record measured.
pub const INV_TAIL_MEASURED: u8 = 0;
/// A ceiling on the record count, so a corrupt length cannot drive an allocation.
pub const MAX_INVENTORY_RECORDS: usize = 1 << 20;

/// A `u16` at a fixed offset of the record, 0 past the end.
fn word(bytes: &[u8; INVENTORY_RECORD_BYTES], at: usize) -> u16 {
    let lo = bytes.get(at).copied().unwrap_or(0);
    let hi = bytes.get(at.saturating_add(1)).copied().unwrap_or(0);
    u16::from_le_bytes([lo, hi])
}

/// One `InventoryEquip` record, verbatim.
///
/// The item id is decoded (see [`InventoryRecord::item_id`]); the other four fields are
/// **views with measured constants and no meaning asserted** — the record's sub-layout is
/// open, so the writer copies the whole record verbatim except when a caller edits the item
/// id through [`InventoryEquipEdit`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InventoryRecord {
    pub bytes: [u8; INVENTORY_RECORD_BYTES],
}

impl InventoryRecord {
    /// Build from an 11-byte slice; a short slice is an error, not a zero fill.
    pub fn parse(bytes: &[u8]) -> R<Self> {
        let raw: [u8; INVENTORY_RECORD_BYTES] = bytes
            .get(..INVENTORY_RECORD_BYTES)
            .and_then(|s| <[u8; INVENTORY_RECORD_BYTES]>::try_from(s).ok())
            .ok_or_else(|| {
                Error::new(ErrorKind::Parse).context(format!(
                    "InventoryEquip record is {} bytes, the measured record is \
                     {INVENTORY_RECORD_BYTES}",
                    bytes.len()
                ))
            })?;
        Ok(Self { bytes: raw })
    }

    /// `+0x00` the head word (`100` in every record measured).
    pub fn head(&self) -> u32 {
        let mut raw = [0u8; 4];
        for (dst, src) in raw.iter_mut().zip(self.bytes.iter().skip(INV_HEAD_OFFSET)) {
            *dst = *src;
        }
        u32::from_le_bytes(raw)
    }

    /// `+0x04` the slot word (`0, 1, 2, …` in record order in every sample measured).
    pub fn slot(&self) -> u16 {
        word(&self.bytes, INV_SLOT_OFFSET)
    }

    /// `+0x06` the item id, raw (the empty marker `0` included).
    pub fn item_id_raw(&self) -> u16 {
        word(&self.bytes, INV_ITEM_ID_OFFSET)
    }

    /// `+0x06` the item id, or `None` for the empty marker `0`.
    ///
    /// The meaning is `verified`: every one of the 305 ids in the measured corpus is a
    /// member of `GameData.cff` chunk 2003's `ItemID` set, and the same field is decoded in
    /// the character save's item record (`evidence/wave-p-11-saves.md` §2).
    pub fn item_id(&self) -> Option<u16> {
        match self.item_id_raw() {
            0 => None,
            id => Some(id),
        }
    }

    /// `+0x08` the word that reads `1` in every record measured.
    pub fn one(&self) -> u16 {
        word(&self.bytes, INV_ONE_OFFSET)
    }

    /// `+0x0A` the byte that reads `0` in every record measured.
    pub fn tail(&self) -> u8 {
        self.bytes.get(INV_TAIL_OFFSET).copied().unwrap_or(0)
    }
}

/// A decoded view of a map save's player database.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayerDb {
    /// The outer `0x24` chunk this came from (its full v3 id word, normally `0x24`).
    pub outer_chunk_id: u32,
    /// Index of that outer chunk in the container's chunk list.
    pub outer_chunk_index: usize,
    /// Offset of the nested ChunkFile inside the outer chunk's **decoded** payload.
    pub nested_at: usize,
    /// How many chunks the nested container holds.
    pub inner_chunks: usize,
    /// Index of the `InventoryEquip` chunk inside the nested container.
    pub equip_chunk_index: usize,
    /// The `InventoryEquip` chunk's decoded payload length.
    pub equip_payload_len: usize,
    /// The records, verbatim.
    pub records: Vec<InventoryRecord>,
    /// The player record (`0x07D0 PlayerMain`), when the container holds one that decodes.
    ///
    /// It is the **same record** the char save's hero block carries, in the map save's
    /// shorter v5 form, so the field map of [`crate::charsave::Hero`] applies to it.
    pub player_main: Option<crate::charsave::Hero>,
    /// The decoded length of the `0x07D0` chunk's payload: 210 (v5) or 212 (v8) bytes.
    pub player_main_bytes: Option<usize>,
    /// The script-variable table (`0x07F5`), when the container holds one that decodes.
    pub script_vars: Option<crate::scriptvars::ScriptVarTable>,
}

impl PlayerDb {
    /// Decode the player database from one `0x24` slot-0 chunk's decoded payload.
    ///
    /// Errors name what failed: no nested container, a nested container that does not parse,
    /// no `InventoryEquip` chunk, or a payload that does not close on 11-byte records.
    pub fn parse(outer_chunk_index: usize, outer_chunk_id: u32, payload: &[u8]) -> R<Self> {
        let nested_at = nested_container_offset(payload).ok_or_else(|| {
            Error::new(ErrorKind::Parse).context(format!(
                "chunk 0x{outer_chunk_id:08x} carries no nested ChunkFile in its first bytes"
            ))
        })?;
        let inner = payload.get(nested_at..).ok_or_else(|| {
            Error::new(ErrorKind::Parse).context(format!(
                "chunk 0x{outer_chunk_id:08x}: nested offset {nested_at} is outside the \
                 {}-byte payload",
                payload.len()
            ))
        })?;
        let container = ChunkFile::parse(inner).map_err(|e| {
            e.context(format!(
                "chunk 0x{outer_chunk_id:08x}: the nested container at {nested_at} did not parse"
            ))
        })?;
        let equip_chunk_index = container
            .chunks()
            .iter()
            .position(|d| d.base_id() == CHUNK_INVENTORY_EQUIP && d.slot() == 0)
            .ok_or_else(|| {
                Error::new(ErrorKind::Schema).context(format!(
                    "chunk 0x{outer_chunk_id:08x}: the nested container holds no \
                     0x{CHUNK_INVENTORY_EQUIP:04x} InventoryEquip chunk"
                ))
            })?;
        let descriptor = container.descriptor(equip_chunk_index).ok_or_else(|| {
            Error::new(ErrorKind::Internal).context("the located InventoryEquip index vanished")
        })?;
        let decoded = container.payload(descriptor, inner).map_err(|e| {
            e.context(format!(
                "chunk 0x{outer_chunk_id:08x}: the InventoryEquip payload did not decode"
            ))
        })?;
        let records = decode_records(&decoded).map_err(|e| {
            e.context(format!(
                "chunk 0x{outer_chunk_id:08x}: the InventoryEquip payload is not a record list"
            ))
        })?;
        let player_main_payload = container
            .chunks()
            .iter()
            .position(|d| d.base_id() == CHUNK_PLAYER_MAIN && d.slot() == 0)
            .and_then(|index| container.payload_at(index, inner).ok());
        let player_main = player_main_payload
            .as_ref()
            .and_then(|payload| crate::charsave::Hero::parse_player_record(payload).ok());
        let player_main_bytes = player_main_payload.as_ref().map(|payload| payload.len());
        let script_vars = container
            .chunks()
            .iter()
            .position(|d| d.base_id() == CHUNK_SCRIPT_VARS && d.slot() == 0)
            .and_then(|index| container.payload_at(index, inner).ok())
            .and_then(|payload| crate::scriptvars::ScriptVarTable::decode(&payload).ok());
        Ok(Self {
            outer_chunk_id,
            outer_chunk_index,
            nested_at,
            inner_chunks: container.len(),
            equip_chunk_index,
            equip_payload_len: decoded.len(),
            records,
            player_main,
            player_main_bytes,
            script_vars,
        })
    }

    /// The number of `InventoryEquip` records.
    pub fn record_count(&self) -> usize {
        self.records.len()
    }

    /// The item ids, in record order; `0` marks an empty slot.
    pub fn item_ids(&self) -> Vec<u16> {
        self.records
            .iter()
            .map(InventoryRecord::item_id_raw)
            .collect()
    }

    /// Whether every record carries the measured constant head `100`.
    pub fn heads_are_100(&self) -> bool {
        self.records.iter().all(|r| r.head() == INV_HEAD_MEASURED)
    }

    /// Whether the slot words run `0, 1, 2, …` in record order.
    pub fn slots_count_in_order(&self) -> bool {
        self.records
            .iter()
            .enumerate()
            .all(|(i, r)| u32::from(r.slot()) == i as u32)
    }

    /// Whether every record carries the measured constant `+0x08 = 1` and `+0x0A = 0`.
    pub fn constants_hold(&self) -> bool {
        self.records
            .iter()
            .all(|r| r.one() == INV_ONE_MEASURED && r.tail() == INV_TAIL_MEASURED)
    }
}

/// A typed edit to one `InventoryEquip` record: a new item id.
///
/// The field is a `u16`, so this is a length-preserving write; the record count and every
/// other byte of the container are untouched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InventoryEquipEdit {
    /// The record to edit, in record order.
    pub record: usize,
    /// The new item id. `0` writes the measured empty marker.
    pub item_id: u16,
}

impl InventoryEquipEdit {
    /// The span inside the decoded `InventoryEquip` payload this edit writes, as
    /// `(offset, length)`.
    ///
    /// Exactly `(record × 11 + 6, 2)`: the `u16` item id. It is exactly that and no more
    /// because the write is length-preserving — there is no fixed-width tail to zero (the
    /// character-save name field's situation) and no count word to re-derive.
    pub fn touched(&self) -> (usize, usize) {
        let at = self
            .record
            .saturating_mul(INVENTORY_RECORD_BYTES)
            .saturating_add(INV_ITEM_ID_OFFSET);
        (at, 2)
    }

    /// Whether an offset inside the decoded `InventoryEquip` payload is one this edit writes.
    pub fn touches(&self, offset: usize) -> bool {
        let (at, len) = self.touched();
        offset >= at && offset < at.saturating_add(len)
    }
}

/// Decode a `0x07D7` payload into records, with the stride and the closure check in one
/// place. A payload that does not close on 11-byte records is a named refusal, and the count
/// is bounded before the allocation.
pub fn decode_records(decoded: &[u8]) -> R<Vec<InventoryRecord>> {
    if !decoded.len().is_multiple_of(INVENTORY_RECORD_BYTES) {
        return Err(Error::new(ErrorKind::Parse).context(format!(
            "InventoryEquip payload is {} bytes, which does not close on \
             {INVENTORY_RECORD_BYTES}-byte records",
            decoded.len()
        )));
    }
    let count = decoded.len() / INVENTORY_RECORD_BYTES;
    if count > MAX_INVENTORY_RECORDS {
        return Err(Error::new(ErrorKind::Limit).context(format!(
            "{count} InventoryEquip records is above the {MAX_INVENTORY_RECORDS} ceiling"
        )));
    }
    let mut records = Vec::with_capacity(count.min(4096));
    for i in 0..count {
        let at = i.saturating_mul(INVENTORY_RECORD_BYTES);
        records.push(InventoryRecord::parse(
            decoded
                .get(at..at.saturating_add(INVENTORY_RECORD_BYTES))
                .unwrap_or(&[]),
        )?);
    }
    Ok(records)
}
