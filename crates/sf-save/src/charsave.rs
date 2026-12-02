// SPDX-License-Identifier: GPL-3.0-or-later
//! The char save: chunk `0x1B59` v8 and its hero block (`docs/FORMATS.md` §5.1).
//!
//! The payload layout, in read order:
//!
//! ```text
//! 0x00  wstr   char name               (u32 count + UTF-16LE, no terminator)
//! ??    wstr   save path
//! ??    u32    save timestamp          (Unix seconds)
//! ??    u16    = 0                     (every sample measured)
//! ??    u32    = 1                     (every sample measured)
//! ??    u32    = 0                     (every sample measured)
//! ??    u8     = 0                     (every sample measured)
//! ??    0xD4   hero block              (212 B, `Hero`)
//! ??    u32    item record count
//! ??    count × 10 B item records      (sub-layout unknown — `RawRecord`)
//! ```
//!
//! The whole layout is `reported` in the parent base (FF §4.2, one reconstructed source)
//! but **re-measured here over the retail corpus**: the closure
//! `name + path + 15 + 0xD4 + 4 + count × 10 == payload length` holds, with no remainder,
//! in every char save under `%SPELLFORCE_INSTALL%\save\CHAR` (`tests/save_corpus.rs`).
//!
//! **Nothing in the hero block is guessed.** [`Hero`] keeps the entire 212-byte block and
//! exposes the documented unknowns (`+0x00`, the `+0x55/+0x59/+0x5B` triplet, `+0x9F`,
//! `+0xAD/+0xB1/+0xB3/+0xB5`, the `+0xC1` tail) as raw words with no meaning attached.
//!
//! The 10-byte item record is carried as [`RawRecord`]: five `u16` lanes, because `[RW]`
//! refuted `A` and `X` as fields and the sub-layout is open item E-3. **One lane of it is
//! decoded** — lane 2 (record bytes `4..6`) is an item id, measured over the retail corpus
//! and corroborated by the map-save DB container's `InventoryEquip` records; see
//! [`ITEM_ID_LANE`] and [`RawRecord::item_id`]. The *writer* still copies every item record
//! verbatim (the coverage map keeps them `Unknown`), because an edit path that writes a field
//! it only half-understands is exactly what the preservation rule forbids.
//!
//! ## One correction to the parent base, measured here
//!
//! FF §4.3 places the hero name at `+0x05` with a width of `0x60` bytes. That **cannot be
//! right**: at `+0x55` every measured sample carries the documented
//! `u32 6666 · u16 146 · u16 385` triplet, repeated verbatim at `+0x5D/+0x61/+0x63`, and
//! the 14 base stats start at `+0x65`. The name field therefore ends at `+0x55`, making it
//! **40 UTF-16LE units** (`0x50` bytes). This crate implements the measured width and the
//! divergence is reported to the owner (see `evidence/wave-e-11-report.md` §6).

use sf_core::error::{Error, ErrorKind, R};
use sf_io::bytes::Cursor;

use crate::coverage::{CoverageBuilder, Span};
use crate::wstr::WStr;

/// The v8 hero block: 212 bytes.
pub const HERO_BLOCK_BYTES: usize = 0xD4;
/// The v5 hero record: 210 bytes - the same record with a two-byte shorter tail.
///
/// The map save's player database carries the hero record in this form; the char save's
/// `0x1B59` chunk carries the v8 form. Every field this crate reads sits before the tail,
/// so one field map covers both.
pub const HERO_BLOCK_BYTES_V5: usize = 0xD2;
/// The hero name at `+0x05`.
pub const HERO_NAME_OFFSET: usize = 0x05;
/// The hero name span in bytes: 40 UTF-16LE units, NUL padded.
///
/// Not `0x60`: the documented `+0x55` triplet sits inside the span the parent base calls a
/// `0x60`-byte name, so the name ends where the triplet begins (see the module docs).
pub const HERO_NAME_BYTES: usize = 0x50;
/// How many UTF-16LE units the hero name holds.
pub const HERO_NAME_UNITS: usize = HERO_NAME_BYTES / 2;
/// `+0x55`: the documented-triplet pair, `u32 · u16 · u16` twice.
pub const TRIPLET_OFFSET: usize = 0x55;
/// `+0x65`: 14 base-stat words.
pub const BASE_STATS_OFFSET: usize = 0x65;
/// How many base-stat words the block carries.
pub const BASE_STATS_COUNT: usize = 14;
/// `+0x81`: 10 ability slots of 3 bytes each.
pub const ABILITY_OFFSET: usize = 0x81;
/// How many ability slots the block carries.
pub const ABILITY_SLOT_COUNT: usize = 10;
/// An ability slot of three `0xFF` bytes means "empty".
pub const EMPTY_SLOT: [u8; 3] = [0xFF, 0xFF, 0xFF];
/// `+0xA1` copper, `+0xA5` silver, `+0xA9` gold.
pub const COPPER_OFFSET: usize = 0xA1;
/// `+0xA5` silver.
pub const SILVER_OFFSET: usize = 0xA5;
/// `+0xA9` gold.
pub const GOLD_OFFSET: usize = 0xA9;
/// `+0xB9` experience.
pub const XP_OFFSET: usize = 0xB9;
/// `+0xBD` unspent ability points.
pub const ABILITY_POINTS_OFFSET: usize = 0xBD;
/// `+0xBF` unspent stat points.
pub const STAT_POINTS_OFFSET: usize = 0xBF;
/// One item record: 10 bytes, sub-layout unknown.
pub const ITEM_RECORD_BYTES: usize = 10;
/// The five `u16` lanes of an item record. These are **lane numbers, not field names**:
/// the layout is open (E-3), so no meaning is asserted for any of them.
pub const ITEM_WORDS: usize = 5;
/// The lane that carries an item id: lane 2, i.e. record bytes `4..6`.
///
/// **Measured over the retail corpus, not assumed** (evidence: `evidence/wave-p-11-saves.md`).
/// Over the 8,119 item records of the 19 retail char saves under
/// `%SPELLFORCE_INSTALL%\save\CHAR`, the value of this lane is a member of the
/// `GameData.cff` chunk **2003** (`items`) `ItemID` set for **8,097** records; the only
/// non-member is `0`, which occurs on exactly the 22 records whose lane 3 is also `0`.
/// A `u16` drawn at random would land in that 7,101-value set about 10.8 % of the time, so
/// 99.7 % is not a coincidence. The second, independent source is the map save's nested
/// player-DB container: its `InventoryEquip` chunk carries the same id after the slot word,
/// and all 305 of its ids are in the same set. `docs/FORMATS.md` §4.4 (FF) names that column
/// `itemId`; the SFCFF-oracle-verified CFF field is `ItemID` (E-19).
pub const ITEM_ID_LANE: usize = 2;
/// Byte offset of the item-id lane inside a 10-byte record (`ITEM_ID_LANE × 2`).
pub const ITEM_ID_OFFSET: usize = ITEM_ID_LANE * 2;
/// A ceiling on the item-record count, so a corrupt count cannot drive an allocation.
pub const MAX_ITEM_RECORDS: u32 = 1 << 20;

/// The 14 base-stat words in byte order (FF §4.3, `reported`, re-measured across the
/// retail char saves: the four resistances cap at 30 and the three speeds at 100 in every
/// sample, which is what makes the lane boundaries credible).
pub const BASE_STAT_NAMES: [&str; BASE_STATS_COUNT] = [
    "agility",
    "charisma",
    "dexterity",
    "intelligence",
    "stamina",
    "strength",
    "wisdom",
    "res_fire",
    "res_ice",
    "res_black",
    "res_mind",
    "speed_run",
    "speed_fight",
    "speed_cast",
];

/// A `u16` at a fixed offset of a fixed-size block, 0 past the end.
fn word(block: &[u8], at: usize) -> u16 {
    let lo = block.get(at).copied().unwrap_or(0);
    let hi = block.get(at.saturating_add(1)).copied().unwrap_or(0);
    u16::from_le_bytes([lo, hi])
}

/// A `u32` at a fixed offset of a fixed-size block, 0 past the end.
fn dword(block: &[u8], at: usize) -> u32 {
    let mut raw = [0u8; 4];
    for (dst, src) in raw.iter_mut().zip(block.iter().skip(at)) {
        *dst = *src;
    }
    u32::from_le_bytes(raw)
}

/// Write a `u16` at a fixed offset, ignoring a range that leaves the block.
fn put_word(block: &mut [u8; HERO_BLOCK_BYTES], at: usize, value: u16) {
    let to = at.saturating_add(2);
    if let Some(slot) = block.get_mut(at..to) {
        slot.copy_from_slice(&value.to_le_bytes());
    }
}

/// Write a `u32` at a fixed offset, ignoring a range that leaves the block.
fn put_dword(block: &mut [u8; HERO_BLOCK_BYTES], at: usize, value: u32) {
    let to = at.saturating_add(4);
    if let Some(slot) = block.get_mut(at..to) {
        slot.copy_from_slice(&value.to_le_bytes());
    }
}

/// Write a byte at a fixed offset, ignoring an offset that leaves the block.
fn put_byte(block: &mut [u8; HERO_BLOCK_BYTES], at: usize, value: u8) {
    if let Some(slot) = block.get_mut(at) {
        *slot = value;
    }
}

// ---------------------------------------------------------------------------
// hero block
// ---------------------------------------------------------------------------

/// The decoded hero block plus the verbatim 212 bytes it was read from.
///
/// `raw` is the authority for the writer: [`HeroPatch::apply`] starts from `raw`, so a byte
/// this crate does not decode — and a byte the patch does not name — survives unchanged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hero {
    /// The whole 212-byte block, unchanged.
    pub raw: [u8; HERO_BLOCK_BYTES],
    /// `+0x04` hero level.
    pub level: u8,
    /// `+0x05` hero name, decoded and cut at the first NUL.
    pub name: String,
    /// `+0x05` the raw 40 units, padding included, so a width-preserving write is possible.
    pub name_units: Vec<u16>,
    /// `+0x65` the 14 base stats in byte order (see [`BASE_STAT_NAMES`]).
    pub base_stats: [u16; BASE_STATS_COUNT],
    /// `+0x81` the 10 ability slots, each `{type, subtype, level}`.
    pub ability_slots: [[u8; 3]; ABILITY_SLOT_COUNT],
    /// `+0xA1` copper.
    pub copper: u32,
    /// `+0xA5` silver.
    pub silver: u32,
    /// `+0xA9` gold.
    pub gold: u32,
    /// `+0xB9` experience.
    pub xp: u32,
    /// `+0xBD` unspent ability points.
    pub ability_points: u8,
    /// `+0xBF` unspent stat points.
    pub stat_points: u8,
    /// `+0x9F` the hero's **head**: a chunk-2049 head id. The engine's figure creation copies
    /// this word into the avatar figure record's head (`+180`), so the block is where a save
    /// keeps the face (FIG-STAT-T3 "the rest of the avatar's record"; SAVE-01-17). 1 in every
    /// sample measured.
    pub head: u16,

    // -- documented unknowns, carried verbatim (E-3; `docs/FORMATS.md` §5.2) ------------
    /// `+0x00` — 100 in every sample measured; meaning unknown.
    pub word_0: u32,
    /// `+0xAD` — 0 in every sample measured; meaning unknown.
    pub word_ad: u32,
    /// `+0xB1` — 0 in every sample measured; meaning unknown.
    pub half_b1: u16,
    /// `+0xB3` — 0 in every sample measured; meaning unknown.
    pub half_b3: u16,
    /// `+0xB5` — 1 in every sample measured; meaning unknown.
    pub word_b5: u32,
    /// The `+0x55` triplet, i.e. the `u32 · u16 · u16` the parent base records as unknown
    /// (candidates HP/mana/stamina) with the repetition at `+0x5D/+0x61/+0x63`.
    pub triplet: (u32, u16, u16),
}

impl Hero {
    /// Decode a hero block. A short block is an error naming the length, never a truncation
    /// to a smaller struct.
    pub fn parse(block: &[u8]) -> R<Self> {
        let raw: [u8; HERO_BLOCK_BYTES] = block
            .get(..HERO_BLOCK_BYTES)
            .and_then(|s| <[u8; HERO_BLOCK_BYTES]>::try_from(s).ok())
            .ok_or_else(|| {
                Error::new(ErrorKind::Parse).context(format!(
                    "hero block is {} bytes, the v8 layout is {HERO_BLOCK_BYTES}",
                    block.len()
                ))
            })?;
        Ok(Self::from_raw(raw))
    }

    /// Decode a hero record in either of the two lengths the game writes it in.
    ///
    /// The char save's `0x1B59` chunk carries the **v8** record (212 bytes) and the map
    /// save's player database carries the same record in the **v5** form (210 bytes); the
    /// two bytes that differ are at the tail, which is zeros in every sample measured. A
    /// record of any other length is an error naming the length.
    pub fn parse_player_record(block: &[u8]) -> R<Self> {
        match block.len() {
            HERO_BLOCK_BYTES => Self::parse(block),
            HERO_BLOCK_BYTES_V5 => {
                let mut raw = [0u8; HERO_BLOCK_BYTES];
                let head = raw.get_mut(..HERO_BLOCK_BYTES_V5).ok_or_else(|| {
                    Error::new(ErrorKind::Internal).context("the v5 head no longer fits the block")
                })?;
                let bytes = block.get(..HERO_BLOCK_BYTES_V5).ok_or_else(|| {
                    Error::new(ErrorKind::Parse)
                        .context("the v5 player record is shorter than its own layout")
                })?;
                head.copy_from_slice(bytes);
                Ok(Self::from_raw(raw))
            }
            other => Err(Error::new(ErrorKind::Parse).context(format!(
                "player record is {other} bytes, the v5 layout is {HERO_BLOCK_BYTES_V5} and the \
                 v8 layout is {HERO_BLOCK_BYTES}"
            ))),
        }
    }

    /// Decode an already-sized block.
    pub fn from_raw(raw: [u8; HERO_BLOCK_BYTES]) -> Self {
        let mut base_stats = [0u16; BASE_STATS_COUNT];
        for (i, slot) in base_stats.iter_mut().enumerate() {
            *slot = word(&raw, BASE_STATS_OFFSET.saturating_add(i.saturating_mul(2)));
        }
        let mut ability_slots = [[0u8; 3]; ABILITY_SLOT_COUNT];
        for (i, slot) in ability_slots.iter_mut().enumerate() {
            let at = ABILITY_OFFSET.saturating_add(i.saturating_mul(3));
            let b0 = raw.get(at).copied().unwrap_or(0);
            let b1 = raw.get(at.saturating_add(1)).copied().unwrap_or(0);
            let b2 = raw.get(at.saturating_add(2)).copied().unwrap_or(0);
            *slot = [b0, b1, b2];
        }
        let mut name_units = Vec::with_capacity(HERO_NAME_UNITS);
        for i in 0..HERO_NAME_UNITS {
            name_units.push(word(
                &raw,
                HERO_NAME_OFFSET.saturating_add(i.saturating_mul(2)),
            ));
        }
        let name: String = name_units
            .iter()
            .copied()
            .take_while(|u| *u != 0)
            .filter_map(|u| char::from_u32(u32::from(u)))
            .collect();
        Self {
            level: raw.get(0x04).copied().unwrap_or(0),
            name,
            name_units,
            base_stats,
            ability_slots,
            copper: dword(&raw, COPPER_OFFSET),
            silver: dword(&raw, SILVER_OFFSET),
            gold: dword(&raw, GOLD_OFFSET),
            xp: dword(&raw, XP_OFFSET),
            ability_points: raw.get(ABILITY_POINTS_OFFSET).copied().unwrap_or(0),
            stat_points: raw.get(STAT_POINTS_OFFSET).copied().unwrap_or(0),
            word_0: dword(&raw, 0x00),
            head: word(&raw, 0x9F),
            word_ad: dword(&raw, 0xAD),
            half_b1: word(&raw, 0xB1),
            half_b3: word(&raw, 0xB3),
            word_b5: dword(&raw, 0xB5),
            triplet: (
                dword(&raw, TRIPLET_OFFSET),
                word(&raw, 0x59),
                word(&raw, 0x5B),
            ),
            raw,
        }
    }

    /// The 14 base stats paired with their lane names, in byte order.
    pub fn base_stats_named(&self) -> Vec<(&'static str, u16)> {
        BASE_STAT_NAMES
            .iter()
            .copied()
            .zip(self.base_stats.iter().copied())
            .collect()
    }

    /// How many of the 10 ability slots hold the `FF FF FF` empty marker.
    pub fn empty_ability_slots(&self) -> usize {
        self.ability_slots
            .iter()
            .filter(|s| **s == EMPTY_SLOT)
            .count()
    }

    /// Whether the `+0x55` triplet is repeated at `+0x5D/+0x61/+0x63`.
    ///
    /// The parent base records the repetition from one reconstructed source (`reported`);
    /// this crate re-measures it over the corpus and the census counts the corroboration.
    pub fn triplet_is_repeated(&self) -> bool {
        self.triplet
            == (
                dword(&self.raw, 0x5D),
                word(&self.raw, 0x61),
                word(&self.raw, 0x63),
            )
    }

    /// `true` when every one of the four resistances is at most 30 and every speed at most
    /// 100 — the caps the parent base quotes. A cheap sanity check on the lane boundaries.
    pub fn caps_hold(&self) -> bool {
        let resistances = self.base_stats.iter().skip(7).take(4).all(|v| *v <= 30);
        let speeds = self.base_stats.iter().skip(11).all(|v| *v <= 100);
        resistances && speeds
    }
}

// ---------------------------------------------------------------------------
// item records
// ---------------------------------------------------------------------------

/// One item record as stored: 10 opaque bytes.
///
/// The sub-layout is **unknown** (E-3). `[RW]` refuted `A` and `X` as fields, and splitting
/// the record into five `u16` lanes here is a *shape* observation only: [`RawRecord::lane`]
/// returns the value of a lane, never a meaning. The writer copies these bytes verbatim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RawRecord {
    pub bytes: [u8; ITEM_RECORD_BYTES],
}

impl RawRecord {
    /// Build from a 10-byte slice; a short slice is an error, not a zero fill.
    pub fn parse(bytes: &[u8]) -> R<Self> {
        let raw: [u8; ITEM_RECORD_BYTES] = bytes
            .get(..ITEM_RECORD_BYTES)
            .and_then(|s| <[u8; ITEM_RECORD_BYTES]>::try_from(s).ok())
            .ok_or_else(|| {
                Error::new(ErrorKind::Parse).context(format!(
                    "item record is {} bytes, the documented record is {ITEM_RECORD_BYTES}",
                    bytes.len()
                ))
            })?;
        Ok(Self { bytes: raw })
    }

    /// The value of one of the five `u16` lanes (0..5), or `None` out of range.
    pub fn lane(&self, index: usize) -> Option<u16> {
        let at = index.checked_mul(2)?;
        let lo = self.bytes.get(at).copied()?;
        let hi = self.bytes.get(at.checked_add(1)?).copied()?;
        Some(u16::from_le_bytes([lo, hi]))
    }

    /// The five lane values in byte order.
    pub fn lanes(&self) -> [u16; ITEM_WORDS] {
        let mut out = [0u16; ITEM_WORDS];
        for (i, slot) in out.iter_mut().enumerate() {
            *slot = self.lane(i).unwrap_or(0);
        }
        out
    }

    /// The raw value of the item-id lane (bytes `4..6`), empty marker included.
    pub fn item_id_raw(&self) -> u16 {
        self.lane(ITEM_ID_LANE).unwrap_or(0)
    }

    /// The item id this record references, or `None` for an empty slot.
    ///
    /// `0` is the measured empty marker: the shipped item table's ids run `22..=7474`, so
    /// `0` is not an item, and in the retail corpus the 22 records whose id lane is `0` are
    /// exactly the records whose lane 3 is `0` as well. The meaning of this lane is
    /// `verified` (see [`ITEM_ID_LANE`]); the rest of the record stays unknown.
    pub fn item_id(&self) -> Option<u16> {
        match self.item_id_raw() {
            0 => None,
            id => Some(id),
        }
    }
}

/// A descriptive census of the five opaque lanes.
///
/// This is recorded because it is the cheapest possible evidence for whoever closes E-3 and
/// it asserts nothing about any lane. All numbers are `measured` over the population the
/// caller hands in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ItemLaneStats {
    pub min: u16,
    pub max: u16,
    pub distinct: usize,
    pub most_common: u16,
}

/// The lane census of one char save's item records, or `None` with no records.
pub fn lane_census(records: &[RawRecord]) -> Option<[ItemLaneStats; ITEM_WORDS]> {
    if records.is_empty() {
        return None;
    }
    let mut out = [ItemLaneStats {
        min: 0,
        max: 0,
        distinct: 0,
        most_common: 0,
    }; ITEM_WORDS];
    for (lane, slot) in out.iter_mut().enumerate() {
        let mut values: Vec<u16> = records.iter().filter_map(|r| r.lane(lane)).collect();
        values.sort_unstable();
        let mut distinct = 0usize;
        let mut best = 0u16;
        let mut best_count = 0usize;
        let mut run = 0usize;
        let mut previous: Option<u16> = None;
        for value in &values {
            if previous == Some(*value) {
                run = run.saturating_add(1);
            } else {
                run = 1;
                previous = Some(*value);
            }
            if run > best_count {
                best_count = run;
                best = *value;
            }
        }
        let mut previous: Option<u16> = None;
        for value in &values {
            if previous != Some(*value) {
                distinct = distinct.saturating_add(1);
                previous = Some(*value);
            }
        }
        *slot = ItemLaneStats {
            min: values.first().copied().unwrap_or(0),
            max: values.last().copied().unwrap_or(0),
            distinct,
            most_common: best,
        };
    }
    Some(out)
}

// ---------------------------------------------------------------------------
// typed edit
// ---------------------------------------------------------------------------

/// A typed edit to a hero block. `None` leaves the field exactly as it was read.
///
/// Every field here is written from its typed value; every byte outside the fields a patch
/// touches is copied from the source file verbatim (`docs/FORMATS.md` §5.3). The hero name
/// takes **raw units**, not a `String`, because the on-disk form is UTF-16LE with no
/// terminator and a width-preserving edit is the only honest kind.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeroPatch {
    pub level: Option<u8>,
    /// Up to 40 units; the span beyond the given units keeps its source bytes.
    pub name_units: Option<Vec<u16>>,
    pub base_stats: Option<[u16; BASE_STATS_COUNT]>,
    pub ability_slots: Option<[[u8; 3]; ABILITY_SLOT_COUNT]>,
    pub copper: Option<u32>,
    pub silver: Option<u32>,
    pub gold: Option<u32>,
    pub xp: Option<u32>,
    pub ability_points: Option<u8>,
    pub stat_points: Option<u8>,
}

impl HeroPatch {
    /// Apply the patch to a block and return which byte offsets inside the block it wrote.
    ///
    /// The offsets are what the round-trip test diffs against: `write_with_hero` must never
    /// touch a byte outside [`HeroPatch::touched`].
    pub fn apply(&self, block: &mut [u8; HERO_BLOCK_BYTES]) -> Vec<(usize, usize)> {
        let mut touched: Vec<(usize, usize)> = Vec::new();
        if let Some(level) = self.level {
            put_byte(block, 0x04, level);
            touched.push((0x04, 1));
        }
        if let Some(units) = &self.name_units {
            let take = units.len().min(HERO_NAME_UNITS);
            for (i, unit) in units.iter().take(take).enumerate() {
                put_word(
                    block,
                    HERO_NAME_OFFSET.saturating_add(i.saturating_mul(2)),
                    *unit,
                );
            }
            // The field is fixed-width: whatever the source held past the new name must be
            // zeroed, or a shorter name leaves the old one's tail behind ("Arika" + "ving").
            for i in take..HERO_NAME_UNITS {
                put_word(
                    block,
                    HERO_NAME_OFFSET.saturating_add(i.saturating_mul(2)),
                    0,
                );
            }
            touched.push((HERO_NAME_OFFSET, HERO_NAME_BYTES));
        }
        if let Some(stats) = &self.base_stats {
            for (i, value) in stats.iter().enumerate() {
                put_word(
                    block,
                    BASE_STATS_OFFSET.saturating_add(i.saturating_mul(2)),
                    *value,
                );
            }
            touched.push((BASE_STATS_OFFSET, BASE_STATS_COUNT.saturating_mul(2)));
        }
        if let Some(slots) = &self.ability_slots {
            for (i, slot) in slots.iter().enumerate() {
                let at = ABILITY_OFFSET.saturating_add(i.saturating_mul(3));
                if let Some(dst) = block.get_mut(at..at.saturating_add(3)) {
                    dst.copy_from_slice(slot);
                }
            }
            touched.push((ABILITY_OFFSET, ABILITY_SLOT_COUNT.saturating_mul(3)));
        }
        if let Some(v) = self.copper {
            put_dword(block, COPPER_OFFSET, v);
            touched.push((COPPER_OFFSET, 4));
        }
        if let Some(v) = self.silver {
            put_dword(block, SILVER_OFFSET, v);
            touched.push((SILVER_OFFSET, 4));
        }
        if let Some(v) = self.gold {
            put_dword(block, GOLD_OFFSET, v);
            touched.push((GOLD_OFFSET, 4));
        }
        if let Some(v) = self.xp {
            put_dword(block, XP_OFFSET, v);
            touched.push((XP_OFFSET, 4));
        }
        if let Some(v) = self.ability_points {
            put_byte(block, ABILITY_POINTS_OFFSET, v);
            touched.push((ABILITY_POINTS_OFFSET, 1));
        }
        if let Some(v) = self.stat_points {
            put_byte(block, STAT_POINTS_OFFSET, v);
            touched.push((STAT_POINTS_OFFSET, 1));
        }
        touched
    }

    /// The hero-block byte ranges this patch writes, as `(offset, length)` pairs.
    ///
    /// This is the documented field set of the writer rule: a diff between the source and
    /// a written file must fall entirely inside these ranges (plus the container's own
    /// re-encoded descriptor and zlib stream for the one chunk that changed).
    pub fn touched(&self) -> Vec<(usize, usize)> {
        let mut block = [0u8; HERO_BLOCK_BYTES];
        self.apply(&mut block)
    }

    /// Whether an offset inside the hero block is one this patch writes.
    pub fn touches(&self, offset: usize) -> bool {
        self.touched()
            .iter()
            .any(|(at, len)| offset >= *at && offset < at.saturating_add(*len))
    }
}

// ---------------------------------------------------------------------------
// the char save
// ---------------------------------------------------------------------------

/// Where the interesting bytes of a char payload live, for the writer and the diff report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CharOffsets {
    /// Index of the `0x1B59` chunk in the container's chunk list.
    pub chunk_index: usize,
    /// The full v3 id word of the hero chunk (normally `0x0001_B59`).
    pub chunk_id: u32,
    /// The chunk format version (8 for the v8 layout).
    pub chunk_version: u16,
    /// Hero block start inside the decoded payload.
    pub hero_at: usize,
    /// Item-record count word inside the decoded payload.
    pub count_at: usize,
    /// First item record inside the decoded payload.
    pub items_at: usize,
    /// Decoded payload length.
    pub payload_len: usize,
    /// Bytes after the last item record; 0 in every sample measured.
    pub trailing: usize,
}

/// The `0x1B59` v8 payload the engine's writer builds (0x00586BA0, then the hero block writer
/// 0x005A1940): label (the file name without `.sav`), path, time, the four header words
/// `u16 0, u32 1, u32 0, u8 0` every retail sample holds, the 212-byte block, and the item list
/// as a count and 10-byte records. [`CharSave::parse`] reads it back.
pub fn encode_payload(
    label: &str,
    path: &str,
    timestamp: u32,
    hero: &[u8; HERO_BLOCK_BYTES],
    records: &[[u8; ITEM_RECORD_BYTES]],
) -> Vec<u8> {
    let mut out = Vec::new();
    for text in [label, path] {
        let units: Vec<u16> = text.encode_utf16().collect();
        out.extend_from_slice(&u32::try_from(units.len()).unwrap_or(u32::MAX).to_le_bytes());
        for unit in units {
            out.extend_from_slice(&unit.to_le_bytes());
        }
    }
    out.extend_from_slice(&timestamp.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.push(0);
    out.extend_from_slice(hero);
    out.extend_from_slice(
        &u32::try_from(records.len())
            .unwrap_or(u32::MAX)
            .to_le_bytes(),
    );
    for record in records {
        out.extend_from_slice(record);
    }
    out
}

/// A parsed char save: the typed view of chunk `0x1B59` v8.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CharSave {
    /// The char name, decoded.
    pub name: String,
    /// The save path, decoded.
    pub path: String,
    /// Unix seconds.
    pub timestamp: u32,
    /// `u16` that reads 0 in every sample measured.
    pub word_zero: u16,
    /// `u32` that reads 1 in every sample measured.
    pub word_one: u32,
    /// `u32` that reads 0 in every sample measured.
    pub word_two: u32,
    /// `u8` that reads 0 in every sample measured.
    pub byte_zero: u8,
    /// The hero block.
    pub hero: Hero,
    /// The item records, verbatim.
    pub items: Vec<RawRecord>,
    /// The decoded payload, verbatim — the writer edits a copy of this.
    pub payload: Vec<u8>,
    /// Where each part sits in `payload`.
    pub offsets: CharOffsets,
    /// The sealed coverage map for the hero chunk (a total partition of `payload`).
    pub coverage: Vec<Span>,
}

impl CharSave {
    /// Parse the decoded payload of a `0x1B59` chunk.
    pub fn parse(chunk_index: usize, chunk_id: u32, chunk_version: u16, payload: &[u8]) -> R<Self> {
        let payload_len = payload.len();
        let mut cursor = Cursor::new(payload);
        let name = WStr::read(&mut cursor)?;
        let path = WStr::read(&mut cursor)?;
        let timestamp = cursor.u32()?;
        let word_zero = cursor.u16()?;
        let word_one = cursor.u32()?;
        let word_two = cursor.u32()?;
        let byte_zero = cursor.u8()?;
        let hero_at = cursor.position();
        let hero = Hero::parse(cursor.bytes(HERO_BLOCK_BYTES)?)?;
        let count_at = cursor.position();
        let count = cursor.u32()?;
        let items_at = cursor.position();
        let remaining = payload_len.saturating_sub(items_at);
        // Bound the count against the payload *before* allocating, and refuse a count that
        // runs past the end instead of clamping it: a truncated save is a named failure.
        if count > MAX_ITEM_RECORDS {
            return Err(Error::new(ErrorKind::Limit).context(format!(
                "chunk 0x{chunk_id:08x} declares {count} item records, above the \
                 {MAX_ITEM_RECORDS} ceiling"
            )));
        }
        let count_usize = usize::try_from(count)
            .map_err(|_| Error::new(ErrorKind::Limit).context("item count does not fit usize"))?;
        let needed = count_usize.checked_mul(ITEM_RECORD_BYTES).ok_or_else(|| {
            Error::new(ErrorKind::Limit).context("item record count overflows the byte length")
        })?;
        if needed > remaining {
            return Err(Error::new(ErrorKind::Parse).context(format!(
                "chunk 0x{chunk_id:08x} declares {count} item records ({needed} bytes) but \
                 only {remaining} bytes follow the count word"
            )));
        }
        let mut items = Vec::with_capacity(count_usize.min(4096));
        for i in 0..count_usize {
            let at = items_at.saturating_add(i.saturating_mul(ITEM_RECORD_BYTES));
            let slice = payload
                .get(at..at.saturating_add(ITEM_RECORD_BYTES))
                .unwrap_or(&[]);
            items.push(RawRecord::parse(slice)?);
        }
        let trailing = remaining.saturating_sub(needed);

        let offsets = CharOffsets {
            chunk_index,
            chunk_id,
            chunk_version,
            hero_at,
            count_at,
            items_at,
            payload_len,
            trailing,
        };
        let coverage = coverage_map(&offsets, &name, &path);

        Ok(Self {
            name: name.text(),
            path: path.text(),
            timestamp,
            word_zero,
            word_one,
            word_two,
            byte_zero,
            hero,
            items,
            payload: payload.to_vec(),
            offsets,
            coverage,
        })
    }

    /// The number of item records.
    pub fn item_count(&self) -> usize {
        self.items.len()
    }

    /// The lane census over this save's item records (descriptive; asserts no field meaning).
    pub fn lane_census(&self) -> Option<[ItemLaneStats; ITEM_WORDS]> {
        lane_census(&self.items)
    }

    /// The item ids this save's records reference, in record order; `0` marks an empty slot.
    ///
    /// This is the raw lane, not [`RawRecord::item_id`], so a caller that wants to count the
    /// empty slots and the distinct ids in one pass does not have to special-case `None`.
    pub fn item_ids(&self) -> Vec<u16> {
        self.items.iter().map(RawRecord::item_id_raw).collect()
    }

    /// How many records carry the measured empty-slot marker `0` in the item-id lane.
    pub fn empty_item_slots(&self) -> usize {
        self.items.iter().filter(|r| r.item_id().is_none()).count()
    }
}

/// Build the closed coverage partition for one char-save payload.
///
/// Every range the reader decodes is `Typed` and carries the field name it was read into;
/// the item records and the hero tail stay `Unknown` with the reason attached. The result
/// tiles `[0, payload_len)` exactly, which is what makes
/// [`SaveFile::coverage_report`](crate::SaveFile::coverage_report) able to report a hole.
fn coverage_map(offsets: &CharOffsets, name: &WStr, path: &WStr) -> Vec<Span> {
    let chunk_id = offsets.chunk_id;
    let len = offsets.payload_len;
    let mut b = CoverageBuilder::new();
    // A builder cannot fail here: every range is derived from the cursor position of a
    // read that already succeeded, so each is inside the payload by construction. The
    // results are checked and the coverage test asserts the partition is exact.
    let mut at = 0usize;
    let _ = b.typed(
        chunk_id,
        at,
        at.saturating_add(name.encoded_len()),
        "char_name",
        len,
    );
    at = at.saturating_add(name.encoded_len());
    let _ = b.typed(
        chunk_id,
        at,
        at.saturating_add(path.encoded_len()),
        "save_path",
        len,
    );
    at = at.saturating_add(path.encoded_len());
    let _ = b.typed(chunk_id, at, at.saturating_add(4), "timestamp", len);
    at = at.saturating_add(4);
    let _ = b.typed(chunk_id, at, at.saturating_add(2), "word_zero", len);
    at = at.saturating_add(2);
    let _ = b.typed(chunk_id, at, at.saturating_add(4), "word_one", len);
    at = at.saturating_add(4);
    let _ = b.typed(chunk_id, at, at.saturating_add(4), "word_two", len);
    at = at.saturating_add(4);
    let _ = b.typed(chunk_id, at, at.saturating_add(1), "byte_zero", len);
    debug_assert_eq!(at.saturating_add(1), offsets.hero_at);

    // The hero block, field by field. Offsets are relative to the block start.
    let h = offsets.hero_at;
    let ft = |b: &mut CoverageBuilder, at: usize, end: usize, label: &'static str| {
        let _ = b.typed(chunk_id, at, end, label, len);
    };
    let fu = |b: &mut CoverageBuilder, at: usize, end: usize, label: &'static str| {
        let _ = b.unknown(chunk_id, at, end, label, len);
    };
    ft(&mut b, h, h.saturating_add(4), "hero.word_0");
    ft(
        &mut b,
        h.saturating_add(0x04),
        h.saturating_add(0x05),
        "hero.level",
    );
    ft(
        &mut b,
        h.saturating_add(HERO_NAME_OFFSET),
        h.saturating_add(HERO_NAME_OFFSET.saturating_add(HERO_NAME_BYTES)),
        "hero.name",
    );
    ft(
        &mut b,
        h.saturating_add(TRIPLET_OFFSET),
        h.saturating_add(0x59),
        "hero.triplet.word",
    );
    ft(
        &mut b,
        h.saturating_add(0x59),
        h.saturating_add(0x5B),
        "hero.triplet.half_a",
    );
    ft(
        &mut b,
        h.saturating_add(0x5B),
        h.saturating_add(0x5D),
        "hero.triplet.half_b",
    );
    ft(
        &mut b,
        h.saturating_add(0x5D),
        h.saturating_add(BASE_STATS_OFFSET),
        "hero.triplet.repeat",
    );
    ft(
        &mut b,
        h.saturating_add(BASE_STATS_OFFSET),
        h.saturating_add(ABILITY_OFFSET),
        "hero.base_stats",
    );
    ft(
        &mut b,
        h.saturating_add(ABILITY_OFFSET),
        h.saturating_add(0x9F),
        "hero.ability_slots",
    );
    ft(
        &mut b,
        h.saturating_add(0x9F),
        h.saturating_add(0xA1),
        "hero.head",
    );
    ft(
        &mut b,
        h.saturating_add(0xA1),
        h.saturating_add(0xA5),
        "hero.copper",
    );
    ft(
        &mut b,
        h.saturating_add(0xA5),
        h.saturating_add(0xA9),
        "hero.silver",
    );
    ft(
        &mut b,
        h.saturating_add(0xA9),
        h.saturating_add(0xAD),
        "hero.gold",
    );
    ft(
        &mut b,
        h.saturating_add(0xAD),
        h.saturating_add(0xB1),
        "hero.word_ad",
    );
    ft(
        &mut b,
        h.saturating_add(0xB1),
        h.saturating_add(0xB3),
        "hero.half_b1",
    );
    ft(
        &mut b,
        h.saturating_add(0xB3),
        h.saturating_add(0xB5),
        "hero.half_b3",
    );
    ft(
        &mut b,
        h.saturating_add(0xB5),
        h.saturating_add(0xB9),
        "hero.word_b5",
    );
    ft(
        &mut b,
        h.saturating_add(0xB9),
        h.saturating_add(0xBD),
        "hero.xp",
    );
    ft(
        &mut b,
        h.saturating_add(0xBD),
        h.saturating_add(0xBE),
        "hero.ability_points",
    );
    ft(
        &mut b,
        h.saturating_add(0xBE),
        h.saturating_add(0xBF),
        "hero.pad_be",
    );
    ft(
        &mut b,
        h.saturating_add(0xBF),
        h.saturating_add(0xC0),
        "hero.stat_points",
    );
    ft(
        &mut b,
        h.saturating_add(0xC0),
        h.saturating_add(0xC1),
        "hero.pad_c0",
    );
    fu(
        &mut b,
        h.saturating_add(0xC1),
        h.saturating_add(HERO_BLOCK_BYTES),
        "hero.tail_0xc1",
    );

    let count_at = offsets.count_at;
    let _ = b.typed(
        chunk_id,
        count_at,
        count_at.saturating_add(4),
        "item_count",
        len,
    );
    let _ = b.unknown(
        chunk_id,
        offsets.items_at,
        len,
        "item_records_10b_sublayout_unknown",
        len,
    );
    b.seal(chunk_id, len)
}
