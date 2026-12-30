// SPDX-License-Identifier: GPL-3.0-or-later
//! The map's object table in a save (SAVE-01-T3, SAVE-01-T9): chunk `0x12` v5 carries the
//! world's **current** table, so an object a script changed, placed or removed (`SCRIPT-02-06`)
//! stands the same way after a load. The engine's writer 0x0071DB20 dumps the table rows; its
//! loader 0x0071CFF0 rebuilds the table from them (SAVE-01-13).
//!
//! The world's table is `World::map_objects` — the rows the map places plus what the scripts
//! made of them. On load [`apply`] replaces the map-derived table with the saved rows (a map
//! object's script id and portal x-data survive by id, the rows do not carry them). On save the
//! writer puts the world's rows over the source chunk: a row the world still holds keeps its 21
//! bytes with the modelled fields (type, position, angle) written from the world, a row the
//! world no longer holds leaves the table, a row the world added is written new. An unchanged
//! world therefore writes the source payload byte for byte (the round-trip rule, D21c).
//!
//! What the world does not model stays where it was: the rows the object table holds are the
//! world's whatever the RTS deposit table says (a finished tree's row is freed by the engine's
//! teardown, not by its resource entry; `depositsave` writes the amounts), and the resource-data
//! packets (`0x18`) move only through `depositsave`. A row the world added after the load (a tree
//! grown back, a sown field) is written as the engine's add `0x006C0260` would enter it, with the
//! resource-data packet `depositsave::added_packets` picks for its deposit (the amount, max and
//! size live there; [`edit`] takes the list and stamps the reference into the row).

use std::collections::{BTreeMap, BTreeSet};

use sf_game::objects::SavedObject;
use sf_game::{Cell, World};
use sf_save::ChunkEdit;

pub(crate) use crate::depositsave::CHUNK_OBJECTS;
use crate::depositsave::{object_rows, ObjectRow};

/// A row is `{u16 id}` then 19 bytes: type, x, y, packet, angle, `u8` flags, rect `x0 y0 x1 y1`.
const ROW: usize = 21;

/// The flag byte's bit 8: the object's script registers a dialog. The retail Greyfell save sets
/// it on the cave n4879 and the gravestones n3322-n3324 and clears it on kinds with the same
/// table-2050 flags whose scripts have no OnBeginDialog (CAMPAIGN-WALK-05 3).
const DIALOG_FLAG: u8 = 8;

/// The flag byte's bit 4: the loot mark of a chest (LOOT-01-10), set when it is placed and taken
/// off by the take that empties it. The retail level-up save has it off on its looted chests 887
/// and 1615 and on for the others.
const LOOT_FLAG: u8 = 4;

/// The rows of the dump's table, or `None` when the dump has none this build reads.
pub(crate) fn table(dump: &sf_save::Dump) -> Option<sf_save::SaveChunk> {
    dump.chunk(CHUNK_OBJECTS, 0)
        .filter(|c| c.version == 5)
        .cloned()
}

/// Read the save's table into the world (the loader): the saved rows replace the map-derived
/// table, so what a script made of an object stands after the load. A chunk of another version
/// is not read and the derived table stays.
pub fn apply(dump: &sf_save::Dump, world: &mut World) {
    let Some(chunk) = table(dump) else {
        return;
    };
    let (header, rows) = object_rows(&chunk.payload);
    if rows.is_empty() {
        return;
    }
    // What the grid was stamped from (the map's placement): the saved table is the state, so
    // the object bits must follow it (r63, item 12).
    let placed: Vec<(Cell, u16, u16)> = world
        .map_objects
        .iter()
        .map(|o| (o.cell, o.kind, o.angle))
        .collect();
    world.map_objects.load_saved(
        rows.iter().map(|r| SavedObject {
            id: r.id,
            kind: r.kind,
            cell: r.cell,
            angle: r.angle,
            dialog: r.flags & DIALOG_FLAG != 0,
        }),
        header[0],
    );
    for r in &rows {
        world
            .loot
            .restore_chest_mark(r.id, r.flags & LOOT_FLAG != 0);
    }
    // A scripted object's script id: the original's `ChangeObject` renumbers the object (its
    // gate's row id is no longer the map's), so the id by which the load kept it is lost, and
    // the row's data packet is where the engine keeps it (SAVE-01-T33). Without it a closed gate
    // has no script (no door leaf, drawn open) and an open one cannot be found by its script.
    if let Some(xdata) = dump.chunk(crate::depositsave::CHUNK_XDATA, 0) {
        for r in rows.iter().filter(|r| r.packet != 0) {
            if let Some(script) = crate::depositsave::script_id_of(&xdata.payload, r.packet) {
                world.map_objects.set_script_id(r.id, u32::from(script));
            }
        }
    }
    world.resync_object_blocking(&placed);
}

/// The world's live rows: id, type, cell and angle, in id order. The object table is the judge
/// (SAVE-01-T3, SAVE-01-T22), not the RTS deposit table: the engine's writer 0x0071DB20 walks the
/// object table and writes every row it holds, and the row leaves that table only with the
/// object's teardown (0x006BFC50) - a cut tree (0x006BFF50), an over-ripe field (0x006BFAB0), a
/// script's `RemoveObject` - which the sim runs in the world itself (`World::cut_down` etc.), so a
/// row the world holds is a row that stands. A deposit whose resource entry is gone but whose row
/// is still there is therefore written as it stands, never filtered on the amount.
///
/// Public so a check can compare what a save or a map dump writes with what comes back
/// (portalfx20, the scenario probe `map.objects_dumped`).
pub fn live(world: &World) -> BTreeMap<u16, (u16, Cell, u16)> {
    world
        .map_objects
        .iter()
        .map(|o| (o.id, (o.kind, o.cell, o.angle)))
        .collect()
}

/// The source chunk with the world's rows written over it, and the ids of the rows the world no
/// longer holds (for the resource-data and tile-list writers). `packets` is
/// [`crate::depositsave::added_packets`]'s `(object, packet)` list: the resource-data packet the
/// resource-data writer adds for a deposit the world made after the map, whose reference the row
/// carries. `None` when there is nothing to write: the dump has no table, or the world has no
/// object table of its own (nothing modelled, so the source's bytes stand).
pub(crate) fn edit(
    dump: &sf_save::Dump,
    world: &World,
    packets: &[(u16, u16)],
) -> Option<(ChunkEdit, BTreeSet<u16>)> {
    let chunk = table(dump)?;
    if world.map_objects.is_empty() {
        return None;
    }
    let (header, rows) = object_rows(&chunk.payload);
    if rows.is_empty() {
        return None;
    }
    let live = live(world);

    // The rows in ascending id order — the engine's writer walks its object array, so the row
    // order is the id order (the placement order of a fresh table): the source's where the
    // world still holds it (the modelled fields written from the world, the rest of the 21
    // bytes kept), a new row where the world added one, nothing where it removed one.
    let mut out: Vec<(u16, [u8; ROW])> = Vec::with_capacity(rows.len());
    let mut dropped: BTreeSet<u16> = BTreeSet::new();
    for r in &rows {
        let Some((kind, cell, angle)) = live.get(&r.id) else {
            dropped.insert(r.id);
            continue;
        };
        let mut row = [0u8; ROW];
        if let Some(src) = r.source_bytes(&chunk.payload) {
            row.copy_from_slice(src);
        }
        row[..2].copy_from_slice(&r.id.to_le_bytes());
        row[2..4].copy_from_slice(&kind.to_le_bytes());
        row[4..6].copy_from_slice(&cell.x.to_le_bytes());
        row[6..8].copy_from_slice(&cell.y.to_le_bytes());
        row[10..12].copy_from_slice(&angle.to_le_bytes());
        // A deposit's flag byte is the RTS lane's (the tree's size, the deposit's marker).
        if let Some(o) = world.rts.objects.resources.get(&r.id) {
            row[12] = o.flags;
        } else if world.map_objects.object(r.id).is_some_and(|o| o.dialog) {
            // The world only ever sets the mark, so a source row's bit stays when it is unmarked.
            row[12] |= DIALOG_FLAG;
        }
        // A chest's loot mark is the world's; every other row keeps the source's bit.
        if world.loot.chest_items(r.id).is_some() {
            row[12] = loot_mark(row[12], world.loot.chest_marked(r.id));
        }
        out.push((r.id, row));
    }
    for (id, (kind, cell, angle)) in &live {
        if !rows.iter().any(|r| r.id == *id) {
            let shape = rows
                .iter()
                .find(|r| r.kind == *kind && r.angle == *angle && r.cell != *cell)
                .and_then(|r| Some((r, r.source_bytes(&chunk.payload)?)));
            let packet = packets
                .iter()
                .find(|(object, _)| object == id)
                .map_or(0, |(_, packet)| *packet);
            out.push((*id, new_row(shape, *id, *kind, *cell, *angle, packet)));
        }
    }
    out.sort_by_key(|(id, _)| *id);

    let count = u16::try_from(out.len()).unwrap_or(u16::MAX);
    let top = out.iter().map(|(id, _)| *id).max().unwrap_or(0);
    // The header, as the engine writes it (the T-001 saves: the cursor grows with the script
    // placements, the second word stays at the map's 1,721 while rows come and go, the third
    // is the live count): the allocator cursor is the world's — the map's plus what the scripts
    // gave out — never below a row id; the second word is the source's (the map's placement
    // watermark, byte for byte). The regrowth counter is the RTS lane's; without RTS state the
    // source's stands.
    let cursor = world
        .map_objects
        .last_id()
        .max(world.rts.objects.last_id)
        .max(top);
    let countdown = if world.rts.objects.used.is_empty() {
        header[3]
    } else {
        world.rts.objects.regrowth_countdown
    };
    let mut payload = Vec::with_capacity(8 + out.len() * ROW);
    payload.extend_from_slice(&cursor.to_le_bytes());
    payload.extend_from_slice(&header[1].to_le_bytes());
    payload.extend_from_slice(&count.to_le_bytes());
    payload.extend_from_slice(&countdown.to_le_bytes());
    for (_, row) in &out {
        payload.extend_from_slice(row);
    }
    Some((
        ChunkEdit {
            id: chunk.id,
            payload,
        },
        dropped,
    ))
}

/// A row's flag byte with the loot mark set or cleared.
pub(crate) fn loot_mark(flags: u8, marked: bool) -> u8 {
    if marked {
        flags | LOOT_FLAG
    } else {
        flags & !LOOT_FLAG
    }
}

/// A new row for an object the world added after the load (a script placement, a tree grown back,
/// a sown field): the modelled fields from the world; flag byte and rect from a source row of the
/// same type and angle (the map placed its own of most props), moved from that row's anchor to
/// this one; zeros when the source has none. `packet` is the resource-data packet the deposits'
/// writer adds for a deposit (0 for a script placement: it carries none).
fn new_row(
    source: Option<(&ObjectRow, &[u8])>,
    id: u16,
    kind: u16,
    cell: Cell,
    angle: u16,
    packet: u16,
) -> [u8; ROW] {
    let mut row = [0u8; ROW];
    row[..2].copy_from_slice(&id.to_le_bytes());
    row[2..4].copy_from_slice(&kind.to_le_bytes());
    row[4..6].copy_from_slice(&cell.x.to_le_bytes());
    row[6..8].copy_from_slice(&cell.y.to_le_bytes());
    row[10..12].copy_from_slice(&angle.to_le_bytes());
    row[8..10].copy_from_slice(&packet.to_le_bytes());
    // The same type at the same angle has the same shape: carry the source row's flag byte and
    // rect, moved from its anchor to this one.
    let Some((r, src)) = source else {
        return row;
    };
    if let Some(dst) = row.get_mut(12) {
        if let Some(flag) = src.get(12) {
            *dst = *flag;
        }
    }
    let (dx, dy) = (
        i32::from(r.cell.x) - i32::from(cell.x),
        i32::from(r.cell.y) - i32::from(cell.y),
    );
    for n in 0..4 {
        let at = 13 + 2 * n;
        let (Some(&lo), Some(&hi)) = (src.get(at), src.get(at + 1)) else {
            break;
        };
        let v = u16::from_le_bytes([lo, hi]);
        let d = if n % 2 == 0 { dx } else { dy };
        let moved = u16::try_from(i32::from(v) - d).unwrap_or(v);
        if let Some(dst) = row.get_mut(at..at + 2) {
            dst.copy_from_slice(&moved.to_le_bytes());
        }
    }
    row
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    fn row_bytes(words: [u16; 6], flags: u8, rect: [u16; 4]) -> Vec<u8> {
        let mut v = Vec::new();
        for w in words {
            v.extend_from_slice(&w.to_le_bytes());
        }
        v.push(flags);
        for r in rect {
            v.extend_from_slice(&r.to_le_bytes());
        }
        v
    }

    fn payload(rows: &[Vec<u8>], cursor: u16, countdown: u16) -> Vec<u8> {
        let mut p = Vec::new();
        p.extend_from_slice(&cursor.to_le_bytes());
        let n = rows.len() as u16;
        p.extend_from_slice(&n.to_le_bytes());
        p.extend_from_slice(&n.to_le_bytes());
        p.extend_from_slice(&countdown.to_le_bytes());
        for r in rows {
            p.extend_from_slice(r);
        }
        p
    }

    #[test]
    fn a_row_the_world_holds_is_written_although_its_deposit_entry_is_gone() {
        // The engine's writer 0x0071DB20 walks the object table and writes its rows; a row
        // leaves the table only with the object's teardown (0x006BFC50). So a row the world
        // still holds is written even when the RTS deposit table has no amount for it - a
        // world loaded from a save that carried such a row, or a sim that did not free it.
        let mut w = World::new(
            sf_game::MapGrid::flat(16),
            sf_game::JobTable::from_millis(&[]),
        );
        w.map_objects.place_at(
            7,
            sf_game::objects::MapObject {
                id: 7,
                kind: 0x205,
                cell: Cell::new(3, 4),
                angle: 90,
                script_id: 0,
                xdata: Default::default(),
                dialog: false,
            },
        );
        w.rts.objects.used.insert(7);
        assert!(w.rts.objects.resources.is_empty(), "the amount is gone");
        let live = live(&w);
        assert_eq!(live.get(&7), Some(&(0x205, Cell::new(3, 4), 90)));
    }

    #[test]
    fn a_new_row_takes_its_shape_from_a_source_row_of_the_same_type() {
        // The source has the same prop at (40, 50) with a rect around its anchor.
        let rows = [row_bytes([7, 803, 40, 50, 0, 90], 0, [38, 48, 42, 52])];
        let p = payload(&rows, 9, 600);
        let parsed = parsed_rows(&p);
        let cell = Cell::new(100, 200);
        let shape = parsed
            .iter()
            .find(|r| r.kind == 803 && r.angle == 90 && r.cell != cell)
            .and_then(|r| Some((r, r.source_bytes(&p)?)));
        let row = new_row(shape, 9, 803, cell, 90, 0);
        assert_eq!(&row[..2], &9u16.to_le_bytes(), "the id is the caller's");
        assert_eq!(&row[2..4], &803u16.to_le_bytes());
        assert_eq!(&row[4..6], &100u16.to_le_bytes());
        assert_eq!(&row[6..8], &200u16.to_le_bytes());
        assert_eq!(row[12], 0, "the flag byte is carried");
        // The rect moved by the anchor difference: the source row's anchor is (40, 50), this
        // one (100, 200).
        assert_eq!(&row[13..15], &98u16.to_le_bytes());
        assert_eq!(&row[15..17], &198u16.to_le_bytes());
        assert_eq!(&row[17..19], &102u16.to_le_bytes());
        assert_eq!(&row[19..21], &202u16.to_le_bytes());
    }

    fn parsed_rows(p: &[u8]) -> Vec<ObjectRow> {
        object_rows(p).1
    }

    #[test]
    fn a_new_row_without_a_matching_source_row_is_zeros_but_the_modelled_fields() {
        let row = new_row(None, 12, 803, Cell::new(100, 200), 45, 0);
        assert_eq!(&row[..2], &12u16.to_le_bytes());
        assert_eq!(&row[2..4], &803u16.to_le_bytes());
        assert_eq!(row[12], 0);
        assert!(row[13..21].iter().all(|b| *b == 0), "no rect to derive");
    }
}
