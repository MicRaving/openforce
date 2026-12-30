// SPDX-License-Identifier: GPL-3.0-or-later
//! The character save of a running game (SAVE-01-17, SAVE-01-65):
//! `save\char\<Hero>~<Label>.sav`, the hero as he stands beside every savegame.
//!
//! The engine's sim packs the live avatar (0x006251C0) into the 212-byte hero block and a list of
//! 10-byte item records, and the client writes the file (0x00586BA0). The player database of the
//! map save written at the same moment holds that block and those items, so this builder takes
//! them from there and the words the database does not keep current from the avatar figure.

use sf_game::stats::AttributeId;
use sf_game::World;
use sf_save::charsave::{encode_payload, BASE_STATS_OFFSET, HERO_BLOCK_BYTES, ITEM_RECORD_BYTES};
use sf_save::SaveFile;

use crate::fresh::{container, ChunkOut};
use crate::lootsave::{self, PAGES};
use crate::SaveGameError;

/// The hero chunk of a character save and its version.
const CHAR_CHUNK: u16 = 0x1B59;
const CHAR_VERSION: u16 = 8;
/// The list that closes the file: `u32 n` + `n x 72` bytes, `n = 0` in every retail sample.
const LIST_CHUNK: u16 = 0x1B5A;
/// The head word of the hero block (`+0x9F`, SAVE-01-17).
const HEAD_OFFSET: usize = 0x9F;
/// The database chunk of the rune board's pages: slot 0 is page `0x10` (one of [`PAGES`]), slots
/// 1..=7 are the pages `0x11..=0x17` ([`crate::herosave::BOARD_PAGES`]). A record's kind is its page
/// (0x00648A40), so the kinds go in page order whatever slot holds them.
const BOARD_CHUNK: u16 = 0x07E3;
/// The worn items by character (slot 0 the avatar); record kind `2 + character` (0x00628A20
/// hands kind - 2 to the equip check).
const EQUIP_CHUNK: u16 = 0x07DA;
/// The memorised spells of the avatar (slot 0); record kind 10.
const MEMORY_CHUNK: u16 = 0x07DB;
/// The record kind of the avatar's worn items.
const KIND_WORN: u8 = 2;
/// The record kind of the memorised spells.
const KIND_MEMORY: u8 = 10;
/// The characters with a worn-items page: the avatar and five hero slots.
const CHARACTERS: u8 = 6;
/// The block's 14 base words in order (the attributes, the resistances, the speeds).
const BLOCK_STATS: [AttributeId; 14] = [
    AttributeId::Agility,
    AttributeId::Charisma,
    AttributeId::Dexterity,
    AttributeId::Intelligence,
    AttributeId::Stamina,
    AttributeId::Strength,
    AttributeId::Wisdom,
    AttributeId::ResistFire,
    AttributeId::ResistIce,
    AttributeId::ResistBlack,
    AttributeId::ResistMind,
    AttributeId::WalkSpeed,
    AttributeId::FightSpeed,
    AttributeId::CastSpeed,
];

/// One item record: `{u8 kind, u8 0, u16 position, u16 item, u16 count, u8 tail, u8 0}`. The
/// import handler reads the kind, the position and the five bytes from `+4`, which are a
/// database row's value; bytes 1 and 9 are never read.
fn record(kind: u8, position: u16, item: u16, count: u16, tail: u8) -> [u8; ITEM_RECORD_BYTES] {
    let [p0, p1] = position.to_le_bytes();
    let [i0, i1] = item.to_le_bytes();
    let [c0, c1] = count.to_le_bytes();
    [kind, 0, p0, p1, i0, i1, c0, c1, tail, 0]
}

/// The bytes of the character save `label` of the avatar figure `avatar`: the hero as the map
/// save `map_save` (written from `world` at the same moment) holds him. `path` is the file's own
/// path, which the engine stores for information.
pub fn character_save(
    map_save: &[u8],
    world: &World,
    avatar: u16,
    label: &str,
    path: &str,
    timestamp: u32,
) -> Result<Vec<u8>, SaveGameError> {
    let missing = |what: &str| SaveGameError::Chunk(format!("character save: {what}"));
    let save = SaveFile::parse(map_save).map_err(|e| SaveGameError::Container(e.to_string()))?;
    let name = lootsave::db_dump_name(&save).ok_or_else(|| missing("no player database"))?;
    let db = save
        .dump(&name)
        .map_err(|e| SaveGameError::Container(e.to_string()))?;
    let figure = world
        .figure(avatar)
        .ok_or_else(|| missing("no avatar figure"))?;

    let stored = db
        .chunk(lootsave::HERO_CHUNK, 0)
        .ok_or_else(|| missing("no hero block"))?;
    let mut hero = <[u8; HERO_BLOCK_BYTES]>::try_from(stored.payload.as_slice())
        .map_err(|_| missing("the hero block is not 212 bytes"))?;
    let mut put = |at: usize, bytes: &[u8]| {
        if let Some(dst) = hero.get_mut(at..at + bytes.len()) {
            dst.copy_from_slice(bytes);
        }
    };
    put(lootsave::LEVEL_OFFSET, &[figure.level.max(1)]);
    for (n, id) in BLOCK_STATS.iter().enumerate() {
        put(
            BASE_STATS_OFFSET + 2 * n,
            &figure.stats.get(*id).base.to_le_bytes(),
        );
    }
    if figure.head != 0 {
        put(HEAD_OFFSET, &figure.head.to_le_bytes());
    }

    // The sim's packer 0x006251C0 replaces the id of every carried item of type 3 (a rune on the
    // board) through the client's virtual `+0xD4`, and the import handler 0x00628A20 turns a
    // board record's id back through `+0xD0` (table 2013, the board item's own rune). So the
    // file holds the rune, not the board item: a board record read back from a retail save has
    // type 2 (measured over the shipped character saves).
    let catalog = world.heroes.catalog.clone();
    let packed_item = |item: u16| {
        catalog
            .as_ref()
            .and_then(|c| c.rune_of(item))
            .unwrap_or(item)
    };
    let mut records = Vec::new();
    let page =
        |records: &mut Vec<_>, kind: u8, chunk: u16, slot: u16| -> Result<(), SaveGameError> {
            let Some(c) = db.chunk(chunk, slot) else {
                return Ok(());
            };
            for row in lootsave::decode_rows(&c.payload)? {
                if row.player == crate::dbpages::HUMAN_PLAYER && row.item != 0 {
                    records.push(record(
                        kind,
                        row.slot,
                        packed_item(row.item),
                        row.count,
                        row.tail,
                    ));
                }
            }
            Ok(())
        };
    // The retail files' order: the bag and spell pages, the rune board, the plans, then the worn
    // items by character and the spell memory.
    for t in PAGES.iter().filter(|t| t.page <= 0x10) {
        page(&mut records, t.page, t.chunk, t.slot)?;
    }
    for kind in 0x11..=0x17u8 {
        if let Some(slot) = crate::herosave::board_chunk_slot(kind) {
            page(&mut records, kind, BOARD_CHUNK, slot)?;
        }
    }
    for t in PAGES.iter().filter(|t| t.page > 0x10) {
        page(&mut records, t.page, t.chunk, t.slot)?;
    }
    for (position, item) in (0u16..).zip(figure.equipment) {
        if item != 0 {
            records.push(record(KIND_WORN, position, packed_item(item), 1, 0));
        }
    }
    for character in 1..CHARACTERS {
        page(
            &mut records,
            KIND_WORN + character,
            EQUIP_CHUNK,
            u16::from(character),
        )?;
    }
    page(&mut records, KIND_MEMORY, MEMORY_CHUNK, 0)?;

    let payload = encode_payload(label, path, timestamp, &hero, &records);
    container(
        &[
            ChunkOut::new(CHAR_CHUNK, CHAR_VERSION, payload),
            ChunkOut::new(LIST_CHUNK, 1, 0u32.to_le_bytes().to_vec()),
        ],
        true,
    )
}
