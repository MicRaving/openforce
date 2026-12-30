// SPDX-License-Identifier: GPL-3.0-or-later
//! Loot: what a dead monster drops, how long its corpse stays, and what the hero takes (LOOT-01).
//!
//! Rules implemented, with their spec entries:
//!
//! - LOOT-01-1: drop tables are GameData chunk 2040 (`unit_loot`), one row per slot: two items
//!   with a percent chance each and a third item without one. Object loot (chunk 2065) has the
//!   same shape.
//! - LOOT-01-2: a slot is rolled in order: item 1 when its chance is not 0 and `roll(100) <=
//!   chance`, else item 2 the same way, else item 3. A slot whose first item is 0 or unknown
//!   drops nothing. Rolls come from the player database's own stream, not the world's.
//! - LOOT-01-3: coins (chunk 2024 `CoinDropAverage`, `CoinDropRandom`) go to the credited player
//!   at once; they never lie on the corpse.
//! - LOOT-01-4/-5: the items stay on the corpse (figure flag HAS_LOOT, 2 ticks after the death);
//!   the corpse rots in job 137 instead of 124 and does not go while loot remains.
//! - LOOT-01-6: taking the loot moves the items into the player's inventory (stackable items in
//!   stacks of up to 50) and, once the corpse is empty, sends it to job 105 at once.
//! - LOOT-01-7: the death job chain 41 -> 124 or 137 -> 105 -> free.

use std::collections::{BTreeMap, BTreeSet};

use sf_data::Database;

use crate::figure::{figure_flags, Cell, Figure};
use crate::handlers::chebyshev;
use crate::job::{JobId, JobRecord, JobTarget};
use crate::map::cell_flags;
use crate::rng::GameRng;
use crate::world::World;

/// Ticks between a death and the corpse's HAS_LOOT flag (T-001: 4 of 4 drops): the
/// `loot.loot_flag_delay_ticks` rule.
/// The most items one drop holds (the drop record has six item words) is `loot.max_drop_items`.
/// The largest stack of a stackable item in the inventory (0x0064F1C0).
pub const STACK_LIMIT: u16 = 50;
/// Item category of a spell-scroll placeholder, replaced by a scroll the player can use
/// (0x006236C0; not modelled, the placeholder is kept).
pub const SCROLL_PLACEHOLDER_KIND: u8 = 11;
// How close (Chebyshev) a loot order brings the looter before it takes the loot (draft: T-001
// took loot at 1 and 3 cells while walking up; two further pickups were at 10 and 13 cells). The
// `loot.loot_reach` rule.

/// The job flag that keeps a corpse while it holds quest or important loot (job flags +525 & 8).
pub const KEEP_CORPSE: u16 = 0x0008;
/// How many rings of the offset table the corpse's cell search walks (0x006E87C0: `0x3C0 < i`
/// ends it; the table is the standing-place one of 15 rings, `4 * r * (r + 1) + 1` = 961 cells).
const CORPSE_RINGS: usize = 15;
/// The corpse jobs (FIG-JOB-03).
pub const CORPSE_ROT: JobId = JobId(124);
pub const CORPSE_ROT_WITH_LOOT: JobId = JobId(137);
pub const RELEASE_DELAY: JobId = JobId(105);

/// Engine dwell (ticks) of the death jobs, used when the job table has no row for them.
const FALLBACK_DWELL: [(JobId, u16); 4] = [
    (JobId::DIE, 20),
    (CORPSE_ROT, 300),
    (CORPSE_ROT_WITH_LOOT, 3600),
    (RELEASE_DELAY, 600),
];

/// Item flag bits (chunk 2003 `Flags`).
pub mod item_flags {
    pub const STACKABLE: u8 = 0x01;
    pub const LORE: u8 = 0x02;
    pub const QUEST: u8 = 0x04;
    pub const IMPORTANT: u8 = 0x08;
}

/// One loot slot (one row of chunk 2040 or 2065).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LootSlot {
    /// The slot's index column (`Count`/`LootIndex`); kept for reference, the roll goes in table
    /// order.
    pub index: u8,
    pub first: (u16, u8),
    pub second: (u16, u8),
    /// Dropped when neither chance came up.
    pub fallback: u16,
}

/// What the loot rules read of an item row (chunk 2003).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ItemInfo {
    /// `ItemType1`, the category.
    pub kind: u8,
    /// `ItemType2`, the sub-category (it picks the page of categories 8 and 9).
    pub kind2: u8,
    pub flags: u8,
    /// The item's set (chunk 2003 `SetID`): three or more worn pieces of one set paint their
    /// doll slots' ground blue (0x009BD7F0, ITEM-01-13).
    pub set_id: u16,
}

impl ItemInfo {
    /// The inventory page the item is stored on ([`item_page`]).
    pub fn page(&self) -> u8 {
        item_page(self.kind, self.kind2)
    }
}

/// The inventory page (one table of the player database, SAVE-01-T4) an item of category `kind`
/// and sub-category `kind2` goes to; 0 when the database has no page for it and refuses the item
/// (0x00644C40, LOOT-01-6).
pub fn item_page(kind: u8, kind2: u8) -> u8 {
    const BY_KIND8: [u8; 6] = [0x20, 0x21, 0x22, 0x23, 0x24, 0x25];
    const BY_KIND9: [u8; 6] = [0x1A, 0x1B, 0x1C, 0x1D, 0x1E, 0x1F];
    let sub = |pages: [u8; 6]| {
        usize::from(kind2)
            .checked_sub(1)
            .and_then(|i| pages.get(i).copied())
            .unwrap_or(0)
    };
    match kind {
        1 => 0x01,
        2 => 0x10,
        4 => 0x08,
        5 => 0x09,
        6 | 7 => 0x19,
        8 => sub(BY_KIND8),
        9 => sub(BY_KIND9),
        10 | 11 => 0x26,
        _ => 0,
    }
}

/// How many slots a player's page holds (the free-slot allocator `CDbLocal_vt23` 0x00646210):
/// the search gives up when the slot number reaches it and answers 0xFFF - the page is full.
/// The 18 storages are exactly the save's 18 item pages (SAVE-01-T4); every other page number
/// (the worn slots, the spell pages) answers "full" at once, so nothing is ever stored there.
pub fn page_capacity(page: u8) -> u16 {
    match page {
        0x01 => 2000,
        0x08 | 0x09 => 1000,
        0x10 => 400,
        0x19..=0x25 => 400,
        0x26 => 2000,
        _ => 0,
    }
}

/// A unit's coin drop (chunk 2024).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CoinDrop {
    /// Copper at the top of the range.
    pub average: u32,
    /// How far below the top the drop may fall, in percent.
    pub spread: u16,
}

/// The loot tables of the game data.
#[derive(Clone, Debug, Default)]
pub struct LootCatalog {
    units: BTreeMap<u16, Vec<LootSlot>>,
    objects: BTreeMap<u16, Vec<LootSlot>>,
    coins: BTreeMap<u16, CoinDrop>,
    infos: BTreeMap<u16, ItemInfo>,
    /// The item rules (requirements, sets, changes) of the same database, so a world that
    /// installed its loot tables also knows what its items ask of a wearer (ITEM-01-5).
    pub items: crate::items::ItemCatalog,
    /// The scroll-placeholder data the drop replacement reads (LOOT-01-2, [`crate::scrolls`]).
    pub scrolls: crate::scrolls::ScrollData,
}

fn slot_from(r: &sf_data::Record) -> LootSlot {
    LootSlot {
        index: r.u8("Count").unwrap_or(0),
        first: (r.u16("ItemID1").unwrap_or(0), r.u8("Chance1").unwrap_or(0)),
        second: (r.u16("ItemID2").unwrap_or(0), r.u8("Chance2").unwrap_or(0)),
        fallback: r.u16("ItemID3").unwrap_or(0),
    }
}

impl LootCatalog {
    /// Read chunks 2003 (items), 2024 (coins), 2040 (unit loot), 2065 (object loot), and the
    /// item rules and scroll data of the same database. Slots keep the table's order per unit
    /// (the engine's loader appends them, 0x0064D770).
    pub fn from_database(db: &Database) -> Self {
        let mut catalog = LootCatalog {
            items: crate::items::ItemCatalog::from_database(db),
            scrolls: crate::scrolls::ScrollData::from_database(db),
            ..LootCatalog::default()
        };
        if let Some(t) = db.table(2003) {
            for r in t.iter() {
                let Some(id) = r.u16("ItemID") else { continue };
                catalog.infos.insert(
                    id,
                    ItemInfo {
                        kind: r.u8("ItemType1").unwrap_or(0),
                        kind2: r.u8("ItemType2").unwrap_or(0),
                        flags: r.u8("Flags").unwrap_or(0),
                        set_id: u16::from(r.u8("SetID").unwrap_or(0)),
                    },
                );
            }
        }
        if let Some(t) = db.table(2024) {
            for r in t.iter() {
                let Some(id) = r.u16("UnitID") else { continue };
                catalog.coins.insert(
                    id,
                    CoinDrop {
                        average: r.u32("CoinDropAverage").unwrap_or(0),
                        spread: r.u16("CoinDropRandom").unwrap_or(0),
                    },
                );
            }
        }
        for (chunk, key, map) in [
            (2040u16, "UnitID", &mut catalog.units),
            (2065u16, "ObjectID", &mut catalog.objects),
        ] {
            if let Some(t) = db.table(chunk) {
                for r in t.iter() {
                    let Some(id) = r.u16(key) else { continue };
                    map.entry(id).or_default().push(slot_from(r));
                }
            }
        }
        catalog
    }

    pub fn insert_item(&mut self, id: u16, info: ItemInfo) {
        self.infos.insert(id, info);
    }

    pub fn insert_unit_slot(&mut self, unit: u16, slot: LootSlot) {
        self.units.entry(unit).or_default().push(slot);
    }

    /// One slot of an object's (a chest's) loot table (chunk 2065), for tests and tools.
    pub fn insert_object_slot(&mut self, object: u16, slot: LootSlot) {
        self.objects.entry(object).or_default().push(slot);
    }

    pub fn insert_coins(&mut self, unit: u16, coins: CoinDrop) {
        self.coins.insert(unit, coins);
    }

    /// The loot slots of a unit, in roll order (empty when it has none).
    pub fn unit_slots(&self, unit: u16) -> &[LootSlot] {
        self.units.get(&unit).map_or(&[], Vec::as_slice)
    }

    /// The loot slots of a map object (chests, chunk 2065).
    pub fn object_slots(&self, object: u16) -> &[LootSlot] {
        self.objects.get(&object).map_or(&[], Vec::as_slice)
    }

    pub fn coins(&self, unit: u16) -> Option<CoinDrop> {
        self.coins.get(&unit).copied()
    }

    pub fn item(&self, id: u16) -> Option<ItemInfo> {
        self.infos.get(&id).copied()
    }

    /// Units that have loot rows.
    pub fn units_with_loot(&self) -> impl Iterator<Item = u16> + '_ {
        self.units.keys().copied()
    }

    fn known(&self, id: u16) -> bool {
        id != 0 && self.infos.contains_key(&id)
    }
}

/// Whether an entry with this chance comes up: no draw for chance 0, else `roll(100) <= chance`.
fn comes_up(chance: u8, rng: &mut GameRng) -> bool {
    chance != 0 && rng.draw(100) <= u16::from(chance)
}

/// Roll one slot (LOOT-01-2). `known` says whether an item id is in the item table.
pub fn roll_slot(slot: &LootSlot, known: impl Fn(u16) -> bool, rng: &mut GameRng) -> Option<u16> {
    if !known(slot.first.0) {
        return None;
    }
    if comes_up(slot.first.1, rng) {
        return Some(slot.first.0);
    }
    if !known(slot.second.0) {
        return None;
    }
    if comes_up(slot.second.1, rng) {
        return Some(slot.second.0);
    }
    known(slot.fallback).then_some(slot.fallback)
}

/// Roll every slot in order; at most `max_items` items are kept (the `loot.max_drop_items` rule).
pub fn roll_drop(
    slots: &[LootSlot],
    known: impl Fn(u16) -> bool,
    rng: &mut GameRng,
    max_items: usize,
) -> Vec<u16> {
    let mut items = Vec::new();
    for slot in slots {
        if let Some(item) = roll_slot(slot, &known, rng) {
            if items.len() < max_items {
                items.push(item);
            }
        }
    }
    items
}

/// The copper a kill pays (LOOT-01-3, 0x00625CA0): two draws of `roll(1000)`.
pub fn roll_coins(drop: CoinDrop, rng: &mut GameRng) -> u32 {
    let first = i64::from(rng.draw(1000));
    let mut scale = (1000 - first * i64::from(drop.spread) / 100).max(1) as u32;
    let second = u32::from(rng.draw(1000));
    // The engine's comparison only passes for a second roll of 0: then the scale inverts.
    if scale > second.wrapping_mul(scale + 1000) {
        scale = 1000 / scale;
    }
    ((u64::from(scale) * u64::from(drop.average)) / 1000) as u32
}

/// Copper split into gold, silver and copper (100 copper = 1 silver, 100 silver = 1 gold).
pub fn split_money(copper: u32) -> (u32, u32, u32) {
    (copper / 10_000, copper / 100 % 100, copper % 100)
}

/// One inventory record (save chunk 0x7D7: position, item, count).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InventoryEntry {
    pub slot: u16,
    pub item: u16,
    pub count: u16,
    /// The database page (table) the entry lies on ([`item_page`]); 0 for an entry the loot
    /// rules added, whose page the save layer works out from the item (SAVE-01-T4).
    pub page: u8,
}

/// A player's backpack.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inventory {
    pub entries: Vec<InventoryEntry>,
}

impl Inventory {
    /// The engine's own item order: the pages ascend, and `page_of` resolves the page of an entry
    /// the loot rules left at 0 (the item's own). The sort is stable, so a page keeps the order
    /// its rows were given (the save keeps one table per page, SAVE-01-T18). The entry's page is
    /// written in, so the world holds the page its save will.
    pub fn canonicalise(&mut self, page_of: impl Fn(u16) -> u8) {
        for e in &mut self.entries {
            if e.page == 0 {
                e.page = page_of(e.item);
            }
        }
        self.entries.sort_by_key(|e| e.page);
    }

    fn free_slot(&self) -> u16 {
        let mut slot = 0u16;
        while self.entries.iter().any(|e| e.slot == slot) {
            slot = slot.wrapping_add(1);
        }
        slot
    }

    /// Add `count` of `item` (LOOT-01-6, 0x0064F1C0): a stackable item tops up an existing
    /// stack with room first; a fresh stack is written with **the whole remaining count** and
    /// the loop continues with `remaining - 50` when that is above 50 (0x0064F34A writes the
    /// remaining, then `cmp si, 0x32` / `ja` subtracts 50 - the engine's own arithmetic, which
    /// double-counts for a count above 50; no shipped item stacks, so only modded data runs
    /// it). Other items take one slot each.
    pub fn add(&mut self, item: u16, count: u16, stackable: bool) {
        let mut left = count;
        while left > 0 {
            if !stackable {
                let slot = self.free_slot();
                self.entries.push(InventoryEntry {
                    slot,
                    item,
                    count: 1,
                    page: 0,
                });
                left -= 1;
                continue;
            }
            if let Some(stack) = self
                .entries
                .iter_mut()
                .find(|e| e.item == item && e.count < STACK_LIMIT)
            {
                let room = STACK_LIMIT - stack.count;
                let put = room.min(left);
                stack.count += put;
                left -= put;
                continue;
            }
            let slot = self.free_slot();
            self.entries.push(InventoryEntry {
                slot,
                item,
                count: left,
                page: 0,
            });
            left = left.saturating_sub(STACK_LIMIT);
        }
    }

    /// [`Inventory::add`] as the engine's add lays it out (0x0064F1C0): the item's `page` is
    /// known, a stack is topped up first, and a fresh entry takes the **lowest free slot of that
    /// page** (the allocator 0x00646210, [`Inventory::put`]), not the lowest slot of the whole
    /// bag. Returns `false` when the page has no free slot (the allocator's 0xFFFF); the pieces
    /// placed before that stay, as in the engine, which the room check ([`Inventory::room_for`])
    /// makes unreachable for a take.
    pub fn add_on_page(
        &mut self,
        item: u16,
        count: u16,
        stackable: bool,
        page: u8,
        page_of: impl Fn(u16) -> u8,
    ) -> bool {
        let mut left = count;
        while left > 0 {
            if stackable {
                if let Some(stack) = self
                    .entries
                    .iter_mut()
                    .find(|e| e.item == item && e.count < STACK_LIMIT)
                {
                    let put = (STACK_LIMIT - stack.count).min(left);
                    stack.count += put;
                    left -= put;
                    continue;
                }
            }
            let piece = if stackable { left } else { 1 };
            if self.put(item, piece, page, &page_of).is_none() {
                return false;
            }
            left = if stackable {
                left.saturating_sub(STACK_LIMIT)
            } else {
                left - 1
            };
        }
        true
    }

    /// The slots of `page` that are taken (an entry the loot rules added counts on the page its
    /// item resolves to, as the save keeps it).
    fn taken_slots(
        &self,
        page: u8,
        page_of: impl Fn(u16) -> u8,
    ) -> std::collections::BTreeSet<u16> {
        self.entries
            .iter()
            .filter(|e| if e.page == 0 { page_of(e.item) } else { e.page } == page)
            .map(|e| e.slot)
            .collect()
    }

    /// Whether `count` pieces of `item` fit on their page (the room check vt+0x150 0x0064F7B0,
    /// which the take-all loop runs before every piece, LOOT-01-6): a non-stackable piece takes
    /// one free slot of the page's [`page_capacity`]. A stackable one tops up its open stacks
    /// and then needs a fresh slot per 50 - modelled after the add, because the engine's own
    /// check over-promises there (it re-consumes one stack's room without counting fresh slots,
    /// 0x0064F8BD; unreachable in the shipped game, which has no stackable item).
    pub fn room_for(
        &self,
        item: u16,
        count: u16,
        stackable: bool,
        page: u8,
        page_of: impl Fn(u16) -> u8,
    ) -> bool {
        if count == 0 {
            return true;
        }
        let capacity = u32::from(page_capacity(page));
        if capacity == 0 {
            return false;
        }
        let taken = self.taken_slots(page, page_of);
        let free = capacity.saturating_sub(u32::try_from(taken.len()).unwrap_or(capacity));
        if !stackable {
            return u32::from(count) <= free;
        }
        let open: u32 = self
            .entries
            .iter()
            .filter(|e| e.item == item && e.count < STACK_LIMIT)
            .map(|e| u32::from(STACK_LIMIT - e.count))
            .sum();
        let fresh = u32::from(count).saturating_sub(open).div_ceil(50);
        fresh <= free
    }

    /// Take the entry at position `index` of [`Inventory::entries`] out and return it.
    pub fn remove_at(&mut self, index: usize) -> Option<InventoryEntry> {
        (index < self.entries.len()).then(|| self.entries.remove(index))
    }

    /// Put `item` (count `count`) into the lowest free slot of database page `page` and return
    /// the slot, `None` when the page holds no [`page_capacity`] slots free (the allocator
    /// answers 0xFFF, 0x00646210) or stores nothing at all. `page_of` gives the page of an item
    /// (an entry the loot rules added carries page 0 and is placed by its item), so slots are
    /// free per page as the save keeps them.
    pub fn put(
        &mut self,
        item: u16,
        count: u16,
        page: u8,
        page_of: impl Fn(u16) -> u8,
    ) -> Option<u16> {
        let capacity = page_capacity(page);
        let mut slot = 0u16;
        while slot < capacity {
            let page_of_entry = |e: &InventoryEntry| {
                if e.page == 0 {
                    page_of(e.item)
                } else {
                    e.page
                }
            };
            if !self
                .entries
                .iter()
                .any(|e| e.slot == slot && page_of_entry(e) == page)
            {
                self.entries.push(InventoryEntry {
                    slot,
                    item,
                    count,
                    page,
                });
                return Some(slot);
            }
            slot += 1;
        }
        None
    }

    /// How many of `item` the backpack holds.
    pub fn count(&self, item: u16) -> u32 {
        self.entries
            .iter()
            .filter(|e| e.item == item)
            .map(|e| u32::from(e.count))
            .sum()
    }
}

/// Something the loot rules did, for UI, sound and tests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LootEvent {
    /// A kill paid copper to a player.
    Coins { owner: u16, copper: u32 },
    /// The corpse holds loot (its HAS_LOOT flag was set this tick).
    Dropped { corpse: u16, items: Vec<u16> },
    /// A player took the loot of a corpse.
    Taken {
        owner: u16,
        corpse: u16,
        items: Vec<u16>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingDrop {
    /// The tick the drop lands on the corpse.
    pub due: u64,
    pub corpse: u16,
    pub items: Vec<u16>,
    /// Quest or important loot: the corpse is kept after the take.
    pub keep: bool,
}

/// The loot side of a world.
#[derive(Clone, Debug)]
pub struct LootState {
    /// The tables; without them nothing drops.
    pub catalog: Option<LootCatalog>,
    /// The player database's own random stream (LOOT-01-2). The original seeds it from the
    /// clock; here it is seeded with a fixed value so a run is reproducible.
    pub rng: GameRng,
    pending: Vec<PendingDrop>,
    corpses: BTreeMap<u16, Vec<u16>>,
    /// The items each chest (map object handle) still holds. A chest is rolled once: a handle
    /// present here has been rolled, with an empty list once it is emptied (LOOT-01-9).
    chests: BTreeMap<u16, Vec<u16>>,
    /// The chests that carry the loot mark (LOOT-01-10): the object row's flag bit 4, set when
    /// the chest is placed whatever its roll gave, and taken off by the take that empties it. It
    /// is what the `LootTreasure` shimmer draws on, so a chest that rolled nothing keeps glowing.
    marked_chests: BTreeSet<u16>,
    purses: BTreeMap<u16, u32>,
    inventories: BTreeMap<u16, Inventory>,
    /// Loot orders: looter figure -> corpse.
    orders: BTreeMap<u16, u16>,
    events: Vec<LootEvent>,
    /// When set, a looter that reaches its corpse opens the loot window instead of taking
    /// everything (the original's `CUiLoot`, LOOT-01-7): the pair lands in `opened`.
    pub window_mode: bool,
    opened: Vec<(u16, u16)>,
}

impl Default for LootState {
    fn default() -> Self {
        LootState {
            catalog: None,
            rng: loot_stream(0),
            pending: Vec::new(),
            corpses: BTreeMap::new(),
            chests: BTreeMap::new(),
            marked_chests: BTreeSet::new(),
            purses: BTreeMap::new(),
            inventories: BTreeMap::new(),
            orders: BTreeMap::new(),
            events: Vec::new(),
            window_mode: false,
            opened: Vec::new(),
        }
    }
}

/// The player database's stream from a seed: the words `(s, s + 1000, s + 2000)` (0x00622440,
/// 0x0062DC20).
pub fn loot_stream(seed: u16) -> GameRng {
    GameRng::from_words(seed, seed.wrapping_add(1000), seed.wrapping_add(2000))
}

impl crate::sync::SyncHash for LootState {
    fn sync_hash(&self, h: &mut crate::sync::SyncHasher) {
        let LootState {
            // The drop tables of the install.
            catalog: _catalog,
            rng,
            pending,
            corpses,
            chests,
            marked_chests,
            purses,
            inventories,
            orders,
            // Output buffer (Subsystem::Outputs).
            events: _events,
            // The application sets it from the player's open windows before every step
            // (`ingame/loot.rs`): a view input, not state the world carries, so a load that has
            // not yet run a frame is not a different world (SAVE-01-T18).
            window_mode: _window_mode,
            opened,
        } = self;
        h.debug(rng);
        h.debug(pending);
        h.debug(corpses);
        h.debug(chests);
        h.debug(marked_chests);
        h.debug(purses);
        h.debug(inventories);
        h.debug(orders);
        h.debug(opened);
    }

    fn sync_outputs(&self, h: &mut crate::sync::SyncHasher) {
        h.debug(&self.events);
    }
}

impl LootState {
    /// The items on a corpse.
    pub fn corpse_items(&self, corpse: u16) -> &[u16] {
        self.corpses.get(&corpse).map_or(&[], Vec::as_slice)
    }

    /// A player's copper.
    pub fn copper(&self, owner: u16) -> u32 {
        self.purses.get(&owner).copied().unwrap_or(0)
    }

    pub fn inventory(&self, owner: u16) -> Option<&Inventory> {
        self.inventories.get(&owner)
    }

    /// The `(looter, corpse)` pairs that reached their corpse in window mode since the last call.
    pub fn take_opened(&mut self) -> Vec<(u16, u16)> {
        std::mem::take(&mut self.opened)
    }

    pub fn take_events(&mut self) -> Vec<LootEvent> {
        std::mem::take(&mut self.events)
    }

    /// The drops that are due on their corpses later (a save carries them: a reload at that
    /// moment would otherwise lose the corpse's loot, SAVE-01-T18).
    pub fn pending_drops(&self) -> &[PendingDrop] {
        &self.pending
    }

    pub fn restore_pending_drops(&mut self, drops: Vec<PendingDrop>) {
        self.pending = drops;
    }

    /// The loot orders in force: looter figure -> corpse.
    pub fn loot_orders(&self) -> impl Iterator<Item = (u16, u16)> + '_ {
        self.orders.iter().map(|(a, b)| (*a, *b))
    }

    pub fn restore_loot_orders(&mut self, orders: BTreeMap<u16, u16>) {
        self.orders = orders;
    }

    /// The loot windows standing open (a looter, the corpse it loots).
    pub fn opened_loot(&self) -> &[(u16, u16)] {
        &self.opened
    }

    pub fn restore_opened_loot(&mut self, opened: Vec<(u16, u16)>) {
        self.opened = opened;
    }

    /// Every corpse that holds loot with its items, in figure order (for saving).
    pub fn corpses(&self) -> impl Iterator<Item = (u16, &[u16])> + '_ {
        self.corpses.iter().map(|(c, items)| (*c, items.as_slice()))
    }

    /// Put `items` on a corpse, or clear it when `items` is empty (for loading a save).
    pub fn set_corpse_items(&mut self, corpse: u16, items: Vec<u16>) {
        if items.is_empty() {
            self.corpses.remove(&corpse);
        } else {
            self.corpses.insert(corpse, items);
        }
    }

    /// The items a chest holds, or `None` when its drop has not been rolled yet.
    pub fn chest_items(&self, chest: u16) -> Option<&[u16]> {
        self.chests.get(&chest).map(Vec::as_slice)
    }

    /// Every rolled chest with its items, in handle order (for saving).
    pub fn chests(&self) -> impl Iterator<Item = (u16, &[u16])> + '_ {
        self.chests.iter().map(|(c, items)| (*c, items.as_slice()))
    }

    /// Set what a chest holds, marking it rolled (also an empty list, for an emptied chest).
    /// Used when its drop is rolled, when the loot window takes items, and when loading a save.
    /// A chest that holds something carries the loot mark; an empty list leaves the mark as it
    /// is ([`LootState::empty_chest`] is the take that ends it).
    pub fn set_chest_items(&mut self, chest: u16, items: Vec<u16>) {
        if !items.is_empty() {
            self.marked_chests.insert(chest);
        }
        self.chests.insert(chest, items);
    }

    /// The take that leaves nothing in a chest: its store is empty and its loot mark is gone
    /// (LOOT-01-10, the command the original's loot window sends once the last item is out).
    pub fn empty_chest(&mut self, chest: u16) {
        self.chests.insert(chest, Vec::new());
        self.marked_chests.remove(&chest);
    }

    /// Whether a chest carries the loot mark, so that it glows (LOOT-01-10).
    pub fn chest_marked(&self, chest: u16) -> bool {
        self.marked_chests.contains(&chest)
    }

    /// Drop the chest stores and loot marks of a freshly built map before a platform dump's own
    /// chest state is restored over it (LOOT-01-10). The map's placement roll marks every chest
    /// and fills its store, while a dumped chest may have been looted (row mark off, store empty);
    /// [`LootState::set_chest_items`] never removes a mark and [`LootState::restore_chest_mark`]
    /// keeps a mark while the store holds anything, so a leftover roll would relight a looted
    /// chest.
    pub fn clear_chests(&mut self) {
        self.chests.clear();
        self.marked_chests.clear();
    }

    /// Put the loot mark a save's object row holds on a chest (SAVE-01-T9). A chest whose store
    /// still holds something keeps its mark.
    pub fn restore_chest_mark(&mut self, chest: u16, marked: bool) {
        if marked {
            self.marked_chests.insert(chest);
        } else if self.chests.get(&chest).is_none_or(Vec::is_empty) {
            self.marked_chests.remove(&chest);
        }
    }

    /// Repair the loot marks of a save written before the mark was recorded in its object rows
    /// (world extras image before version 26, LOOT-01-10): a marked chest whose store entry is
    /// present and empty loses its mark; one that holds items keeps it; one the store does not
    /// hold (never rolled or never opened) keeps what the object row gave it. The old save cannot
    /// tell a chest emptied by a take from one whose roll gave nothing (both hold an empty entry
    /// and the row's bit was the source's), so an empty entry is treated as looted.
    pub fn repair_loot_marks_before_26(&mut self) {
        let empty: Vec<u16> = self
            .chests
            .iter()
            .filter(|(_, items)| items.is_empty())
            .map(|(chest, _)| *chest)
            .collect();
        for chest in empty {
            self.marked_chests.remove(&chest);
        }
    }

    /// Roll the drop of every chest that holds none yet, on the loot stream (LOOT-01-9). `chests`
    /// is `(handle, object id)` in placement order; a chest is rolled once, when its map is built
    /// (the retail start save already holds the rolled contents). Without the tables nothing rolls.
    pub fn roll_chests(&mut self, chests: &[(u16, u16)], max_items: usize) {
        let Some(catalog) = self.catalog.as_ref() else {
            return;
        };
        for &(handle, object) in chests {
            if self.chests.contains_key(&handle) {
                continue;
            }
            let slots = catalog.object_slots(object);
            let mut items = roll_drop(
                slots,
                |id| catalog.item(id).is_some(),
                &mut self.rng,
                max_items,
            );
            items.truncate(max_items);
            self.chests.insert(handle, items);
            // Placed is marked, also when the roll gave nothing.
            self.marked_chests.insert(handle);
        }
    }

    /// Every player with a purse, in owner order (for saving).
    pub fn purses(&self) -> impl Iterator<Item = (u16, u32)> + '_ {
        self.purses.iter().map(|(o, c)| (*o, *c))
    }

    /// Set a player's copper (for loading a save). A purse of no coin is no entry: the world
    /// creates one when coin arrives, so the same empty purse has one representation and a save
    /// of it reloads equal (SAVE-01-T18).
    pub fn set_copper(&mut self, owner: u16, copper: u32) {
        if copper == 0 {
            self.purses.remove(&owner);
        } else {
            self.purses.insert(owner, copper);
        }
    }

    /// Every inventory, in owner order (for saving).
    pub fn inventories(&self) -> impl Iterator<Item = (u16, &Inventory)> + '_ {
        self.inventories.iter().map(|(o, i)| (*o, i))
    }

    /// Replace a player's inventory (for loading a save).
    pub fn set_inventory(&mut self, owner: u16, inventory: Inventory) {
        let mut inventory = inventory;
        match self.catalog.as_ref() {
            Some(catalog) => {
                inventory.canonicalise(|item| catalog.item(item).map_or(0, |i| i.page()))
            }
            None => inventory.canonicalise(|_| 0),
        }
        self.inventories.insert(owner, inventory);
    }
}

/// Why loot could not be taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LootError {
    NoLooter,
    NoLoot,
    /// The inventory's page for the item is full (the room check vt+0x150, LOOT-01-12).
    NoRoom,
    /// The opener does not stand beside the chest (the loot window's reach, LOOT-01-9).
    TooFar,
}

/// The figure a monster's death is credited to (COMBAT-01-06 step 11, 0x006F7E04 read r42
/// mech-units): the last player-owned hate entry when player-owned hate is more than 10 % of all
/// hate. The engine's routine sums the ten hate entries, keeps the last entry whose figure has an
/// owner, and raises the credit flag only when `total * 100 / 10 < player_hate * 100`; with no
/// player-owned hate the event carries owner 0 and neither coins nor experience are paid.
///
/// Two gates of `deal_damage`'s death tail 0x006F4A57 stand before the broadcast, which this
/// function states:
/// - **a prey race** (race `Flags` bit 2, 0x0066DB10: the hunters' game, deer and moose included)
///   never raises the event 0xD at all: no coins, no experience and no drop roll (RACE-01-10,
///   LOOT-01-3, FIG-STAT-T6 rule 1);
/// - the credited figure may be **any** owned figure of the player - avatar, rune hero, worker,
///   follower or tower: 0x006F7E04 never tests its kind, it hands the owner to the handler
///   0x00625CA0, which pays the owner's group (FIG-STAT-T6 rule 2).
///
/// Ours adds a fallback the engine does not have (the killer, when the table is empty): a monster
/// killed by something that never built hate would go unpaid in the original, ours pays its
/// killer — a known deviation, kept because every damaging blow builds hate and the case is
/// unreachable in play.
pub(crate) fn credited_figure(world: &World, dead: &Figure, killer: u16) -> Option<u16> {
    if world.handlers.spells.race_flags(dead.race) & crate::race::flags::PREY != 0 {
        return None;
    }
    let owner_of = |i: u16| world.figure(i).map_or(0, |f| f.owner);
    let total: u32 = dead.hate.iter().map(|e| u32::from(e.hate)).sum();
    let mut player_hate = 0u32;
    let mut last_player = None;
    for e in dead.hate.iter().filter(|e| e.figure != 0 && e.hate != 0) {
        let owner = owner_of(e.figure);
        if owner != 0 && owner != 0xFFFF {
            player_hate += u32::from(e.hate);
            last_player = Some(e.figure);
        }
    }
    if total > 0 {
        return if player_hate * 100 > total * 10 {
            last_player
        } else {
            None
        };
    }
    match owner_of(killer) {
        0 | 0xFFFF => None,
        _ => Some(killer),
    }
}

/// The player a monster's death is credited to: the owner of [`credited_figure`], 0 for nobody.
pub(crate) fn credited_owner(world: &World, dead: &Figure, killer: u16) -> u16 {
    credited_figure(world, dead, killer).map_or(0, |i| world.figure(i).map_or(0, |f| f.owner))
}

impl World {
    /// Give `count` of `item` to a bag the way the engine's add does (0x0064F1C0, LOOT-01-6): a
    /// piece takes the **lowest free slot of its own page**, so a plan lands on its race's board
    /// in the order it was acquired, after the plans already there. The page-less
    /// [`Inventory::add`] took the lowest slot free in the **whole bag** (every page numbers its
    /// slots from 0), which put a given plan at a slot unrelated to its board: a plan given later
    /// could sort before one given earlier once a lower slot of another page was free (UI-01-182).
    /// An item the catalog does not know, or a full page, falls back to the page-less add so the
    /// piece is never lost (ours: the engine answers "full" and loses it).
    pub fn give_to_bag(&self, bag: &mut Inventory, item: u16, count: u16, stackable: bool) {
        let catalog = self.loot.catalog.as_ref();
        let page_of = |i: u16| catalog.and_then(|c| c.item(i)).map_or(0, |i| i.page());
        let page = page_of(item);
        if page == 0 || page_capacity(page) == 0 {
            bag.add(item, count, stackable);
            return;
        }
        let before = bag.entries.len();
        let held: Vec<(u16, u16)> = bag.entries.iter().map(|e| (e.slot, e.count)).collect();
        if !bag.add_on_page(item, count, stackable, page, page_of) {
            // A full page: undo the pieces placed so far and let the page-less add keep them.
            bag.entries.truncate(before);
            for (e, (slot, c)) in bag.entries.iter_mut().zip(held) {
                e.slot = slot;
                e.count = c;
            }
            bag.add(item, count, stackable);
        }
    }

    pub(crate) fn death_dwell(&self, id: JobId) -> u16 {
        match self.jobs.dwell(id) {
            0 => FALLBACK_DWELL
                .iter()
                .find(|(j, _)| *j == id)
                .map_or(0, |(_, d)| *d),
            d => d,
        }
    }

    pub(crate) fn enter_corpse_job(&mut self, index: u16, id: JobId, dwell: u16) {
        if let Some(f) = self.figure_mut(index) {
            f.job.id = id;
            f.countdown = dwell;
            f.countdown_carry = 0;
            f.anim_length = dwell;
            f.anim_carry = 0;
        }
    }

    /// A figure has just died (COMBAT-01-06 step 11): it enters the Die job, takes its rest pose
    /// from this blow (FIG-JOB-14) and, for a monster, the kill pays coins and rolls its drop
    /// (LOOT-01-2/-3).
    pub(crate) fn on_death(
        &mut self,
        index: u16,
        killer: u16,
        blow: crate::spells::Blow,
        amount: u16,
    ) {
        // A dead worker's place at its building is free at once: the engine's job dispatch
        // (0x006F0EF0) runs the worker's leave (0x006E5370 -> the count 0x006C6280) for every
        // job change, the Die job included, so the building's count never outlives its worker.
        // Ours set the Die job directly, so a killed miner left its mine at "4/5" with three
        // dead figures: the mine took no replacement and delivered nothing (pt-free3 F3-12/F3-15;
        // Greyfell G2-5). RTS-01-20, AI-02-26's row set.
        self.leave_workplace(index);
        self.stat_death(index, killer);
        let die = self.death_dwell(JobId::DIE);
        let tick = self.tick;
        // Killer 0 is "nobody" (the damage path's own convention): the body then falls the way
        // it faced.
        let killer_cell = if killer == 0 {
            None
        } else {
            self.figure(killer).map(|k| k.cell)
        };
        let death_cell = self.figure(index).map(|f| f.cell);
        let Some(f) = self.figure(index) else {
            return;
        };
        // The pose at the death tick and the blow decide how the corpse comes to rest; the
        // drawing blends it in once Die has played (FIG-JOB-14).
        let mut pose = crate::corpse::CorpsePose::seed(f, killer_cell, tick);
        if let Some(cell) = death_cell {
            // The killing blow's throw (H9): sim state whether or not ragdolls are drawn.
            pose = pose.with_throw(&self.grid, cell, blow, amount);
        }
        let Some(f) = self.figure_mut(index) else {
            return;
        };
        f.corpse = Some(pose);
        f.next_job = JobRecord::default();
        f.job.target = JobTarget::default();
        f.path_code = crate::direction::PathCode::default();
        self.enter_corpse_job(index, JobId::DIE, die);
        // The reward broadcast 0x006F7E04 runs only for an unowned figure; the prey-race rule
        // (0x0066DB10, race Flags bit 2) is kept once, in credited_figure: the spell catalog's
        // race flags carry the chunk-2022 Flags (and runtime overrides) and return no credit at
        // all, so no coins, no experience and no drop roll follow. What lies outside the
        // broadcast - the statistics and race rewards above and below - stays for every death.
        let rewarded = self.figure(index).is_some_and(|f| f.owner == 0);
        if rewarded {
            self.award_kill_xp(index, killer);
            self.roll_loot(index, killer);
        }
        self.race_kill_rewards(index, killer);
        // The learned units' death effects (0x006F4A57's tail, UPGRADE-DEATH/WORLD-01-5): the
        // upgraded necromancer (0x50F) joins his owner's midnight list, the upgraded warlock
        // (0x512) leaves a Death Spider (0x503) at his cell. The engine runs both before
        // Eng_Figure_Combat, the dying unit's own death ring.
        self.death_upgrade_effect(index);
        // The unit's own death ring, the combat cleanup deal_damage runs after a death
        // (0x006F4A57 -> 0x006FA035, SPELL-01-24): unit 0x50E damages the enemies around it.
        self.unit_death_ring(index);
    }

    fn roll_loot(&mut self, index: u16, killer: u16) {
        let Some(dead) = self.figure(index) else {
            return;
        };
        if dead.owner != 0 || self.loot.catalog.is_none() {
            return;
        }
        let unit = dead.unit_id;
        let credited = credited_owner(self, dead, killer);
        // No credited player, no event 0xD: the handler 0x00625CA0 does not run at all, so
        // neither the coins nor the drop roll happens (a prey race, or no player-owned hate
        // over 10 %, 0x006F4A57 -> 0x006F7E04).
        if credited == 0 {
            return;
        }
        let tick = self.tick;
        let max_items = self.rules.max_drop_items;
        let loot_flag_delay = self.rules.loot_flag_delay;
        let loot = &mut self.loot;
        let Some(catalog) = loot.catalog.as_ref() else {
            return;
        };
        // Coins first, then the items, on the one database stream (0x00625CA0).
        if let Some(coins) = catalog.coins(unit) {
            let copper = roll_coins(coins, &mut loot.rng);
            if copper > 0 {
                let purse = loot.purses.entry(credited).or_default();
                *purse = purse.saturating_add(copper);
                loot.events.push(LootEvent::Coins {
                    owner: credited,
                    copper,
                });
            }
        }
        let slots = catalog.unit_slots(unit);
        let items = roll_drop(slots, |id| catalog.known(id), &mut loot.rng, max_items);
        if items.is_empty() {
            return;
        }
        // Quest or important loot keeps the corpse (the first item of each dropping slot is
        // tested, 0x006230E0; here the dropped items are, which differs only for mixed slots).
        let keep = items.iter().any(|id| {
            catalog
                .item(*id)
                .is_some_and(|i| i.flags & (item_flags::QUEST | item_flags::IMPORTANT) != 0)
        });
        loot.pending.push(PendingDrop {
            due: tick + loot_flag_delay,
            corpse: index,
            items,
            keep,
        });
    }

    /// The loot step of a tick, after the figure pass: drops that are due land on their corpses
    /// (LOOT-01-4), and looters that reached their corpse take the loot.
    pub(crate) fn loot_step(&mut self) {
        let tick = self.tick;
        let (due, later): (Vec<_>, Vec<_>) = std::mem::take(&mut self.loot.pending)
            .into_iter()
            .partition(|d| d.due <= tick);
        self.loot.pending = later;
        for drop in due {
            let rot_with_loot = self.death_dwell(CORPSE_ROT_WITH_LOOT);
            let Some(f) = self.figure_mut(drop.corpse) else {
                continue;
            };
            if f.is_free() {
                continue;
            }
            f.flags |= figure_flags::HAS_LOOT;
            if drop.keep {
                f.job.flags |= KEEP_CORPSE;
            }
            if f.job.id == CORPSE_ROT {
                // FIG-JOB-11: the time already rotted counts.
                let elapsed = self
                    .death_dwell(CORPSE_ROT)
                    .saturating_sub(self.figure(drop.corpse).map_or(0, |f| f.countdown));
                self.enter_corpse_job(
                    drop.corpse,
                    CORPSE_ROT_WITH_LOOT,
                    rot_with_loot.saturating_sub(elapsed),
                );
            }
            self.loot.events.push(LootEvent::Dropped {
                corpse: drop.corpse,
                items: drop.items.clone(),
            });
            self.loot.corpses.insert(drop.corpse, drop.items);
        }
        let orders: Vec<(u16, u16)> = self.loot.orders.iter().map(|(a, b)| (*a, *b)).collect();
        for (looter, corpse) in orders {
            let (Some(l), Some(c)) = (self.figure(looter), self.figure(corpse)) else {
                self.loot.orders.remove(&looter);
                continue;
            };
            if !c.has_flag(figure_flags::HAS_LOOT) || l.has_flag(figure_flags::DEAD) {
                self.loot.orders.remove(&looter);
                continue;
            }
            if chebyshev(l.cell, c.cell) <= self.rules.loot_reach {
                self.loot.orders.remove(&looter);
                if self.loot.window_mode {
                    self.loot.opened.push((looter, corpse));
                } else {
                    let _ = self.take_loot(looter, corpse);
                }
            }
        }
    }

    /// The corpses that still hold loot, with their cell, in figure order: what the render lane
    /// draws its circle and glow on (LOOT-01-7; the state is the sim's, the dead figure's loot
    /// flag, so the mark goes away exactly when the loot does - r63, item 13's visual half).
    pub fn lootable_corpses(&self) -> Vec<(u16, Cell)> {
        self.figures()
            .filter(|(_, f)| {
                !f.is_free() && f.has_flag(figure_flags::DEAD) && f.has_flag(figure_flags::HAS_LOOT)
            })
            .map(|(i, f)| (i, f.cell))
            .collect()
    }

    /// Order a figure to loot a corpse: it runs there (the gait of a right-click move, the same
    /// as the hero's other orders from a click) and takes the loot once within `loot.loot_reach`
    /// (INPUT-01-07, draft).
    pub fn order_loot(&mut self, looter: u16, corpse: u16) {
        let Some(cell) = self.figure(corpse).map(|c| c.cell) else {
            return;
        };
        self.loot.orders.insert(looter, corpse);
        let here = self.figure(looter).map(|f| f.cell);
        if here.is_some_and(|h| chebyshev(h, cell) > self.rules.loot_reach) {
            self.order_walk(looter, cell, true);
        }
    }

    /// Loot a corpse at once with a figure that needs no walk: the window opens (window mode)
    /// or everything is taken (headless), on this tick. The reach is the caller's check
    /// (LOOT-01-7: any of the player's figures within 7 steps), nothing here moves the figure
    /// (LOOT-01-17).
    pub fn loot_now(&mut self, looter: u16, corpse: u16) {
        if self.loot_owner(looter, corpse).is_err() {
            return;
        }
        self.loot.orders.remove(&looter);
        if self.loot.window_mode {
            if !self.loot.opened.contains(&(looter, corpse)) {
                self.loot.opened.push((looter, corpse));
            }
        } else {
            let _ = self.take_loot(looter, corpse);
        }
    }

    /// The chest-open command (LOOT-01-9; CAMPAIGN-WALK's headless gap): the opener must stand
    /// within `loot.loot_reach` of the chest's anchor — the walk there is the caller's own
    /// `World::order_walk` or chest goal — and its items then go into the opener's owner's
    /// inventory: the scroll placeholders are replaced as on a corpse take and only what fits is
    /// taken, the rest staying in the chest. An emptied chest keeps an empty store (it is no
    /// longer a chest the player can open). The original's take happens in the loot window's
    /// `CUiLoot`, so no `LootEvent::Taken` is raised (that event names a corpse); the app's chest
    /// window draws its own rows.
    pub fn open_chest(&mut self, opener: u16, chest: u16) -> Result<Vec<u16>, LootError> {
        let owner = match self.figure(opener) {
            Some(f) if !f.is_free() => f.owner,
            _ => return Err(LootError::NoLooter),
        };
        let Some(here) = self.figure(opener).map(|f| f.cell) else {
            return Err(LootError::NoLooter);
        };
        let Some(at) = self.map_objects.object(chest).map(|o| o.cell) else {
            return Err(LootError::NoLoot);
        };
        if chebyshev(here, at) > self.rules.loot_reach {
            return Err(LootError::TooFar);
        }
        let items = self
            .loot
            .chest_items(chest)
            .map(<[u16]>::to_vec)
            .unwrap_or_default();
        if items.is_empty() {
            return Err(LootError::NoLoot);
        }
        let (received, rest) = self.give_loot(owner, None, &items);
        if rest.is_empty() {
            self.loot.empty_chest(chest);
        } else {
            self.loot.set_chest_items(chest, rest);
        }
        Ok(received)
    }

    /// Take everything on a corpse into the looter's owner's inventory (LOOT-01-6). The
    /// take-all loop runs while the inventory has room: the first piece that does not fit
    /// stays on the corpse (with everything behind it). The corpse is finished only when
    /// nothing is left.
    pub fn take_loot(&mut self, looter: u16, corpse: u16) -> Result<Vec<u16>, LootError> {
        let owner = self.loot_owner(looter, corpse)?;
        let items = self.loot.corpses.remove(&corpse).unwrap_or_default();
        let (received, rest) = self.give_loot(owner, Some(corpse), &items);
        if rest.is_empty() {
            self.finish_loot(corpse);
        } else {
            self.loot.set_corpse_items(corpse, rest);
        }
        Ok(received)
    }

    /// Take the item at `index` of a corpse's loot (the loot window's click). When it was the
    /// last one the corpse is finished as in [`World::take_loot`]. Returns the item received
    /// (a scroll placeholder becomes its replacement). An item the inventory cannot take stays
    /// on the corpse ([`LootError::NoRoom`], draft: the engine's single take shows the same
    /// refusal shape).
    pub fn take_loot_item(
        &mut self,
        looter: u16,
        corpse: u16,
        index: usize,
    ) -> Result<u16, LootError> {
        let owner = self.loot_owner(looter, corpse)?;
        let list = self.loot.corpses.entry(corpse).or_default();
        if index >= list.len() {
            return Err(LootError::NoLoot);
        }
        let item = list.remove(index);
        let empty = list.is_empty();
        if empty {
            self.loot.corpses.remove(&corpse);
        }
        let (mut received, rest) = self.give_loot(owner, Some(corpse), &[item]);
        if rest.is_empty() {
            if empty {
                self.finish_loot(corpse);
            }
            received.pop().ok_or(LootError::NoLoot)
        } else {
            // The piece did not fit: back onto the corpse (the engine's replacement has
            // already rewritten the list, so the replaced form is what lies there), which
            // keeps its loot flag.
            self.loot.set_corpse_items(corpse, rest);
            Err(LootError::NoRoom)
        }
    }

    fn loot_owner(&self, looter: u16, corpse: u16) -> Result<u16, LootError> {
        let owner = match self.figure(looter) {
            Some(f) if !f.is_free() => f.owner,
            _ => return Err(LootError::NoLooter),
        };
        if !self
            .figure(corpse)
            .is_some_and(|c| c.has_flag(figure_flags::HAS_LOOT))
        {
            return Err(LootError::NoLoot);
        }
        Ok(owner)
    }

    /// Add the items to the owner's inventory, replacing the scroll placeholders first
    /// ([`World::loot_replacement`], LOOT-01-11) and taking only what fits (the room check
    /// vt+0x150 before every piece, LOOT-01-12). Returns what was received and the pieces
    /// that stayed behind.
    /// Take the items into the owner's inventory. `corpse` is `Some` for a corpse take (the
    /// `Taken` event names it); a chest take passes `None` — the loot window's own line carries
    /// it, so the log is not given a corpse id it does not have.
    fn give_loot(
        &mut self,
        owner: u16,
        corpse: Option<u16>,
        items: &[u16],
    ) -> (Vec<u16>, Vec<u16>) {
        let taken = self.loot_replacement(owner, items);
        let catalog = self.loot.catalog.clone();
        let pages: Vec<(u8, bool)> = taken
            .iter()
            .map(|&item| {
                let info = catalog.as_ref().and_then(|c| c.item(item));
                (
                    info.map_or(0, |i| i.page()),
                    info.is_some_and(|i| i.flags & item_flags::STACKABLE != 0),
                )
            })
            .collect();
        let mut received = Vec::new();
        let mut rest = Vec::new();
        let mut inv = self.loot.inventories.remove(&owner).unwrap_or_default();
        {
            let page_of = |i: u16| {
                catalog
                    .as_ref()
                    .and_then(|c| c.item(i))
                    .map_or(0, |i| i.page())
            };
            for (&item, &(page, stackable)) in taken.iter().zip(&pages) {
                if inv.room_for(item, 1, stackable, page, page_of) {
                    // The entry knows the page it lives on (a save writes per-page tables, and
                    // the page is the item's category, `item_page`) and takes that page's
                    // lowest free slot: the world and the file agree from the first loot on
                    // (SAVE-01-T18, SAVE-01-T39).
                    inv.add_on_page(item, 1, stackable, page, page_of);
                    received.push(item);
                } else {
                    rest.push(item);
                }
            }
        }
        inv.canonicalise(|item| {
            catalog
                .as_ref()
                .and_then(|c| c.item(item))
                .map_or(0, |i| i.page())
        });
        self.loot.inventories.insert(owner, inv);
        if let (Some(corpse), false) = (corpse, received.is_empty()) {
            self.loot.events.push(LootEvent::Taken {
                owner,
                corpse,
                items: received.clone(),
            });
        }
        (received, rest)
    }

    /// The scroll-placeholder replacement of a take (0x00627A70 -> 0x006236C0, LOOT-01-2):
    /// every category-11 item of `items` becomes the taker's scroll, or a Violet Gem when
    /// nothing matches, or vanishes when the drawn spell item has no scroll. The other items
    /// pass through; the draws go on the loot stream in order. Chest takes run the same rule
    /// (the chest's contents are rolled with the placeholders and replaced when taken).
    pub fn loot_replacement(&mut self, owner: u16, items: &[u16]) -> Vec<u16> {
        let Some(catalog) = self.loot.catalog.as_ref() else {
            return items.to_vec();
        };
        let scrolls = &catalog.scrolls;
        if scrolls.levels.is_empty() {
            return items.to_vec();
        }
        let abilities = self.xp.abilities(owner).unwrap_or(&[]).to_vec();
        let mut taken = Vec::with_capacity(items.len());
        for &item in items {
            if scrolls.levels.contains_key(&item) {
                match crate::scrolls::replacement(scrolls, item, &abilities, &mut self.loot.rng) {
                    Some(0) | None => {}
                    Some(replaced) => taken.push(replaced),
                }
            } else {
                taken.push(item);
            }
        }
        taken
    }

    /// The corpse holds no more loot: clear the flag and release a rotting corpse at once.
    fn finish_loot(&mut self, corpse: u16) {
        let release = self.death_dwell(RELEASE_DELAY);
        if let Some(c) = self.figure_mut(corpse) {
            c.flags &= !figure_flags::HAS_LOOT;
            c.job.flags &= !KEEP_CORPSE;
            if c.job.id == CORPSE_ROT_WITH_LOOT {
                self.enter_corpse_job(corpse, RELEASE_DELAY, release);
            }
        }
    }

    /// Where a corpse comes to lie when Die ends (0x006E87C0): the first cell of the offset table
    /// within [`CORPSE_RINGS`], its own first, that is walkable, without a work mark, in the
    /// sector it fell in and under no other dead figure. `None` leaves it where it is.
    pub(crate) fn corpse_cell(&self, index: u16) -> Option<Cell> {
        let at = self.figure(index)?.cell;
        let sector = self.grid.sector(at);
        let lain: std::collections::BTreeSet<Cell> = self
            .figures()
            .filter(|(i, f)| *i != index && !f.is_free() && f.has_flag(figure_flags::DEAD))
            .map(|(_, f)| f.cell)
            .collect();
        let last = 4 * CORPSE_RINGS * (CORPSE_RINGS + 1);
        crate::spells::spiral()
            .iter()
            .take(last + 1)
            .filter_map(|&(dx, dy)| {
                let x = at.x.checked_add_signed(dx)?;
                let y = at.y.checked_add_signed(dy)?;
                Some(Cell::new(x, y))
            })
            .find(|c| {
                self.grid.cell(*c).is_some_and(|g| {
                    g.path_bits != 0 && g.flags & cell_flags::WORK == 0 && g.sector == sector
                }) && !lain.contains(c)
            })
            // The body keeps a cell at (0, 0) as the "none found" value (0x006E87C0 tests the
            // chosen pair against 0 before it moves the figure).
            .filter(|c| c.x != 0 || c.y != 0)
    }

    /// Die (41) ends: the corpse moves to its resting cell ([`World::corpse_cell`]) and rots, with
    /// loot (137) or without (124) (0x006E87C0); the rest pose starts to settle from here
    /// (FIG-JOB-14). Looting, resurrection and the corpse collector read the cell it has then.
    pub(crate) fn die_done(&mut self, index: u16) {
        if let Some(cell) = self.corpse_cell(index) {
            if let Some(f) = self.figure_mut(index).filter(|f| f.cell != cell) {
                f.cell = cell;
                // The blow's throw is kept when the cell moves: the rendering glides the base
                // from the old cell to the new one (Stance::Dead, 1.5 cells/s), so dropping or
                // zeroing push here would snap the body back by the throw's length.
                if let Some(pose) = f.corpse.as_mut() {
                    pose.rest_cell = cell;
                }
            }
        }
        let has_loot = self
            .figure(index)
            .is_some_and(|f| f.has_flag(figure_flags::HAS_LOOT));
        let id = if has_loot {
            CORPSE_ROT_WITH_LOOT
        } else {
            CORPSE_ROT
        };
        let dwell = self.death_dwell(id);
        self.enter_corpse_job(index, id, dwell);
        let tick = self.tick;
        if let Some(pose) = self.figure_mut(index).and_then(|f| f.corpse.as_mut()) {
            pose.settle_from = tick;
        }
    }

    /// Corpse rot (124, 137) ends: a corpse with loot (or kept loot) waits again, any other goes
    /// to the release delay (0x006E8680).
    pub(crate) fn rot_done(&mut self, index: u16) {
        let Some(f) = self.figure(index) else {
            return;
        };
        let current = f.job.id;
        if f.has_flag(figure_flags::HAS_LOOT) || f.job.flags & KEEP_CORPSE != 0 {
            let dwell = self.death_dwell(current);
            self.enter_corpse_job(index, current, dwell);
            return;
        }
        let dwell = self.death_dwell(RELEASE_DELAY);
        self.enter_corpse_job(index, RELEASE_DELAY, dwell);
    }

    /// The release delay (105) ends: the slot is freed (trace T-001: owner 0xFFFF, record zero).
    pub(crate) fn release_done(&mut self, index: u16) {
        if let Some(f) = self.figure_mut(index) {
            *f = Figure {
                owner: 0xFFFF,
                cell: Cell::default(),
                ..Figure::default()
            };
        }
        self.loot.corpses.remove(&index);
    }
}

impl World {
    /// Take from a chest's store through the chest rule ([`World::open_chest`]): the item at
    /// row `pick`, or everything when `pick` is `None`. The sim decides reach, room and the
    /// scroll replacement; what it leaves stays in the chest, in its order. A refused single
    /// take puts the store back as it was. The UI's chest window queues this as a command
    /// (MP-01-17: no world write leaves the command stream).
    pub fn take_from_chest(&mut self, hero: u16, chest: u16, pick: Option<usize>) {
        let store = self
            .loot
            .chest_items(chest)
            .map_or_else(Vec::new, <[u16]>::to_vec);
        match pick {
            None => {
                let _ = self.open_chest(hero, chest);
            }
            Some(row) => {
                let Some(&item) = store.get(row) else {
                    return;
                };
                // One item goes through the sim's rule alone; what it leaves (the item itself,
                // when refused) goes back into the row it came from.
                self.loot.set_chest_items(chest, vec![item]);
                let _ = self.open_chest(hero, chest);
                let left = self
                    .loot
                    .chest_items(chest)
                    .map_or_else(Vec::new, <[u16]>::to_vec);
                let after: Vec<u16> = store
                    .iter()
                    .take(row)
                    .chain(left.iter())
                    .chain(store.iter().skip(row + 1))
                    .copied()
                    .collect();
                self.loot.set_chest_items(chest, after);
            }
        }
    }

    /// The loot window's scroll reveal (LOOT-01-16): the placeholder scrolls of a corpse's or
    /// a chest's store become the real scrolls once, when the window opens; the result is
    /// written back, so the take gives exactly what the window showed. The UI queues this as
    /// a command at the open (the roll is the loot RNG - sim state - so every peer rolls it,
    /// MP-01-17).
    pub fn reveal_loot_scroll_replacement(
        &mut self,
        owner: u16,
        corpse: Option<u16>,
        chest: Option<u16>,
    ) {
        if let Some(corpse) = corpse {
            let items = self.loot.corpse_items(corpse).to_vec();
            let shown = self.loot_replacement(owner, &items);
            if shown != items {
                self.loot.set_corpse_items(corpse, shown);
            }
        }
        if let Some(chest) = chest {
            let items = self
                .loot
                .chest_items(chest)
                .map_or_else(Vec::new, <[u16]>::to_vec);
            let shown = self.loot_replacement(owner, &items);
            if shown != items {
                self.loot.set_chest_items(chest, shown);
            }
        }
    }

    /// Apply the inventory window's sort result: the entries keep their order in the table,
    /// each one takes the `(page, slot)` the sort computed (the UI sorts a copy - its
    /// tie-break reads the localized names, which the sim does not hold). `places` is one
    /// `(page, slot)` per entry, in table order; a length mismatch is refused (MP-01-17).
    pub fn sort_inventory_as(&mut self, owner: u16, places: &[(u8, u16)]) {
        let Some(mut inv) = self.loot.inventory(owner).cloned() else {
            return;
        };
        if inv.entries.len() != places.len() {
            return;
        }
        for (entry, (page, slot)) in inv.entries.iter_mut().zip(places.iter()) {
            entry.page = *page;
            entry.slot = *slot;
        }
        self.loot.set_inventory(owner, inv);
    }

    /// Move the entry `index` to `slot` on its page (a drop on another backpack cell): an
    /// empty cell takes the item; an occupied one swaps places with it. The rule of the
    /// inventory window's drag (UI-01); the page of an entry without one comes from the
    /// catalogue.
    pub fn move_inventory_item(&mut self, owner: u16, index: usize, slot: u16) {
        let Some(mut inv) = self.loot.inventory(owner).cloned() else {
            return;
        };
        let catalog = self.loot.catalog.clone();
        let page_of = |item: u16| {
            catalog
                .as_ref()
                .and_then(|c| c.item(item))
                .map_or(0, |row| row.page())
        };
        let Some(moved) = inv.entries.get(index).copied() else {
            return;
        };
        let page = if moved.page == 0 {
            page_of(moved.item)
        } else {
            moved.page
        };
        if moved.slot == slot {
            return;
        }
        let other = inv.entries.iter().position(|e| {
            let p = if e.page == 0 { page_of(e.item) } else { e.page };
            p == page && e.slot == slot
        });
        if let Some(other) = other {
            if let Some(e) = inv.entries.get_mut(other) {
                e.page = page;
                e.slot = moved.slot;
            }
        }
        if let Some(e) = inv.entries.get_mut(index) {
            e.page = page;
            e.slot = slot;
        }
        self.loot.set_inventory(owner, inv);
    }

    /// Destroy the entry at `index` of the player's backpack (the window's destroy button).
    /// Returns whether there was such an entry.
    pub fn destroy_inventory_item(&mut self, owner: u16, index: usize) -> bool {
        let Some(mut inv) = self.loot.inventory(owner).cloned() else {
            return false;
        };
        if index >= inv.entries.len() {
            return false;
        }
        inv.remove_at(index);
        self.loot.set_inventory(owner, inv);
        true
    }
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
    fn put_takes_the_lowest_free_slot_of_its_page() {
        let mut inv = Inventory::default();
        inv.entries.push(InventoryEntry {
            slot: 0,
            item: 5,
            count: 1,
            page: 1,
        });
        inv.entries.push(InventoryEntry {
            slot: 0,
            item: 6,
            count: 1,
            page: 0x26,
        });
        assert_eq!(inv.put(7, 1, 1, |_| 1), Some(1));
        assert_eq!(inv.put(8, 1, 0x26, |_| 0x26), Some(1));
        assert_eq!(inv.remove_at(0).map(|e| e.item), Some(5));
        assert_eq!(inv.put(9, 1, 1, |_| 1), Some(0));
    }

    /// UI-01-182 / the allocator 0x00646210: after two items are given to a page, the chest taken
    /// off the doll lands in the next free slot (2), never in cell 0; a scenario that drags "the
    /// container's first cell" back onto the doll picks the first given item (inv20, the
    /// `charwin_drag40_r63c` / `heroui_r39` cell numbers). The chest is in the bag, not lost.
    #[test]
    fn an_item_taken_off_lands_after_the_given_items_of_its_page() {
        let mut inv = Inventory::default();
        assert!(inv.add_on_page(3265, 1, false, 1, |_| 1));
        assert!(inv.add_on_page(3266, 1, false, 1, |_| 1));
        let slots: Vec<(u16, u16)> = inv.entries.iter().map(|e| (e.item, e.slot)).collect();
        assert!(slots.contains(&(3265, 0)) && slots.contains(&(3266, 1)));
        assert_eq!(inv.put(578, 1, 1, |_| 1), Some(2));
        assert!(inv.entries.iter().any(|e| e.item == 578 && e.slot == 2));
    }

    /// SAVE-01-T39 (B4): an item added to the bag takes the lowest free slot of **its page**
    /// (0x00646210), whatever the other pages hold; a page of any storing type, a full page
    /// (answer 0xFFFF, so the add stops) and a stack top-up (0x0064F1C0, vt+0x60).
    #[test]
    fn add_on_page_takes_the_lowest_free_slot_of_every_storing_page() {
        let storing: Vec<u8> = (1..=0x26u8).filter(|p| page_capacity(*p) > 0).collect();
        assert!(
            storing.len() >= 17,
            "the pages the allocator knows: {storing:?}"
        );
        let mut inv = Inventory::default();
        // Every other page already holds slots 0..4: a global free-slot search would answer 4.
        for &p in &storing {
            for slot in 0..4u16 {
                inv.entries.push(InventoryEntry {
                    slot,
                    item: 1000 + u16::from(p) * 10 + slot,
                    count: 1,
                    page: p,
                });
            }
        }
        // Free slot 1 of every page by taking its entry out.
        for &p in &storing {
            let at = inv
                .entries
                .iter()
                .position(|e| e.page == p && e.slot == 1)
                .unwrap();
            inv.entries.remove(at);
        }
        for &p in &storing {
            let item = 5000 + u16::from(p);
            assert!(inv.add_on_page(item, 1, false, p, |_| p));
            let e = inv.entries.iter().find(|e| e.item == item).unwrap();
            assert_eq!(
                (e.page, e.slot),
                (p, 1),
                "page {p:#x}: the lowest free slot of the page"
            );
        }
        // A full page answers "full" and adds nothing; a stackable item tops its stack up.
        let mut full = Inventory::default();
        for slot in 0..400u16 {
            full.entries.push(InventoryEntry {
                slot,
                item: 100 + slot,
                count: 1,
                page: 0x19,
            });
        }
        assert!(!full.add_on_page(9, 1, false, 0x19, |_| 0x19));
        assert_eq!(full.entries.len(), 400);
        let mut stack = Inventory::default();
        assert!(stack.add_on_page(7, 20, true, 0x08, |_| 0x08));
        assert!(stack.add_on_page(7, 10, true, 0x08, |_| 0x08));
        assert_eq!(stack.entries.len(), 1, "the second add tops the stack up");
        assert_eq!(stack.entries[0].count, 30);
        assert_eq!(stack.entries[0].slot, 0);
    }

    #[test]
    fn a_page_is_full_at_its_capacity_and_a_non_storage_holds_nothing() {
        let mut inv = Inventory::default();
        // The rune page (0x10) holds 400 slots (0x00646210).
        for slot in 0..400u16 {
            inv.entries.push(InventoryEntry {
                slot,
                item: 100 + slot,
                count: 1,
                page: 0x10,
            });
        }
        assert_eq!(
            inv.put(99, 1, 0x10, |_| 0x10),
            None,
            "the rune page is full"
        );
        // A page that stores nothing (a worn slot, a spell page) is always full.
        assert_eq!(inv.put(99, 1, 2, |_| 2), None);
        // One free slot left: the put takes it.
        inv.entries.pop();
        assert_eq!(inv.put(99, 1, 0x10, |_| 0x10), Some(399));
    }

    /// The chest-open command (LOOT-01-9, CAMPAIGN-WALK's headless gap): the opener must stand
    /// within `loot_reach` of the chest's anchor, the items go into its owner's inventory, and an
    /// emptied chest stays an empty store.
    #[test]
    fn a_chest_that_rolled_nothing_keeps_its_loot_mark_and_a_looted_one_loses_it() {
        let mut loot = LootState {
            catalog: Some(LootCatalog::default()),
            ..LootState::default()
        };
        // No slots in the tables: the roll gives nothing, the mark is on all the same.
        loot.roll_chests(&[(3, 0x300)], 6);
        assert_eq!(loot.chest_items(3), Some(&[][..]));
        assert!(loot.chest_marked(3));
        // What is taken bit by bit is marked until the last item is out.
        loot.set_chest_items(4, vec![5, 6]);
        loot.set_chest_items(4, vec![6]);
        assert!(loot.chest_marked(4));
        loot.empty_chest(4);
        assert!(!loot.chest_marked(4));
        // A save's row decides, but a chest that holds something is marked.
        loot.restore_chest_mark(4, true);
        assert!(loot.chest_marked(4));
        loot.restore_chest_mark(4, false);
        assert!(!loot.chest_marked(4));
        loot.set_chest_items(5, vec![5]);
        loot.restore_chest_mark(5, false);
        assert!(loot.chest_marked(5));
    }

    /// LOOT-01-10 (rules174): a save from before the mark was written into the object rows has
    /// the source bit on every chest. The repair clears only the mark of a chest whose store
    /// entry is present and empty; a chest with items and a chest with no store entry keep it.
    #[test]
    fn repairing_an_older_saves_marks_keeps_the_items_and_the_never_opened() {
        let mut loot = LootState::default();
        // 1: holds items; 2: emptied by a take; 3: rolled nothing (empty entry); 4: no entry.
        loot.set_chest_items(1, vec![5]);
        loot.empty_chest(2);
        loot.set_chest_items(3, Vec::new());
        for chest in [1u16, 2, 3, 4] {
            loot.restore_chest_mark(chest, true);
        }
        loot.repair_loot_marks_before_26();
        assert!(
            loot.chest_marked(1),
            "a chest that holds items keeps its mark"
        );
        assert!(!loot.chest_marked(2), "a looted chest loses the old mark");
        assert!(
            !loot.chest_marked(3),
            "an empty store entry is treated as looted (the old data cannot tell)"
        );
        assert!(
            loot.chest_marked(4),
            "a chest with no store entry was never opened and keeps its mark"
        );
    }

    /// LOOT-01-10: a map dump replaces the fresh map's roll; a chest the dump marks looted stays
    /// dark even when the fresh roll happened to hold items.
    #[test]
    fn a_dump_restore_clears_the_fresh_maps_chest_marks_and_store() {
        let mut loot = LootState {
            catalog: Some(LootCatalog::default()),
            ..LootState::default()
        };
        loot.roll_chests(&[(3, 0x300), (4, 0x300)], 6);
        loot.set_chest_items(3, vec![5]);
        assert!(loot.chest_marked(3) && loot.chest_marked(4));
        loot.clear_chests();
        // Rows: 3 was looted (mark off, empty), 4 rolled nothing and keeps its placed mark.
        loot.restore_chest_mark(3, false);
        loot.restore_chest_mark(4, true);
        loot.set_chest_items(3, Vec::new());
        loot.set_chest_items(4, Vec::new());
        assert!(!loot.chest_marked(3), "the dump's looted chest stays dark");
        assert!(loot.chest_marked(4), "the dump's placed empty chest glows");
    }

    #[test]
    fn opening_a_chest_needs_the_reach_and_takes_its_items() {
        use crate::figure::Figure;
        use crate::map::MapGrid;
        let mut w = World::new(MapGrid::flat(48), crate::JobTable::from_millis(&[]));
        // Weapons (category 1) go on page 0x01 (2000 slots).
        let mut catalog = LootCatalog::default();
        for item in [5u16, 6] {
            catalog.insert_item(
                item,
                ItemInfo {
                    kind: 1,
                    kind2: 0,
                    flags: 0,
                    set_id: 0,
                },
            );
        }
        w.loot.catalog = Some(catalog);
        // A chest kind at (10,10): the table gives it the first free id.
        assert!(w.map_objects.set(Cell::new(10, 10), 0x300, 0, false, false));
        let handle = w
            .map_objects
            .at(Cell::new(10, 10))
            .map(|o| o.id)
            .expect("the chest");
        w.loot.set_chest_items(handle, vec![5, 6]);
        w.insert(
            7,
            Figure {
                owner: 1,
                cell: Cell::new(20, 20),
                ..Figure::default()
            },
        );
        assert_eq!(
            w.open_chest(7, handle),
            Err(LootError::TooFar),
            "20 cells away is out of reach"
        );
        assert_eq!(w.loot.chest_items(handle), Some([5, 6].as_slice()));
        if let Some(f) = w.figure_mut(7) {
            f.cell = Cell::new(11, 10);
        }
        assert_eq!(w.open_chest(7, handle), Ok(vec![5, 6]));
        assert_eq!(
            w.loot.inventory(1).map(|i| i.count(5) + i.count(6)),
            Some(2),
            "both pieces went into the owner's inventory"
        );
        assert_eq!(
            w.loot.chest_items(handle),
            Some([].as_slice()),
            "the emptied chest keeps an empty store"
        );
        assert_eq!(w.open_chest(7, handle), Err(LootError::NoLoot));
        assert_eq!(w.open_chest(99, handle), Err(LootError::NoLooter));
    }

    #[test]
    fn room_follows_the_page_capacity() {
        let mut inv = Inventory::default();
        // Nothing on the plans page yet: 100 swords fit in 100 of the 400 slots.
        assert!(inv.room_for(7, 100, false, 0x19, |_| 0x19));
        // Fill every slot but one: one sword fits, two do not.
        for slot in 1..400u16 {
            inv.entries.push(InventoryEntry {
                slot,
                item: slot,
                count: 1,
                page: 0x19,
            });
        }
        assert!(inv.room_for(7, 1, false, 0x19, |_| 0x19));
        assert!(!inv.room_for(7, 2, false, 0x19, |_| 0x19));
        assert!(!inv.room_for(7, 1, false, 2, |_| 2), "no storage, no room");
    }

    fn slot(a: (u16, u8), b: (u16, u8), c: u16) -> LootSlot {
        LootSlot {
            index: 0,
            first: a,
            second: b,
            fallback: c,
        }
    }

    fn all_known(id: u16) -> bool {
        id != 0
    }

    /// The draws a fresh copy of the stream would give, for predicting outcomes.
    fn draws(rng: GameRng, bounds: &[u16]) -> Vec<u16> {
        let mut r = rng;
        bounds.iter().map(|b| r.draw(*b)).collect()
    }

    #[test]
    fn chance_100_always_drops_the_first_item_with_one_draw() {
        let mut rng = loot_stream(7);
        let before = rng;
        assert_eq!(
            roll_slot(&slot((5, 100), (6, 100), 7), all_known, &mut rng),
            Some(5)
        );
        let mut one = before;
        one.draw(100);
        assert_eq!(rng, one);
    }

    #[test]
    fn chance_0_skips_without_a_draw_and_item_3_needs_none() {
        let mut rng = loot_stream(3);
        let before = rng;
        assert_eq!(
            roll_slot(&slot((5, 0), (6, 0), 7), all_known, &mut rng),
            Some(7)
        );
        assert_eq!(rng, before);
    }

    #[test]
    fn a_missing_first_or_second_item_ends_the_slot() {
        let mut rng = loot_stream(3);
        assert_eq!(
            roll_slot(&slot((0, 100), (6, 100), 7), all_known, &mut rng),
            None
        );
        assert_eq!(
            roll_slot(&slot((5, 0), (0, 100), 7), all_known, &mut rng),
            None
        );
        // An unknown item counts as missing.
        assert_eq!(
            roll_slot(&slot((5, 0), (6, 0), 7), |id| id == 5 || id == 6, &mut rng),
            None
        );
    }

    #[test]
    fn the_roll_compares_with_less_or_equal() {
        // Find a seed whose first draw(100) is some value v, then chance v drops and v - 1 not.
        let rng = loot_stream(11);
        let v = draws(rng, &[100])[0] as u8;
        assert!(v > 0);
        let mut a = rng;
        assert_eq!(
            roll_slot(&slot((5, v), (0, 0), 0), all_known, &mut a),
            Some(5)
        );
        let mut b = rng;
        assert_eq!(
            roll_slot(&slot((5, v - 1), (0, 0), 0), all_known, &mut b),
            None
        );
    }

    #[test]
    fn a_drop_keeps_at_most_six_items() {
        let slots = vec![slot((1, 100), (0, 0), 0); 8];
        let mut rng = loot_stream(0);
        assert_eq!(roll_drop(&slots, all_known, &mut rng, 6).len(), 6);
    }

    #[test]
    fn coins_fall_within_the_spread() {
        let mut rng = loot_stream(5);
        for _ in 0..500 {
            let c = roll_coins(
                CoinDrop {
                    average: 1000,
                    spread: 20,
                },
                &mut rng,
            );
            // 1000 * (1 - 0.2) = 800 .. 1000, or the inverted scale on a zero second roll.
            assert!((800..=1000).contains(&c) || c <= 1, "{c}");
        }
        let mut rng = loot_stream(5);
        assert_eq!(
            roll_coins(
                CoinDrop {
                    average: 50,
                    spread: 0
                },
                &mut rng
            ),
            50
        );
    }

    #[test]
    fn money_splits_by_hundreds() {
        assert_eq!(split_money(1_234_567), (123, 45, 67));
    }

    #[test]
    fn stackable_items_stack_to_fifty() {
        let mut inv = Inventory::default();
        inv.add(9, 49, true);
        inv.add(9, 3, true);
        assert_eq!(inv.entries.len(), 2);
        assert_eq!(inv.entries[0].count, 50);
        assert_eq!(inv.entries[1].count, 2);
        inv.add(4, 2, false);
        assert_eq!(inv.entries.len(), 4);
        assert_eq!(inv.count(4), 2);
        assert_eq!(inv.count(9), 52);
        let slots: Vec<u16> = inv.entries.iter().map(|e| e.slot).collect();
        assert_eq!(slots, vec![0, 1, 2, 3]);
    }

    #[test]
    fn a_fresh_stack_takes_the_whole_remaining_and_loops_with_fifty_less() {
        // The engine's add writes the remaining count into the fresh stack and continues with
        // remaining - 50 (0x0064F34A writes si, then `cmp si, 0x32` / `ja`): 120 pieces give
        // stacks of 120, 70 and 20.
        let mut inv = Inventory::default();
        inv.add(9, 120, true);
        let counts: Vec<u16> = inv.entries.iter().map(|e| e.count).collect();
        assert_eq!(counts, vec![120, 70, 20]);
    }

    #[test]
    fn a_take_stops_when_the_page_is_full() {
        let mut w = world_with_beetle(&[slot((3197, 100), (0, 0), 0)]);
        w.deal_damage(167, 17, 10);
        step(&mut w, 3);
        // The equipment page (0x01, 2000 slots) is filled to the last slot; the loot item is
        // of category 1, so its piece has nowhere to go.
        let mut inv = Inventory::default();
        for s in 0..2000u16 {
            inv.entries.push(InventoryEntry {
                slot: s,
                item: 3197,
                count: 1,
                page: 0,
            });
        }
        w.loot.set_inventory(1, inv);
        assert_eq!(w.take_loot(167, 17), Ok(vec![]));
        assert_eq!(w.loot.corpse_items(17), &[3197], "the piece stays");
        assert!(w.figure(17).unwrap().has_flag(figure_flags::HAS_LOOT));
        // Room again: the take goes through.
        w.loot.set_inventory(1, Inventory::default());
        assert_eq!(w.take_loot(167, 17), Ok(vec![3197]));
        assert!(!w.figure(17).unwrap().has_flag(figure_flags::HAS_LOOT));
    }

    /// COMBAT-01-06 step 11: the reward broadcast 0x006F7E04 runs only for an unowned figure
    /// whose race is no prey race (0x0066DB10, race Flags bit 2). An animal leaves no purse
    /// and no drop; the same beetle of a hunter's race still pays (the other tests here). The
    /// rule is the spell catalog's race Flags, the one copy that also serves runtime overrides.
    #[test]
    fn an_animal_of_a_prey_race_pays_no_coins_and_drops_nothing() {
        let mut w = world_with_beetle(&[slot((3197, 100), (0, 0), 0)]);
        w.handlers
            .spells
            .set_race_flags(125, crate::race::flags::PREY);
        w.figure_mut(17).unwrap().race = 125;
        w.deal_damage(167, 17, 10);
        assert!(w.figure(17).unwrap().has_flag(figure_flags::DEAD));
        assert_eq!(w.loot.copper(1), 0);
        assert!(w.loot.pending.is_empty());
        let delay = w.rules.loot_flag_delay as u32 + 2;
        step(&mut w, delay);
        assert!(!w.figure(17).unwrap().has_flag(figure_flags::HAS_LOOT));
        assert_eq!(w.loot.corpse_items(17), &[] as &[u16]);
    }

    fn world_with_beetle(slots: &[LootSlot]) -> World {
        let mut catalog = LootCatalog::default();
        for id in [3197u16, 9] {
            catalog.insert_item(
                id,
                ItemInfo {
                    kind: 1,
                    ..ItemInfo::default()
                },
            );
        }
        for s in slots {
            catalog.insert_unit_slot(1148, *s);
        }
        catalog.insert_coins(
            1148,
            CoinDrop {
                average: 40,
                spread: 0,
            },
        );
        let mut w = World::new(
            crate::map::MapGrid::flat(32),
            crate::job::JobTable::from_millis(&[]),
        );
        w.loot.catalog = Some(catalog);
        let mut beetle = Figure {
            owner: 0,
            unit_id: 1148,
            cell: Cell::new(10, 10),
            ..Figure::default()
        };
        beetle.stats.life.base = 5;
        w.insert(17, beetle);
        let mut hero = Figure {
            owner: 1,
            cell: Cell::new(11, 10),
            ..Figure::default()
        };
        hero.stats.life.base = 25;
        w.insert(167, hero);
        w
    }

    fn step(w: &mut World, n: u32) {
        for _ in 0..n {
            w.step(&mut crate::world::GridPlanner);
        }
    }

    #[test]
    fn a_kill_pays_coins_and_leaves_loot_on_the_corpse() {
        let mut w = world_with_beetle(&[slot((3197, 100), (0, 0), 0)]);
        w.deal_damage(167, 17, 10);
        let dead = w.figure(17).unwrap();
        assert!(dead.has_flag(figure_flags::DEAD));
        assert_eq!(dead.job.id, JobId::DIE);
        assert_eq!(dead.countdown, 20);
        // The hero is credited (no hate recorded: the killer's owner).
        assert_eq!(w.loot.copper(1), 40);
        assert!(!dead.has_flag(figure_flags::HAS_LOOT));
        let delay = w.rules.loot_flag_delay as u32;
        step(&mut w, delay);
        assert!(w.figure(17).unwrap().has_flag(figure_flags::HAS_LOOT));
        assert_eq!(w.loot.corpse_items(17), &[3197]);
        // Die ends after its dwell and the corpse rots with loot.
        step(&mut w, 20);
        assert_eq!(w.figure(17).unwrap().job.id, CORPSE_ROT_WITH_LOOT);
        // It does not go while the loot is there.
        step(&mut w, 3700);
        assert_eq!(w.figure(17).unwrap().job.id, CORPSE_ROT_WITH_LOOT);
        assert_eq!(w.take_loot(167, 17), Ok(vec![3197]));
        let corpse = w.figure(17).unwrap();
        assert_eq!(corpse.job.id, RELEASE_DELAY);
        assert!(!corpse.has_flag(figure_flags::HAS_LOOT));
        assert_eq!(w.loot.inventory(1).unwrap().count(3197), 1);
        assert_eq!(w.take_loot(167, 17), Err(LootError::NoLoot));
        step(&mut w, 600);
        assert!(w.figure(17).unwrap().is_free());
    }

    #[test]
    fn a_corpse_without_loot_rots_and_is_freed() {
        let mut w = world_with_beetle(&[]);
        w.deal_damage(167, 17, 10);
        step(&mut w, 20);
        assert_eq!(w.figure(17).unwrap().job.id, CORPSE_ROT);
        step(&mut w, 300);
        assert_eq!(w.figure(17).unwrap().job.id, RELEASE_DELAY);
        step(&mut w, 600);
        assert!(w.figure(17).unwrap().is_free());
    }

    #[test]
    fn a_kill_seeds_the_rest_pose_and_settles_it_once_die_has_played() {
        let mut w = world_with_beetle(&[]);
        // The hero is east of the beetle at (11, 10), so the blow pushes it west.
        w.deal_damage(167, 17, 10);
        let dead = w.figure(17).unwrap();
        let pose = dead.corpse.expect("a dead figure has a rest pose");
        assert_eq!(pose.fall, 4, "the blow from the east lays the body west");
        assert_eq!(pose.settle_from, 0, "seeded at the death tick");
        assert!(!pose.settled(0));
        // While Die plays, the settle has not started; the corpse job starts it.
        step(&mut w, 19);
        assert_eq!(w.figure(17).unwrap().corpse.unwrap(), pose);
        step(&mut w, 1);
        let corpse = w.figure(17).unwrap();
        assert_eq!(corpse.job.id, CORPSE_ROT);
        let pose = corpse.corpse.unwrap();
        assert_eq!(pose.settle_from, 20);
        assert!(!pose.settled(20));
        step(&mut w, u32::from(pose.settle_ticks));
        assert!(w.figure(17).unwrap().corpse.unwrap().settled(w.tick));
    }

    #[test]
    fn a_death_with_no_killer_falls_the_way_the_body_faced() {
        let mut w = world_with_beetle(&[]);
        w.figure_mut(17).unwrap().direction = crate::direction::Direction::new(6);
        // Killer 0 is "nobody" for the damage path.
        w.deal_damage(0, 17, 10);
        assert_eq!(w.figure(17).unwrap().corpse.unwrap().fall, 6);
    }

    #[test]
    fn the_rest_pose_leaves_the_world_stream_alone() {
        let mut a = world_with_beetle(&[]);
        let mut b = world_with_beetle(&[]);
        // The same death from different sides must not touch the random stream: the pose is
        // derived, not drawn.
        a.deal_damage(167, 17, 10);
        b.figure_mut(167).unwrap().cell = Cell::new(9, 10);
        b.deal_damage(167, 17, 10);
        assert_eq!(a.rng, b.rng);
        assert_ne!(
            a.figure(17).unwrap().corpse.unwrap().fall,
            b.figure(17).unwrap().corpse.unwrap().fall
        );
    }

    #[test]
    fn loot_rolls_leave_the_world_stream_alone() {
        let mut a = world_with_beetle(&[slot((3197, 50), (9, 50), 9)]);
        let mut b = world_with_beetle(&[]);
        a.deal_damage(167, 17, 10);
        b.deal_damage(167, 17, 10);
        assert_eq!(a.rng, b.rng);
        assert_ne!(a.loot.rng, b.loot.rng);
    }

    #[test]
    fn a_loot_order_takes_the_loot_within_reach() {
        let mut w = world_with_beetle(&[slot((3197, 100), (0, 0), 0)]);
        w.deal_damage(167, 17, 10);
        step(&mut w, 3);
        w.order_loot(167, 17);
        step(&mut w, 1);
        assert!(w.loot.corpse_items(17).is_empty());
        assert_eq!(w.loot.inventory(1).unwrap().count(3197), 1);
    }

    #[test]
    fn in_window_mode_arrival_opens_the_window_and_items_are_taken_one_by_one() {
        let mut w = world_with_beetle(&[slot((3197, 100), (0, 0), 0)]);
        w.loot.window_mode = true;
        w.deal_damage(167, 17, 10);
        step(&mut w, 3);
        // A second, known item on the corpse (the room check refuses an item with no row).
        w.loot.set_corpse_items(17, vec![3197, 9]);
        w.order_loot(167, 17);
        step(&mut w, 1);
        // Nothing was taken; the pair waits for the UI.
        assert_eq!(w.loot.corpse_items(17).len(), 2);
        assert_eq!(w.loot.take_opened(), vec![(167, 17)]);
        assert_eq!(w.take_loot_item(167, 17, 0), Ok(3197));
        assert_eq!(w.loot.inventory(1).unwrap().count(3197), 1);
        assert!(w.figure(17).unwrap().has_flag(figure_flags::HAS_LOOT));
        assert_eq!(w.take_loot_item(167, 17, 5), Err(LootError::NoLoot));
        assert_eq!(w.take_loot_item(167, 17, 0), Ok(9));
        assert!(!w.figure(17).unwrap().has_flag(figure_flags::HAS_LOOT));
    }

    #[test]
    fn the_loot_marks_follow_the_corpse_flag() {
        let mut w = world_with_beetle(&[slot((3197, 100), (0, 0), 0)]);
        assert!(w.lootable_corpses().is_empty(), "nothing dead yet");
        w.deal_damage(167, 17, 10);
        step(&mut w, 3);
        let marks = w.lootable_corpses();
        assert_eq!(marks.len(), 1, "the dead beetle holds loot");
        assert_eq!(marks.first().map(|(i, _)| *i), Some(17));
        w.loot.set_corpse_items(17, Vec::new());
        let _ = w.take_loot(167, 17);
        assert!(
            w.lootable_corpses().is_empty(),
            "the empty corpse is no mark"
        );
    }

    #[test]
    fn the_stream_is_seeded_with_offsets_of_1000() {
        assert_eq!(loot_stream(5).words(), (5, 1005, 2005));
    }

    /// Die's end moves a corpse to the first free cell of the standing-place ring (0x006E87C0):
    /// its own when nobody lies there, else the next free one, and the rest pose follows.
    #[test]
    fn a_corpse_lies_on_the_first_free_cell_of_its_ring() {
        let mut w = world_with_beetle(&[]);
        let mut other = w.figure(17).cloned().unwrap();
        other.flags |= figure_flags::DEAD;
        other.job.id = CORPSE_ROT;
        other.countdown = 60_000;
        w.insert(18, other);
        w.deal_damage(167, 17, 10);
        step(&mut w, 20);
        let corpse = w.figure(17).unwrap();
        assert_ne!(corpse.cell, Cell::new(10, 10), "the cell was taken");
        let pose = corpse.corpse.unwrap();
        assert_eq!(pose.rest_cell, corpse.cell);
        assert_ne!(
            pose.push,
            (0, 0),
            "the throw stays with the pose while the base glides to the new cell"
        );
        let mut w = world_with_beetle(&[]);
        w.deal_damage(167, 17, 10);
        step(&mut w, 20);
        assert_eq!(
            w.figure(17).unwrap().cell,
            Cell::new(10, 10),
            "its own cell is free"
        );
    }

    /// FIG-STAT-T6 rule 1 / LOOT-01-3 / RACE-01-10: a victim of a prey race (race Flags bit 2,
    /// 0x0066DB10) never sends the credit event 0xD (0x006F4A57 skips 0x006F7E04): no coins and
    /// no drop roll, though the killer is the hero and the row has coins and a chance-100 item.
    #[test]
    fn a_prey_animals_death_pays_no_coins_and_rolls_no_loot() {
        let mut w = world_with_beetle(&[slot((3197, 100), (0, 0), 0)]);
        w.handlers
            .spells
            .set_race_flags(131, crate::race::flags::PREY);
        w.figure_mut(17).unwrap().race = 131;
        w.deal_damage(167, 17, 10);
        assert!(w.figure(17).unwrap().has_flag(figure_flags::DEAD));
        assert_eq!(w.loot.copper(1), 0, "no coins for a prey race");
        assert!(w.loot.pending.is_empty(), "no drop roll for a prey race");
        let delay = w.rules.loot_flag_delay as u32 + 2;
        step(&mut w, delay);
        assert!(
            !w.figure(17).unwrap().has_flag(figure_flags::HAS_LOOT),
            "the corpse carries no loot"
        );
    }
}
