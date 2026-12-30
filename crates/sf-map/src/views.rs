// SPDX-License-Identifier: GPL-3.0-or-later
//! Typed projections over the documented chunk families (`docs/FORMATS.md` §6).
//!
//! Rules: (a) a view carries exactly the documented fields plus the record’s raw bytes for
//! the parts the format leaves unnamed — nothing is guessed; (b) a view over a family whose
//! per-record size varies by chunk version resolves the size from the chunk’s **version** (never
//! from the payload length, which can close by coincidence) and records which one it used;
//! (c) anything without a documented layout is [`OpaqueBlock`] and its bytes survive.

use crate::cell::PackedCell;
use crate::ids;
use crate::payload::{le_u16, le_u32, le_u8, short_read};
use serde::{Deserialize, Serialize};

/// A failure to build a view: chunk id, family, and why.
#[derive(Clone, Debug)]
pub struct ViewError {
    pub chunk_id: u32,
    pub family: String,
    pub message: String,
}

impl std::fmt::Display for ViewError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "chunk 0x{:x} ({}): {}",
            self.chunk_id, self.family, self.message
        )
    }
}

/// Chunk `0x2`: `{u16 mapSize, u8, mapSize² tile types}` — one byte per cell indexing the
/// map's tile table (terrain type), **not** a height: the engine's loader stores it as the cell's
/// type byte (docs/spec/MAP-01.md). The heights are the slot columns ([`SlotColumn`];
/// [`crate::MapDocument::height_field`]). Closure `3 + mapSize²` is asserted by the caller; the
/// `u8` is stored uninterpreted.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TileLayer {
    pub map_size: u16,
    pub unknown_u8: u8,
    pub tiles: Vec<u8>,
}

impl TileLayer {
    pub fn parse(chunk_id: u32, p: &[u8]) -> Result<Self, ViewError> {
        let map_size =
            le_u16(p, 0).ok_or_else(|| short(chunk_id, "tile layer", "mapSize", 2, p.len()))?;
        let unknown_u8 =
            le_u8(p, 2).ok_or_else(|| short(chunk_id, "tile layer", "flags", 1, p.len()))?;
        let need = 3usize + (map_size as usize) * (map_size as usize);
        if p.len() < need {
            return Err(short(chunk_id, "tile layer", "tiles", need, p.len()));
        }
        let tiles = p.get(3..need).unwrap_or(&[]).to_vec();
        Ok(Self {
            map_size,
            unknown_u8,
            tiles,
        })
    }

    /// The tile-type byte at `(x, y)` in row-major order.
    pub fn tile_at(&self, x: usize, y: usize) -> Option<u8> {
        let idx = y.checked_mul(self.map_size as usize)?.checked_add(x)?;
        self.tiles.get(idx).copied()
    }
}

fn short(chunk_id: u32, family: &str, field: &str, need: usize, have: usize) -> ViewError {
    ViewError {
        chunk_id,
        family: family.to_string(),
        message: short_read(family, field, need, have),
    }
}

/// One row of the height field (`(row<<16)|6`, `slot` = the row): `mapSize × u16` heights, in the
/// engine's height units (0.01 world units each; docs/spec/MAP-01.md, CAM-01).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SlotColumn {
    pub slot: u16,
    pub samples: Vec<u16>,
}

impl SlotColumn {
    pub fn parse(chunk_id: u32, slot: u16, map_size: usize, p: &[u8]) -> Result<Self, ViewError> {
        let want = map_size.checked_mul(2).unwrap_or(0);
        if p.len() < want {
            return Err(ViewError {
                chunk_id,
                family: "slot".into(),
                message: short_read("slot", "samples", want, p.len()),
            });
        }
        let mut samples = Vec::with_capacity(map_size);
        for i in 0..map_size {
            let at = i.saturating_mul(2);
            if let Some(v) = le_u16(p, at) {
                samples.push(v);
            }
        }
        Ok(Self { slot, samples })
    }
}

/// Chunk `0xB`: a **building placement** (RTS-01-41, the engine's reader at `0x006DA6E0`). The
/// record is 9 B on v1, 10 B on v2 (a level byte) and 11 B on v3 (a third `u8`, the race), chosen
/// by the chunk's own version.
///
/// The name (`CreoPlacement`, and the field names below) is **kept for compatibility and is
/// refuted** — the record carries no figure id at all:
///
/// * the **leading pair** (`id_low`, `id_high`) is the placement's **map cell**: it is inside the
///   map's own size for **4,450 / 4,450** records (measured, `docs/FORMATS.md` §6), and the engine
///   CONCAT22s it into one argument that the *building* loader splits back as a grid cell;
/// * the **`+8` byte** (`a`) is a **chunk-2029 `BuildingID`**: re-measured over the 181-map
///   corpus (138 maps carry the chunk, 4,450 records), **4,450 / 4,450** records resolve into that
///   table's key column and **0** land in one of its 6 in-range gaps (a uniform draw over the
///   key column's own range would hit ≈125);
/// * the `+4` word (`x`) and the `+6` word (`y`) are unnamed; the `+6` word is **0** in every
///   record of the corpus, and the `+4` word's 169 distinct values are mostly multiples of 5 (with
///   a tail at `≡ 4 (mod 5)`) — the distribution of an angle, but its unit and its frame stay
///   `unknown`;
/// * the `+9` byte (`b`, v2 and v3 only) and the `+10` byte (`c`, v3 only) are unnamed; `b` is
///   constant within a map for 99 of the 138 maps that carry the chunk, `c` for 95.
///
/// What the engine does with a placement is **not** read here: see
/// retired sf-sim, `terrain.rs` for why the placement's **cell footprint** is not derivable
/// from the map (`evidence/wave-af-09-building.md`).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CreoPlacement {
    /// The placement's cell `x` — the leading word of the record.
    pub id_low: u16,
    /// The placement's cell `y` — the second leading word.
    pub id_high: u16,
    /// The record's `+4` word: **meaning unestablished** (the distribution of an angle).
    pub x: u16,
    /// The record's `+6` word: **meaning unestablished**; `0` in every corpus record.
    pub y: u16,
    /// The record's `+8` byte: the **chunk-2029 `BuildingID`** the placement names.
    pub a: u8,
    /// The record's `+9` byte (**v2 and v3 records only**): **meaning unestablished**.
    pub b: Option<u8>,
    /// The record's `+10` byte (**v3 records only**): **meaning unestablished**.
    pub c: Option<u8>,
}

impl CreoPlacement {
    pub fn parse(chunk_id: u32, p: &[u8]) -> Result<Self, ViewError> {
        let id_low = le_u16(p, 0).ok_or_else(|| short(chunk_id, "creo", "idLow", 2, p.len()))?;
        let id_high = le_u16(p, 2).ok_or_else(|| short(chunk_id, "creo", "idHigh", 2, p.len()))?;
        let x = le_u16(p, 4).ok_or_else(|| short(chunk_id, "creo", "x", 2, p.len()))?;
        let y = le_u16(p, 6).ok_or_else(|| short(chunk_id, "creo", "y", 2, p.len()))?;
        let a = le_u8(p, 8).ok_or_else(|| short(chunk_id, "creo", "a", 1, p.len()))?;
        let b = le_u8(p, 9);
        let c = le_u8(p, 10);
        Ok(Self {
            id_low,
            id_high,
            x,
            y,
            a,
            b,
            c,
        })
    }

    /// `(idHigh << 16) | idLow` — **the packed map cell**, not a creo id.
    ///
    /// The name is kept for compatibility and is **refuted**: the leading pair is inside the
    /// map's own size for 4,450 / 4,450 `0x0B` records (measured, `docs/FORMATS.md` §6), and the
    /// engine CONCAT22s it into one argument that the building loader splits back as a grid cell.
    /// The record's `+8` byte is a chunk-2029 `BuildingID`
    /// (`evidence/wave-q-04-placement.md`), so no field of this family is a figure id.
    pub fn creo_id(&self) -> u32 {
        (u32::from(self.id_high) << 16) | u32::from(self.id_low)
    }

    /// The placement's **map cell**, as `(x, y)`.
    ///
    /// The leading pair, read as two little-endian words: it is inside the map's own size for
    /// **4,450 / 4,450** corpus records (measured, `docs/FORMATS.md` §6), and the engine
    /// CONCAT22s it into one argument that the building loader splits back as a grid cell.
    pub fn cell(&self) -> (u16, u16) {
        (self.id_low, self.id_high)
    }

    /// The **chunk-2029 `BuildingID`** the placement names (the record's `+8` byte).
    ///
    /// Established by the gap test (`crates/sf-map/tests/placement_reference.rs`): a reference
    /// never names a row that does not exist, so its value set may not land in the key column's
    /// in-range gaps. Re-measured over the 181-map corpus: **4,450 / 4,450** records resolve
    /// into chunk 2029's `BuildingID` key column and **0** land in one of its 6 in-range gaps (a
    /// uniform draw over the same range would hit ≈125). The same byte against chunk 2005's
    /// `CreoID` lands in **1,983** of its 403 in-range gaps, so it is a building id and not a
    /// figure id; and the `u16` at the same offset resolves into **no** building id at all.
    ///
    /// What a building **occupies** is a separate question, and this crate does not answer it:
    /// the footprint is not derivable from the database (`evidence/wave-af-09-building.md`).
    pub fn building_id(&self) -> u16 {
        u16::from(self.a)
    }
}

/// The four chunk-2024 `UnitID`s the engine's `0x0C` loader refuses to spawn.
///
/// The loader reads the record's `+6` word (the word this crate exposes as
/// [`ObjectPlacement::unit_id`]) into its `type` argument and creates a figure only when the type
/// is known **and** is not one of these four (`sfreslo`'s `P04_map_format_semantics.md` §3.5,
/// attested in the v1.66 game; the rewrite's own reader still creates the entity, which its notes
/// record as a defect). The claim that matters here is the corpus half: in the shipped database
/// all four rows are named `... (DO NOT PLACE!)`, and **0** of the 14,871 placed records carries
/// any of them (`measured`, `tests/placement_gate.rs`). The loader's *other* conjunct — that the
/// type is known — is not decoded by this crate; its measured consequence is that every placed
/// word is a `Units` row (`UnitID`).
pub const LOADER_SKIPPED_UNIT_IDS: [u16; 4] = [0x339, 0x33A, 0x341, 0x342];

/// Chunk `0xC`: a unit/object record; 13 B (chunk v4) or 14 B (chunk v5), chosen by the
/// chunk's own version — never by the payload length (a v4 payload can also be a multiple of
/// 14, and a version is evidence where a divisibility is not).
///
/// The **leading** pair `w0, w1` is the placement's map cell (measured in-grid for
/// 14,871 / 14,871 records over the 181-map corpus; retired sf-sim, `placement.rs` reads it
/// and carries the same measurement). The words after it are **not** a `{cellX, cellY, owner}`
/// triple: the pair at bytes 6 / 8 is inside the map size for only 25.68% of records (3,819 / 14,871)
/// (`evidence/wave-i-09-terrain.md` §7.1, ledger `WP9-3`), so `docs/FORMATS.md` §6's `[RW]`
/// reading is contradicted. `w3` (byte 6) is established as a **chunk-2024 `UnitID`** — see
/// [`ObjectPlacement::unit_id`]; `w2`, `w4` and `w5` keep neutral names. The bytes after the
/// fixed words stay raw in [`ObjectPlacement::tail`], preserved.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ObjectPlacement {
    /// The placement's cell `x` (leading word).
    pub w0: u16,
    /// The placement's cell `y` (leading word).
    pub w1: u16,
    /// Third word (meaning unestablished).
    pub w2: u16,
    /// Fourth word: the record's `+6` word, established as a **chunk-2024 `UnitID`** (see
    /// [`ObjectPlacement::unit_id`]); **not** a cell coordinate.
    pub w3: u16,
    /// Fifth word (meaning unestablished).
    pub w4: u16,
    /// Sixth word (the word `docs/FORMATS.md` §6 called `owner`; measurement shows 0 for
    /// all 14,871 records, so it is **not** an owner — kept neutral).
    pub w5: u16,
    /// The bytes after the named words, verbatim (1 byte on v4, 2 on v5).
    pub tail: Vec<u8>,
}

impl ObjectPlacement {
    /// The record's `+6` word (`w3`): the **unit the map places**, as a chunk-2024 `UnitID`.
    ///
    /// Measured over the 181-map corpus (Wave Q, `evidence/wave-q-04-placement.md`; pinned by
    /// `tests/placement_reference.rs`): **14,871 / 14,871** `0x0C` records carry a value that
    /// resolves into the `Units` key column (2,617 rows), with **0** of the **265** gaps of that
    /// key column inside the observed range `117..=2982` hit — a uniform draw would hit ≈159 of
    /// them. So the word is a row key of the unit table and not a coincidence.
    ///
    /// It is **not** a chunk-2005 `CreoID`: 143 of its 1,716 distinct values are gaps in the
    /// `Creos` key column. The **figure** (the `Creos` row) is one hop away — `Units.CreoID`
    /// (`Units` row `+4`) resolves for **14,871 / 14,871** of the placed units.
    ///
    /// `sf-map` reads the map and not the database, so this accessor returns the word and names
    /// the reading; the census that proves the reading reads the database through `sf-io`.
    pub fn unit_id(&self) -> u16 {
        self.w3
    }

    /// The record's **first owner byte** (`+12`, the first byte of [`Self::tail`]), when the
    /// record carries one.
    ///
    /// Measured over the 181-map corpus (Wave V, `evidence/wave-v-04-placement2.md`): of the
    /// 14,871 records (3,883 at v4, 10,988 at v5) **3,479** carry a non-zero value and **every
    /// one of them is an id in the same map's chunk-`0x2E` clan list** — 0 undeclared — while
    /// 11,392 carry 0 ("no owner"). The `+4` word (`w2`) is 0 for every record and is **not** the
    /// owner. A record whose payload left no tail (a version this view does not model) has no
    /// owner field, and returns `None` rather than a zero.
    ///
    /// The `+13` byte the `sfreslo` rewrite reads as a **second owner** on v5 (668 non-zero
    /// records in the corpus, all value `1`, all declared) is **not** exposed: one value cannot
    /// distinguish an owner from a flag, so it stays `reported` and lives in `tail`.
    pub fn owner_clan(&self) -> Option<u8> {
        self.tail.first().copied()
    }

    /// Whether the record names a unit the engine's `0x0C` loader refuses to spawn.
    ///
    /// The loader reads `+6` into its `type` argument and creates a figure only when the type is
    /// known **and** is not one of [`LOADER_SKIPPED_UNIT_IDS`]; the four rows are named
    /// `... (DO NOT PLACE!)` in the shipped database and **0** of the 14,871 placed records
    /// carries one of them (measured, `tests/placement_gate.rs`).
    pub fn is_loader_skipped(&self) -> bool {
        LOADER_SKIPPED_UNIT_IDS.contains(&self.unit_id())
    }

    /// Parse one record of `len` bytes at `at` in `p`.
    ///
    /// `len` is the record size the caller resolved from the chunk's **version** (13 for v4,
    /// 14 for v5) — it is fixed for every record of a chunk, so a v4 payload that happens to
    /// be a multiple of 14 is still read at a 13-byte stride. A record that does not fit is a
    /// schema error, never a short read: the caller stops at the last complete record and
    /// preserves the remainder rather than slicing past it.
    pub fn parse_at(chunk_id: u32, p: &[u8], at: usize, len: usize) -> Result<Self, ViewError> {
        let end = at.checked_add(len).unwrap_or(p.len());
        let rec = p.get(at..end).ok_or_else(|| ViewError {
            chunk_id,
            family: "object".into(),
            message: short_read("object", "record", len, p.len().saturating_sub(at)),
        })?;
        Ok(Self {
            w0: le_u16(rec, 0).unwrap_or(0),
            w1: le_u16(rec, 2).unwrap_or(0),
            w2: le_u16(rec, 4).unwrap_or(0),
            w3: le_u16(rec, 6).unwrap_or(0),
            w4: le_u16(rec, 8).unwrap_or(0),
            w5: le_u16(rec, 10).unwrap_or(0),
            tail: rec.get(12..).unwrap_or(&[]).to_vec(),
        })
    }
}

/// Chunk `0x1D`: a world-object placement; 8/12/14/16 B by **chunk version** (v1–v3 = 8 B,
/// v4 = 12, v5 = 14, v6 = 16 — `docs/FORMATS.md` §6 and the parent KB). The record size is the
/// version's, never the payload length: a v4 payload can also be a multiple of 16, and the old
/// "divisible by 16" rule read those 15 chunks at a 16-byte stride (`evidence/wave-q-04-placement.md`
/// §5.3, ledger `WP-Q-2`).
///
/// The four leading words (`idLow`, `idHigh`, `objectType`, `pos`) are present on every version.
/// The trailing words are present only on the versions wide enough to carry them: `v17` (bytes
/// 8..12) on v4–v6, `v34` (bytes 12..14) on v5–v6, `v35` (bytes 14..16) on v6 only. An absent
/// word is `None`, **not** a zero — there is no byte there to read (`AGENTS.md` section 1, "Original first").
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorldObjectPlacement {
    pub id_low: u16,
    pub id_high: u16,
    pub object_type: u16,
    pub pos: u16,
    /// Bytes 8..12; `Some` on v4–v6, `None` on the 8-byte v1–v3 records.
    pub v17: Option<u32>,
    /// Bytes 12..14; `Some` on v5–v6, `None` otherwise.
    pub v34: Option<u16>,
    /// Bytes 14..16; `Some` on v6 only, `None` otherwise.
    pub v35: Option<u16>,
    /// The chunk version the record size was resolved from (1..=6 for a shipped map).
    pub version: u8,
}

impl WorldObjectPlacement {
    /// The v6 (16 B) layout, as a convenience over [`WorldObjectPlacement::parse_at`]. Other
    /// versions project their documented prefix through `parse_at`.
    pub fn parse_v6(chunk_id: u32, p: &[u8]) -> Result<Self, ViewError> {
        Self::parse_at(chunk_id, p, 0, 16, 6)
    }

    /// Parse one record of `len` bytes at `at` in `p`, where `len` is the size the chunk's
    /// **version** selected (8/12/14/16). A record that does not fit is a schema error, never a
    /// short read: the caller stops at the last complete record and preserves the remainder.
    ///
    /// The four leading words are read on every size; a trailing word is read only when the
    /// record is wide enough to carry it, and is `None` otherwise.
    pub fn parse_at(
        chunk_id: u32,
        p: &[u8],
        at: usize,
        len: usize,
        version: u16,
    ) -> Result<Self, ViewError> {
        let end = at.checked_add(len).unwrap_or(p.len());
        let rec = p.get(at..end).ok_or_else(|| ViewError {
            chunk_id,
            family: "world_object".into(),
            message: short_read("world_object", "record", len, p.len().saturating_sub(at)),
        })?;
        let id_low =
            le_u16(rec, 0).ok_or_else(|| short(chunk_id, "world_object", "idLow", 2, rec.len()))?;
        let id_high = le_u16(rec, 2)
            .ok_or_else(|| short(chunk_id, "world_object", "idHigh", 2, rec.len()))?;
        let object_type =
            le_u16(rec, 4).ok_or_else(|| short(chunk_id, "world_object", "type", 2, rec.len()))?;
        let pos =
            le_u16(rec, 6).ok_or_else(|| short(chunk_id, "world_object", "pos", 2, rec.len()))?;
        Ok(Self {
            id_low,
            id_high,
            object_type,
            pos,
            v17: if len >= 12 { le_u32(rec, 8) } else { None },
            v34: if len >= 14 { le_u16(rec, 12) } else { None },
            v35: if len >= 16 { le_u16(rec, 14) } else { None },
            version: u8::try_from(version).unwrap_or(u8::MAX),
        })
    }

    /// `(idHigh << 16) | idLow` — **the packed map cell** `(y << 16) | x`, not an identity.
    ///
    /// The name is kept for compatibility and is **misleading**: the engine's `0x1D` loader
    /// CONCAT22s the leading pair into one argument and the placement helper splits it back as
    /// `x = packed & 0xffff`, `y = packed >> 16` (measured in-grid for the overwhelming majority
    /// of the version-correct records, retired sf-sim, `placement.rs`). The record's actual
    /// database reference is [`WorldObjectPlacement::object_type`] — a chunk-2050 `ObjectID`
    /// (`evidence/wave-q-04-placement.md`).
    ///
    /// The cell is also a **blocking** cell: **70.65 %** of the `0x1D` cells in the save lanes of
    /// the same maps carry the engine's own `Blocked` bit (all-or-nothing per object type — 248
    /// types on 100 % and 108 on none), so `sf-sim` closes it as passability precedence 2
    /// (`evidence/wave-z-09-pathing.md` §2; retired sf-sim, `terrain.rs`). The 29.35 % the
    /// engine leaves open are a known over-block: which property of a type decides it is not
    /// established.
    pub fn object_id(&self) -> u32 {
        (u32::from(self.id_high) << 16) | u32::from(self.id_low)
    }
}

/// The chunk-2050 rows the `0x1E` loader accepts: `0x301` and `0x303`..=`0x309`.
///
/// `0x302` (`770`) is **excluded** by the loader (`sfreslo`'s `P04_map_format_semantics.md`
/// §3.5, attested in the v1.66 game), and the corpus agrees exactly: the 1,440 `0x1E` records
/// carry these eight values and no other (`measured`, `tests/placement_gate.rs`). The parent
/// knowledge base's "types `0x301..0x309`" is therefore one value too wide.
pub const SPECIAL_OBJECT_IDS: [u16; 8] = [0x301, 0x303, 0x304, 0x305, 0x306, 0x307, 0x308, 0x309];

/// Chunk `0x1E`: a special object: 9 B.
///
/// The record's `+4` word is a chunk-**2050 `ObjectID`**, not a kind. Its eight distinct values
/// are exactly the special-object rows of the `Objects` catalogue — `769 Bindstone` and the
/// seven racial monuments `771`..`777` — and they are the loader's accepted set
/// [`SPECIAL_OBJECT_IDS`]. The same eight values are also `Units` rows, which is why the key
/// column's gap test is blind here (both columns populate the run `769..=777`); the *names* and
/// the loader's accepted set are the second source. Chunk `0x1D` never carries one of them
/// (0 of 432,187 records), so the two chunks partition the special objects. See
/// `evidence/wave-v-04-placement2.md`.
///
/// The leading pair is the record's packed map cell (in-grid for 1,440 / 1,440 records). The
/// engine passes `+6` as a *position* argument, not a coordinate, and the last byte is not
/// established; those field names are kept for JSON compatibility, and [`Self::object_id`] names
/// the established reading.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SpecialPlacement {
    pub id_low: u16,
    pub id_high: u16,
    /// The record's `+4` word: a chunk-2050 `ObjectID` (see [`Self::object_id`]). The field name
    /// is kept for JSON compatibility; it is not a type/kind.
    pub special_type: u16,
    /// The record's `+6` word. The engine passes it as a position argument; its meaning is
    /// unestablished (the old name `x` is not evidence).
    pub x: u16,
    /// The record's `+8` byte. Meaning unestablished.
    pub y: u8,
}

impl SpecialPlacement {
    pub fn parse(chunk_id: u32, p: &[u8]) -> Result<Self, ViewError> {
        Ok(Self {
            id_low: le_u16(p, 0).ok_or_else(|| short(chunk_id, "special", "idLow", 2, p.len()))?,
            id_high: le_u16(p, 2)
                .ok_or_else(|| short(chunk_id, "special", "idHigh", 2, p.len()))?,
            special_type: le_u16(p, 4)
                .ok_or_else(|| short(chunk_id, "special", "type", 2, p.len()))?,
            x: le_u16(p, 6).ok_or_else(|| short(chunk_id, "special", "x", 2, p.len()))?,
            y: le_u8(p, 8).ok_or_else(|| short(chunk_id, "special", "y", 1, p.len()))?,
        })
    }

    /// The record's `+4` word: a chunk-2050 **`ObjectID`** — the special object the map places.
    ///
    /// Measured over the 181-map corpus (Wave V, `evidence/wave-v-04-placement2.md`; pinned by
    /// `tests/placement_gate.rs`): `1,440` records carry exactly `8` distinct values,
    /// `{0x301, 0x303..=0x309}` ([`SPECIAL_OBJECT_IDS`]); all `1,440` resolve as `Objects` rows
    /// **and** as `Units` rows (so the gap test cannot decide); the leading pair is in-grid for
    /// `1,440 / 1,440`; and `0` of the `432,187` `0x1D` records carries one of them.
    ///
    /// The `Objects` rows are `769 Bindstone`, `771 Human Monument`, `772 Dwarf Monument`,
    /// `773 Elf Monument`, `774 Darkelf Monument`, `775 Orc Monument`, `776 Troll Monument`,
    /// `777 Hero Monument`. The loader passes the word as the `type` argument of the **same**
    /// placement helper that receives `0x1D`'s `ObjectID`, and its guard is a range check on the
    /// value (`0x301`, or `0x302 < value < 0x30A`) — a dispatch on the catalogue key, not an
    /// independent enum tag (`evidence/wave-v-04-placement2.md` §3.4). The `Units` rows with the
    /// same values are unrelated creatures (`769 Frost Thing`,
    /// `775 DO NOT PLACE! BUG-UNIT! PLEASE REPORT!`), so the `Units` reading is **refuted** by
    /// meaning, not by a gap.
    pub fn object_id(&self) -> u16 {
        self.special_type
    }
}

/// Chunk `0x23`: a portal: 8 B. The leading pair is the packed map cell ([RW]).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PortalPlacement {
    pub cell: PackedCell,
    pub x: u16,
    pub prop: u16,
}

impl PortalPlacement {
    pub fn parse(chunk_id: u32, p: &[u8]) -> Result<Self, ViewError> {
        let packed = le_u32(p, 0).ok_or_else(|| short(chunk_id, "portal", "cell", 4, p.len()))?;
        Ok(Self {
            cell: PackedCell::from_u32(packed),
            x: le_u16(p, 4).ok_or_else(|| short(chunk_id, "portal", "x", 2, p.len()))?,
            prop: le_u16(p, 6).ok_or_else(|| short(chunk_id, "portal", "prop", 2, p.len()))?,
        })
    }
}

/// The **pitch** of the dense scatter grid: the engine addresses the world cell grid at
/// `x + y*1024` on a 256², a 512² and a 1024² map alike, so the grid is 1024 cells wide
/// whatever the map's own side is (`evidence/wave-ag-04-mapbytes.md` §2).
pub const SCATTER_GRID_PITCH: usize = 1024;

/// Chunk `0x1F` v2: the dense per-cell scatter-class index (1024×1024 bytes).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScatterGrid {
    pub width: usize,
    pub height: usize,
    pub cells: Vec<u8>,
}

impl ScatterGrid {
    /// The dense v2 grid: the payload *is* `width × height` bytes (1024 wide by construction
    /// of the observed corpus); `chunk_id` is kept for the error/trace symmetry of the
    /// sibling parsers.
    pub fn parse_dense(_chunk_id: u32, p: &[u8]) -> Result<Self, ViewError> {
        let width = SCATTER_GRID_PITCH;
        let height = p.len() / width;
        Ok(Self {
            width,
            height,
            cells: p.to_vec(),
        })
    }

    /// The scatter class of `(x, y)`.
    pub fn class_at(&self, x: usize, y: usize) -> Option<u8> {
        let idx = y.checked_mul(self.width)?.checked_add(x)?;
        self.cells.get(idx).copied()
    }
}

/// Chunk `0x1F` v1: a sparse `{u16 row, u16 col, u8 value}` cell.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SparseScatterCell {
    pub row: u16,
    pub col: u16,
    pub value: u8,
}

/// The size of one `0x20` record, in bytes: **90**.
///
/// The block is 22,950 B = **255 records × 90 B**, not 255 × 30: the record is a *struct of
/// arrays*, so entry `i`'s id and weight are 60 B apart (`evidence/wave-ag-04-mapbytes.md` §1).
pub const SCATTER_RECORD_SIZE: usize = 90;

/// The number of entries in one `0x20` record.
pub const SCATTER_ENTRIES: usize = 30;

/// The byte offset of entry `i`'s **weight** inside a record; entry `i`'s **id** is the `u16`
/// at `2*i`.
pub const SCATTER_WEIGHT_OFFSET: usize = 0x3C;

/// The number of records in a `0x20` block (the class byte indexes them).
pub const SCATTER_TABLE_RECORDS: usize = 255;

/// The lowest id a `0x20` entry carries over the 181-map corpus, and the highest.
///
/// These are **measured bounds of the shipped corpus**, not a declared range: 120 distinct ids
/// occur, all inside `[1024, 1243]`, and 118 of them name rows of the game's `objects`
/// catalogue (chunk 2050). A mod may use other ids; the reader does not refuse them.
pub const SCATTER_ID_RANGE: (u16, u16) = (1024, 1243);

/// Chunk `0x20`: one **90-byte** scatter record.
///
/// The record is a *struct of arrays*: entry `i`'s **id** is the `u16` at `record + 2*i` and
/// entry `i`'s **weight** is the `u8` at `record + 0x3C + i`. Reading it as an array of
/// `{u16 id, u8 weight}` triples instead (the shape the block had before this wave) puts the
/// weights in the wrong place and names ids that no catalogue row carries.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct ScatterRecord {
    /// The 30 entry ids (the `u16` at `record + 2*i`).
    pub ids: [u16; SCATTER_ENTRIES],
    /// The 30 entry weights (the `u8` at `record + 0x3C + i`).
    pub weights: [u8; SCATTER_ENTRIES],
}

impl ScatterRecord {
    /// One 90-B record at `at`.
    pub fn parse(chunk_id: u32, p: &[u8], at: usize) -> Result<Self, ViewError> {
        let end = at.checked_add(SCATTER_RECORD_SIZE).unwrap_or(p.len());
        let rec = p.get(at..end).ok_or_else(|| ViewError {
            chunk_id,
            family: "scatter_table".into(),
            message: short_read(
                "scatter_table",
                "record",
                SCATTER_RECORD_SIZE,
                p.len().saturating_sub(at),
            ),
        })?;
        let mut ids = [0u16; SCATTER_ENTRIES];
        for (i, slot) in ids.iter_mut().enumerate() {
            let at = i * 2;
            *slot = le_u16(rec, at)
                .ok_or_else(|| short(chunk_id, "scatter_table", "id", 2, rec.len()))?;
        }
        let mut weights = [0u8; SCATTER_ENTRIES];
        for (i, slot) in weights.iter_mut().enumerate() {
            let at = SCATTER_WEIGHT_OFFSET + i;
            *slot = le_u8(rec, at)
                .ok_or_else(|| short(chunk_id, "scatter_table", "weight", 1, rec.len()))?;
        }
        Ok(Self { ids, weights })
    }

    /// The entries the engine can use: those whose weight is non-zero.
    ///
    /// A weight of zero is "not in this class", not "weight zero": over the corpus the live
    /// entries of a record carry the whole weight vocabulary (17 distinct values) and the dead
    /// ones carry an id of zero, so the two never overlap.
    pub fn live_entries(&self) -> impl Iterator<Item = (u16, u8)> + '_ {
        self.ids
            .iter()
            .zip(self.weights.iter())
            .filter(|(_, w)| **w > 0)
            .map(|(id, w)| (*id, *w))
    }

    /// `true` when the record names at least one entry.
    pub fn is_live(&self) -> bool {
        self.weights.iter().any(|w| *w > 0)
    }
}

/// The whole chunk `0x20` as 255 records of 90 bytes.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScatterTable {
    pub record_size: usize,
    pub records: Vec<ScatterRecord>,
}

impl ScatterTable {
    pub fn parse(chunk_id: u32, p: &[u8]) -> Result<Self, ViewError> {
        let record_size = SCATTER_RECORD_SIZE;
        let count = p.len() / record_size;
        let mut records = Vec::with_capacity(count.min(4096));
        for i in 0..count {
            records.push(ScatterRecord::parse(chunk_id, p, i * record_size)?);
        }
        Ok(Self {
            record_size,
            records,
        })
    }

    /// The record a class byte selects.
    ///
    /// The class byte is a **record index**, not a bit field: class `0` selects the empty
    /// record ("no record") and a class of `255` or more selects nothing at all.
    pub fn record_for(&self, class: u8) -> Option<&ScatterRecord> {
        self.records.get(class as usize)
    }
}

/// A `{u16, u16}` cell from the flagged-cell chunks (`0x2A` / `0x38`). The pair's order is
/// **measured** as `(x, y)`: on the `0x2A` list 575,879 / 576,190 cells carry the save lane's
/// `Blocked` bit under that reading against 25,454 under the swap
/// (`evidence/wave-y-11-gdlanes.md` §2.3).
///
/// **On `0x2A` the reading is now exact, not statistical** (`evidence/wave-ab-09-gap.md` §1): the
/// list is *exactly* the cells whose saved flag word has bit `0x1000` — 23,470 of 23,470 over 683
/// lanes and 36 maps, with no cell in one and not the other. That is also what refutes the parent
/// knowledge base's `(flags & 0x1000) && (flags & 0x20)` derivation for this chunk: no cell carries
/// both bits, so the conjunction would select nothing.
///
/// **The two chunks are the map's two per-cell flag lists** (2026-10-22, Wave AM,
/// `evidence/wave-am-04-38.md`): the editor's map loader reads `0x2A` and sets **bit 4 (`0x10`)**
/// in the map's per-cell flag array on every cell the chunk names, and reads `0x38` and sets
/// **bit 3 (`0x08`)** on every cell the chunk names
/// (`..\knowledge\reference\formats\editor_map_format.md` §6, from the editor v1.52
/// decompilation — `reported`, one source). The save lane corroborates the same two flags:
/// `0x2A` is *exactly* the lane's flag word bit `0x1000`, and `0x38` is the lane's bit **3
/// (`0x0008`)** — exactly so on 19 of the 21 base-game lane maps, and in 97.35 % of the 510,544
/// lane occurrences overall. Both lists are **raster-ordered**: strictly increasing in `(y, x)`.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct FlaggedCell {
    pub x: u16,
    pub y: u16,
}

/// A `u8 count` + bytes chunk (`0x2C` / `0x2E`).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CountedBytes {
    pub count: u8,
    pub bytes: Vec<u8>,
}

impl CountedBytes {
    pub fn parse(chunk_id: u32, family: &str, p: &[u8]) -> Result<Self, ViewError> {
        let count = le_u8(p, 0).ok_or_else(|| ViewError {
            chunk_id,
            family: family.to_string(),
            message: short_read(family, "count", 1, p.len()),
        })?;
        let want = 1usize + count as usize;
        Ok(Self {
            count,
            bytes: p.get(1..want.min(p.len())).unwrap_or(&[]).to_vec(),
        })
    }
}

/// Chunk `0x2C`: a `u8 count` + `count` percentage weights.
///
/// **The framing is attested by two shipped readers.** The game v1.66 reads the chunk at
/// `0x6AD100` — a count byte, then exactly that many bytes — and writes it at `0x6AD460`;
/// the Editor v1.52 does the same at `0x0066FAD0` / `0x0066FC70`. Over the 181-map corpus the
/// framing closes in **181 / 181** maps — `count == len - 1` without a single exception.
///
/// **The values are the weights of a roulette, and the consumer is the engine's atmosphere
/// (measured 2026-10-23, Wave AO, `evidence/wave-ao-04-left.md`).** The chunk tells the map
/// loader which of the atmosphere's *weather* entries is chosen next:
///
/// * the map constructor (`0x67562E`) builds the atmosphere at map `+0x84` (`0x6AC720`), and
///   the load driver `0x7286F0` loads `0x2C` into it at `0x6AD100` — the chunk fills the byte
///   vector at `+0`, `+4`, `+8` of that object;
/// * `0x6ACCF0` rolls it: the object's xorshift generator (`0x6AD200`, seeded as
///   `rand(0..99)` by `0x6AD5D0`) draws a byte, and the loop **subtracts each weight in order
///   and returns the index whose weight catches the remainder** — a roulette wheel;
/// * the only caller is `0x8791B0`, the atmosphere's update: the returned index selects a
///   weather entry (`0x6C`-byte records at atmosphere `+0x3C`, built by `0x877900`, resized to
///   **ten** by `WeatherActivate` `0x877830`) and applies it (`0x878F10`).
///
/// That is why the values **always sum to exactly 100**: the roll is uniform over `0..100`, so
/// only a partition of 100 covers every roll. Measured over the corpus
/// (`evidence/wave-al-04-2c.md`): 181 / 181 sum to 100; the chunk is invariant under the
/// `_dark`/`_light` variant (39 / 40 pairs) and not map-unique (41 distinct payloads).
///
/// **Which weather a slot names stays `unknown`**, because the atmosphere builds its ten
/// entries from game data (`0x877900` reads a table row and the world), not from the map. The
/// natural map-side candidate is **refuted** by measurement: the documented `0x1F40` weather
/// byte is a slot of the same list in only **114 / 149** settings-carrying maps, names a slot
/// with a non-zero weight in **64 / 149**, and is the heaviest slot in **31 / 149** — and 35
/// maps name a slot **past the end of their own list**. [`ByteList::pick`] is the shipped
/// roulette, exposed so a future consumer reproduces it rather than re-deriving it.
///
/// **What consumes it in this workspace: nothing, yet.**
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ByteList {
    /// The values, in order. The count byte is not kept: it *is* the length, and the framing
    /// closes exactly (`count == len - 1` in 181 of 181 corpus payloads).
    pub values: Vec<u8>,
}

impl ByteList {
    /// Parse the payload: a count byte, then exactly that many values.
    ///
    /// A count that does not match the payload's length is **refused**, not truncated — the
    /// caller keeps such a chunk verbatim rather than re-slicing it.
    pub fn parse(chunk_id: u32, p: &[u8]) -> Result<Self, ViewError> {
        let count = le_u8(p, 0).ok_or_else(|| short(chunk_id, "byte_list", "count", 1, p.len()))?;
        let want = 1usize + count as usize;
        if p.len() != want {
            return Err(ViewError {
                chunk_id,
                family: "byte_list".into(),
                message: format!(
                    "the count byte says {count} values, the payload carries {}",
                    p.len().saturating_sub(1)
                ),
            });
        }
        Ok(Self {
            values: p.get(1..want).unwrap_or(&[]).to_vec(),
        })
    }

    /// The number of values.
    pub fn count(&self) -> usize {
        self.values.len()
    }

    /// The sum of the values — **100 in every corpus map** (measured, 181 / 181).
    pub fn total(&self) -> u32 {
        self.values.iter().map(|&v| u32::from(v)).sum()
    }

    /// The weight of slot `index`, or `0` when the list is shorter than `index + 1`.
    pub fn weight(&self, index: usize) -> u8 {
        self.values.get(index).copied().unwrap_or(0)
    }

    /// The shipped roulette: the slot the engine picks when its generator draws `roll`.
    ///
    /// This mirrors `0x6ACCF0` exactly, including its two edges: the comparison is
    /// **`roll <= weight`** (so a zero-weight slot `0` still catches a roll of `0`), and a
    /// roll no weight catches falls through to slot `0` (the engine initialises the result to
    /// zero). With a list that sums to 100 and a roll uniformly drawn from `0..100`, every
    /// roll is caught — which is the corpus invariant, not a property of this function.
    ///
    /// The caller supplies the roll: the engine's own generator (`0x6AD200`/`0x6AD5D0`) is
    /// not reproduced here.
    pub fn pick(&self, roll: u8) -> u8 {
        let mut remaining = roll;
        for (index, &weight) in self.values.iter().enumerate() {
            if remaining <= weight {
                // the count byte bounds the list at 255, so the index always fits
                return index as u8;
            }
            remaining = remaining.saturating_sub(weight);
        }
        0
    }
}

/// Chunk `0x28`: a region seed: 7 B `{u16, u16, u16, u8}` ([RW]: 3 of 4 words resolved).
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct RegionSeed {
    pub w0: u16,
    pub w1: u16,
    pub w2: u16,
    pub b0: u8,
}

/// Chunk `0x37`: a map start point `{u16, u16, u32}`.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct StartPoint {
    pub w0: u16,
    pub w1: u16,
    pub w2: u32,
}

/// Chunk `0x3C`: a cell-flag patch list — `{u32 count}` then `count × {u8 value, u16 x, u16 y}`
/// (5 B each).
///
/// **Decoded 2026-10-20 (Wave AA), precedence measured 2026-10-20 (Wave AC,
/// `evidence/wave-ac-09-last.md`).** The payload is **count-prefixed**: all **67** `0x3C` chunks in
/// the 181-map corpus close as `4 + 5·count`, the `u32` equals the record count in **67 / 67**, and
/// all **163,496** records' `(x, y)` are inside the map's own side (**100 %**, no duplicates).
/// Reading the same bytes from offset 0 at a 5-byte stride — what this view did before Wave AA —
/// put 0.2 % of the records in grid, which is why `evidence/wave-y-11-gdlanes.md` §5 recorded the
/// record order as *not established*.
///
/// Against the save lane's verified `Blocked` bit the value byte splits almost perfectly: `1` →
/// **99.90 %** blocked, `3` → **99.46 %**, `2` → **1.30 %**. So the list is the export's own final
/// word on a cell, in **both** directions, and `sf-sim` consumes it as passability **precedence 0**
/// (retired sf-sim, `terrain.rs`): `1`/`3` close the cell and `2` **opens** it even over a
/// blocking record. Two measurements decide that and are not guesses: **none** of the 80,243
/// value-`1`/`3` cells is a `0x2A` cell (they all have lane bit `0x1000` clear, and `0x2A` is
/// *exactly* the cells that carry it), and of the cells the list re-opens that a record had closed,
/// **68.2 %** are open in the engine against 13.3 % of record-closed cells at large.
///
/// **What the three values are (measured 2026-10-20, Wave AE, `evidence/wave-ae-map.md`).** The
/// value byte is **not** a brush mode: it is the same **two-bit cell state** the save lane keeps in
/// its flag word, `value == ((word >> 2) & 3)` — **1,274,704 / 1,302,473 = 97.87 %** of cell
/// occurrences over 683 lanes and the 14 lane-paired maps that carry a `0x3C`. Value `1` is
/// `Blocked` (`0x0004`) without flag bit 3, value `2` is bit 3 (`0x0008`) without `Blocked`, value
/// `3` is both. Hence two exact one-sided relations: no value-`1` cell is ever *open with bit 3
/// set* (**0 / 346,412**) and no value-`2`/`3` cell is ever *blocked with bit 3 clear*
/// (**0 / 956,061**). Value `2` is therefore not a hand-written "open" mark — it is the middle
/// state, and its `Blocked` bit is clear in **98.70 %** of the lane's occurrences, which is why
/// `sf-sim`'s reading of it as open is still right. The state with **both bits clear has no
/// value**: **0 / 163,496** records carry it, so it is refused rather than invented
/// ([`CellPatch::state`]). What flag bit 3 *means* to the engine stays `unknown`; it is named by
/// its number here, never by a guess. The 2.1 % of occurrences that disagree are one-sided and
/// map-specific (per map 80.5 %–100.0 %), and `0x38` membership explains part of them (`0x38`
/// cells are 97.2 % bit-3, and admitting it lifts the state agreement to 99.34 %).
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct CellPatch {
    pub value: u8,
    pub x: u16,
    pub y: u16,
}

/// The two bits a [`CellPatch`]'s value byte carries, as measured (see [`CellPatch`]).
///
/// The low bit is the save lane's `Blocked` bit — the same state `0x2A` encodes as an exact list
/// and that the passability legs write. The high bit is the lane's **unnamed bit 3**
/// (`0x0008`): 1.13 % of all cells carry it, and its engine meaning is `unknown`, so the field is
/// named by its number on purpose. Nothing consumes the pair yet: `sf-sim` reads the value byte's
/// `Blocked` half only.
///
/// **What bit 3 is the map's own per-cell flag (2026-10-22, Wave AM,
/// `evidence/wave-am-04-38.md`).** The editor's map loader sets **bit 3 (`0x08`)** in the map's
/// per-cell flag array on every cell the `0x38` chunk names — the chunk is the map's record of
/// that flag, and the save lane mirrors the flag as its own flag-word bit `0x0008`: `0x38`'s cells
/// carry it in 97.35 % of 510,544 lane occurrences, and on 19 of the 21 base-game lane maps the
/// lane's bit-3 set **is** the `0x38` set, cell for cell. The *meaning* of the flag is still
/// `unknown` — it is necessary but not sufficient for the engine to close a cell (47.4 % of the
/// `0x38` cells are blocked, and not one blocked `0x38` cell lacks it) — so the bit keeps its
/// number as its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellPatchState {
    /// The save lane's `Blocked` bit (flag word bit 2, mask `0x0004`).
    pub blocked: bool,
    /// The map's per-cell flag bit 3 (lane flag word mask `0x0008`), the flag the `0x38` chunk
    /// records; its engine meaning is `unknown`.
    pub bit3: bool,
}

impl CellPatch {
    /// The two-bit state this record carries, or `None` for a value outside the measured
    /// `{1, 2, 3}`.
    ///
    /// `None` is a **refusal, not a default**: the corpus carries no value outside that set
    /// (163,496 / 163,496 records, 67 / 67 chunks), and in particular never the value that would
    /// mean "neither bit" — the list is sparse over a two-bit state, so the fourth state has no
    /// encoding to decode. A mod that writes one is left to the consumer (`sf-sim` counts it,
    /// never obeys it: `PATCH_CLOSED_VALUES` / `PATCH_OPEN_VALUE` in
    /// retired sf-sim, `terrain.rs`).
    pub fn state(self) -> Option<CellPatchState> {
        match self.value {
            1 => Some(CellPatchState {
                blocked: true,
                bit3: false,
            }),
            2 => Some(CellPatchState {
                blocked: false,
                bit3: true,
            }),
            3 => Some(CellPatchState {
                blocked: true,
                bit3: true,
            }),
            _ => None,
        }
    }

    /// One 5-byte record at `at`; `chunk_id` is kept for the error/trace symmetry of the sibling
    /// parsers.
    pub fn parse(chunk_id: u32, p: &[u8]) -> Result<Self, ViewError> {
        Ok(Self {
            value: le_u8(p, 0).ok_or_else(|| short(chunk_id, "cell_patch", "value", 1, p.len()))?,
            x: le_u16(p, 1).ok_or_else(|| short(chunk_id, "cell_patch", "x", 2, p.len()))?,
            y: le_u16(p, 3).ok_or_else(|| short(chunk_id, "cell_patch", "y", 2, p.len()))?,
        })
    }

    /// The whole chunk: `{u32 count}` then `count` records. A payload that does not close as
    /// `4 + 5·count` is a schema error (the chunk is then preserved, never mis-sliced), and the
    /// count is bounded by the payload length **before** anything is allocated.
    pub fn parse_payload(chunk_id: u32, p: &[u8]) -> Result<Vec<Self>, ViewError> {
        let count = le_u32(p, 0)
            .ok_or_else(|| short(chunk_id, "cell_patch", "count", 4, p.len()))?
            as usize;
        let want = 4usize.saturating_add(count.saturating_mul(5));
        if want != p.len() {
            return Err(ViewError {
                chunk_id,
                family: "cell_patch".into(),
                message: format!("{count} records want {want} B, payload is {} B", p.len()),
            });
        }
        let mut out = Vec::with_capacity(count.min(4096));
        for i in 0..count {
            let at = 4 + i * 5;
            out.push(Self::parse(chunk_id, p.get(at..at + 5).unwrap_or(&[]))?);
        }
        Ok(out)
    }
}

/// Chunk `0x1F40`: map settings, optional in 167/181 maps. The low `u16` of the v3 payload
/// reads `{settingsFormat, weatherType}` ([RW]); time-of-day defaults to 100 when absent.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MapSettings {
    pub version: u16,
    pub settings_format: Option<u8>,
    pub weather: Option<u8>,
    pub time_of_day_pct: u16,
}

impl MapSettings {
    pub fn parse(chunk_id: u32, p: &[u8]) -> Result<Self, ViewError> {
        let version =
            le_u8(p, 0).ok_or_else(|| short(chunk_id, "settings", "first", 1, p.len()))? as u16;
        // The payload's own first byte doubles as the version marker in v1/v2; v3 reads
        // two bytes then the time-of-day word. Nothing beyond the documented tuple is
        // claimed.
        let (settings_format, weather, time_of_day_pct) = match p.len() {
            0 => (None, None, 100),
            1 => (le_u8(p, 0), None, 100),
            2 => (le_u8(p, 0), le_u8(p, 1), 100),
            _ => (le_u8(p, 0), le_u8(p, 1), le_u16(p, 2).unwrap_or(100)),
        };
        Ok(Self {
            version,
            settings_format,
            weather,
            time_of_day_pct,
        })
    }
}

/// The largest raster side the lightmap parser accepts. A bound on the parser, not a claim
/// about the format.
pub const LIGHTMAP_MAX_SIDE: u32 = 4096;

/// Chunk `0x35`: the map's **lightmap raster** — a terminal `u32 width, u32 height` tuple
/// followed by `width · height · 3` RGB bytes, and a prefix that is a list of **groups of
/// labelled cells** ([`LightmapPrefix`]).
///
/// **Measured 2026-10-20 (Wave AK, `evidence/wave-ak-04-mapbytes.md`).** Over the 181-map
/// corpus **121** maps carry the chunk — exactly one each — and **every one** closes on
/// **128 × 128 × 3 = 49,152 B**, with the `width`/`height` tuple **uniquely** located (121 of
/// 121 payloads have exactly one closing tuple). The prefix is 40…160 B over 18 distinct
/// lengths and 111 distinct values.
///
/// **The prefix is decoded (2026-10-22, Wave AN, `evidence/wave-an-04-mapleft.md`).** It closes
/// as `group*` with `group := u32 n, n × {u16 x, u16 y, u16 label_id}` — plus two UTF-16 tags
/// per record in the v4 chunks — in **121 of 121** payloads with **zero bytes left over**; see
/// [`LightmapPrefix::parse`]. [`Lightmap::parse`] keeps the prefix byte-for-byte as well, and
/// [`Lightmap::markers`] is the decoded form (`None` when a prefix does not close).
///
/// **The raster does not scale with the map.** The same 128 × 128 raster is carried by maps of
/// side 256, 512 and 1024 alike, so the engine must address it at the map's own scale-down
/// ([`Lightmap::texel_for_cell`]). The corpus agrees with that frame and with no other: the
/// raster's uniform-colour region and the map's own void region reach a mean Jaccard of
/// **0.8629** at the scale-down frame, against **0.2398** for a shuffled raster, **0.5765** for
/// the transposed frame and **0.0015** for the competing reading "the uniform region is the
/// land"; at a texel's resolution the raster's own outline lies within one texel of the map's
/// void outline for **53.19 %** of its texels, against **19.87 %** transposed and **8.99 %**
/// shuffled.
///
/// **What consumes it: nothing, yet.** The chunk is a *format* input; the renderer obligation
/// is a separate one (the engine's own lightmap is file-based), so this view is a faithful
/// read of the bytes and nothing more.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Lightmap {
    pub width: u16,
    pub height: u16,
    /// The bytes before the `width`/`height` tuple, kept verbatim (40…160 B in the corpus).
    pub prefix: Vec<u8>,
    /// The prefix decoded ([`LightmapPrefix`]); `None` when it did not close under the
    /// grammar its chunk version selects — the raw bytes above survive either way.
    #[serde(default)]
    pub markers: Option<LightmapPrefix>,
    /// `width · height · 3` bytes, row-major, RGB.
    pub pixels: Vec<u8>,
}

impl Lightmap {
    /// Split the payload into its prefix and its raster.
    ///
    /// The framing is *located*, not assumed: every offset at which a `(width, height)` pair
    /// leaves exactly `width · height · 3` bytes behind it is a candidate, and the payload is
    /// accepted only when **exactly one** candidate exists. Two candidates are a refusal, not a
    /// guess — the chunk is then preserved verbatim by the caller.
    pub fn parse(chunk_id: u32, p: &[u8]) -> Result<Self, ViewError> {
        let mut found: Option<(usize, u32, u32)> = None;
        let last = p.len().saturating_sub(8);
        for off in 0..=last {
            let (Some(w), Some(h)) = (le_u32(p, off), le_u32(p, off + 4)) else {
                continue;
            };
            if w == 0 || h == 0 || w > LIGHTMAP_MAX_SIDE || h > LIGHTMAP_MAX_SIDE {
                continue;
            }
            let Some(need) = (w as usize)
                .checked_mul(h as usize)
                .and_then(|n| n.checked_mul(3))
            else {
                continue;
            };
            if off + 8 + need != p.len() {
                continue;
            }
            if found.is_some() {
                return Err(ViewError {
                    chunk_id,
                    family: "lightmap".into(),
                    message: "the width/height tuple is not unique in this payload".into(),
                });
            }
            found = Some((off, w, h));
        }
        let (off, w, h) = found.ok_or_else(|| ViewError {
            chunk_id,
            family: "lightmap".into(),
            message: format!("no width/height tuple closes the {} B payload", p.len()),
        })?;
        let need = (w as usize) * (h as usize) * 3;
        Ok(Self {
            width: w as u16,
            height: h as u16,
            prefix: p.get(..off).unwrap_or(&[]).to_vec(),
            markers: None,
            pixels: p.get(off + 8..off + 8 + need).unwrap_or(&[]).to_vec(),
        })
    }

    /// [`Lightmap::parse`], plus the prefix decoded under the chunk's own **version**.
    ///
    /// The prefix grammar depends on the version and on nothing else: over the corpus the 12
    /// `v2` prefixes close **without** the per-record tags and the 109 `v4` prefixes close
    /// **with** them, and no prefix closes under the other reading
    /// (`evidence/wave-an-04-mapleft.md` §2). A prefix that does not close leaves
    /// [`Lightmap::markers`] `None`; the raster above it is still a valid parse, so this is not
    /// an error.
    pub fn parse_versioned(chunk_id: u32, version: u16, p: &[u8]) -> Result<Self, ViewError> {
        let mut lm = Self::parse(chunk_id, p)?;
        lm.markers =
            LightmapPrefix::parse(chunk_id, &lm.prefix, u8::try_from(version).unwrap_or(0)).ok();
        Ok(lm)
    }

    /// The RGB triple at raster texel `(x, y)`.
    pub fn texel(&self, x: usize, y: usize) -> Option<[u8; 3]> {
        if x >= self.width as usize || y >= self.height as usize {
            return None;
        }
        let idx = y.checked_mul(self.width as usize)?.checked_add(x)?;
        let at = idx.checked_mul(3)?;
        let px = self.pixels.get(at..at.checked_add(3)?)?;
        Some([*px.first()?, *px.get(1)?, *px.get(2)?])
    }

    /// The raster texel that covers the map cell `(x, y)` of a map `side` cells wide.
    ///
    /// The frame is the map's own **scale-down**, `tx = x · width / side`, because the raster
    /// is 128 × 128 whatever the map's side — a 256², a 512² and a 1024² map all carry the
    /// same 49,152-byte block. Measured: the raster's uniform-colour region coincides with the
    /// map's void region only at this frame.
    pub fn texel_for_cell(&self, x: usize, y: usize, side: usize) -> Option<[u8; 3]> {
        if side == 0 {
            return None;
        }
        let tx = x.checked_mul(self.width as usize)? / side;
        let ty = y.checked_mul(self.height as usize)? / side;
        self.texel(tx, ty)
    }
}

/// The largest number of markers the `0x35` prefix parser will read from one group. A bound on
/// the parser, not a claim about the format (the corpus' largest group holds 4).
pub const MARKER_GROUP_LIMIT: usize = 4096;

/// The longest tag the prefix parser accepts, in UTF-16 code units. A bound on the parser, not a
/// claim about the format (the corpus' longest is 10).
pub const MARKER_TAG_MAX: usize = 64;

/// One labelled cell of the `0x35` prefix.
///
/// **Measured 2026-10-22 (Wave AN, `evidence/wave-an-04-mapleft.md`).** The record is
/// `{u16 x, u16 y, u16 label_id}` plus — in v4 chunks only — two length-prefixed UTF-16 tags.
///
/// * `x`/`y` are **map cells**: all **460** records of the 121-map corpus lie inside their own
///   map's `[0, side)` corner, and all 460 sit on **land** (not one on a void cell, against a
///   **41.30 %** void base rate on the same maps).
/// * `label_id` is a **TextID** into the game's text chunk (2016), not a runtime id: its **19**
///   corpus values resolve, at language 1, to short labels — the six avatar races (`1048`
///   "Humans" … `1053` "Darkelves"), three numbered variants ("Humans 1"…"Humans 3"), six
///   paired-side labels ("Elves/Orcs", …) and four compass-side labels ("Northern Light Side" …
///   "Southern Light Side"). The crate does **not** resolve the id: the text chunk is `sf-data`'s,
///   and this view keeps the number.
/// * `variant` is one of **three** values over the corpus — `"Dark Side"`, `"Light Side"`,
///   `"RPG"` — or empty in the 16 v4 maps and all 12 v2 maps that carry none. It equals the map
///   file's own `_dark` / `_light` / `_rpg` suffix in **90 of the 91** maps that carry both
///   (`Coop_20_light` says "Dark Side" beside light-race labels — the tag is stale, the labels are
///   not), and the labels beside it are that side's races in **91 / 91**.
/// * `section` is a free-text label ("30", "31 - 32", "Questgiver Map", …), **41** values over
///   the corpus. **What it denotes is `unknown`.**
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Marker {
    pub x: u16,
    pub y: u16,
    pub label_id: u16,
    /// v4 chunks only; empty otherwise and in the 19 v4 maps that carry no tag.
    pub variant: String,
    /// v4 chunks only; empty otherwise. Its meaning is `unknown`.
    pub section: String,
}

/// The `0x35` prefix: a list of **groups of labelled cells**.
///
/// **Measured 2026-10-22 (Wave AN, `evidence/wave-an-04-mapleft.md` §2–§4).** The grammar is
///
/// ```text
/// prefix  := group*                              -- runs to the end of the prefix
/// group   := u32 n, n × marker
/// marker  := u16 x, u16 y, u16 label_id, tag, tag    -- the two tags are v4 only
/// tag     := u32 code_units, code_units × u16        -- UTF-16LE
/// ```
///
/// and it closes **121 of 121** corpus prefixes with **zero bytes left over** (109 v4 with the
/// tags, 12 v2 without). The reading is not one of several: the same bytes read as a *single*
/// top-level count followed by flat records close **0 / 121**, the parse from any offset but 0
/// closes **0 / 121**, and the same bytes shuffled close **0 / 1,210** (10 shuffles over each of
/// the 121 prefixes, seed pinned in the suite).
///
/// **What a group denotes is `unknown`.** The corpus nests 4…8 groups per map in **10** distinct
/// shapes (`[3, 0, 0, 0]` in 92 maps, `[4, 4, 0, 2, 2, 2, 2]` in 4, …), and the groups are kept
/// exactly as the bytes nest them.
///
/// **What the list itself is stays `unreported`** — the cells agree with the map's own `0x37`
/// point list (whose third word is a TextID too: **320 / 328 = 97.6 %** of the prefix's cells are
/// in it, **273 = 83.2 %** among its *unlabelled* points, and the cell sets are identical in
/// **77 / 109** maps) and the labels name avatar races, but nothing in the tree reads the chunk,
/// so the name stays descriptive. **Nothing consumes it yet.**
///
/// **The engine's own reading (MAP-01-15, src: `0x0069B720` [decomp], 2026-11-22; corrected
/// lane versus226).** The map loader reads the same bytes as **sections**: key 0, 1, 2 carry the
/// versus sections for 2, 3 and 4 **teams** (a section for `t` teams is `t` groups, one per
/// team: the start points the players of that team may choose); chunk versions 3 and 4 put one
/// more section first, the free game's own list (key 3: one group). A section whose first count
/// is 0 is that one word and offers nothing. The flat `group*` list above is exactly the
/// sections' groups in order, so [`LightmapPrefix::sections`] regroups it.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LightmapPrefix {
    /// The groups exactly as the bytes nest them.
    pub groups: Vec<Vec<Marker>>,
    /// Whether the chunk was version 4 (the records carry tags and the free game's section comes
    /// first).
    #[serde(default)]
    pub tagged: bool,
    /// The chunk version the prefix came from (MAP-01-15: 1 and 2 carry the three versus
    /// sections, 3 the free game's list first like 4, 4 the two tags per record). 0 in data
    /// written before the version was kept: then `tagged` gives 4, else 2.
    #[serde(default)]
    pub version: u8,
}

/// The `0x35` prefix as the engine's sections (MAP-01-15, `0x0069B720`): the free game's list
/// (key 3) and the three versus sections by **team limit** (key 0, 1, 2 = 2, 3, 4 teams). A
/// section is one group per team; a group is the start points the players of that team may
/// choose (`0x0098FD20`), so its length is the most players that team can hold.
#[derive(Clone, Debug, Default)]
pub struct SeatSections<'a> {
    /// Version 3 and 4 only: the free game's list (key 3; the screen's single and co-op modes):
    /// one group of start points the players pick from. Empty in version 1 and 2 chunks and in
    /// the versus maps.
    pub free_game: &'a [Marker],
    /// Index 0, 1, 2 = a game of 2, 3, 4 teams (key 0, 1, 2): one group per team, that team's
    /// start points. An empty list: the map offers no game with that team limit.
    pub versus: [Vec<&'a [Marker]>; 3],
}

impl<'a> SeatSections<'a> {
    /// The largest team count the map offers a versus game for, and its teams.
    pub fn largest_versus(&self) -> Option<(usize, &[&'a [Marker]])> {
        self.versus
            .iter()
            .enumerate()
            .rev()
            .find(|(_, groups)| !groups.is_empty())
            .map(|(at, groups)| (at + 2, groups.as_slice()))
    }

    /// The section for a team limit (2, 3 or 4 teams: key 0, 1, 2): one group per team, the
    /// start points the players of that team may choose. `None` when the map offers no game with
    /// that team limit.
    pub fn section(&self, teams: usize) -> Option<&[&'a [Marker]]> {
        (2..=4)
            .contains(&teams)
            .then(|| self.versus.get(teams - 2))
            .flatten()
            .filter(|groups| !groups.is_empty())
            .map(Vec::as_slice)
    }

    /// The player seats of the section for `teams` teams (`0x0098FD20`, `0x0098F4E0`): every
    /// start point of every team's group, in team order, each with its team (the 0-based group
    /// index, the engine's alliance byte). `None` when the map offers no game with that team
    /// limit.
    pub fn section_seats(&self, teams: usize) -> Option<Vec<(usize, &'a Marker)>> {
        let section = self.section(teams)?;
        Some(
            section
                .iter()
                .enumerate()
                .flat_map(|(team, group)| group.iter().map(move |m| (team, m)))
                .collect(),
        )
    }

    /// The section with the most start points over all its teams (tie: the one with more
    /// teams).
    pub fn fullest(&self) -> Option<(usize, &[&'a [Marker]])> {
        self.versus
            .iter()
            .enumerate()
            .filter(|(_, groups)| !groups.is_empty())
            .map(|(at, groups)| {
                let seats: usize = groups.iter().map(|g| g.len()).sum();
                (seats, at + 2, groups.as_slice())
            })
            .max_by_key(|(seats, teams, _)| (*seats, *teams))
            .map(|(_, teams, groups)| (teams, groups))
    }

    /// The most players and the most teams the map info names for a versus map (`0x009D98A0`):
    /// the largest number of start points over one section's groups, and the last section's
    /// number of teams. `None`: the map offers no versus game.
    pub fn versus_size(&self) -> Option<(usize, usize)> {
        let (teams, _) = self.largest_versus()?;
        let players = self
            .versus
            .iter()
            .map(|groups| groups.iter().map(|g| g.len()).sum())
            .max()?;
        Some((players, teams))
    }
}

impl LightmapPrefix {
    /// Decode a `0x35` prefix of chunk `version` (MAP-01-15: 1 and 2 carry the three versus
    /// sections, 3 the free game's list first like 4, 4 the two tags per record).
    ///
    /// Every field is bounds-checked against the prefix, every count is bounded by
    /// [`MARKER_GROUP_LIMIT`] and every tag by [`MARKER_TAG_MAX`], and a prefix that does not
    /// close **exactly** is an `Err` — a partial read is never returned.
    pub fn parse(chunk_id: u32, prefix: &[u8], version: u8) -> Result<Self, ViewError> {
        let v4_tags = version >= 4;
        let mut groups: Vec<Vec<Marker>> = Vec::new();
        let mut at = 0usize;
        while at < prefix.len() {
            let left = prefix.len() - at;
            let count = le_u32(prefix, at)
                .ok_or_else(|| short(chunk_id, "lightmap prefix", "group count", 4, left))?
                as usize;
            at += 4;
            if count > MARKER_GROUP_LIMIT {
                return Err(ViewError {
                    chunk_id,
                    family: "lightmap prefix".into(),
                    message: format!("group count {count} exceeds the parser's bound"),
                });
            }
            let mut markers = Vec::with_capacity(count);
            for _ in 0..count {
                let (x, y, label_id) = match (
                    le_u16(prefix, at),
                    le_u16(prefix, at.saturating_add(2)),
                    le_u16(prefix, at.saturating_add(4)),
                ) {
                    (Some(x), Some(y), Some(label_id)) => (x, y, label_id),
                    _ => {
                        let left = prefix.len().saturating_sub(at);
                        return Err(short(chunk_id, "lightmap prefix", "marker", 6, left));
                    }
                };
                at += 6;
                let (variant, section) = if v4_tags {
                    let (variant, next) = read_tag(chunk_id, prefix, at)?;
                    at = next;
                    let (section, next) = read_tag(chunk_id, prefix, at)?;
                    at = next;
                    (variant, section)
                } else {
                    (String::new(), String::new())
                };
                markers.push(Marker {
                    x,
                    y,
                    label_id,
                    variant,
                    section,
                });
            }
            groups.push(markers);
        }
        if at != prefix.len() {
            return Err(ViewError {
                chunk_id,
                family: "lightmap prefix".into(),
                message: format!(
                    "the prefix did not close: {} bytes left over",
                    prefix.len() - at
                ),
            });
        }
        Ok(Self {
            groups,
            tagged: v4_tags,
            version,
        })
    }

    /// The groups regrouped into the engine's sections (MAP-01-15). `None` when the groups do not
    /// fill the sections exactly (no corpus map: all 121 close).
    pub fn sections(&self) -> Option<SeatSections<'_>> {
        let mut groups = self.groups.iter();
        let mut out = SeatSections::default();
        // Versions 3 and 4 read the free game's single-group list first (key 3); versions 1
        // and 2 start with the 2-team section.
        if self.effective_version() >= 3 {
            let first = groups.next()?;
            out.free_game = first.as_slice();
        }
        for (at, teams) in [2usize, 3, 4].into_iter().enumerate() {
            let first = groups.next()?;
            if first.is_empty() {
                continue;
            }
            let mut section = vec![first.as_slice()];
            for _ in 1..teams {
                section.push(groups.next()?.as_slice());
            }
            if let Some(slot) = out.versus.get_mut(at) {
                *slot = section;
            }
        }
        groups.next().is_none().then_some(out)
    }

    /// The chunk version: 1..=4, or from data without one 4 when tagged, else 2.
    pub fn effective_version(&self) -> u8 {
        if self.version != 0 {
            self.version
        } else if self.tagged {
            4
        } else {
            2
        }
    }

    /// The map's player seats (MAP-01-15): the free game's list (key 3) when the chunk has one;
    /// otherwise every start point of the fullest versus section, team after team (Ankbrand 4
    /// seats in 2 teams, Ashvale 6 in 2; tie: the section with more teams). The lobby does not
    /// use this list for a versus map: it takes the section of its team limit
    /// ([`SeatSections::section_seats`]). A prefix whose groups do not fill the sections keeps
    /// its first group.
    pub fn seats(&self) -> Vec<&Marker> {
        let first_group = || -> Vec<&Marker> {
            self.groups
                .first()
                .map(|g| g.iter().collect())
                .unwrap_or_default()
        };
        let Some(sections) = self.sections() else {
            return first_group();
        };
        if self.effective_version() >= 3 && !sections.free_game.is_empty() {
            return sections.free_game.iter().collect();
        }
        match sections.fullest() {
            Some((_, teams)) => teams.iter().flat_map(|g| g.iter()).collect(),
            None => first_group(),
        }
    }

    /// Every marker, group after group.
    pub fn iter(&self) -> impl Iterator<Item = &Marker> {
        self.groups.iter().flatten()
    }

    /// How many markers the prefix holds.
    pub fn len(&self) -> usize {
        self.groups.iter().map(Vec::len).sum()
    }

    /// Whether the prefix holds no marker at all.
    pub fn is_empty(&self) -> bool {
        self.groups.iter().all(Vec::is_empty)
    }

    /// The `(x, y)` cells, group after group. Duplicates are kept: **8** corpus maps list the
    /// same cell twice.
    pub fn cells(&self) -> impl Iterator<Item = (u16, u16)> + '_ {
        self.iter().map(|m| (m.x, m.y))
    }
}

/// Read one `u32 code_units` + `code_units × u16` tag; returns the text and the next offset.
fn read_tag(chunk_id: u32, p: &[u8], at: usize) -> Result<(String, usize), ViewError> {
    let left = p.len().saturating_sub(at);
    let units = le_u32(p, at)
        .ok_or_else(|| short(chunk_id, "lightmap prefix", "tag length", 4, left))?
        as usize;
    if units > MARKER_TAG_MAX {
        return Err(ViewError {
            chunk_id,
            family: "lightmap prefix".into(),
            message: format!("tag length {units} exceeds the parser's bound"),
        });
    }
    let start = at.saturating_add(4);
    let bytes = units
        .checked_mul(2)
        .and_then(|n| start.checked_add(n))
        .and_then(|end| p.get(start..end))
        .ok_or_else(|| {
            short(
                chunk_id,
                "lightmap prefix",
                "tag",
                units.saturating_mul(2),
                p.len().saturating_sub(start),
            )
        })?;
    let mut units: Vec<u16> = Vec::with_capacity(units);
    let mut i = 0usize;
    while i + 1 < bytes.len() {
        if let (Some(lo), Some(hi)) = (bytes.get(i).copied(), bytes.get(i + 1).copied()) {
            units.push(u16::from_le_bytes([lo, hi]));
        }
        i += 2;
    }
    Ok((String::from_utf16_lossy(&units), start + bytes.len()))
}

/// A chunk kept opaque (ground block, map info, `0x3B`, unknown ids).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OpaqueBlock {
    pub chunk_id: u32,
    pub label: String,
    pub bytes: Vec<u8>,
}

/// A chunk with a documented id whose *payload* did not close (defect or a version the
/// loader does not know) — the chunk is kept, never dropped.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UndecodedChunk {
    pub chunk_id: u32,
    pub label: String,
    pub reason: String,
    pub bytes: Vec<u8>,
}

/// The typed projections of one map, plus everything kept opaque and every view failure.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct MapViews {
    pub tile_layer: Option<TileLayer>,
    pub slots: Vec<SlotColumn>,
    pub creos: Vec<CreoPlacement>,
    pub objects: Vec<ObjectPlacement>,
    pub world_objects: Vec<WorldObjectPlacement>,
    pub specials: Vec<SpecialPlacement>,
    pub portals: Vec<PortalPlacement>,
    pub scatter_grid: Option<ScatterGrid>,
    pub scatter_table: Option<ScatterTable>,
    /// Chunk `0x2A`: **the cells the shipped map has itself closed** (`verified`,
    /// `evidence/wave-y-11-gdlanes.md`): 575,879 of 576,190 of these cells carry the engine's own
    /// `Blocked` bit in the save lanes of the same map (99.946 %, against nulls of 2.79-8.48 %).
    /// `sf-sim` consumes this list as passability precedence 1 (retired sf-sim, `terrain.rs`).
    /// The name `bridge_cells` is kept for JSON compatibility and is **not** a finding — what the
    /// chunk's records are for is `unknown`.
    pub bridge_cells: Vec<FlaggedCell>,
    /// Chunk `0x38`: `count × {u16 x, u16 y}` — **one chunk per map** (`181 / 181` corpus payloads
    /// close exactly on a 4-byte stride; 78,477 records, **all** inside their map's own side, none
    /// repeated, and the list is **strictly increasing in `(y, x)`** — a raster-ordered cell list,
    /// like `0x2A`) — and the cells are **consumed by `sf-sim` as a blocking leg**, precedence 4.
    ///
    /// **What the chunk is (2026-10-22, Wave AM, `evidence/wave-am-04-38.md`): the map's own
    /// second per-cell flag list, the sibling of `0x2A`.** The editor's map loader applies the
    /// chunk as a *bit set on the map's per-cell flag array*: `CGdWorld::LoadMap` reads `0x2A` and
    /// sets **bit 4 (`0x10`)** on every cell it names, and reads `0x38` and sets **bit 3
    /// (`0x08`)** on every cell it names; `CGdWorld::SaveMap` writes the two lists back out of
    /// that same array (`..\knowledge\reference\formats\editor_map_format.md` §6, from the editor
    /// v1.52 decompilation — `reported`, one source). So the chunk is a **source** record, not a
    /// projection of anything else in the file.
    ///
    /// The save lane corroborates the flag identity in the same way `0x2A` is corroborated:
    /// `0x2A` is *exactly* the cells whose lane flag word carries bit `0x1000` (576,190 /
    /// 576,190), and `0x38`'s cells carry the lane's bit **3 (`0x0008`)** in **97.35 %** of
    /// **510,544** lane occurrences (683 lanes / 36 maps) against a base rate of 0.75 % — and on
    /// **19 of the 21** base-game lane maps the lane's bit-3 set **is** the `0x38` set, cell for
    /// cell. The residual is stated, not hidden: the lane's bit 3 also carries the map's `0x3C`
    /// patches (values 2 and 3) and **63,632** runtime-blocked cells, and **13,509** `0x38` cells
    /// carry no bit 3 in the lane — **not one of them blocked**.
    ///
    /// **What the flag bit *means* stays `unknown`,** and the list is *not* containment the way
    /// `0x2A` is (only 47.4 % of the `0x38` cells are engine-blocked, lane-weighted). No formula
    /// over the now-known fields reproduces it: the best map-side candidate is the world-object
    /// cell set at Jaccard **0.1501**, and the best formula over the saved flag word reaches
    /// **0.2138** of the list (Wave AM's measured null, in the evidence file). The leg is consumed
    /// on the measurement — **87.5 %** of the cells it names that no other leg names are
    /// engine-blocked (0.55–1.00 per map) — and **its precedence is unchanged**.
    pub flagged_cells: Vec<FlaggedCell>,
    /// Chunk `0x2C`: the map's **byte list** — a `u8 count` + `count` values, present in
    /// **181 of 181** corpus maps and closing in every one of them.
    ///
    /// The framing is attested by two shipped readers (the game v1.66, `0x6AD100`, and the
    /// Editor v1.52, `0x0066FAD0`); the **values always sum to 100** (measured, 181 / 181),
    /// so the chunk is a partition of a whole over at most eight slots — but **what the slots
    /// are stays `unknown`** (`evidence/wave-al-04-2c.md`). **Nothing consumes it yet.**
    pub byte_list: Option<ByteList>,
    pub clan_ids: Option<CountedBytes>,
    pub region_seeds: Vec<RegionSeed>,
    pub start_points: Vec<StartPoint>,
    /// Chunk `0x3C`: the export's own **cell-state patch list** — values `1`/`3` close their cell
    /// and value `2` opens it, consumed by `sf-sim` as passability **precedence 0**
    /// (retired sf-sim, `terrain.rs`, `evidence/wave-ac-09-last.md`).
    pub cell_patches: Vec<CellPatch>,
    pub settings: Option<MapSettings>,
    /// Chunk `0x35`: the map's **lightmap raster** — 128 × 128 RGB in every corpus map that
    /// carries the chunk (121 of 181), plus the decoded [`LightmapPrefix`] (a list of groups of
    /// labelled cells; what a group denotes is `unknown`) and the prefix bytes verbatim.
    ///
    /// The raster is addressed at the map's own scale-down
    /// ([`Lightmap::texel_for_cell`]); **nothing consumes the chunk yet.**
    pub lightmap: Option<Lightmap>,
    pub opaque: Vec<OpaqueBlock>,
    pub undecoded: Vec<UndecodedChunk>,
}

impl MapViews {
    /// The scatter record the cell `(x, y)` selects.
    ///
    /// The dense `0x1F` grid's byte at `(x, y)` is a **record index** into the `0x20` scatter
    /// table: the class byte selects one of the table's 255 records of 90 bytes, and that
    /// record names the entries the engine may place on such a cell (an id and a weight per
    /// entry). The coordinate frame is the engine's own — `x + y*1024` — so the grid is
    /// addressed at the **1024 pitch** whatever the map's side is
    /// (`evidence/wave-ag-04-mapbytes.md` §1-§2).
    ///
    /// **Nothing consumes this yet.** The consumer is a rendering/scattering pass, not a
    /// simulation rule; the passability legs never read the scatter class, and the corpus
    /// measurement that fixed the layout is a *format* measurement, not a gameplay one.
    pub fn scatter_record_at(&self, x: usize, y: usize) -> Option<&ScatterRecord> {
        let class = self.scatter_grid.as_ref()?.class_at(x, y)?;
        self.scatter_table.as_ref()?.record_for(class)
    }

    /// The lightmap texel that covers the map cell `(x, y)`.
    ///
    /// The raster is 128 × 128 whatever the map's side, so the frame is the map's own
    /// scale-down (`tx = x · 128 / side`). Measured over the 181-map corpus
    /// (`evidence/wave-ak-04-mapbytes.md`): the raster's uniform-colour region coincides with
    /// the map's own void region only at this frame.
    ///
    /// **Nothing consumes this yet.** The chunk is a *format* input; the engine's own
    /// lightmap is file-based, so this is a faithful read of the bytes and nothing more.
    pub fn lightmap_texel_at(&self, x: usize, y: usize, side: usize) -> Option<[u8; 3]> {
        self.lightmap.as_ref()?.texel_for_cell(x, y, side)
    }
}

/// Split a payload into fixed-size records, returning the remainder length (0, 1, 2, 3).
pub fn record_remainder(len: usize, size: usize) -> usize {
    if size == 0 {
        len
    } else {
        len % size
    }
}

/// Record-size candidates per family version (the loader tolerates all of them).
pub fn creo_record_sizes() -> &'static [usize] {
    &[9, 10, 11]
}

pub fn object_record_sizes() -> &'static [usize] {
    &[13, 14]
}

pub fn world_object_record_sizes() -> &'static [usize] {
    &[8, 12, 14, 16]
}

/// The `0x1D` world-object record size the chunk's **version** selects: v1–v3 = 8 B, v4 = 12 B,
/// v5 = 14 B, v6 = 16 B (`docs/FORMATS.md` §6; the parent KB's `0x1D` row). An unrecognised
/// version resolves to the smaller size (8 B), so no record is over-read — the same conservative
/// rule [`crate::document`] uses for `0x0B` and `0x0C`. The shipped corpus carries only v4, v5
/// and v6, so this fallback never fires on a real map.
pub fn world_object_record_size(version: u16) -> usize {
    match version {
        4 => 12,
        5 => 14,
        6 => 16,
        _ => 8,
    }
}

/// A convenience re-export so callers can ask “is this id in the inventory?”.
pub fn is_documented(base_id: u16) -> bool {
    ids::kind_of(base_id).is_some()
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;

    /// A payload of `n` **complete** records of `size` bytes, record `i`'s leading word
    /// carrying `0xA000 + i` — enough to tell a real record from one split at the wrong stride.
    fn payload(n: usize, size: usize) -> Vec<u8> {
        let mut v = vec![0u8; n * size];
        for i in 0..n {
            let at = i * size;
            v[at] = (i & 0xff) as u8;
            v[at + 1] = 0xA0;
            v[at + 2] = (i >> 8) as u8;
            v[at + 3] = 0xB0;
        }
        v
    }

    /// The leading-word markers of `n` records, as `payload` writes them.
    fn markers(n: usize) -> Vec<u16> {
        (0..n).map(|i| 0xA000 + i as u16).collect()
    }

    /// Every complete record of the payload, read at the fixed `len`; the remainder is
    /// everything after the last complete record. Returns `(records, remainder)`.
    fn read_all(p: &[u8], len: usize) -> (Vec<u16>, usize) {
        let mut words = Vec::new();
        let mut at = 0;
        while at + len <= p.len() {
            let r = ObjectPlacement::parse_at(0xC, p, at, len).unwrap();
            words.push(r.w0);
            at += len;
        }
        (words, p.len() - at)
    }

    /// A v4 payload that is **also** a multiple of 14 must still be read at a 13-byte stride —
    /// the defect this fixes. 78 = 6x13 = a malformed-looking length for the old rule.
    #[test]
    fn a_v4_payload_that_is_a_multiple_of_14_is_read_at_a_13_byte_stride() {
        let p = payload(6, 13);
        assert_eq!(p.len(), 78);
        let (words, rem) = read_all(&p, 13);
        assert_eq!(words, markers(6));
        assert_eq!(rem, 0, "a clean multiple leaves no remainder");
        // The next stride is exactly the record length, so the bytes the old over-read touched
        // (the 12th onward) are never part of the previous record.
        let second = ObjectPlacement::parse_at(0xC, &p, 13, 13).unwrap();
        assert_eq!(second.w0, 0xA001);
        assert_eq!(second.tail, vec![0x00], "tail is record bytes 12 only");
    }

    /// A one-byte tail: six complete records, one byte preserved, and the byte is *not* added
    /// to the last record.
    #[test]
    fn a_one_byte_tail_is_preserved_not_appended_to_the_last_record() {
        let mut p = payload(6, 13);
        p.push(0x77);
        assert_eq!(p.len(), 79);
        let (words, rem) = read_all(&p, 13);
        assert_eq!(words, markers(6), "a v4 chunk has 13-byte records");
        assert_eq!(rem, 1);
        let last = ObjectPlacement::parse_at(0xC, &p, 6 * 13, 13);
        assert!(last.is_err(), "the 79th byte is not a record");
    }

    /// A truncated final record (two bytes short of seven records) yields six records and a
    /// five-byte remainder.
    #[test]
    fn a_truncated_final_record_is_a_remainder_not_a_record() {
        let p = payload(7, 13);
        let cut = p.get(..7 * 13 - 2).unwrap().to_vec();
        let (words, rem) = read_all(&cut, 13);
        assert_eq!(words, markers(6));
        assert_eq!(rem, 11);
    }

    #[test]
    fn an_empty_payload_yields_no_records_and_no_remainder() {
        let (words, rem) = read_all(&[], 13);
        assert!(words.is_empty());
        assert_eq!(rem, 0);
    }

    /// One byte short of a single record: no record, nothing over-read.
    #[test]
    fn a_payload_one_byte_short_of_a_record_yields_nothing() {
        let (words, rem) = read_all(&[0u8; 12], 13);
        assert!(words.is_empty());
        assert_eq!(rem, 12);
    }

    /// Property-style: for every payload length 0..=40 and every record size 1..=20, a parse
    /// loop never panics and never reads outside the payload.
    #[test]
    fn no_length_or_size_makes_the_reader_over_read() {
        for len in 0usize..=40 {
            for size in 1usize..=20 {
                let buf: Vec<u8> = (0..len).map(|i| (i * 7 + 1) as u8).collect();
                let mut at = 0usize;
                let mut count = 0usize;
                while at + size <= buf.len() {
                    let r = ObjectPlacement::parse_at(0xC, &buf, at, size);
                    assert!(r.is_ok(), "len {len} size {size} at {at}");
                    let rec = r.expect("checked");
                    // Every named word is a real read from inside the payload; tail is a slice
                    // of the record, never something past it.
                    assert!(rec.tail.len() <= size);
                    at += size;
                    count += 1;
                }
                assert!(count * size <= buf.len());
            }
        }
    }

    /// A payload of `n` records of `size` bytes with the first word `i`, `0xA0`, the second
    /// word `i`, `0xB0` — a shape that reveals a parse at the wrong stride.
    fn creo_payload(n: usize, size: usize) -> Vec<u8> {
        let mut v = vec![0u8; n * size];
        for i in 0..n {
            let at = i * size;
            v[at] = (i & 0xff) as u8;
            v[at + 1] = 0xA0;
            v[at + 2] = (i & 0xff) as u8;
            v[at + 3] = 0xB0;
        }
        v
    }

    /// Read a creo payload strictly at `len`, returning the leading pairs.
    fn read_creos(p: &[u8], len: usize) -> Vec<(u16, u16)> {
        let mut out = Vec::new();
        let mut at = 0;
        while at + len <= p.len() {
            let rec = CreoPlacement::parse(0xB, p.get(at..at + len).unwrap()).unwrap();
            out.push((rec.id_low, rec.id_high));
            at += len;
        }
        out
    }

    /// The three `0x0B` versions: a v3 payload is read at 11 B even when its length is a
    /// multiple of 10, a v2 payload at 10 B even when its length is a multiple of 11, and a v1
    /// payload at 9 B (the engine's sizes at `0x006DA6E0`). The old payload-length rule had it
    /// backwards in both directions and could not read a v1 record at all.
    #[test]
    fn creo_versions_select_the_record_size() {
        // v3 -> 11 B: 33 bytes is three real 11-byte records, and 33 % 10 != 0, so the old
        // rule (11 only when the payload is exactly 11 bytes) read it at 10 B and mis-aligned.
        let v3 = creo_payload(3, 11);
        assert_eq!(
            read_creos(&v3, 11),
            vec![(0xA000, 0xB000), (0xA001, 0xB001), (0xA002, 0xB002)]
        );
        // v2 -> 10 B: 30 bytes is three real 10-byte records, and 30 % 11 != 0 so the old rule
        // happened to be right here; the v3 case above is the one it got wrong.
        let v2 = creo_payload(3, 10);
        assert_eq!(
            read_creos(&v2, 10),
            vec![(0xA000, 0xB000), (0xA001, 0xB001), (0xA002, 0xB002)]
        );
        // v1 -> 9 B: a v1 record carries no `+9` byte; it must decode, not be refused as short.
        let v1 = creo_payload(3, 9);
        assert_eq!(
            read_creos(&v1, 9),
            vec![(0xA000, 0xB000), (0xA001, 0xB001), (0xA002, 0xB002)]
        );
    }

    /// A v1 record (9 B) has no `+9`/`+10` bytes; a v2 record has `+9` but not `+10`; a v3 record
    /// carries all three.
    #[test]
    fn creo_trailing_bytes_follow_the_version() {
        let v1 = CreoPlacement::parse(0xB, &[1, 0, 2, 0, 3, 0, 4, 0, 5]).unwrap();
        assert_eq!((v1.a, v1.b, v1.c), (5, None, None));
        let v2 = CreoPlacement::parse(0xB, &[1, 0, 2, 0, 3, 0, 4, 0, 5, 6]).unwrap();
        assert_eq!((v2.a, v2.b, v2.c), (5, Some(6), None));
        let v3 = CreoPlacement::parse(0xB, &[1, 0, 2, 0, 3, 0, 4, 0, 5, 6, 7]).unwrap();
        assert_eq!((v3.a, v3.b, v3.c), (5, Some(6), Some(7)));
    }

    /// The `0x1D` version -> size table (v1–v3 = 8, v4 = 12, v5 = 14, v6 = 16); an unknown
    /// version resolves to the smaller size, never over-reading.
    #[test]
    fn world_object_record_size_follows_the_version() {
        for (version, size) in [(1u16, 8usize), (2, 8), (3, 8), (4, 12), (5, 14), (6, 16)] {
            assert_eq!(world_object_record_size(version), size, "v{version}");
        }
        assert_eq!(world_object_record_size(0), 8, "unknown -> smaller");
        assert_eq!(world_object_record_size(7), 8, "unknown -> smaller");
        assert_eq!(world_object_record_size(u16::MAX), 8);
    }

    /// A `0x1D` record read at the version's own size carries only the words that fit: the four
    /// leading words always, and the trailing words only when the record is wide enough. The
    /// positive control is a v4 payload whose length is **also** a multiple of 16: read at 12 B
    /// every record decodes; read at 16 B (the old rule) the records mis-align and a whole one is
    /// swallowed.
    #[test]
    fn world_object_records_read_at_the_version_size() {
        // Four v4 records of 12 B = 48 B, which is also 3 × 16.
        let mut p = vec![0u8; 4 * 12];
        for i in 0..4usize {
            let at = i * 12;
            p[at] = (i & 0xff) as u8;
            p[at + 1] = 0xA0;
            p[at + 4] = (i as u8) | 0x10; // object_type low byte
        }
        assert!(p.len().is_multiple_of(16), "48 is also a multiple of 16");
        let mut at = 0usize;
        let mut types = Vec::new();
        while at + 12 <= p.len() {
            let r = WorldObjectPlacement::parse_at(0x1D, &p, at, 12, 4).unwrap();
            assert_eq!(r.version, 4);
            assert_eq!(r.v17, Some(0), "v4 carries bytes 8..12");
            assert_eq!(r.v34, None, "v4 does not carry bytes 12..14");
            assert_eq!(r.v35, None, "v4 does not carry bytes 14..16");
            types.push(r.object_type);
            at += 12;
        }
        assert_eq!(types, (0..4).map(|i| (i as u16) | 0x10).collect::<Vec<_>>());
        assert_eq!(at, 48, "the whole payload is consumed");

        // A v6 record carries every trailing word; a v1 (8 B) record carries none.
        let v6 = WorldObjectPlacement::parse_at(0x1D, &[0u8; 16], 0, 16, 6).unwrap();
        assert_eq!((v6.v17, v6.v34, v6.v35), (Some(0), Some(0), Some(0)));
        let v1 = WorldObjectPlacement::parse_at(0x1D, &[0u8; 8], 0, 8, 1).unwrap();
        assert_eq!((v1.v17, v1.v34, v1.v35), (None, None, None));

        // A record that does not fit is a schema error, never a short read.
        assert!(WorldObjectPlacement::parse_at(0x1D, &[0u8; 8], 0, 12, 4).is_err());
    }

    /// `0x3C` is **count-prefixed**: `{u32 count}` + `count × {u8 value, u16 x, u16 y}`. The old
    /// read started at offset 0 at a 5-byte stride, which left only 3 % of the corpus's records
    /// in grid; the count-prefixed read puts **all** of them there
    /// (`evidence/wave-aa-09-water.md` §2). The control is the same bytes read the old way.
    #[test]
    fn a_cell_patch_payload_is_count_prefixed() {
        let mut p = vec![0u8; 4 + 3 * 5];
        p[0..4].copy_from_slice(&3u32.to_le_bytes());
        for i in 0..3usize {
            let at = 4 + i * 5;
            p[at] = 1 + i as u8;
            p[at + 1..at + 3].copy_from_slice(&(10u16 + i as u16).to_le_bytes());
            p[at + 3..at + 5].copy_from_slice(&(20u16 + i as u16).to_le_bytes());
        }
        let patches = CellPatch::parse_payload(0x3C, &p).unwrap();
        assert_eq!(patches.len(), 3);
        assert_eq!((patches[0].value, patches[0].x, patches[0].y), (1, 10, 20));
        assert_eq!((patches[2].value, patches[2].x, patches[2].y), (3, 12, 22));

        // Control: the pre-2026-10-20 reading, offset 0 at a 5-byte stride. Its first "record"
        // is the count's low byte and two words that straddle the header.
        let misaligned = CellPatch::parse(0x3C, &p[0..5]).unwrap();
        assert_eq!(misaligned.value, 3, "the count's low byte reads as a value");
        assert_ne!((misaligned.x, misaligned.y), (10, 20));

        // A count that does not close the payload is refused, not over-read.
        let mut bad = p.clone();
        bad[0] = 9;
        assert!(CellPatch::parse_payload(0x3C, &bad).is_err());
        assert!(CellPatch::parse_payload(0x3C, &[]).is_err());
        // A bare header with no records is a valid, empty list.
        assert_eq!(CellPatch::parse_payload(0x3C, &[0u8; 4]).unwrap().len(), 0);
    }

    /// The value byte is a two-bit state, not a brush mode: `1` = blocked only, `2` = flag bit 3
    /// only, `3` = both, and the fourth state has no value (Wave AE,
    /// `evidence/wave-ae-map.md`). The refusal is the point: a value outside the measured three is
    /// `None`, so a mod cannot make this reader invent a state.
    #[test]
    fn a_cell_patch_value_is_one_of_three_non_zero_states() {
        let at = |value| CellPatch { value, x: 3, y: 4 }.state();
        assert_eq!(
            at(1),
            Some(CellPatchState {
                blocked: true,
                bit3: false
            })
        );
        assert_eq!(
            at(2),
            Some(CellPatchState {
                blocked: false,
                bit3: true
            })
        );
        assert_eq!(
            at(3),
            Some(CellPatchState {
                blocked: true,
                bit3: true
            })
        );
        // The three states are distinct, and every one of them is non-zero (the sparse list never
        // carries the both-clear state).
        for value in [1u8, 2, 3] {
            let s = at(value).expect("a measured value");
            assert!(s.blocked || s.bit3, "value {value} is the both-clear state");
        }
        // The both-clear state has no encoding: value 0 (and anything unmeasured) is refused.
        assert_eq!(at(0), None, "the both-clear state is never carried");
        assert_eq!(at(4), None);
        assert_eq!(at(7), None);
    }
}
