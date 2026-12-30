// SPDX-License-Identifier: GPL-3.0-or-later
//! Loot, purses and inventories in a save (SAVE-01-T4, LOOT-01-8).
//!
//! The engine keeps all of it in the player database (`DB.sav`), not in the platform dump:
//!
//! | what | chunk | layout |
//! |---|---|---|
//! | items lying in a corpse or a chest | `0x080C` v1 | 29-byte entries `{u32 map, u8 kind, u16 target, 4 zero bytes}` + `{u32 head, u16 spare, u16 item x 6}`; kind 1 is a figure, kind 3 an object |
//! | the human player's coins | `0x07D0` v6 | the 212-byte hero block: copper `+0xA1`, silver `+0xA5`, gold `+0xA9` |
//! | the human player's inventory | 18 tables, one per item page | 11-byte rows `{u32 player, u16 slot, u16 item, u16 count, u8 0}` |
//! | what the merchants hold | `0x07FA` v1 | 6-byte rows `{u16 merchant, u16 item, u16 count}` in `(merchant, item)` order (ITEM-01-4) |
//!
//! Only the human player (number 100) is saved; the controller's own random stream is not saved
//! at all. This module moves the parts the loot rules model ([`sf_game::loot::LootState`]) in and
//! out of a world and keeps everything else as it was: other maps' entries, chests, other
//! players' rows. A part the world did not change is not rewritten, so `load -> save` is the
//! source file, byte for byte.

use std::collections::BTreeMap;

use sf_game::avatar::HERO_OWNER;
use sf_game::experience::HeroProgress;
use sf_game::loot::{item_page, split_money, Inventory, InventoryEntry};
use sf_game::World;
use sf_save::gdstates::GdStateMachineTable;
use sf_save::{ChunkEdit, DumpEdit, SaveFile};

use crate::scripts::HUMAN_PLAYER;
use crate::SaveGameError;

/// The loot store (`0x080C`) and its version.
pub const STORE_CHUNK: u16 = 0x080C;
pub const STORE_VERSION: u16 = 1;
/// Bytes of one store entry: an 11-byte key and an 18-byte value.
pub const STORE_ENTRY_BYTES: usize = 29;
/// A store entry on a figure (a corpse).
pub const KIND_FIGURE: u8 = 1;
/// A store entry on a map object (a chest).
pub const KIND_OBJECT: u8 = 3;

/// The merchants' goods (`0x07FA`): GameData table 2042 as the engine's map of merchants to goods
/// writes it back (writer 0x00651CC0; a row whose count reached 0 is gone).
pub const GOODS_CHUNK: u16 = 0x07FA;
pub const GOODS_VERSION: u16 = 1;
const GOODS_ROW_BYTES: usize = 6;

/// What every merchant holds: merchant -> item -> count.
pub type Goods = BTreeMap<u16, BTreeMap<u16, u16>>;

/// Read the merchants' goods rows; `None` when the payload is not whole rows.
pub fn decode_goods(payload: &[u8]) -> Option<Goods> {
    if !payload.len().is_multiple_of(GOODS_ROW_BYTES) {
        return None;
    }
    let mut goods = Goods::new();
    for row in payload.as_chunks::<GOODS_ROW_BYTES>().0 {
        let w = |i: usize| {
            row.get(i..i + 2)
                .and_then(|b| <[u8; 2]>::try_from(b).ok())
                .map_or(0, u16::from_le_bytes)
        };
        goods.entry(w(0)).or_default().insert(w(2), w(4));
    }
    Some(goods)
}

/// Write the goods in `(merchant, item)` order.
pub fn encode_goods(goods: &Goods) -> Vec<u8> {
    let mut out = Vec::new();
    for (merchant, items) in goods {
        for (item, count) in items {
            out.extend_from_slice(&merchant.to_le_bytes());
            out.extend_from_slice(&item.to_le_bytes());
            out.extend_from_slice(&count.to_le_bytes());
        }
    }
    out
}

/// The player-DB hero chunk (`0x07D0`), its version and size.
pub const HERO_CHUNK: u16 = 0x07D0;
pub const HERO_VERSION: u16 = 6;
pub const HERO_BLOCK_BYTES: usize = 212;
/// Offsets of the coin words in the hero block: copper, silver, gold.
pub const MONEY_OFFSETS: [usize; 3] = [0xA1, 0xA5, 0xA9];
/// Offsets in the hero block of the level byte, the experience word, the ability points and the
/// attribute points (FIG-STAT-T6).
pub const LEVEL_OFFSET: usize = 0x04;
pub const XP_OFFSET: usize = 0xB9;
pub const ABILITY_POINTS_OFFSET: usize = 0xBD;
pub const STAT_POINTS_OFFSET: usize = 0xBF;
/// The ten ability slots `{school, specialisation, level}` of the hero block.
pub const ABILITY_SLOTS: usize = 0x81;
/// The avatar-type word of the hero block (SAVE-01-63; the same offset as `dbpages::INDEX_WORD`):
/// 3/4/7 for campaign slots 0/1/2, 7 for the add-on's import, 5/1 for a predefined hero.
pub const AVATAR_TYPE_OFFSET: usize = 0xD2;

/// The player-DB kill counters (`0x07FD`, version 2): rows of `{u32 player, u16 unit, u32 count}`
/// in `(player, unit)` order, the number of kills of each unit type the player has made (the
/// counter behind the experience falloff).
pub const KILLS_CHUNK: u16 = 0x07FD;
pub const KILLS_VERSION: u16 = 2;
const KILL_ROW_BYTES: usize = 10;

/// The rows of the kill counter chunk; `None` when its length is not a whole number of rows.
pub fn decode_kills(payload: &[u8]) -> Option<Vec<(u32, u16, u32)>> {
    if !payload.len().is_multiple_of(KILL_ROW_BYTES) {
        return None;
    }
    Some(
        payload
            .as_chunks::<KILL_ROW_BYTES>()
            .0
            .iter()
            .filter_map(|r| {
                Some((
                    u32::from_le_bytes(r.get(0..4)?.try_into().ok()?),
                    u16::from_le_bytes(r.get(4..6)?.try_into().ok()?),
                    u32::from_le_bytes(r.get(6..10)?.try_into().ok()?),
                ))
            })
            .collect(),
    )
}

/// The chunk bytes of kill counter rows.
pub fn encode_kills(rows: &[(u32, u16, u32)]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rows.len() * KILL_ROW_BYTES);
    for (player, unit, count) in rows {
        out.extend_from_slice(&player.to_le_bytes());
        out.extend_from_slice(&unit.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
    }
    out
}

/// The progress words of a hero block.
pub fn progress_of(block: &[u8]) -> Option<HeroProgress> {
    let w16 = |at: usize| Some(u16::from_le_bytes(block.get(at..at + 2)?.try_into().ok()?));
    Some(HeroProgress {
        level: *block.get(LEVEL_OFFSET)?,
        xp: u32::from_le_bytes(block.get(XP_OFFSET..XP_OFFSET + 4)?.try_into().ok()?),
        ability_points: w16(ABILITY_POINTS_OFFSET)?,
        stat_points: w16(STAT_POINTS_OFFSET)?,
    })
}

/// Write the progress words into a hero block.
pub fn apply_progress(block: &mut [u8], p: HeroProgress) {
    if let Some(b) = block.get_mut(LEVEL_OFFSET) {
        *b = p.level;
    }
    for (at, bytes) in [
        (XP_OFFSET, p.xp.to_le_bytes().to_vec()),
        (
            ABILITY_POINTS_OFFSET,
            p.ability_points.to_le_bytes().to_vec(),
        ),
        (STAT_POINTS_OFFSET, p.stat_points.to_le_bytes().to_vec()),
    ] {
        if let Some(dst) = block.get_mut(at..at + bytes.len()) {
            dst.copy_from_slice(&bytes);
        }
    }
}

/// Version of the item-page chunks.
pub const PAGE_VERSION: u16 = 2;
/// Bytes of one item row.
pub const PAGE_ROW_BYTES: usize = 11;

/// One item page of the player database: the page number the category table gives
/// ([`item_page`]) and the chunk (id and slot) that holds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageTable {
    pub page: u8,
    pub chunk: u16,
    pub slot: u16,
}

const fn table(page: u8, chunk: u16, slot: u16) -> PageTable {
    PageTable { page, chunk, slot }
}

/// The 18 item pages items are added to, with their chunks (loader 0x0064A9E0, page lookup
/// 0x00646B70). Equipment (`0x7DA`), spell memory (`0x7DB`), `0x7E3` slots 1..7 and `0x7E5` are
/// not item targets and stay as the save has them.
pub const PAGES: [PageTable; 18] = [
    table(0x01, 0x7D7, 0),
    table(0x08, 0x7D8, 0),
    table(0x09, 0x7D9, 0),
    table(0x10, 0x7E3, 0),
    table(0x19, 0x7F1, 0),
    table(0x1A, 0x7F3, 1),
    table(0x1B, 0x7F3, 3),
    table(0x1C, 0x7F3, 2),
    table(0x1D, 0x7F3, 5),
    table(0x1E, 0x7F3, 6),
    table(0x1F, 0x7F3, 4),
    table(0x20, 0x7F2, 1),
    table(0x21, 0x7F2, 3),
    table(0x22, 0x7F2, 2),
    table(0x23, 0x7F2, 5),
    table(0x24, 0x7F2, 6),
    table(0x25, 0x7F2, 4),
    table(0x26, 0x7FB, 0),
];

/// One row of an item page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PageRow {
    /// The player number (100 for the human).
    pub player: u32,
    pub slot: u16,
    pub item: u16,
    pub count: u16,
    /// A byte that is 0 in every row measured.
    pub tail: u8,
}

/// Decode an item page; a payload that is not a whole number of rows is refused.
pub fn decode_rows(payload: &[u8]) -> Result<Vec<PageRow>, SaveGameError> {
    if !payload.len().is_multiple_of(PAGE_ROW_BYTES) {
        return Err(SaveGameError::Chunk(format!(
            "an item page of {} bytes is not a whole number of {PAGE_ROW_BYTES}-byte rows",
            payload.len()
        )));
    }
    let mut rows = Vec::with_capacity(payload.len() / PAGE_ROW_BYTES);
    for r in payload.as_chunks::<PAGE_ROW_BYTES>().0 {
        let Some(row) = Reader::new(r.as_slice()).row() else {
            return Err(SaveGameError::Chunk("a short item row".into()));
        };
        rows.push(row);
    }
    Ok(rows)
}

/// The payload of an item page; the inverse of [`decode_rows`].
pub fn encode_rows(rows: &[PageRow]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rows.len() * PAGE_ROW_BYTES);
    for r in rows {
        out.extend_from_slice(&r.player.to_le_bytes());
        out.extend_from_slice(&r.slot.to_le_bytes());
        out.extend_from_slice(&r.item.to_le_bytes());
        out.extend_from_slice(&r.count.to_le_bytes());
        out.push(r.tail);
    }
    out
}

/// One entry of the loot store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoreEntry {
    /// The platform (map) the loot lies on; Greyfell is 63.
    pub map: u32,
    /// [`KIND_FIGURE`] or [`KIND_OBJECT`].
    pub kind: u8,
    /// The figure or object handle.
    pub target: u16,
    /// The last four bytes of the 7-byte target; 0 in every entry measured.
    pub key_tail: [u8; 4],
    /// The first word of the value: 0 in every entry measured (the store call passes 0).
    pub head: u32,
    /// The next word: 0 in every entry measured.
    pub spare: u16,
    /// Up to six items, packed to the front; 0 ends the list.
    pub items: [u16; 6],
}

impl StoreEntry {
    /// An entry with the given items (at most six are kept).
    pub fn new(map: u32, kind: u8, target: u16, items: &[u16]) -> Self {
        let mut packed = [0u16; 6];
        for (dst, src) in packed.iter_mut().zip(items.iter().filter(|i| **i != 0)) {
            *dst = *src;
        }
        StoreEntry {
            map,
            kind,
            target,
            key_tail: [0; 4],
            head: 0,
            spare: 0,
            items: packed,
        }
    }

    /// The items on it, zero words dropped.
    pub fn item_list(&self) -> Vec<u16> {
        self.items.iter().copied().filter(|i| *i != 0).collect()
    }

    /// The store is a tree ordered by this key.
    fn order(&self) -> (u32, u8, u16) {
        (self.map, self.kind, self.target)
    }
}

/// Decode the loot store; a payload that is not a whole number of entries is refused.
pub fn decode_store(payload: &[u8]) -> Result<Vec<StoreEntry>, SaveGameError> {
    if !payload.len().is_multiple_of(STORE_ENTRY_BYTES) {
        return Err(SaveGameError::Chunk(format!(
            "the loot store of {} bytes is not a whole number of {STORE_ENTRY_BYTES}-byte entries",
            payload.len()
        )));
    }
    let mut out = Vec::with_capacity(payload.len() / STORE_ENTRY_BYTES);
    for e in payload.as_chunks::<STORE_ENTRY_BYTES>().0 {
        let mut r = Reader::new(e.as_slice());
        let (Some(map), Some(kind), Some(target), Some(tail), Some(head), Some(spare)) =
            (r.u32(), r.u8(), r.u16(), r.u32(), r.u32(), r.u16())
        else {
            return Err(SaveGameError::Chunk("a short loot store entry".into()));
        };
        let mut items = [0u16; 6];
        for item in &mut items {
            *item = r
                .u16()
                .ok_or_else(|| SaveGameError::Chunk("a short loot store entry".into()))?;
        }
        out.push(StoreEntry {
            map,
            kind,
            target,
            key_tail: tail.to_le_bytes(),
            head,
            spare,
            items,
        });
    }
    Ok(out)
}

/// The payload of the loot store, entries in the order given; the inverse of [`decode_store`].
pub fn encode_store(entries: &[StoreEntry]) -> Vec<u8> {
    let mut out = Vec::with_capacity(entries.len() * STORE_ENTRY_BYTES);
    for e in entries {
        out.extend_from_slice(&e.map.to_le_bytes());
        out.push(e.kind);
        out.extend_from_slice(&e.target.to_le_bytes());
        out.extend_from_slice(&e.key_tail);
        out.extend_from_slice(&e.head.to_le_bytes());
        out.extend_from_slice(&e.spare.to_le_bytes());
        for i in e.items {
            out.extend_from_slice(&i.to_le_bytes());
        }
    }
    out
}

/// A little-endian cursor that returns `None` at the end instead of panicking.
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Reader { bytes, at: 0 }
    }

    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let end = self.at.checked_add(N)?;
        let slice = self.bytes.get(self.at..end)?;
        self.at = end;
        slice.try_into().ok()
    }

    fn u8(&mut self) -> Option<u8> {
        self.take::<1>().map(|b| b[0])
    }

    fn u16(&mut self) -> Option<u16> {
        self.take::<2>().map(u16::from_le_bytes)
    }

    fn u32(&mut self) -> Option<u32> {
        self.take::<4>().map(u32::from_le_bytes)
    }

    fn row(&mut self) -> Option<PageRow> {
        Some(PageRow {
            player: self.u32()?,
            slot: self.u16()?,
            item: self.u16()?,
            count: self.u16()?,
            tail: self.u8()?,
        })
    }
}

/// The coins of a hero block as one copper total (the words are not normalised: the engine adds
/// a kill's gold, silver and copper to their words separately).
pub fn purse_of(block: &[u8]) -> Option<u32> {
    let word = |at: usize| -> Option<u64> {
        let b = block.get(at..at.checked_add(4)?)?;
        Some(u64::from(u32::from_le_bytes(b.try_into().ok()?)))
    };
    let [c, s, g] = MONEY_OFFSETS;
    let total = word(c)? + word(s)? * 100 + word(g)? * 10_000;
    Some(u32::try_from(total).unwrap_or(u32::MAX))
}

/// Write a purse change into a hero block: a gain is added to the three words the way the engine
/// adds a kill's coins; a loss rewrites them normalised.
pub fn apply_purse(block: &mut [u8], loaded: u32, now: u32) {
    if loaded == now {
        return;
    }
    let [c, s, g] = MONEY_OFFSETS;
    let get = |block: &[u8], at: usize| -> u32 {
        block
            .get(at..at + 4)
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map_or(0, u32::from_le_bytes)
    };
    let put = |block: &mut [u8], at: usize, v: u32| {
        if let Some(dst) = block.get_mut(at..at + 4) {
            dst.copy_from_slice(&v.to_le_bytes());
        }
    };
    if now > loaded {
        let (gold, silver, copper) = split_money(now - loaded);
        let (oc, os, og) = (get(block, c), get(block, s), get(block, g));
        put(block, c, oc.saturating_add(copper));
        put(block, s, os.saturating_add(silver));
        put(block, g, og.saturating_add(gold));
    } else {
        let (gold, silver, copper) = split_money(now);
        put(block, c, copper);
        put(block, s, silver);
        put(block, g, gold);
    }
}

type Placed = BTreeMap<u8, BTreeMap<u16, (u16, u16)>>;

/// Lay a hero's inventory out on the database pages: an entry with a page keeps its slot; one
/// without (added by the loot rules) goes to the page of its item (`page_of`; page 1 when the
/// database has none) and takes the lowest free slot there. `base` rows (a starter kit) are
/// placed first. The result is `page -> [(slot, item, count)]` in slot order.
pub fn place_items(
    base: &BTreeMap<u8, Vec<(u16, u16, u16)>>,
    inventory: Option<&Inventory>,
    page_of: &dyn Fn(u16) -> u8,
) -> BTreeMap<u8, Vec<(u16, u16, u16)>> {
    let mut placed: Placed = BTreeMap::new();
    for (page, rows) in base {
        let t = placed.entry(*page).or_default();
        for (slot, item, count) in rows {
            t.insert(*slot, (*item, *count));
        }
    }
    let mut unplaced: Vec<&InventoryEntry> = Vec::new();
    if let Some(inv) = inventory {
        for e in &inv.entries {
            let t = placed.entry(e.page).or_default();
            // The world holds the base row already (the kit's plans the game start put on the
            // board, RTS-01-17): it is written once.
            if e.page != 0 && t.get(&e.slot) == Some(&(e.item, e.count)) {
                continue;
            }
            if e.page != 0 && !t.contains_key(&e.slot) {
                t.insert(e.slot, (e.item, e.count));
            } else {
                unplaced.push(e);
            }
        }
    }
    placed.remove(&0);
    for e in unplaced {
        let page = if e.page != 0 {
            e.page
        } else {
            match page_of(e.item) {
                0 => 0x01,
                p => p,
            }
        };
        let t = placed.entry(page).or_default();
        let mut slot = 0u16;
        while t.contains_key(&slot) {
            slot = slot.wrapping_add(1);
        }
        t.insert(slot, (e.item, e.count));
    }
    placed
        .into_iter()
        .map(|(page, t)| {
            (
                page,
                t.into_iter()
                    .map(|(slot, (item, count))| (slot, item, count))
                    .collect(),
            )
        })
        .collect()
}

/// What the load read of the loot parts, kept to know what the world changed and to write back
/// what it does not model.
#[derive(Clone, Debug, Default)]
pub struct LootCarry {
    /// False when the save has no readable player database; nothing is written then.
    active: bool,
    /// The platform number of the dump's map, from its state machines.
    platform: Option<u32>,
    /// The store as loaded.
    store: Vec<StoreEntry>,
    /// The corpse loot of this map as loaded (figure -> items).
    corpses: BTreeMap<u16, Vec<u16>>,
    /// The chests of this map as loaded (object handle -> items; a chest in the store is rolled).
    chests: BTreeMap<u16, Vec<u16>>,
    /// The human purse as loaded.
    copper: Option<u32>,
    /// The hero's level, experience and points as loaded.
    progress: Option<HeroProgress>,
    /// The hero's ability slots as loaded.
    abilities: Option<Vec<[u8; 3]>>,
    /// The kill counter rows as loaded (all players), when the save has the chunk.
    kills: Option<Vec<(u32, u16, u32)>>,
    /// The rows of every item page as loaded (all players).
    pages: BTreeMap<u8, Vec<PageRow>>,
    /// The human inventory as loaded, placed (`page -> [(slot, item, count)]`).
    items: BTreeMap<u8, Vec<(u16, u16, u16)>>,
    /// The merchants' goods as loaded.
    goods: Option<Goods>,
}

impl LootCarry {
    /// The platform number the corpse entries are keyed with, when the save names one.
    pub fn platform(&self) -> Option<u32> {
        self.platform
    }

    /// Whether the save's player database was read.
    pub fn is_active(&self) -> bool {
        self.active
    }
}

/// The platform the state machines of a dump run on: the number most of them carry.
pub(crate) fn platform_of(dump: &sf_save::Dump) -> Option<u32> {
    let c = dump.chunk(0x1770, 0)?;
    let t = GdStateMachineTable::decode(&c.payload, c.version).ok()?;
    let mut counts: BTreeMap<u32, usize> = BTreeMap::new();
    for e in &t.entries {
        if let Some(p) = e.words.get(1).copied().filter(|p| *p != 0) {
            *counts.entry(p).or_default() += 1;
        }
    }
    counts.into_iter().max_by_key(|(_, n)| *n).map(|(p, _)| p)
}

/// Items by object or figure handle, as a dump keeps its chests and corpses.
pub(crate) type HandleItems = Vec<(u16, Vec<u16>)>;

/// The chests and the corpses of one map from the player database's loot store (O5-4): the store
/// is global, keyed by platform, so a visited map's loot is read from it without being the
/// current map. Returns `(chests by object handle, corpses by figure handle)`, as a dump holds
/// them.
pub(crate) fn store_loot_of(db: &sf_save::Dump, platform: u32) -> (HandleItems, HandleItems) {
    let mut chests = Vec::new();
    let mut corpses = Vec::new();
    let Some(c) = db
        .chunk(STORE_CHUNK, 0)
        .filter(|c| c.version == STORE_VERSION)
    else {
        return (chests, corpses);
    };
    for e in decode_store(&c.payload).unwrap_or_default() {
        let items = e.item_list();
        if e.map == platform && e.kind == KIND_FIGURE && !items.is_empty() {
            corpses.push((e.target, items));
        } else if e.map == platform && e.kind == KIND_OBJECT {
            chests.push((e.target, items));
        }
    }
    (chests, corpses)
}

/// The name of the dump that holds the player database: the save's `DB.sav` (or the dump whose
/// chunks are a hero block and a bag page, for a file that names it differently). The
/// character save's writer and the import both read the pages from it (`0x0058A140`'s import
/// reads the picked savegame's inner `DB.sav`).
pub fn db_dump_name(save: &SaveFile) -> Option<String> {
    save.dump_names().into_iter().find(|n| {
        n.eq_ignore_ascii_case("DB.sav")
            || save
                .dump(n)
                .is_ok_and(|d| d.chunk(HERO_CHUNK, 0).is_some() && d.chunk(0x07D7, 0).is_some())
    })
}

/// The start position of the player database's hero block (`DB 0x7D0`): the second position
/// triplet (`+0x5D` map, `+0x61` x, `+0x63` y), for a block of the human player whose `+0xB5`
/// flag says a start is set. The engine writes the initial bind point there when a game starts
/// (`0x005A1A40`, CAMPAIGN-01-B3 - the cell a death with no bind point returns to) and reads it
/// back on a load, so the world's map start is a saved field, not one to re-guess.
pub fn hero_block_start(save: &SaveFile) -> Option<sf_game::Cell> {
    let name = db_dump_name(save)?;
    let dump = save.dump(&name).ok()?;
    let block = dump.chunk(HERO_CHUNK, 0)?.payload.as_slice();
    if block.len() != HERO_BLOCK_BYTES
        || block.get(..4) != Some(&HUMAN_PLAYER.to_le_bytes()[..])
        || block.get(HERO_START_SET).copied() != Some(1)
    {
        return None;
    }
    let x = u16::from_le_bytes([*block.get(HERO_START + 4)?, *block.get(HERO_START + 5)?]);
    let y = u16::from_le_bytes([*block.get(HERO_START + 6)?, *block.get(HERO_START + 7)?]);
    (x != 0 || y != 0).then_some(sf_game::Cell::new(x, y))
}

/// The active bind point of the player database's hero block: the same second triplet
/// (`+0x5D`), which the engine rewrites with every Bind and every journey to another map
/// (0x00650710, CAMPAIGN-01-13). `None` when the block has none.
pub fn hero_block_active(save: &SaveFile) -> Option<sf_game::BindPoint> {
    let cell = hero_block_start(save)?;
    let name = db_dump_name(save)?;
    let dump = save.dump(&name).ok()?;
    let block = dump.chunk(HERO_CHUNK, 0)?.payload.as_slice();
    let map = block.get(HERO_START..HERO_START + 4)?;
    let platform = u32::from_le_bytes(map.try_into().ok()?);
    (platform != 0).then(|| sf_game::BindPoint::at(platform, cell))
}

/// Write the active bind point into the hero block ([`hero_block_active`]'s inverse).
pub(crate) fn apply_active_bind(block: &mut [u8], point: sf_game::BindPoint) {
    let mut bytes = [0u8; 8];
    bytes[..4].copy_from_slice(&point.platform.to_le_bytes());
    bytes[4..6].copy_from_slice(&point.x.to_le_bytes());
    bytes[6..].copy_from_slice(&point.y.to_le_bytes());
    if block.len() != HERO_BLOCK_BYTES {
        return;
    }
    if let Some(dst) = block.get_mut(HERO_START..HERO_START + 8) {
        dst.copy_from_slice(&bytes);
    }
    if let Some(flag) = block.get_mut(HERO_START_SET) {
        *flag = 1;
    }
}

/// The hero block's second position triplet, `{u32 map, u16 x, u16 y}`: the start position.
pub const HERO_START: usize = 0x5D;
/// The hero block's "a start position is set" flag (`+0xB5`).
pub const HERO_START_SET: usize = 0xB5;

/// The hero's ability slots `{school, specialisation, level}` from the player database's hero
/// block (`+0x81`, ten slots of three bytes; `FF FF FF` is empty). `None` when the save has no
/// hero block of the known size.
pub fn hero_abilities(save: &SaveFile) -> Option<Vec<[u8; 3]>> {
    let name = db_dump_name(save)?;
    let dump = save.dump(&name).ok()?;
    let c = dump.chunk(HERO_CHUNK, 0)?;
    if c.payload.len() != HERO_BLOCK_BYTES {
        return None;
    }
    let slots = c.payload.get(0x81..0x81 + 30)?;
    Some(slots.as_chunks::<3>().0.to_vec())
}

/// The hero's name from the player database's hero block (`+0x05`, 40 UTF-16 units, as in the
/// char save's hero block).
pub fn hero_name(save: &SaveFile) -> Option<String> {
    let name = db_dump_name(save)?;
    let dump = save.dump(&name).ok()?;
    let c = dump.chunk(HERO_CHUNK, 0)?;
    let raw = c.payload.get(0x05..0x55)?;
    let units: Vec<u16> = raw
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| u16::from_le_bytes(*b))
        .take_while(|u| *u != 0)
        .collect();
    let text = String::from_utf16_lossy(&units);
    (!text.is_empty()).then_some(text)
}

/// Read the loot parts of a save into the world and return what to remember of them.
pub fn read(save: &SaveFile, dump: &sf_save::Dump, world: &mut World) -> LootCarry {
    let mut carry = LootCarry {
        platform: platform_of(dump),
        ..LootCarry::default()
    };
    let Some(db_name) = db_dump_name(save) else {
        return carry;
    };
    let Ok(db) = save.dump(&db_name) else {
        return carry;
    };
    match read_db(&db, &mut carry, world) {
        Ok(()) => carry.active = true,
        Err(_) => carry = LootCarry::default(),
    }
    carry
}

fn read_db(
    db: &sf_save::Dump,
    carry: &mut LootCarry,
    world: &mut World,
) -> Result<(), SaveGameError> {
    // The store.
    if let Some(c) = db.chunk(STORE_CHUNK, 0) {
        if c.version != STORE_VERSION {
            return Err(SaveGameError::Chunk("loot store version".into()));
        }
        carry.store = decode_store(&c.payload)?;
    }
    if carry.platform.is_none() {
        // No state machines (a save the script layer has not filled yet): the platform most of
        // the store's entries lie on.
        let mut counts: BTreeMap<u32, usize> = BTreeMap::new();
        for e in &carry.store {
            *counts.entry(e.map).or_default() += 1;
        }
        carry.platform = counts.into_iter().max_by_key(|(_, n)| *n).map(|(p, _)| p);
    }
    if let Some(map) = carry.platform {
        for e in &carry.store {
            let items = e.item_list();
            if e.map == map && e.kind == KIND_FIGURE && !items.is_empty() {
                carry.corpses.insert(e.target, items);
            } else if e.map == map && e.kind == KIND_OBJECT {
                carry.chests.insert(e.target, items);
            }
        }
    }
    // The purse.
    if let Some(c) = db.chunk(HERO_CHUNK, 0) {
        if c.version == HERO_VERSION
            && c.payload.len() == HERO_BLOCK_BYTES
            && c.payload.get(..4) == Some(&HUMAN_PLAYER.to_le_bytes()[..])
        {
            carry.copper = purse_of(&c.payload);
            carry.progress = progress_of(&c.payload);
            carry.abilities = c
                .payload
                .get(ABILITY_SLOTS..ABILITY_SLOTS + 30)
                .map(|b| b.as_chunks::<3>().0.to_vec());
            // The avatar-type word (SAVE-01-63): the ability check and the 0x817 page read it.
            if let Some(word) = c
                .payload
                .get(AVATAR_TYPE_OFFSET..AVATAR_TYPE_OFFSET + 2)
                .and_then(|s| <[u8; 2]>::try_from(s).ok())
            {
                world.avatar_type = i16::from_le_bytes(word);
            }
        }
    }
    // The kill counters behind the experience falloff.
    if let Some(c) = db.chunk(KILLS_CHUNK, 0) {
        if c.version == KILLS_VERSION {
            if let Some(rows) = decode_kills(&c.payload) {
                for (player, unit, count) in &rows {
                    if *player == HUMAN_PLAYER {
                        world.xp.set_kills(HERO_OWNER, *unit, *count);
                    }
                }
                carry.kills = Some(rows);
            }
        }
    }
    // What the merchants hold.
    if let Some(c) = db.chunk(GOODS_CHUNK, 0) {
        if c.version == GOODS_VERSION {
            if let Some(goods) = decode_goods(&c.payload) {
                world.trade.set_goods(goods.clone());
                carry.goods = Some(goods);
            }
        }
    }
    // The inventory.
    let mut inventory = Inventory::default();
    for t in &PAGES {
        let Some(c) = db.chunk(t.chunk, t.slot) else {
            continue;
        };
        if c.version != PAGE_VERSION {
            return Err(SaveGameError::Chunk(format!(
                "item page chunk 0x{:04X} is version {}",
                t.chunk, c.version
            )));
        }
        let rows = decode_rows(&c.payload)?;
        let mut mine = Vec::new();
        for r in &rows {
            if r.player == HUMAN_PLAYER {
                mine.push((r.slot, r.item, r.count));
                inventory.entries.push(InventoryEntry {
                    slot: r.slot,
                    item: r.item,
                    count: r.count,
                    page: t.page,
                });
            }
        }
        carry.items.insert(t.page, mine);
        carry.pages.insert(t.page, rows);
    }
    // Apply to the world.
    for (figure, items) in &carry.corpses {
        world.loot.set_corpse_items(*figure, items.clone());
    }
    for (chest, items) in &carry.chests {
        world.loot.set_chest_items(*chest, items.clone());
    }
    if let Some(copper) = carry.copper.filter(|c| *c != 0) {
        // A purse of no coin is no entry: the world creates one when coin arrives, so a reloaded
        // world equals the one that never left (SAVE-01-T16).
        world.loot.set_copper(HERO_OWNER, copper);
    }
    if let Some(progress) = carry.progress {
        world.xp.set_hero(HERO_OWNER, progress);
    }
    if let Some(slots) = &carry.abilities {
        world.xp.set_abilities(HERO_OWNER, slots.clone());
    }
    if !inventory.entries.is_empty() {
        // The per-page tables carry each row's page; the world holds its items in the engine's
        // own order, pages ascending (SAVE-01-T18), so a loaded world equals the one that never
        // left.
        inventory.canonicalise(|_| 0);
        world.loot.set_inventory(HERO_OWNER, inventory);
    }
    Ok(())
}

/// How the world's items find their pages when the loot rules left it open: the catalogue the
/// world carries, else page 1.
pub fn world_page_of(world: &World) -> impl Fn(u16) -> u8 + '_ {
    move |item| {
        world
            .loot
            .catalog
            .as_ref()
            .and_then(|c| c.item(item))
            .map_or(0, |i| i.page())
    }
}

/// The corpse entries of a world on a platform.
pub fn corpse_entries(world: &World, map: u32) -> Vec<StoreEntry> {
    world
        .loot
        .corpses()
        .filter(|(_, items)| !items.is_empty())
        .map(|(figure, items)| StoreEntry::new(map, KIND_FIGURE, figure, items))
        .collect()
}

/// The chunk edits that write the world's loot parts into the player database, and the dump they
/// belong to. A part the world did not change is not in the list.
pub fn edits(
    save: &SaveFile,
    carry: &LootCarry,
    world: &World,
) -> Result<Option<DumpEdit>, SaveGameError> {
    if !carry.active {
        return Ok(None);
    }
    let Some(db_name) = db_dump_name(save) else {
        return Ok(None);
    };
    let db = save
        .dump(&db_name)
        .map_err(|e| SaveGameError::Container(e.to_string()))?;
    let mut chunks = Vec::new();

    // The store: this map's corpses and chests against the loaded ones.
    if let (Some(map), Some(c)) = (carry.platform, db.chunk(STORE_CHUNK, 0)) {
        let now: BTreeMap<u16, Vec<u16>> = world
            .loot
            .corpses()
            .filter(|(_, items)| !items.is_empty())
            .map(|(f, items)| (f, items.to_vec()))
            .collect();
        let now_chests: BTreeMap<u16, Vec<u16>> = world
            .loot
            .chests()
            .map(|(h, items)| (h, items.to_vec()))
            .collect();
        let corpses_changed = now != carry.corpses;
        let chests_changed = now_chests != carry.chests;
        if corpses_changed || chests_changed {
            // Each kind is rebuilt only when it changed; the other kinds and other maps stay.
            let mut entries: Vec<StoreEntry> = carry
                .store
                .iter()
                .filter(|e| {
                    !(e.map == map
                        && ((e.kind == KIND_FIGURE && corpses_changed)
                            || (e.kind == KIND_OBJECT && chests_changed)))
                })
                .copied()
                .collect();
            let mut push = |kind: u8, target: u16, items: &[u16]| {
                let mut e = StoreEntry::new(map, kind, target, items);
                if let Some(old) = carry
                    .store
                    .iter()
                    .find(|o| o.map == map && o.kind == kind && o.target == target)
                {
                    e.key_tail = old.key_tail;
                    e.head = old.head;
                    e.spare = old.spare;
                }
                entries.push(e);
            };
            if corpses_changed {
                for (figure, items) in &now {
                    push(KIND_FIGURE, *figure, items);
                }
            }
            if chests_changed {
                for (chest, items) in &now_chests {
                    push(KIND_OBJECT, *chest, items);
                }
            }
            entries.sort_by_key(StoreEntry::order);
            chunks.push(ChunkEdit {
                id: c.id,
                payload: encode_store(&entries),
            });
        }
    }

    // The purse and the hero's progress share the hero block.
    if let Some(c) = db.chunk(HERO_CHUNK, 0) {
        let mut block = c.payload.clone();
        if let Some(loaded) = carry.copper {
            let now = world
                .loot
                .purses()
                .find(|(o, _)| *o == HERO_OWNER)
                .map_or(0, |(_, v)| v);
            apply_purse(&mut block, loaded, now);
        }
        if let (Some(loaded), Some(now)) = (carry.progress, world.xp.hero(HERO_OWNER)) {
            if loaded != now {
                apply_progress(&mut block, now);
            }
        }
        if let (Some(loaded), Some(now)) = (&carry.abilities, world.xp.abilities(HERO_OWNER)) {
            if loaded.as_slice() != now {
                for (i, slot) in now.iter().take(10).enumerate() {
                    if let Some(dst) =
                        block.get_mut(ABILITY_SLOTS + 3 * i..ABILITY_SLOTS + 3 * i + 3)
                    {
                        dst.copy_from_slice(slot);
                    }
                }
            }
        }
        // The active bind point (the stored one or the list's last-entry fallback).
        if let Some(point) = world.active_bind_point() {
            apply_active_bind(&mut block, point);
        }
        if block != c.payload {
            chunks.push(ChunkEdit {
                id: c.id,
                payload: block,
            });
        }
    }

    // The kill counters.
    if let (Some(rows), Some(c)) = (&carry.kills, db.chunk(KILLS_CHUNK, 0)) {
        let mut now: Vec<(u32, u16, u32)> = rows
            .iter()
            .filter(|(p, _, _)| *p != HUMAN_PLAYER)
            .copied()
            .collect();
        now.extend(
            world
                .xp
                .kill_counts(HERO_OWNER)
                .map(|(unit, count)| (HUMAN_PLAYER, unit, count)),
        );
        now.sort_by_key(|(p, u, _)| (*p, *u));
        let mut was = rows.clone();
        was.sort_by_key(|(p, u, _)| (*p, *u));
        if now != was {
            chunks.push(ChunkEdit {
                id: c.id,
                payload: encode_kills(&now),
            });
        }
    }

    // What the merchants hold: written only when a trade changed it.
    if let (Some(loaded), Some(c)) = (&carry.goods, db.chunk(GOODS_CHUNK, 0)) {
        if world.trade.all_goods() != loaded {
            chunks.push(ChunkEdit {
                id: c.id,
                payload: encode_goods(world.trade.all_goods()),
            });
        }
    }

    // The inventory.
    let inventory = world
        .loot
        .inventories()
        .find(|(o, _)| *o == HERO_OWNER)
        .map(|(_, i)| i);
    if inventory.is_some() || !carry.items.is_empty() {
        let page_of = world_page_of(world);
        let placed = place_items(&BTreeMap::new(), inventory, &page_of);
        for t in &PAGES {
            let now = placed.get(&t.page).cloned().unwrap_or_default();
            let was = carry.items.get(&t.page).cloned().unwrap_or_default();
            if now == was {
                continue;
            }
            let Some(c) = db.chunk(t.chunk, t.slot) else {
                return Err(SaveGameError::Chunk(format!(
                    "the save has no item page chunk 0x{:04X} slot {}",
                    t.chunk, t.slot
                )));
            };
            let mut rows: Vec<PageRow> = carry
                .pages
                .get(&t.page)
                .map(|rows| {
                    rows.iter()
                        .filter(|r| r.player != HUMAN_PLAYER)
                        .copied()
                        .collect()
                })
                .unwrap_or_default();
            rows.extend(now.iter().map(|(slot, item, count)| PageRow {
                player: HUMAN_PLAYER,
                slot: *slot,
                item: *item,
                count: *count,
                tail: 0,
            }));
            rows.sort_by_key(|r| (r.player, r.slot));
            chunks.push(ChunkEdit {
                id: c.id,
                payload: encode_rows(&rows),
            });
        }
    }

    if chunks.is_empty() {
        return Ok(None);
    }
    Ok(Some(DumpEdit {
        file_name: db.file_name.clone(),
        chunks,
    }))
}

/// The category page of an item for a database table: the engine's rule for an item row.
pub fn page_of_types(kind: u8, kind2: u8) -> u8 {
    item_page(kind, kind2)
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

    #[test]
    fn a_store_round_trips() {
        let a = StoreEntry::new(63, KIND_OBJECT, 887, &[678, 729]);
        let b = StoreEntry::new(63, KIND_FIGURE, 12, &[1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(b.item_list(), vec![1, 2, 3, 4, 5, 6]);
        let bytes = encode_store(&[a, b]);
        assert_eq!(bytes.len(), 58);
        assert_eq!(decode_store(&bytes).unwrap(), vec![a, b]);
        assert!(decode_store(&bytes[..57]).is_err());
        assert!(decode_store(&[]).unwrap().is_empty());
    }

    #[test]
    fn rows_round_trip_and_short_payloads_are_refused() {
        let rows = vec![
            PageRow {
                player: 100,
                slot: 0,
                item: 678,
                count: 1,
                tail: 0,
            },
            PageRow {
                player: 100,
                slot: 3,
                item: 9,
                count: 40,
                tail: 0,
            },
        ];
        let bytes = encode_rows(&rows);
        assert_eq!(bytes.len(), 22);
        assert_eq!(decode_rows(&bytes).unwrap(), rows);
        assert!(decode_rows(&bytes[..21]).is_err());
    }

    #[test]
    fn the_purse_adds_a_gain_to_its_words_and_normalises_a_loss() {
        let mut block = vec![0u8; HERO_BLOCK_BYTES];
        for (at, v) in [(0xA1usize, 90u32), (0xA5, 3), (0xA9, 1)] {
            block[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
        assert_eq!(purse_of(&block), Some(90 + 300 + 10_000));
        apply_purse(&mut block, 10_390, 10_390 + 25);
        // 25 copper joins the copper word without a carry, as the engine does.
        assert_eq!(&block[0xA1..0xA5], &115u32.to_le_bytes());
        assert_eq!(purse_of(&block), Some(10_415));
        apply_purse(&mut block, 10_415, 120);
        assert_eq!(&block[0xA1..0xA5], &20u32.to_le_bytes());
        assert_eq!(&block[0xA5..0xA9], &1u32.to_le_bytes());
        assert_eq!(&block[0xA9..0xAD], &0u32.to_le_bytes());
        assert_eq!(purse_of(&block[..10]), None);
    }

    #[test]
    fn items_find_their_pages_and_lowest_free_slots() {
        let mut inv = Inventory::default();
        inv.entries.push(InventoryEntry {
            slot: 1,
            item: 5,
            count: 1,
            page: 1,
        });
        inv.add(7, 1, false);
        inv.add(8, 1, false);
        let page_of = |item: u16| if item == 8 { 0x09 } else { 0 };
        let placed = place_items(&BTreeMap::new(), Some(&inv), &page_of);
        // Item 5 keeps slot 1 on page 1; item 7 has no page and goes to page 1's slot 0; item 8
        // is a spell book.
        assert_eq!(placed[&1], vec![(0, 7, 1), (1, 5, 1)]);
        assert_eq!(placed[&9], vec![(0, 8, 1)]);
        let base = BTreeMap::from([(0x20u8, vec![(0u16, 1270u16, 1u16)])]);
        let kit = place_items(&base, None, &page_of);
        assert_eq!(kit[&0x20], vec![(0, 1270, 1)]);
    }
}
