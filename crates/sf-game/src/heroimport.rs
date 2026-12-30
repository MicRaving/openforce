// SPDX-License-Identifier: GPL-3.0-or-later
//! The item list of an imported hero (SAVE-01-18, SAVE-01-81): the engine's `0x1F9F` handler
//! 0x00628A20.
//!
//! A character save's records and the savegame import's pages both reach the player through this
//! one handler. It takes the rows in their order and checks each against the page its `kind`
//! names: the item's category, the race of a board or plan page, the equip check of a worn,
//! memorised or board item, and whether the page already has it. A row that fails is skipped;
//! nothing falls back to the backpack.

use crate::heroes::{item_type, worker_slot_of_rune_race, BoardSlot, HERO_SLOTS};
use crate::loot::{page_capacity, InventoryEntry};
use crate::rts::plans::{item_kind, BUILDING_PLAN_PAGE, SCROLL_PAGE as PLAN_SCROLLS};
use crate::spellmemory::{BOOK_PAGE, MEMORY_SLOTS, SCROLL_PAGE};
use crate::World;

/// The row kinds of the hero's item list; every other page's kind is its page number.
pub mod kind {
    /// The backpack.
    pub const BAG: u8 = 1;
    /// The avatar's worn items; `WORN + k` are the worn items of hero place `k - 1`.
    pub const WORN: u8 = 2;
    /// The worn items of the last hero place.
    pub const WORN_LAST: u8 = 7;
    /// The avatar's memorised spells.
    pub const MEMORY: u8 = 10;
    /// The carried runes.
    pub const RUNES: u8 = 0x10;
    /// The hero places of the rune board.
    pub const HEROES: u8 = 0x11;
    /// The first worker place of the rune board (one page each, `0x12..=0x17`).
    pub const WORKERS: u8 = 0x12;
    pub const WORKERS_LAST: u8 = 0x17;
    /// The first and last plan board page (six building pages, then six unit pages).
    pub const PLANS: u8 = 0x1A;
    pub const PLANS_LAST: u8 = 0x25;
    /// The last item page.
    pub const LAST: u8 = 0x26;
}

/// `ItemType1` of equipment and miscellaneous items, and of the installed spells.
const EQUIPMENT: u8 = 1;
const SPELL: u8 = 5;
/// `ItemType1` of the items the last page takes in an import.
const LAST_PAGE_ITEM: u8 = 10;

/// One row of the item list: the page it names (`kind`), the place on it, the item and the count.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImportItem {
    pub kind: u8,
    pub position: u16,
    pub item: u16,
    pub count: u16,
}

/// What the handler took of the avatar's own worn set and spell bar (the caller dresses the
/// figure and sets the bar), and the rows it refused.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportedItems {
    pub worn: [u16; 16],
    pub memory: [u16; MEMORY_SLOTS],
    pub refused: Vec<ImportItem>,
}

impl World {
    /// Give `player` the item list of an imported hero. The player's sheet (level and abilities)
    /// must be the imported one already: the equip check reads it. The item pages, the rune board,
    /// its hero records and the companions' worn sets go into the world; the avatar's worn set and
    /// spell bar are returned.
    pub fn import_hero_items(&mut self, player: u16, rows: &[ImportItem]) -> ImportedItems {
        let mut out = ImportedItems::default();
        for row in rows.iter().filter(|r| r.item != 0) {
            if self.import_hero_item(player, *row, &mut out).is_none() {
                out.refused.push(*row);
            }
        }
        out
    }

    /// One row; `None` when the handler skips it.
    fn import_hero_item(
        &mut self,
        player: u16,
        row: ImportItem,
        out: &mut ImportedItems,
    ) -> Option<()> {
        let loot = self.loot.catalog.clone()?;
        let rules = &loot.items;
        let info = loot.item(row.item)?;
        // The item a scroll or rune becomes when it is installed (vtable +0xD0, chunk 2013).
        let installed = rules.changed(row.item).unwrap_or(row.item);
        let level = self.avatar_level(player);
        let abilities = self.xp.abilities(player).unwrap_or(&[]).to_vec();
        let avatar_may = |item: u16| rules.requirements_met(item, level, &abilities);
        match row.kind {
            kind::WORN..=kind::WORN_LAST => {
                let at = u8::try_from(row.position).ok()?;
                let character = row.kind - kind::WORN;
                if info.kind != EQUIPMENT || !rules.equip_slot_accepts(row.item, at) {
                    return None;
                }
                let mut worn = match character {
                    0 => out.worn,
                    _ => self
                        .heroes
                        .equipment
                        .get(&(player, character))
                        .copied()
                        .unwrap_or_default(),
                };
                let may = match character {
                    0 => avatar_may(row.item),
                    // A place without a hero has no level and no abilities.
                    _ => {
                        let record = self.heroes.records.get(&(player, character - 1));
                        let (level, slots) =
                            record.map_or((0, &[][..]), |r| (r.level, &r.abilities[..]));
                        rules.requirements_met(row.item, level, slots)
                    }
                };
                // An item that excludes one already worn is skipped, not swapped in.
                if !may || rules.equip_knock_on(row.item, at, &worn).is_some() {
                    return None;
                }
                *worn.get_mut(usize::from(at))? = row.item;
                if character == 0 {
                    out.worn = worn;
                } else {
                    self.heroes.equipment.insert((player, character), worn);
                }
                Some(())
            }
            kind::MEMORY => {
                if info.kind != SPELL || !avatar_may(row.item) || out.memory.contains(&row.item) {
                    return None;
                }
                *out.memory.get_mut(usize::from(row.position))? = row.item;
                Some(())
            }
            kind::HEROES..=kind::WORKERS_LAST => {
                if !matches!(info.kind, item_type::RUNE | item_type::BOARD) || !avatar_may(row.item)
                {
                    return None;
                }
                let item = if info.kind == item_type::RUNE {
                    installed
                } else {
                    row.item
                };
                self.import_board_item(player, row, info.kind2, item)
            }
            kind::PLANS..=kind::PLANS_LAST => {
                // The page's own category: buildings on the first six pages, units on the rest.
                let buildings = row.kind < BUILDING_PLAN_PAGE + 6;
                let (scroll, board) = if buildings {
                    (item_kind::BUILDING_SCROLL, item_kind::BUILDING_BOARD)
                } else {
                    (item_kind::UNIT_SCROLL, item_kind::UNIT_BOARD)
                };
                let item = match info.kind {
                    k if k == scroll => installed,
                    k if k == board => row.item,
                    _ => return None,
                };
                let held = self.loot.inventory(player).is_some_and(|inv| {
                    inv.entries
                        .iter()
                        .any(|e| e.page == row.kind && e.item == item)
                });
                if self.plan_page_of(item) != row.kind || held || !avatar_may(row.item) {
                    return None;
                }
                self.import_page_item(player, ImportItem { item, ..row })
            }
            // The spell book installs a scroll; every other page takes its own category only.
            BOOK_PAGE if info.page() == SCROLL_PAGE => self.import_page_item(
                player,
                ImportItem {
                    item: installed,
                    ..row
                },
            ),
            // The last page takes category 10; category 11, which a pick-up puts there too, is not
            // asked for.
            kind::LAST if info.kind != LAST_PAGE_ITEM => None,
            kind::BAG | SCROLL_PAGE | BOOK_PAGE | kind::RUNES | PLAN_SCROLLS | kind::LAST
                if info.page() == row.kind =>
            {
                self.import_page_item(player, row)
            }
            // The other characters' spell memory (11..=15) and the cursor slot (0x18) have no arm
            // in the handler.
            _ => None,
        }
    }

    /// The plan board page of a board item (a faction's on its engine race's shelf).
    fn plan_page_of(&self, item: u16) -> u8 {
        self.loot
            .catalog
            .as_ref()
            .and_then(|c| c.item(item))
            .map_or(0, |i| i.page())
            .max(self.faction_plan_page(item).unwrap_or(0))
    }

    /// Put a row on its item page, over whatever lies at its place.
    fn import_page_item(&mut self, player: u16, row: ImportItem) -> Option<()> {
        if row.position >= page_capacity(row.kind) {
            return None;
        }
        let mut inv = self.loot.inventory(player).cloned().unwrap_or_default();
        inv.entries
            .retain(|e| !(e.page == row.kind && e.slot == row.position));
        inv.entries.push(InventoryEntry {
            slot: row.position,
            item: row.item,
            count: row.count.max(1),
            page: row.kind,
        });
        self.loot.set_inventory(player, inv);
        Some(())
    }

    /// Put a rune's board item on the rune board: a hero place takes a hero whose creature no
    /// other place has, and gets a new hero record with its spells and built-in gear
    /// (0x0062F290); a worker page takes its own race alone.
    fn import_board_item(
        &mut self,
        player: u16,
        row: ImportItem,
        race: u8,
        item: u16,
    ) -> Option<()> {
        let mut board = self.heroes.board(player);
        if row.kind == kind::HEROES {
            let place = u8::try_from(row.position)
                .ok()
                .filter(|p| usize::from(*p) < HERO_SLOTS)?;
            let creo = self.heroes.catalog.as_ref()?.item(item)?.creo;
            if race != 0 || self.hero_creature_on_board(player, creo) {
                return None;
            }
            self.start_rune_board(player, &[(BoardSlot::Hero(place), item)]);
            self.new_hero_on_place(player, place, creo);
            return Some(());
        }
        let place = usize::from(row.kind - kind::WORKERS);
        let own = match worker_slot_of_rune_race(race) {
            Some(own) => own == place,
            // A mod race's runes take the place the board gives them (RACE-NEW 33).
            None => race != 0 && self.heroes.worker_place_fits(player, race, place),
        };
        if !own {
            return None;
        }
        *board.workers.get_mut(place)? = item;
        self.heroes.boards.insert(player, board);
        Some(())
    }
}
