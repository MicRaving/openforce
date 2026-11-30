// SPDX-License-Identifier: GPL-3.0-or-later
//! The resource deposits of a save (RTS-01-16, SAVE-01-13): the objects' resource data (`0x18`
//! v3), the regrowth map (`0x13` v1), the tree list (`0x1B` v1) and the object lists of the tile
//! sectors (`0x08` v2). The object table itself (`0x12` v5) is `objsave`'s chunk; this module
//! reads its rows and frees what its writer dropped.
//!
//! Loading reads every deposit's amount (attribute `0x0D`), maximum (`0x0C`) and size (`7`), its
//! regrowth fraction, the object table's allocator cursor and regrowth counter, and the tree list
//! into `World::rts.objects`; a deposit the map places but the table no longer holds is gone.
//! Saving writes them back over the source chunks: the values in place, a deposit used up since
//! the load leaves the table (its id is in `dropped`, so its resource data and tile-list rows go
//! the same way — the engine frees all three, 0x006BFC50: T-001's main save holds none of the
//! seven cut trees), and the regrowth map and the tree list are written whole. An unchanged load
//! writes the source bytes.
//!
//! Not written (draft): an object the world added after the load (a tree grown back on a free
//! cell) has no row in the source table; it is kept in the world only.

use std::collections::{BTreeMap, BTreeSet};

use sf_game::rts::objects::{Deposit, TreeRegrowth};
use sf_game::{Cell, World};
use sf_save::ChunkEdit;

pub(crate) const CHUNK_OBJECTS: u16 = 0x12;
pub(crate) const CHUNK_REGROWTH: u16 = 0x13;
pub(crate) const CHUNK_XDATA: u16 = 0x18;
pub(crate) const CHUNK_TREES: u16 = 0x1B;
pub(crate) const CHUNK_TILES: u16 = 0x08;

/// An object row: `{u16 id}` then 19 bytes `{type, x, y, packet, angle, u8 flags, rect x0 y0 x1
/// y1}` (the writer 0x0071DB20 writes the 19-byte record whole).
const ROW: usize = 21;
/// A resource-data packet: `{u16 id}` then 32 bytes `{u16 next, u16, 6 keys at +4, 6 values at
/// +10}` (0x00753D70 reads a key's value from the chain).
const PACKET: usize = 34;
/// The tile lists: 128 x 128 sectors, four counted `u16` lists each (figures, buildings,
/// objects, areas).
const SECTORS: usize = 128 * 128;
const OBJECT_LIST: usize = 2;

fn word(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*b.get(at)?, *b.get(at + 1)?]))
}

fn put(b: &mut [u8], at: usize, v: u16) {
    if let Some(d) = b.get_mut(at..at + 2) {
        d.copy_from_slice(&v.to_le_bytes());
    }
}

/// One row of the object table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObjectRow {
    pub id: u16,
    pub kind: u16,
    pub cell: Cell,
    pub packet: u16,
    pub angle: u16,
    pub flags: u8,
    /// Where the row starts in the chunk.
    offset: usize,
}

impl ObjectRow {
    /// The row's 21 bytes in the chunk payload.
    pub(crate) fn source_bytes<'a>(&self, payload: &'a [u8]) -> Option<&'a [u8]> {
        payload.get(self.offset..self.offset + ROW)
    }

    /// The row's rect words `x0 y0 x1 y1` (the bounding box of its solid cells around the
    /// anchor), or `None` when the payload is cut short.
    pub fn rect(&self, payload: &[u8]) -> Option<[u16; 4]> {
        let b = payload.get(self.offset + 13..self.offset + ROW)?;
        Some([
            u16::from_le_bytes([*b.first()?, *b.get(1)?]),
            u16::from_le_bytes([*b.get(2)?, *b.get(3)?]),
            u16::from_le_bytes([*b.get(4)?, *b.get(5)?]),
            u16::from_le_bytes([*b.get(6)?, *b.get(7)?]),
        ])
    }
}

/// The rows of `0x12` and its four header words.
pub fn object_rows(payload: &[u8]) -> ([u16; 4], Vec<ObjectRow>) {
    let header = [
        word(payload, 0).unwrap_or(0),
        word(payload, 2).unwrap_or(0),
        word(payload, 4).unwrap_or(0),
        word(payload, 6).unwrap_or(0),
    ];
    let mut rows = Vec::new();
    let mut at = 8;
    while at + ROW <= payload.len() {
        if let (Some(id), Some(kind), Some(x), Some(y), Some(packet), Some(angle), Some(&flags)) = (
            word(payload, at),
            word(payload, at + 2),
            word(payload, at + 4),
            word(payload, at + 6),
            word(payload, at + 8),
            word(payload, at + 10),
            payload.get(at + 12),
        ) {
            rows.push(ObjectRow {
                id,
                kind,
                cell: Cell::new(x, y),
                packet,
                angle,
                flags,
                offset: at,
            });
        }
        at += ROW;
    }
    (header, rows)
}

/// The packets of `0x18`: id -> offset of its 32 bytes.
fn packet_offsets(payload: &[u8]) -> BTreeMap<u16, usize> {
    let mut out = BTreeMap::new();
    let mut at = 2usize;
    while at + PACKET <= payload.len() {
        if let Some(id) = word(payload, at) {
            out.insert(id, at + 2);
        }
        at += PACKET;
    }
    out
}

/// The packet chain of an object, from its first packet (a packet's `+0` names the next).
fn chain(payload: &[u8], offsets: &BTreeMap<u16, usize>, first: u16) -> Vec<u16> {
    let mut out = Vec::new();
    let mut id = first;
    while id != 0 && !out.contains(&id) && out.len() < 64 {
        let Some(&at) = offsets.get(&id) else { break };
        out.push(id);
        id = word(payload, at).unwrap_or(0);
    }
    out
}

/// Where in `0x18` the value of `key` of an object's chain sits.
fn value_at(payload: &[u8], offsets: &BTreeMap<u16, usize>, first: u16, key: u8) -> Option<usize> {
    for id in chain(payload, offsets, first) {
        let at = *offsets.get(&id)?;
        for k in 0..6 {
            if payload.get(at + 4 + k) == Some(&key) {
                return Some(at + 10 + 2 * k);
            }
        }
    }
    None
}

/// The script id a row's data packet chain names (SAVE-01-T33): the engine writes a scripted
/// object's id as a second key/value pair of the packet, key word `0x17` at `+22` and the value
/// at `+24` (the pair `fresh.rs` writes for a map record with a script id). `None` when the
/// chain has none or names 0.
pub(crate) fn script_id_of(xdata: &[u8], first: u16) -> Option<u16> {
    let offsets = packet_offsets(xdata);
    for id in chain(xdata, &offsets, first) {
        let at = *offsets.get(&id)?;
        if word(xdata, at + 22) == Some(0x17) {
            return word(xdata, at + 24).filter(|v| *v != 0);
        }
    }
    None
}

/// The attribute keys of a deposit (SAVE-01-T3).
mod key {
    pub const SIZE: u8 = 7;
    pub const MAX: u8 = 0x0C;
    pub const AMOUNT: u8 = 0x0D;
}

/// Read the deposits of a save into a world whose RTS part was set up from the map.
pub fn apply(dump: &sf_save::Dump, world: &mut World) {
    let Some(objects) = dump.chunk(CHUNK_OBJECTS, 0).filter(|c| c.version == 5) else {
        return;
    };
    let (header, rows) = object_rows(&objects.payload);
    if rows.is_empty() {
        return;
    }
    let xdata = dump
        .chunk(CHUNK_XDATA, 0)
        .filter(|c| c.version == 3)
        .map(|c| c.payload.clone())
        .unwrap_or_default();
    let offsets = packet_offsets(&xdata);
    let fractions: BTreeMap<u16, u16> = dump
        .chunk(CHUNK_REGROWTH, 0)
        .map(|c| {
            c.payload
                .as_chunks::<4>()
                .0
                .iter()
                .filter_map(|e| Some((word(e, 0)?, word(e, 2)?)))
                .collect()
        })
        .unwrap_or_default();
    let objs = &mut world.rts.objects;
    objs.used = rows.iter().map(|r| r.id).collect();
    objs.last_id = header[0];
    objs.regrowth_countdown = header[3];
    let present: BTreeSet<u16> = rows
        .iter()
        .filter(|r| Deposit::of_type(r.kind).is_some())
        .map(|r| r.id)
        .collect();
    objs.resources.retain(|id, _| present.contains(id));
    let value = |r: &ObjectRow, k: u8| -> Option<u16> {
        value_at(&xdata, &offsets, r.packet, k).and_then(|at| word(&xdata, at))
    };
    for r in rows.iter().filter(|r| present.contains(&r.id)) {
        // A row with no resource-data packet keeps the amount the map gives the deposit (the
        // engine's own table always carries one for a deposit; an older OpenForce save wrote none
        // for a deposit kind outside its derived rule, and zeroing it lost the tree - SAVE-01-T16).
        let amount = value(r, key::AMOUNT);
        let e = objs.resources.entry(r.id).or_insert_with(|| {
            sf_game::rts::ResourceObject::placed(r.kind, r.cell, r.angle, amount.unwrap_or(0))
        });
        e.kind = r.kind;
        e.cell = r.cell;
        e.angle = r.angle;
        e.flags = r.flags;
        if let Some(amount) = amount {
            e.amount = amount;
        }
        e.max = value(r, key::MAX).unwrap_or(e.max);
        if let Some(size) = value(r, key::SIZE) {
            e.size = size.min(255) as u8;
        }
        e.regrowth = fractions.get(&r.id).copied();
    }
    if let Some(trees) = dump.chunk(CHUNK_TREES, 0) {
        objs.trees = trees
            .payload
            .as_chunks::<12>()
            .0
            .iter()
            .filter_map(|e| {
                Some(TreeRegrowth {
                    object: word(e, 0)?,
                    kind: word(e, 2)?,
                    cell: Cell::new(word(e, 4)?, word(e, 6)?),
                    countdown: u32::from(word(e, 8)?) | u32::from(word(e, 10)?) << 16,
                })
            })
            .collect();
    }
}

/// The resource-data packet of a deposit: keys `0x0C` (max) and `0x0D` (amount), and the size `7`
/// of a tree (100, or a young one's) or a sown field (`0x006C0560`/`0x006C0180` write the three
/// attributes of the object the add `0x006C0260` made).
pub(crate) fn deposit_packet(amount: u16, max: u16, size: u8) -> [u8; 32] {
    let mut e = [0u8; 32];
    if let Some(d) = e.get_mut(4..6) {
        d.copy_from_slice(&[0x0C, 0x0D]);
    }
    if let Some(d) = e.get_mut(10..12) {
        d.copy_from_slice(&max.to_le_bytes());
    }
    if let Some(d) = e.get_mut(12..14) {
        d.copy_from_slice(&amount.to_le_bytes());
    }
    if size != 0 {
        if let Some(d) = e.get_mut(6..7) {
            d.copy_from_slice(&[7]);
        }
        if let Some(d) = e.get_mut(14..16) {
            d.copy_from_slice(&u16::from(size).to_le_bytes());
        }
    }
    e
}

/// The objects the world added after the source table that carry a deposit: each with the packet
/// the resource-data writer must give it, in row order from `first` up (the caller starts after
/// the source's packets and the worker packets the figures' writer adds). The engine's object add
/// `0x006C0260` gives every new object a resource-data packet, and a deposit's amount, max and
/// size live there - a grown tree (`0x006C0560`) or a sown field (`0x006C0180`) without one comes
/// back with amount 0 and cannot be gathered.
pub(crate) fn added_packets(dump: &sf_save::Dump, world: &World, first: u16) -> Vec<(u16, u16)> {
    let source: BTreeSet<u16> = dump
        .chunk(CHUNK_OBJECTS, 0)
        .filter(|c| c.version == 5)
        .map(|c| {
            object_rows(&c.payload)
                .1
                .into_iter()
                .map(|r| r.id)
                .collect()
        })
        .unwrap_or_default();
    world
        .map_objects
        .iter()
        .filter(|o| !source.contains(&o.id))
        .filter(|o| world.rts.objects.resources.contains_key(&o.id))
        .enumerate()
        .map(|(k, o)| {
            (
                o.id,
                first.saturating_add(u16::try_from(k).unwrap_or(u16::MAX)),
            )
        })
        .collect()
}

/// `0x18` with every deposit's amount and size written into its packet, the packets of the
/// used-up deposits left out, and a packet added for every deposit the world made after the map
/// (`added`: object and packet, from [`added_packets`]).
pub(crate) fn write_xdata(
    payload: &[u8],
    rows: &[ObjectRow],
    gone: &BTreeSet<u16>,
    world: &World,
    added: &[(u16, u16)],
) -> Vec<u8> {
    let offsets = packet_offsets(payload);
    let mut out = payload.to_vec();
    let mut freed: BTreeSet<u16> = BTreeSet::new();
    for r in rows {
        if gone.contains(&r.id) {
            freed.extend(chain(payload, &offsets, r.packet));
            continue;
        }
        let Some(o) = world.rts.objects.resources.get(&r.id) else {
            continue;
        };
        if let Some(at) = value_at(payload, &offsets, r.packet, key::AMOUNT) {
            put(&mut out, at, o.amount);
        }
        if Deposit::of_type(o.kind) == Some(Deposit::Tree) {
            if let Some(at) = value_at(payload, &offsets, r.packet, key::SIZE) {
                put(&mut out, at, u16::from(o.size));
            }
        }
    }
    // The deposits the world made after the map: a packet each, as the object add 0x006C0260
    // gives it, with the pool's cursor raised to the last id given out.
    if !added.is_empty() {
        let mut top = word(&out, 0).unwrap_or(0);
        let mut offsets_now = packet_offsets(&out);
        for (object, packet) in added {
            if offsets_now.contains_key(packet) {
                continue;
            }
            let Some(o) = world.rts.objects.resources.get(object) else {
                continue;
            };
            out.extend_from_slice(&packet.to_le_bytes());
            out.extend_from_slice(&deposit_packet(o.amount, o.max, o.size));
            offsets_now.insert(*packet, out.len() - 32);
            top = top.max(*packet);
        }
        if let Some(dst) = out.get_mut(0..2) {
            dst.copy_from_slice(&top.to_le_bytes());
        }
    }
    if freed.is_empty() {
        return out;
    }
    let mut kept = Vec::with_capacity(out.len());
    kept.extend_from_slice(out.get(..2).unwrap_or_default());
    let mut at = 2usize;
    while at + PACKET <= out.len() {
        let id = word(&out, at).unwrap_or(0);
        if !freed.contains(&id) {
            kept.extend_from_slice(out.get(at..at + PACKET).unwrap_or_default());
        }
        at += PACKET;
    }
    kept.extend_from_slice(out.get(at..).unwrap_or_default());
    kept
}

/// `0x13`: `{u16 object, u16 fraction}` for every deposit in the regrowth map, by id.
fn write_regrowth(world: &World) -> Vec<u8> {
    let mut out = Vec::new();
    for (id, o) in &world.rts.objects.resources {
        if let Some(f) = o.regrowth {
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&f.to_le_bytes());
        }
    }
    out
}

/// `0x1B`: the tree list in its order.
pub(crate) fn write_trees(world: &World) -> Vec<u8> {
    let mut out = Vec::new();
    for t in &world.rts.objects.trees {
        out.extend_from_slice(&t.object.to_le_bytes());
        out.extend_from_slice(&t.kind.to_le_bytes());
        out.extend_from_slice(&t.cell.x.to_le_bytes());
        out.extend_from_slice(&t.cell.y.to_le_bytes());
        out.extend_from_slice(&t.countdown.to_le_bytes());
    }
    out
}

/// `0x08` with the used-up objects out of the sectors' object lists.
fn write_tiles(payload: &[u8], gone: &BTreeSet<u16>) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(payload.len());
    let mut at = 0usize;
    for _ in 0..SECTORS {
        for list in 0..4 {
            let n = usize::from(word(payload, at)?);
            let items = payload.get(at + 2..at + 2 + 2 * n)?;
            at += 2 + 2 * n;
            if list != OBJECT_LIST {
                out.extend_from_slice(payload.get(at - 2 - 2 * n..at)?);
                continue;
            }
            let kept: Vec<&[u8; 2]> = items
                .as_chunks::<2>()
                .0
                .iter()
                .filter(|v| word(&v[..], 0).is_some_and(|id| !gone.contains(&id)))
                .collect();
            out.extend_from_slice(&(kept.len() as u16).to_le_bytes());
            for v in kept {
                out.extend_from_slice(v);
            }
        }
    }
    out.extend_from_slice(payload.get(at..)?);
    Some(out)
}

/// The deposits' chunk edits over the source dump. `xdata` is the resource data as the other
/// writers left it (the workers' packets, `rtssave`); the deposits' values are written into it.
/// `dropped` holds the ids the object-table writer removed (used-up deposits, script removals,
/// `objsave`); their packets and their rows in the tile sectors' object lists go the same way.
/// The object table itself is `objsave::edit`'s chunk.
pub(crate) fn edits(
    dump: &sf_save::Dump,
    world: &World,
    xdata: Option<Vec<u8>>,
    dropped: &BTreeSet<u16>,
    added: &[(u16, u16)],
) -> Vec<ChunkEdit> {
    let mut out = Vec::new();
    let objects = dump.chunk(CHUNK_OBJECTS, 0).filter(|c| c.version == 5);
    let (_, rows) = objects
        .map(|c| object_rows(&c.payload))
        .unwrap_or_else(|| ([0; 4], Vec::new()));
    // The resource data: the workers' packets (`xdata`) and the deposits' values, with the
    // packets of the dropped rows freed. Without RTS state only those packets are touched.
    if let Some(c) = dump.chunk(CHUNK_XDATA, 0).filter(|c| c.version == 3) {
        let source = xdata.unwrap_or_else(|| c.payload.clone());
        out.push(ChunkEdit {
            id: c.id,
            payload: write_xdata(&source, &rows, dropped, world, added),
        });
    } else if let Some(x) = xdata {
        if let Some(c) = dump.chunk(CHUNK_XDATA, 0) {
            out.push(ChunkEdit {
                id: c.id,
                payload: x,
            });
        }
    }
    if !dropped.is_empty() {
        if let Some(c) = dump.chunk(CHUNK_TILES, 0).filter(|c| c.version == 2) {
            if let Some(payload) = write_tiles(&c.payload, dropped) {
                out.push(ChunkEdit { id: c.id, payload });
            }
        }
    }
    if world.rts.objects.used.is_empty() {
        // The world owns no deposit state: the regrowth map and the tree list are the source's.
        return out;
    }
    if let Some(c) = dump.chunk(CHUNK_REGROWTH, 0) {
        out.push(ChunkEdit {
            id: c.id,
            payload: write_regrowth(world),
        });
    }
    if let Some(c) = dump.chunk(CHUNK_TREES, 0) {
        out.push(ChunkEdit {
            id: c.id,
            payload: write_trees(world),
        });
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn a_tile_list_loses_only_the_gone_objects() {
        let mut p = Vec::new();
        for s in 0..SECTORS {
            for list in 0..4 {
                if s == 3 && list == OBJECT_LIST {
                    p.extend_from_slice(&3u16.to_le_bytes());
                    for v in [7u16, 9, 11] {
                        p.extend_from_slice(&v.to_le_bytes());
                    }
                } else if s == 3 && list == 0 {
                    p.extend_from_slice(&1u16.to_le_bytes());
                    p.extend_from_slice(&9u16.to_le_bytes());
                } else {
                    p.extend_from_slice(&0u16.to_le_bytes());
                }
            }
        }
        let gone: BTreeSet<u16> = [9].into_iter().collect();
        let out = write_tiles(&p, &gone).unwrap();
        assert_eq!(out.len(), p.len() - 2);
        // Sector 3: figure list {9} kept, object list {7, 11}.
        let at = 3 * 8;
        assert_eq!(&out[at..at + 4], &[1, 0, 9, 0]);
        assert_eq!(&out[at + 6..at + 12], &[2, 0, 7, 0, 11, 0]);
        assert_eq!(write_tiles(&p, &BTreeSet::new()).unwrap(), p);
    }

    fn dump_with(rows: Vec<u8>, xdata: Vec<u8>) -> sf_save::Dump {
        let chunk = |base: u16, version: u16, payload: Vec<u8>| sf_save::SaveChunk {
            id: u32::from(base),
            slot: 0,
            base_id: base,
            flags: 0,
            data_size: payload.len() as u32,
            version,
            decompressed_size: 0,
            payload_offset: 0,
            payload,
        };
        sf_save::Dump {
            outer_index: 0,
            file_name: "001_liannon.sav".into(),
            chunks: vec![chunk(CHUNK_OBJECTS, 5, rows), chunk(CHUNK_XDATA, 3, xdata)],
        }
    }

    /// The source table with one prop row (id 1) and one resource-data packet (id 1).
    fn source_table() -> (Vec<u8>, Vec<u8>) {
        let mut rows = Vec::new();
        for w in [9u16, 1, 1, 0] {
            rows.extend_from_slice(&w.to_le_bytes());
        }
        for w in [1u16, 803, 10, 10, 1, 0] {
            rows.extend_from_slice(&w.to_le_bytes());
        }
        rows.extend_from_slice(&[0u8, 0, 0, 0, 0, 0, 0, 0, 0]);
        let mut xdata = Vec::new();
        xdata.extend_from_slice(&1u16.to_le_bytes());
        xdata.extend_from_slice(&1u16.to_le_bytes());
        xdata.extend_from_slice(&[0u8; 32]);
        (rows, xdata)
    }

    #[test]
    fn a_deposit_the_world_added_keeps_its_packet_its_amount_and_its_size() {
        // The world after a tree grew back (a young one, size 1) and a farmer sowed a field: one
        // row and one deposit each, at ids the source table does not hold.
        let mut w = World::new(
            sf_game::MapGrid::flat(16),
            sf_game::JobTable::from_millis(&[]),
        );
        let tree = sf_game::Cell::new(5, 5);
        let field = sf_game::Cell::new(6, 6);
        // The source's own prop row (id 1), which an unchanged world keeps.
        assert!(w.map_objects.place_at(
            1,
            sf_game::objects::MapObject {
                id: 1,
                kind: 803,
                cell: sf_game::Cell::new(10, 10),
                angle: 0,
                script_id: 0,
                xdata: BTreeMap::new(),
                dialog: false,
            }
        ));
        assert!(w.map_objects.place_at(
            7,
            sf_game::objects::MapObject {
                id: 7,
                kind: 0x205,
                cell: tree,
                angle: 30,
                script_id: 0,
                xdata: BTreeMap::new(),
                dialog: false,
            }
        ));
        assert!(w.map_objects.place_at(
            8,
            sf_game::objects::MapObject {
                id: 8,
                kind: 0x300,
                cell: field,
                angle: 0,
                script_id: 0,
                xdata: BTreeMap::new(),
                dialog: false,
            }
        ));
        let mut grown = sf_game::rts::ResourceObject::placed(0x205, tree, 30, 80);
        grown.amount = 70;
        grown.size = 1;
        w.rts.objects.resources.insert(7, grown);
        let mut sown = sf_game::rts::ResourceObject::placed(0x300, field, 0, 5);
        sown.size = 3;
        w.rts.objects.resources.insert(8, sown);

        let (rows, xdata) = source_table();
        let dump = dump_with(rows, xdata);
        // The packet ids follow the source's pool (its cursor is 1), in row order.
        let added = added_packets(&dump, &w, 2);
        assert_eq!(added, vec![(7, 2), (8, 3)]);

        // The object writer stamps each row's reference; the deposits' writer adds the packets.
        let (edit, _dropped) = crate::objsave::edit(&dump, &w, &added).unwrap();
        let (_, out_rows) = object_rows(&edit.payload);
        let packet = |id: u16| out_rows.iter().find(|r| r.id == id).map(|r| r.packet);
        assert_eq!(packet(1), Some(1), "the source row keeps its packet");
        assert_eq!(packet(7), Some(2));
        assert_eq!(packet(8), Some(3));

        let out = write_xdata(
            &dump.chunk(CHUNK_XDATA, 0).unwrap().payload,
            &out_rows,
            &BTreeSet::new(),
            &w,
            &added,
        );
        let offsets = packet_offsets(&out);
        assert_eq!(word(&out, 0), Some(3), "the pool's cursor is the last id");
        let value = |packet: u16, key: u8| {
            value_at(&out, &offsets, packet, key).and_then(|at| word(&out, at))
        };
        assert_eq!(value(2, key::MAX), Some(80));
        assert_eq!(value(2, key::AMOUNT), Some(70));
        assert_eq!(value(2, key::SIZE), Some(1), "the young tree's size");
        assert_eq!(value(3, key::MAX), Some(5));
        assert_eq!(value(3, key::AMOUNT), Some(5));
        assert_eq!(value(3, key::SIZE), Some(3), "the sown field's size");

        // And the two chunks read back into a world: the row and its deposit agree.
        let read_back = dump_with(edit.payload, out);
        let mut back = World::new(
            sf_game::MapGrid::flat(16),
            sf_game::JobTable::from_millis(&[]),
        );
        crate::objsave::apply(&read_back, &mut back);
        apply(&read_back, &mut back);
        for (id, kind, cell, amount, max, size) in
            [(7, 0x205, tree, 70, 80, 1), (8, 0x300, field, 5, 5, 3)]
        {
            let row = back.map_objects.object(id).unwrap();
            assert_eq!((row.kind, row.cell), (kind, cell));
            let o = back.rts.objects.resources.get(&id).unwrap();
            assert_eq!(
                (o.amount, o.max, o.size),
                (amount, max, size),
                "deposit {id}"
            );
        }
    }
}
