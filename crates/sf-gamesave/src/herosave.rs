// SPDX-License-Identifier: GPL-3.0-or-later
//! Rune heroes in a save (HERO-01-10): the rune board, the hero records and the characters'
//! worn items in the player database, and the player's hero slots in the players' chunk.
//!
//! - DB chunk `0x7E3` v2, slots 1..=7: the board pages `0x11..=0x17` (SAVE-01-T4's page layout,
//!   11-byte rows `{u32 player, u16 slot, u16 item, u16 count, u8 0}`), the last three out of
//!   order ([`BOARD_PAGES`]); slot 0 is the rune page `0x10`, which the inventory code
//!   (`lootsave`) writes.
//! - DB chunk `0x7E4` v3: the hero records, `{u32 player, u16 slot}` and 0x95 bytes each
//!   (loader 0x0064B290, writer 0x00651C00), in key order.
//! - DB chunk `0x7DA` v2, slot = character (0 the avatar, `k + 1` hero slot `k`): the worn
//!   items, rows of the page layout with the equipment slot.
//! - Map chunk `0x15` v23 (`rtssave`): the five hero figure words `+0xC5` and the five hero
//!   names `+0xCF` of each player.
//!
//! Only the human player (number 100, the world's player 1) is read and written; every other row
//! is kept. A save or a dump carries the computer seats' boards, records, memorised spells and worn
//! items in OpenForce's extras image instead (`extras`, version 15; SAVE-01-T26), because the
//! engine and the retail corpus define no database number for a second player. A part the world
//! did not change is not written, so `load -> save` is the source.

use std::collections::BTreeMap;

use sf_game::heroes::{BoardSlot, HeroRecord, RuneBoard, ABILITY_SLOTS, HERO_SLOTS};
use sf_game::spellmemory::MEMORY_SLOTS;
use sf_game::World;
use sf_save::{ChunkEdit, SaveFile};

use crate::lootsave::{decode_rows, encode_rows, PageRow};
use crate::scripts::HUMAN_PLAYER;
use crate::SaveGameError;

/// The world's player the database's human (100) is.
const PLAYER: u16 = sf_game::avatar::HERO_OWNER;

/// The board pages' chunk (slot 1 = page `0x11`, ..., slot 7 = page `0x17`).
pub const BOARD_CHUNK: u16 = 0x07E3;
/// The board page of each slot 1..=7 of [`BOARD_CHUNK`] (loader 0x0064A9E0, writer 0x00646B70, the
/// savegame import 0x0058A140): the dark elf page `0x17` comes before the orcs' `0x15` and the
/// trolls' `0x16`.
pub const BOARD_PAGES: [(u16, u8); 7] = [
    (1, 0x11),
    (2, 0x12),
    (3, 0x13),
    (4, 0x14),
    (5, 0x17),
    (6, 0x15),
    (7, 0x16),
];

/// The board page (`0x11..=0x17`) of a slot of [`BOARD_CHUNK`].
pub fn board_page(chunk_slot: u16) -> Option<u8> {
    BOARD_PAGES
        .iter()
        .find(|(slot, _)| *slot == chunk_slot)
        .map(|(_, page)| *page)
}

/// The slot of [`BOARD_CHUNK`] that holds the board page `page`.
pub fn board_chunk_slot(page: u8) -> Option<u16> {
    BOARD_PAGES
        .iter()
        .find(|(_, p)| *p == page)
        .map(|(slot, _)| *slot)
}
/// The hero records' chunk and version.
pub const RECORD_CHUNK: u16 = 0x07E4;
pub const RECORD_VERSION: u16 = 3;
/// The bytes of a record after its key.
pub const RECORD_BYTES: usize = 0x95;
/// A record row: `u32 player, u16 slot` and the record.
pub const RECORD_ROW_BYTES: usize = 6 + RECORD_BYTES;
/// The characters' worn items (slot = character).
pub const EQUIP_CHUNK: u16 = 0x07DA;
/// The characters' spell memory (slot = character; rows `{slot, item}` of the page layout).
pub const MEMORY_CHUNK: u16 = 0x07DB;
/// The characters: the avatar and the five heroes.
pub const CHARACTERS: u16 = 6;
/// The player's bind point list (`DB 0x815` v4, CAMPAIGN-01-13).
pub const BIND_CHUNK: u16 = 0x0815;
pub const BIND_VERSION: u16 = 4;

/// Decode a `0x815` payload: `u16 count` and `count` entries of `{u32 platform, u16 x, u16 y}`
/// (8 bytes each). `None` when the payload is not exactly a whole list.
pub fn decode_bind_points(payload: &[u8]) -> Option<Vec<sf_game::BindPoint>> {
    let count = usize::from(u16::from_le_bytes([*payload.first()?, *payload.get(1)?]));
    let want = 2usize.checked_add(count.checked_mul(8)?)?;
    if payload.len() != want {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    for rec in payload.get(2..)?.as_chunks::<8>().0 {
        let word = |at: usize| -> Option<[u8; 2]> { Some([*rec.get(at)?, *rec.get(at + 1)?]) };
        let platform =
            u32::from_le_bytes([*rec.first()?, *rec.get(1)?, *rec.get(2)?, *rec.get(3)?]);
        out.push(sf_game::BindPoint {
            platform,
            x: u16::from_le_bytes(word(4)?),
            y: u16::from_le_bytes(word(6)?),
        });
    }
    Some(out)
}

/// Encode `0x815`: the count and the entries in order.
pub fn encode_bind_points(points: &[sf_game::BindPoint]) -> Vec<u8> {
    // The count is a u16: a longer list is cut to what the count can name, so the count and the
    // entries always agree (a truncated count over every entry would not decode).
    let points = points.get(..usize::from(u16::MAX)).unwrap_or(points);
    let mut out = Vec::with_capacity(2 + 8 * points.len());
    out.extend_from_slice(
        &u16::try_from(points.len())
            .unwrap_or(u16::MAX)
            .to_le_bytes(),
    );
    for p in points {
        out.extend_from_slice(&p.platform.to_le_bytes());
        out.extend_from_slice(&p.x.to_le_bytes());
        out.extend_from_slice(&p.y.to_le_bytes());
    }
    out
}

/// Decode one hero record (0x95 bytes).
pub fn decode_record(b: &[u8]) -> Option<HeroRecord> {
    if b.len() != RECORD_BYTES {
        return None;
    }
    let word = |at: usize| Some(u16::from_le_bytes([*b.get(at)?, *b.get(at + 1)?]));
    let units: Vec<u16> = (0..40)
        .map(|i| word(0x05 + 2 * i))
        .collect::<Option<Vec<u16>>>()?
        .into_iter()
        .take_while(|u| *u != 0)
        .collect();
    let mut stats = [0u16; 14];
    for (i, s) in stats.iter_mut().enumerate() {
        *s = word(0x55 + 2 * i)?;
    }
    let mut abilities = [[0xFFu8; 3]; ABILITY_SLOTS];
    for (i, a) in abilities.iter_mut().enumerate() {
        let at = 0x73 + 3 * i;
        *a = [*b.get(at)?, *b.get(at + 1)?, *b.get(at + 2)?];
    }
    Some(HeroRecord {
        creo: word(0)?,
        level: *b.get(2)?,
        head: *b.get(3)?,
        byte4: *b.get(4)?,
        name: String::from_utf16_lossy(&units),
        stats,
        scaling: word(0x71)?,
        abilities,
        flags: u32::from_le_bytes([*b.get(0x91)?, *b.get(0x92)?, *b.get(0x93)?, *b.get(0x94)?]),
    })
}

/// Encode one hero record; the inverse of [`decode_record`] (the name is cut to 39 units and
/// padded with zeros).
pub fn encode_record(r: &HeroRecord) -> Vec<u8> {
    let mut out = Vec::with_capacity(RECORD_BYTES);
    out.extend_from_slice(&r.creo.to_le_bytes());
    out.push(r.level);
    out.push(r.head);
    out.push(r.byte4);
    let mut name: Vec<u16> = r.name.encode_utf16().take(39).collect();
    name.resize(40, 0);
    for u in name {
        out.extend_from_slice(&u.to_le_bytes());
    }
    for s in r.stats {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out.extend_from_slice(&r.scaling.to_le_bytes());
    for a in r.abilities {
        out.extend_from_slice(&a);
    }
    out.extend_from_slice(&r.flags.to_le_bytes());
    out
}

/// One row of `0x7E4`: the key and the record's bytes as stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordRow {
    pub player: u32,
    pub slot: u16,
    pub bytes: Vec<u8>,
}

/// Decode `0x7E4`; a payload that is not a whole number of rows is refused.
pub fn decode_records(payload: &[u8]) -> Result<Vec<RecordRow>, SaveGameError> {
    if !payload.len().is_multiple_of(RECORD_ROW_BYTES) {
        return Err(SaveGameError::Chunk(format!(
            "hero records: {} bytes are not whole rows of {RECORD_ROW_BYTES}",
            payload.len()
        )));
    }
    let mut out = Vec::with_capacity(payload.len() / RECORD_ROW_BYTES);
    for row in payload.as_chunks::<RECORD_ROW_BYTES>().0 {
        let (head, bytes) = row.split_at(6);
        let (Ok(p), Ok(s)) = (
            <[u8; 4]>::try_from(head.get(0..4).unwrap_or_default()),
            <[u8; 2]>::try_from(head.get(4..6).unwrap_or_default()),
        ) else {
            continue;
        };
        out.push(RecordRow {
            player: u32::from_le_bytes(p),
            slot: u16::from_le_bytes(s),
            bytes: bytes.to_vec(),
        });
    }
    Ok(out)
}

/// Encode `0x7E4` rows (in the order given).
pub fn encode_records(rows: &[RecordRow]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rows.len() * RECORD_ROW_BYTES);
    for r in rows {
        out.extend_from_slice(&r.player.to_le_bytes());
        out.extend_from_slice(&r.slot.to_le_bytes());
        out.extend_from_slice(&r.bytes);
    }
    out
}

/// What the load read of the hero parts, to write only what changed.
#[derive(Clone, Debug, Default)]
pub struct HeroCarry {
    active: bool,
    /// The board pages' rows as loaded (all players), by chunk slot 1..=7.
    board_rows: BTreeMap<u16, Vec<PageRow>>,
    /// The records as loaded (all players).
    records: Vec<RecordRow>,
    /// The worn items as loaded (all players), by character.
    equipment: BTreeMap<u16, Vec<PageRow>>,
    /// The spell memory rows as loaded (all players), by character.
    memory_rows: BTreeMap<u16, Vec<PageRow>>,
    /// The human's spell memory as loaded, by character (a chunk without rows is all zero).
    memory: BTreeMap<u8, [u16; MEMORY_SLOTS]>,
    /// The human's board, records and worn items as the world got them.
    board: RuneBoard,
    hero_records: BTreeMap<u8, HeroRecord>,
    worn: BTreeMap<u8, [u16; 16]>,
    /// The human's bind points as loaded (`None`: the chunk was not read, so nothing is written).
    bind_points: Option<Vec<sf_game::BindPoint>>,
}

impl HeroCarry {
    pub fn is_active(&self) -> bool {
        self.active
    }
}

/// Read the hero parts of the player database into the world.
pub fn read(save: &SaveFile, world: &mut World) -> HeroCarry {
    let mut carry = HeroCarry::default();
    let Some(name) = crate::lootsave::db_dump_name(save) else {
        return carry;
    };
    let Ok(db) = save.dump(&name) else {
        return carry;
    };
    for slot in 1..=7u16 {
        if let Some(c) = db.chunk(BOARD_CHUNK, slot) {
            if let Ok(rows) = decode_rows(&c.payload) {
                carry.board_rows.insert(slot, rows);
            }
        }
    }
    if let Some(c) = db
        .chunk(RECORD_CHUNK, 0)
        .filter(|c| c.version == RECORD_VERSION)
    {
        if let Ok(rows) = decode_records(&c.payload) {
            carry.records = rows;
        }
    }
    for character in 0..CHARACTERS {
        if let Some(c) = db.chunk(EQUIP_CHUNK, character) {
            if let Ok(rows) = decode_rows(&c.payload) {
                carry.equipment.insert(character, rows);
            }
        }
    }
    for character in 0..CHARACTERS {
        if let Some(c) = db.chunk(MEMORY_CHUNK, character) {
            if let Ok(rows) = decode_rows(&c.payload) {
                let mut mem = [0u16; MEMORY_SLOTS];
                for r in rows.iter().filter(|r| r.player == HUMAN_PLAYER) {
                    if let Some(cell) = mem.get_mut(usize::from(r.slot)) {
                        *cell = r.item;
                    }
                }
                if let Ok(c) = u8::try_from(character) {
                    carry.memory.insert(c, mem);
                }
                carry.memory_rows.insert(character, rows);
            }
        }
    }
    // The human's part into the world.
    let mut board = RuneBoard::default();
    for (slot, rows) in &carry.board_rows {
        for r in rows.iter().filter(|r| r.player == HUMAN_PLAYER) {
            let place = board_page(*slot).and_then(|page| board_slot(page, r.slot));
            let cell = match place {
                Some(BoardSlot::Hero(k)) => board.heroes.get_mut(usize::from(k)),
                Some(BoardSlot::Worker(k)) => board.workers.get_mut(usize::from(k)),
                None => None,
            };
            if let Some(cell) = cell {
                *cell = r.item;
            }
        }
    }
    for r in carry.records.iter().filter(|r| r.player == HUMAN_PLAYER) {
        if let (Some(rec), Ok(slot)) = (decode_record(&r.bytes), u8::try_from(r.slot)) {
            carry.hero_records.insert(slot, rec);
        }
    }
    for (character, rows) in &carry.equipment {
        let mut worn = [0u16; 16];
        for r in rows.iter().filter(|r| r.player == HUMAN_PLAYER) {
            if let Some(w) = worn.get_mut(usize::from(r.slot)) {
                *w = r.item;
            }
        }
        if worn.iter().any(|w| *w != 0) {
            if let Ok(c) = u8::try_from(*character) {
                carry.worn.insert(c, worn);
            }
        }
    }
    carry.board = board;
    for (c, mem) in &carry.memory {
        // A character with no memorised spell is no entry: the world creates one when it learns a
        // spell, so a reloaded world equals the one that never left (SAVE-01-T16).
        if mem.iter().any(|item| *item != 0) {
            world.heroes.memory.insert((PLAYER, *c), *mem);
        }
    }
    // A board with no rune on it is no board entry (the same rule).
    if board.heroes.iter().any(|h| *h != 0) || board.workers.iter().any(|w| *w != 0) {
        world.heroes.boards.insert(PLAYER, board);
    }
    for (slot, rec) in &carry.hero_records {
        world.heroes.records.insert((PLAYER, *slot), rec.clone());
    }
    for (c, worn) in &carry.worn {
        world.heroes.equipment.insert((PLAYER, *c), *worn);
    }
    // The player's bind points (`0x815` v4, CAMPAIGN-01-13): the last entry is the active one.
    if let Some(c) = db
        .chunk(BIND_CHUNK, 0)
        .filter(|c| c.version == BIND_VERSION)
    {
        if let Some(points) = decode_bind_points(&c.payload) {
            world.bind_points = points.clone();
            // The retail list's last entry is its active bind point (CAMPAIGN-01-13); the
            // extras image overrides this when a re-bind made an earlier point active.
            world.active_bind_points.remove(&PLAYER);
            if let Some(last) = points.last().copied() {
                world.active_bind_points.insert(PLAYER, last);
            }
            carry.bind_points = Some(points);
        }
    }
    carry.active = true;
    carry
}

/// The player database's hero chunks the world changed (none for an unchanged load).
pub fn db_edits(
    save: &SaveFile,
    carry: &HeroCarry,
    world: &World,
) -> Result<Vec<ChunkEdit>, SaveGameError> {
    let mut out = Vec::new();
    if !carry.active {
        return Ok(out);
    }
    let Some(name) = crate::lootsave::db_dump_name(save) else {
        return Ok(out);
    };
    let db = save
        .dump(&name)
        .map_err(|e| SaveGameError::Container(e.to_string()))?;
    let board = world.heroes.board(PLAYER);
    if board != carry.board {
        let now_rows = board_rows(&board);
        for slot in 1..=7u16 {
            let now: Vec<(u16, u16)> = now_rows
                .iter()
                .filter(|(s, _)| *s == slot)
                .flat_map(|(_, rows)| rows.iter().map(|r| (r.slot, r.item)))
                .collect();
            let was_rows = carry.board_rows.get(&slot).cloned().unwrap_or_default();
            let was: Vec<(u16, u16)> = was_rows
                .iter()
                .filter(|r| r.player == HUMAN_PLAYER)
                .map(|r| (r.slot, r.item))
                .collect();
            if now == was {
                continue;
            }
            let Some(c) = db.chunk(BOARD_CHUNK, slot) else {
                return Err(SaveGameError::Chunk(format!(
                    "the save has no board page chunk 0x{BOARD_CHUNK:04X} slot {slot}"
                )));
            };
            let mut rows: Vec<PageRow> = was_rows
                .into_iter()
                .filter(|r| r.player != HUMAN_PLAYER)
                .collect();
            rows.extend(now.iter().map(|(s, item)| PageRow {
                player: HUMAN_PLAYER,
                slot: *s,
                item: *item,
                count: 1,
                tail: 0,
            }));
            rows.sort_by_key(|r| (r.player, r.slot));
            out.push(ChunkEdit {
                id: c.id,
                payload: encode_rows(&rows),
            });
        }
    }
    let now_records: BTreeMap<u8, &HeroRecord> = world
        .heroes
        .records
        .iter()
        .filter(|((p, _), _)| *p == PLAYER)
        .map(|((_, s), r)| (*s, r))
        .collect();
    let was_records: BTreeMap<u8, &HeroRecord> =
        carry.hero_records.iter().map(|(s, r)| (*s, r)).collect();
    if now_records != was_records {
        if let Some(c) = db.chunk(RECORD_CHUNK, 0) {
            let mut rows: Vec<RecordRow> = carry
                .records
                .iter()
                .filter(|r| r.player != HUMAN_PLAYER)
                .cloned()
                .collect();
            for (slot, rec) in &now_records {
                // A record the world kept as loaded keeps its bytes.
                let loaded = carry
                    .records
                    .iter()
                    .find(|r| r.player == HUMAN_PLAYER && r.slot == u16::from(*slot))
                    .filter(|r| decode_record(&r.bytes).as_ref() == Some(*rec));
                rows.push(RecordRow {
                    player: HUMAN_PLAYER,
                    slot: u16::from(*slot),
                    bytes: loaded.map_or_else(|| encode_record(rec), |r| r.bytes.clone()),
                });
            }
            rows.sort_by_key(|r| (r.player, r.slot));
            out.push(ChunkEdit {
                id: c.id,
                payload: encode_records(&rows),
            });
        }
    }
    for character in 0..CHARACTERS {
        let key = u8::try_from(character).unwrap_or(0);
        let now = world
            .heroes
            .equipment
            .get(&(PLAYER, key))
            .copied()
            .unwrap_or_default();
        let was = carry.worn.get(&key).copied().unwrap_or_default();
        if now == was {
            continue;
        }
        let Some(c) = db.chunk(EQUIP_CHUNK, character) else {
            continue;
        };
        let mut rows: Vec<PageRow> = carry
            .equipment
            .get(&character)
            .map(|rows| {
                rows.iter()
                    .filter(|r| r.player != HUMAN_PLAYER)
                    .copied()
                    .collect()
            })
            .unwrap_or_default();
        rows.extend(
            now.iter()
                .enumerate()
                .filter(|(_, i)| **i != 0)
                .map(|(s, item)| PageRow {
                    player: HUMAN_PLAYER,
                    slot: s as u16,
                    item: *item,
                    count: 1,
                    tail: 0,
                }),
        );
        rows.sort_by_key(|r| (r.player, r.slot));
        out.push(ChunkEdit {
            id: c.id,
            payload: encode_rows(&rows),
        });
    }
    for character in 0..CHARACTERS {
        let key = u8::try_from(character).unwrap_or(0);
        let Some(now) = world.heroes.memory.get(&(PLAYER, key)).copied() else {
            continue;
        };
        let was = carry.memory.get(&key).copied().unwrap_or_default();
        if now == was {
            continue;
        }
        let Some(c) = db.chunk(MEMORY_CHUNK, character) else {
            continue;
        };
        let mut rows: Vec<PageRow> = carry
            .memory_rows
            .get(&character)
            .map(|rows| {
                rows.iter()
                    .filter(|r| r.player != HUMAN_PLAYER)
                    .copied()
                    .collect()
            })
            .unwrap_or_default();
        rows.extend(memory_rows(&now));
        rows.sort_by_key(|r| (r.player, r.slot));
        out.push(ChunkEdit {
            id: c.id,
            payload: encode_rows(&rows),
        });
    }
    // The player's bind points (`0x815` v4): written when the chunk was read and the list
    // changed (a claimed bindstone, CAMPAIGN-01-15).
    if let Some(was) = &carry.bind_points {
        if *was != world.bind_points {
            if let Some(c) = db
                .chunk(BIND_CHUNK, 0)
                .filter(|c| c.version == BIND_VERSION)
            {
                out.push(ChunkEdit {
                    id: c.id,
                    payload: encode_bind_points(&world.bind_points),
                });
            }
        }
    }
    Ok(out)
}

/// The rows of one character's spell memory (the human's, the filled slots).
pub fn memory_rows(memory: &[u16; MEMORY_SLOTS]) -> Vec<PageRow> {
    memory
        .iter()
        .enumerate()
        .filter(|(_, item)| **item != 0)
        .map(|(slot, item)| PageRow {
            player: HUMAN_PLAYER,
            slot: slot as u16,
            item: *item,
            count: 1,
            tail: 0,
        })
        .collect()
}

/// The board as database rows for a fresh save: `(chunk slot, rows)` for slots 1..=7.
pub fn board_rows(board: &RuneBoard) -> Vec<(u16, Vec<PageRow>)> {
    let row = |slot: u16, item: u16| PageRow {
        player: HUMAN_PLAYER,
        slot,
        item,
        count: 1,
        tail: 0,
    };
    let mut out = vec![(
        1u16,
        board
            .heroes
            .iter()
            .enumerate()
            .take(HERO_SLOTS)
            .filter(|(_, i)| **i != 0)
            .map(|(s, i)| row(s as u16, *i))
            .collect::<Vec<_>>(),
    )];
    for (slot, page) in BOARD_PAGES {
        let Some(BoardSlot::Worker(k)) = board_slot(page, 0) else {
            continue;
        };
        let item = board.workers.get(usize::from(k)).copied().unwrap_or(0);
        let rows = if item != 0 {
            vec![row(0, item)]
        } else {
            Vec::new()
        };
        out.push((slot, rows));
    }
    out
}

/// The hero records of the world's human player as `0x7E4` rows (a fresh save).
pub fn record_rows(world: &World) -> Vec<RecordRow> {
    world
        .heroes
        .records
        .iter()
        .filter(|((p, _), _)| *p == PLAYER)
        .map(|((_, s), r)| RecordRow {
            player: HUMAN_PLAYER,
            slot: u16::from(*s),
            bytes: encode_record(r),
        })
        .collect()
}

/// The board slot of a page and slot (pages `0x11..=0x17`).
pub fn board_slot(page: u8, slot: u16) -> Option<BoardSlot> {
    match page {
        0x11 => u8::try_from(slot).ok().map(BoardSlot::Hero),
        0x12..=0x17 => Some(BoardSlot::Worker(page - 0x12)),
        _ => None,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    /// Every worker place goes to its own page's slot and comes back: the dark elves' page `0x17`
    /// is slot 5, the orcs' and trolls' slots 6 and 7 (0x0064A9E0 / 0x00646B70).
    #[test]
    fn the_worker_places_use_the_engines_slots() {
        let board = RuneBoard {
            heroes: [1, 2, 3, 4, 5],
            // Human, dwarf, elf, orc, troll, dark elf.
            workers: [11, 12, 13, 14, 15, 16],
        };
        let rows = board_rows(&board);
        let workers: Vec<(u16, u16)> = rows
            .iter()
            .filter(|(slot, _)| *slot != 1)
            .map(|(slot, rows)| (*slot, rows[0].item))
            .collect();
        assert_eq!(
            workers,
            [(2, 11), (3, 12), (4, 13), (5, 16), (6, 14), (7, 15)]
        );
        for (slot, page) in BOARD_PAGES {
            assert_eq!(board_chunk_slot(page), Some(slot));
            assert_eq!(board_page(slot), Some(page));
        }
    }

    #[test]
    fn a_record_round_trips() {
        let r = HeroRecord {
            creo: 2195,
            level: 29,
            head: 4,
            byte4: 0,
            name: "Hexe Nuala".into(),
            stats: [30, 30, 30, 40, 40, 80, 95, 30, 30, 30, 30, 100, 100, 100],
            scaling: 100,
            abilities: {
                let mut a = [[0xFF; 3]; ABILITY_SLOTS];
                a[0] = [5, 0, 11];
                a
            },
            flags: 1,
        };
        let b = encode_record(&r);
        assert_eq!(b.len(), RECORD_BYTES);
        assert_eq!(&b[..5], &[0x93, 0x08, 0x1D, 0x04, 0x00]);
        assert_eq!(decode_record(&b), Some(r));
        let rows = vec![RecordRow {
            player: 100,
            slot: 0,
            bytes: b,
        }];
        assert_eq!(decode_records(&encode_records(&rows)).unwrap(), rows);
    }
}
