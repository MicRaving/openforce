// SPDX-License-Identifier: GPL-3.0-or-later
//! The GD container's `0x34` chunk: the map's **region tree**.
//!
//! `docs/FORMATS.md` §5.2 names the chunk as *"offsets (`f0a` tile sector id, `f04` node size,
//! `f06/f08` tile x/y, blob = 4 child slots, `+0x1C` adjacency)"*. Those offsets are the
//! rewrite's wave-J findings (`[RW]`, revision `699eb833`); this module **re-measures** them
//! in this crate's own census, which is what makes them load-bearing here
//! (`Rust/AGENTS.md` §2: an imported `[RW]` fact becomes load-bearing when the consuming
//! workpackage re-measures it in its own census test).
//!
//! # The layout, as measured
//!
//! ```text
//! +0x00  u32   pair count
//!         u32  pair key          (semantics unknown - carried, not guessed)
//!         u32  pair limit        (semantics unknown - carried, not guessed)
//!         ... pair count times ...
//! +0x00  u32   record count
//!         record, record count times:
//!           +0x00  u32  node id
//!           +0x04  u16  node size   (a power of two: the node's extent in tiles)
//!           +0x06  u16  tile x      (the node's centre tile)
//!           +0x08  u16  tile y
//!           +0x0A  u16  sector      (the sector of the node's block; 0 when it spans sectors)
//!           +0x0C  u32  child[4]    (four child node ids)
//!           +0x1C  u32  adjacency count
//!           +0x20  u32  adjacency[] (the adjacency ids)
//! ```
//!
//! The record is **not** a fixed stride: the adjacency vector's length is in the record, so
//! the next record starts where this one ends. The payload therefore **closes exactly** - a
//! measure this crate takes over every map container it has (`evidence/wave-ak-05-variables.md`).
//!
//! # What is established, and what is not
//!
//! * **Verified here**: the layout above closes on every map container of the wide retail
//!   population; every `node size` is a power of two; every child id and every adjacency id
//!   is below the record count; every `tile x`/`tile y` is inside the map's tile grid.
//! * **Verified here, with an independent value**: the `sector` word of a node whose block
//!   lies in one sector equals the `Sector` word of the `0x1A/s0` lane at the node's tiles -
//!   the lane's own field, which this crate reads elsewhere. A node's block is centred on
//!   its `tile x`/`tile y` and is `node size` tiles on a side.
//! * **Not established, carried verbatim**: the pair array's `key`/`limit` words, the
//!   `node id`, and the meaning of a `sector` word on the tree's top nodes. They stay
//!   `unknown` with their offsets.

use sf_core::error::{Error, ErrorKind, R};

/// The chunk id of the GD container's region tree.
pub const GD_OFFSETS_CHUNK_ID: u16 = 0x0034;

/// The stride of one pair of the leading pair array.
pub const GD_OFFSETS_PAIR_STRIDE: usize = 8;
/// `+0x00` of a pair: the key word. **Unknown meaning**, carried verbatim.
pub const GD_OFFSETS_PAIR_KEY_OFFSET: usize = 0;
/// `+0x04` of a pair: the limit word. **Unknown meaning**, carried verbatim.
pub const GD_OFFSETS_PAIR_LIMIT_OFFSET: usize = 4;

/// The bytes a record occupies before its adjacency vector: `+0x20`.
pub const GD_OFFSETS_RECORD_HEADER_BYTES: usize = 0x20;
/// `+0x00` of a record: the node id. **Unknown meaning**, carried verbatim.
pub const GD_OFFSETS_NODE_ID_OFFSET: usize = 0x00;
/// `+0x04` of a record: the node's size in tiles. Measured: always a power of two.
pub const GD_OFFSETS_NODE_SIZE_OFFSET: usize = 0x04;
/// `+0x06` of a record: the node's centre tile x.
pub const GD_OFFSETS_TILE_X_OFFSET: usize = 0x06;
/// `+0x08` of a record: the node's centre tile y.
pub const GD_OFFSETS_TILE_Y_OFFSET: usize = 0x08;
/// `+0x0A` of a record: the sector the node's block lies in.
pub const GD_OFFSETS_SECTOR_OFFSET: usize = 0x0A;
/// `+0x0C` of a record: the four child node ids.
pub const GD_OFFSETS_CHILDREN_OFFSET: usize = 0x0C;
/// How many child slots a record carries.
pub const GD_OFFSETS_CHILD_SLOT_COUNT: usize = 4;
/// `+0x1C` of a record: how many adjacency ids follow the header.
pub const GD_OFFSETS_ADJACENCY_COUNT_OFFSET: usize = 0x1C;

/// A ceiling on the record count, so a corrupt count cannot drive an allocation.
pub const GD_OFFSETS_MAX_RECORDS: usize = 1 << 24;
/// A ceiling on the pair count, for the same reason.
pub const GD_OFFSETS_MAX_PAIRS: usize = 1 << 22;

/// One pair of the leading array. Both words are **unknown**; they are carried verbatim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GdOffsetsPair {
    /// `+0x00` of the pair.
    pub key: u32,
    /// `+0x04` of the pair.
    pub limit: u32,
}

/// One node of the region tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GdOffsetsRecord {
    /// Where the record starts in the payload. A caller can read the raw bytes of the
    /// record from here.
    pub at: usize,
    /// `+0x00` — the node id. **Unknown meaning**; it is *not* the record's index.
    pub node_id: u32,
    /// `+0x04` — the node's extent in tiles. Measured: always a power of two.
    pub node_size: u16,
    /// `+0x06` — the node's centre tile x.
    pub tile_x: u16,
    /// `+0x08` — the node's centre tile y.
    pub tile_y: u16,
    /// `+0x0A` — the sector the node's block lies in; `0` when the block spans sectors.
    pub sector: u16,
    /// `+0x0C` — the four child node ids.
    pub children: [u32; GD_OFFSETS_CHILD_SLOT_COUNT],
    /// `+0x20` — the adjacency ids.
    pub adjacency: Vec<u32>,
}

impl GdOffsetsRecord {
    /// The node's block in tile coordinates: the origin `(x, y)` and the size in tiles.
    ///
    /// The block is **centred** on the record's tile pair and is `node_size` tiles on a side,
    /// which is what the corpus shows: the tree's root covers the whole map from the tile
    /// pair at the map's centre.
    pub fn block(&self) -> (usize, usize, usize) {
        let size = usize::from(self.node_size);
        let half = size / 2;
        let x = usize::from(self.tile_x).saturating_sub(half);
        let y = usize::from(self.tile_y).saturating_sub(half);
        (x, y, size)
    }
}

/// A decoded region tree: the pair array, the records, and how much of the payload was used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GdOffsetsLane {
    /// The leading pair array. Both words of a pair are **unknown**.
    pub pairs: Vec<GdOffsetsPair>,
    /// The nodes.
    pub records: Vec<GdOffsetsRecord>,
    /// How many bytes of the payload the tree occupies.
    pub consumed: usize,
    /// How many bytes of the payload the tree does **not** occupy.
    pub trailing: usize,
}

impl GdOffsetsLane {
    /// Decode a `0x34` payload.
    ///
    /// The payload must hold a whole tree: a count that does not fit, a record that runs
    /// past the end and an adjacency vector that runs past the end are named errors. The
    /// bytes left over after the last record are **not** an error - they are counted, so a
    /// caller can see whether the tree closed exactly.
    pub fn decode(payload: &[u8]) -> R<Self> {
        let mut at = 0usize;
        let pair_count = read_u32(payload, &mut at, "pair count")? as usize;
        if pair_count > GD_OFFSETS_MAX_PAIRS {
            return Err(Error::new(ErrorKind::Limit).context(format!(
                "{pair_count} pairs is above the {GD_OFFSETS_MAX_PAIRS} ceiling"
            )));
        }
        let mut pairs = Vec::with_capacity(pair_count.min(4096));
        for _ in 0..pair_count {
            let key = read_u32(payload, &mut at, "pair key")?;
            let limit = read_u32(payload, &mut at, "pair limit")?;
            pairs.push(GdOffsetsPair { key, limit });
        }
        let record_count = read_u32(payload, &mut at, "record count")? as usize;
        if record_count > GD_OFFSETS_MAX_RECORDS {
            return Err(Error::new(ErrorKind::Limit).context(format!(
                "{record_count} records is above the {GD_OFFSETS_MAX_RECORDS} ceiling"
            )));
        }
        let mut records = Vec::with_capacity(record_count.min(4096));
        for index in 0..record_count {
            let header_at = at;
            if header_at.saturating_add(GD_OFFSETS_RECORD_HEADER_BYTES) > payload.len() {
                return Err(Error::new(ErrorKind::Parse).context(format!(
                    "record {index} (at {header_at}): its header runs past the {}-byte payload",
                    payload.len()
                )));
            }
            let node_id = read_u32_at(payload, header_at, GD_OFFSETS_NODE_ID_OFFSET, "node id")?;
            let node_size =
                read_u16_at(payload, header_at, GD_OFFSETS_NODE_SIZE_OFFSET, "node size")?;
            let tile_x = read_u16_at(payload, header_at, GD_OFFSETS_TILE_X_OFFSET, "tile x")?;
            let tile_y = read_u16_at(payload, header_at, GD_OFFSETS_TILE_Y_OFFSET, "tile y")?;
            let sector = read_u16_at(payload, header_at, GD_OFFSETS_SECTOR_OFFSET, "sector")?;
            let mut children = [0u32; GD_OFFSETS_CHILD_SLOT_COUNT];
            for (slot, child) in children.iter_mut().enumerate() {
                *child = read_u32_at(
                    payload,
                    header_at,
                    GD_OFFSETS_CHILDREN_OFFSET + slot * 4,
                    "child id",
                )?;
            }
            let adjacency_count = read_u32_at(
                payload,
                header_at,
                GD_OFFSETS_ADJACENCY_COUNT_OFFSET,
                "adjacency count",
            )? as usize;
            let adjacency_bytes = adjacency_count.checked_mul(4).ok_or_else(|| {
                Error::new(ErrorKind::Limit).context("adjacency count overflows the byte length")
            })?;
            let adjacency_at = header_at.saturating_add(GD_OFFSETS_RECORD_HEADER_BYTES);
            if adjacency_at.saturating_add(adjacency_bytes) > payload.len() {
                return Err(Error::new(ErrorKind::Parse).context(format!(
                    "record {index} (at {header_at}): its adjacency vector of {adjacency_count} \
                     ids runs past the {}-byte payload",
                    payload.len()
                )));
            }
            at = adjacency_at;
            let mut adjacency = Vec::with_capacity(adjacency_count.min(4096));
            for _ in 0..adjacency_count {
                adjacency.push(read_u32(payload, &mut at, "adjacency id")?);
            }
            records.push(GdOffsetsRecord {
                at: header_at,
                node_id,
                node_size,
                tile_x,
                tile_y,
                sector,
                children,
                adjacency,
            });
        }
        let consumed = at;
        Ok(Self {
            pairs,
            records,
            consumed,
            trailing: payload.len().saturating_sub(consumed),
        })
    }

    /// Whether the tree used every byte of the payload.
    pub fn closes_exactly(&self) -> bool {
        self.trailing == 0
    }

    /// How many records carry a node size that is a power of two.
    pub fn power_of_two_sizes(&self) -> usize {
        self.records
            .iter()
            .filter(|r| r.node_size != 0 && r.node_size.is_power_of_two())
            .count()
    }
}

fn read_u32(payload: &[u8], at: &mut usize, what: &str) -> R<u32> {
    let start = *at;
    let end = start.saturating_add(4);
    let bytes = payload.get(start..end).ok_or_else(|| {
        Error::new(ErrorKind::Parse).context(format!(
            "the {what} at {start} runs past the {}-byte payload",
            payload.len()
        ))
    })?;
    let mut raw = [0u8; 4];
    raw.copy_from_slice(bytes);
    *at = end;
    Ok(u32::from_le_bytes(raw))
}

/// Read a `u32` at a **fixed offset** from a record's start.
///
/// The offset constants are load-bearing: a wrong one moves the field, and the corpus check
/// that ties the field to a value outside the chunk fails.
fn read_u32_at(payload: &[u8], base: usize, offset: usize, what: &str) -> R<u32> {
    let start = base.saturating_add(offset);
    let end = start.saturating_add(4);
    let bytes = payload.get(start..end).ok_or_else(|| {
        Error::new(ErrorKind::Parse).context(format!(
            "the {what} at {start} (record offset {offset}) runs past the {}-byte payload",
            payload.len()
        ))
    })?;
    let mut raw = [0u8; 4];
    raw.copy_from_slice(bytes);
    Ok(u32::from_le_bytes(raw))
}

/// Read a `u16` at a **fixed offset** from a record's start.
fn read_u16_at(payload: &[u8], base: usize, offset: usize, what: &str) -> R<u16> {
    let start = base.saturating_add(offset);
    let end = start.saturating_add(2);
    let bytes = payload.get(start..end).ok_or_else(|| {
        Error::new(ErrorKind::Parse).context(format!(
            "the {what} at {start} (record offset {offset}) runs past the {}-byte payload",
            payload.len()
        ))
    })?;
    let mut raw = [0u8; 2];
    raw.copy_from_slice(bytes);
    Ok(u16::from_le_bytes(raw))
}
