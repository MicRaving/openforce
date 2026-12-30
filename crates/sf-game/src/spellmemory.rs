// SPDX-License-Identifier: GPL-3.0-or-later
//! Learning spells from scrolls and memorising them (SPELL-01-25, ITEM-01-9).
//!
//! The spell book is the player's inventory page 9 (the items of category 5, "installed"
//! spells); a spell scroll (category 4) lies on page 8. A scroll moved into the book is
//! converted to its installed spell item (the item-change table, chunk 2013) and is known from
//! then on; the engine moves it without a check (the equip command, case 9, 0x0062AB90).
//! Memorising a known spell puts its item into one of the character's ten memory slots (case
//! 10): there the equip check runs ([`crate::items::ItemCatalog::requirements_met`], ITEM-01-5).
//! The memory is the character's spell bar. The memory is saved in DB chunk `0x07DB`.

use crate::items::ItemCatalog;
use crate::loot::Inventory;
use crate::World;

/// The memory slots of a character: the kits' memorised lists hold at most ten spells (the
/// comment of every `sk_*.des`), the spell book's row and the HUD's command row show ten.
pub const MEMORY_SLOTS: usize = 10;
/// The tutorial's platform, where a memorised spell is ready after [`TUTORIAL_READY`] ticks
/// whatever its own recast is (0x0062AB90: `0x4E`, `+ 0x1E`).
pub const TUTORIAL_PLATFORM: u32 = 0x4E;
/// Three seconds, in ticks.
pub const TUTORIAL_READY: u64 = 0x1E;
/// The inventory page of the scrolls (`ItemType1` 4) and the spell book (`ItemType1` 5).
pub const SCROLL_PAGE: u8 = 0x08;
pub const BOOK_PAGE: u8 = 0x09;

/// The eleven combat arts the memorise handler refuses by its hard-coded id list (0x0062F070,
/// called by 0x00626520 right after the quest-flag test; answer 1 = refused with code 0xC): the
/// hero's eleven combat-art spell items, 3207 "War Cry" .. 3217 "Salvo". The ability trainer
/// installs them itself (SPELL-01-26, 0x00626770 -> 0x00624630 with the flag 1, which writes the
/// book **and** the memory), so a drag of a book copy onto the bar is refused.
pub const SEALED_ARTS: std::ops::RangeInclusive<u16> = 0x0C87..=0x0C91;

/// Whether `item` is on the memorise handler's sealed list (0x0062F070).
pub fn sealed_art(item: u16) -> bool {
    SEALED_ARTS.contains(&item)
}

/// Why a spell action was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpellError {
    /// The entry is not a spell scroll of the scroll page.
    NotAScroll,
    /// The spell of the scroll is already in the book (draft: the scroll stays).
    AlreadyKnown,
    /// The item is not in the spell book.
    NotKnown,
    /// The item names no spell.
    NotASpell,
    /// The equip check failed: the hero lacks the school levels (ITEM-01-5).
    Requirements,
    /// The item carries the quest flag: the memorise handler refuses it with result 0xC
    /// (0x00626520, the flag test vt+0xC8 = 0x00649950).
    Sealed,
    /// A slot beyond [`MEMORY_SLOTS`], or a slot without a spell.
    BadSlot,
    /// All ten memory slots are used and no slot was named: the engine's memory is a map keyed
    /// by (character, slot) and the destination slot comes from the order (the UI drag's cell);
    /// a click has no free cell to name, so nothing is memorised (there is no fallback slot -
    /// `vt +0x90`, 0x006490E0, only looks a spell up and never chooses a slot).
    Full,
    /// No such player or hero.
    NoHero,
}

impl World {
    pub(crate) fn page_of_item(&self, item: u16) -> u8 {
        self.loot
            .catalog
            .as_ref()
            .and_then(|c| c.item(item))
            .map_or(0, |i| i.page())
    }

    fn entry_page(&self, e: &crate::loot::InventoryEntry) -> u8 {
        if e.page != 0 {
            e.page
        } else {
            self.page_of_item(e.item)
        }
    }

    /// The memorised spell items of a character, slot by slot (0 = empty).
    pub fn spell_memory(&self, owner: u16, character: u8) -> [u16; MEMORY_SLOTS] {
        self.heroes
            .memory
            .get(&(owner, character))
            .copied()
            .unwrap_or_default()
    }

    /// Whether a character has a memory (a save or a new game set it), even an empty one.
    pub fn has_spell_memory(&self, owner: u16, character: u8) -> bool {
        self.heroes.memory.contains_key(&(owner, character))
    }

    /// Set a character's memory and, for the avatar's figure `figure`, its spell bar.
    pub fn set_spell_memory(
        &mut self,
        owner: u16,
        character: u8,
        figure: Option<u16>,
        memory: [u16; MEMORY_SLOTS],
    ) {
        self.heroes.memory.insert((owner, character), memory);
        if let Some(figure) = figure {
            self.sync_spell_bar(owner, character, figure);
        }
    }

    /// Rebuild a figure's spell list (its bar, slot by slot, 0 for an empty slot, trailing empty
    /// slots cut) from the character's memory.
    pub fn sync_spell_bar(&mut self, owner: u16, character: u8, figure: u16) {
        let memory = self.spell_memory(owner, character);
        let mut bar: Vec<u16> = memory
            .iter()
            .map(|item| self.handlers.spells.spell_of_item(*item).unwrap_or(0))
            .collect();
        while bar.last() == Some(&0) {
            bar.pop();
        }
        self.set_spellbook(figure, bar);
    }

    /// The items of the spell book (page 9) of `owner`, in slot order.
    pub fn known_spell_items(&self, owner: u16) -> Vec<u16> {
        let Some(inv) = self.loot.inventory(owner) else {
            return Vec::new();
        };
        let mut rows: Vec<(u16, u16)> = inv
            .entries
            .iter()
            .filter(|e| self.entry_page(e) == BOOK_PAGE)
            .map(|e| (e.slot, e.item))
            .collect();
        rows.sort_unstable();
        rows.into_iter().map(|(_, i)| i).collect()
    }

    /// Move the scroll at `index` of the player's entries into the spell book (the equip
    /// command, case 9: no check). The scroll becomes its installed spell item (chunk 2013) on
    /// the lowest free book slot; returns that item. [draft: a spell already in the book keeps
    /// the scroll in the backpack; the engine's duplicate rule is not read]
    pub fn learn_spell(
        &mut self,
        owner: u16,
        index: usize,
        rules: &ItemCatalog,
    ) -> Result<u16, SpellError> {
        let Some(inv) = self.loot.inventory(owner) else {
            return Err(SpellError::NoHero);
        };
        let Some(entry) = inv.entries.get(index).copied() else {
            return Err(SpellError::NotAScroll);
        };
        if self.entry_page(&entry) != SCROLL_PAGE {
            return Err(SpellError::NotAScroll);
        }
        let installed = rules.changed(entry.item).unwrap_or(entry.item);
        if self.known_spell_items(owner).contains(&installed) {
            return Err(SpellError::AlreadyKnown);
        }
        let mut inv = inv.clone();

        // One piece of a stack goes into the book.
        if entry.count > 1 {
            if let Some(e) = inv.entries.get_mut(index) {
                e.count -= 1;
            }
        } else {
            inv.remove_at(index);
        }
        let _ = inv.put(installed, 1, BOOK_PAGE, |item| self.page_of_item(item));
        self.loot.set_inventory(owner, inv);
        Ok(installed)
    }
    /// Whether `figure` (level, ability slots) may memorise `item`: the equip check on the spell
    /// item (ITEM-01-5).
    pub fn may_memorise(&self, owner: u16, figure: u16, item: u16, rules: &ItemCatalog) -> bool {
        let level = self.figure(figure).map_or(1, |f| f.level);
        let slots = self.xp.abilities(owner).unwrap_or(&[]);
        rules.requirements_met(item, level, slots)
    }

    /// Memorise the known spell item `item` (the equip command, case 10). With `slot` it goes
    /// there: a spell already memorised elsewhere moves (the two slots swap), another spell on
    /// the slot is replaced. Without a slot it takes the first free one; with all ten used it is
    /// refused ([`SpellError::Full`]): the engine's memory holds the slot in the order's own
    /// destination (`vt +0x90`, 0x006490E0, is a lookup by item and chooses no slot), so a click
    /// with no free cell has nowhere to put the spell. The equip check runs first.
    pub fn memorise_spell(
        &mut self,
        owner: u16,
        character: u8,
        figure: u16,
        item: u16,
        slot: Option<usize>,
        rules: &ItemCatalog,
    ) -> Result<usize, SpellError> {
        // A quest-flagged spell item is refused (vt+0xC8; no shipped spell item carries the flag,
        // so the gate is dormant on the shipped data), and so is one of the eleven combat arts of
        // the hard-coded list 0x0062F070 (3207..3217; both answer the code 0xC).
        if rules
            .row(item)
            .is_some_and(|row| row.flags & crate::items::flags::QUEST != 0)
            || sealed_art(item)
        {
            return Err(SpellError::Sealed);
        }
        if self.handlers.spells.spell_of_item(item).is_none() {
            return Err(SpellError::NotASpell);
        }
        if !self.known_spell_items(owner).contains(&item) {
            return Err(SpellError::NotKnown);
        }
        if !self.may_memorise(owner, figure, item, rules) {
            return Err(SpellError::Requirements);
        }
        let mut memory = self.spell_memory(owner, character);
        let target = match slot {
            Some(s) if s < MEMORY_SLOTS => s,
            Some(_) => return Err(SpellError::BadSlot),
            None => {
                if let Some(at) = memory.iter().position(|m| *m == item) {
                    return Ok(at);
                }
                match memory.iter().position(|m| *m == 0) {
                    Some(at) => at,
                    None => return Err(SpellError::Full),
                }
            }
        };
        if let Some(from) = memory.iter().position(|m| *m == item) {
            memory.swap(from, target);
        } else if let Some(cell) = memory.get_mut(target) {
            *cell = item;
        }
        self.set_spell_memory(owner, character, Some(figure), memory);
        // The slot's ready time starts with the memorising (0x0062AB90 case 10): now plus the
        // spell's recast, or [`TUTORIAL_READY`] in the tutorial. The bar's cell is disabled until
        // then (0x009E2BA0, 0x009F0DD0 through 0x009E6F20), as after a cast.
        if let Some(spell) = self.handlers.spells.spell_of_item(item) {
            let wait = if self.platform == TUTORIAL_PLATFORM {
                TUTORIAL_READY
            } else {
                self.handlers
                    .spells
                    .row(spell)
                    .map_or(0, |row| row.recast_ticks())
            };
            let until = self.tick + wait;
            let stamps = self.handlers.recasts.entry(figure).or_default();
            stamps.spells.insert(spell, until);
        }
        Ok(target)
    }

    /// Exchange two memory slots (a memorised spell dragged onto another slot).
    pub fn swap_spell_memory(
        &mut self,
        owner: u16,
        character: u8,
        figure: u16,
        a: usize,
        b: usize,
    ) -> Result<(), SpellError> {
        let mut memory = self.spell_memory(owner, character);
        if a >= MEMORY_SLOTS || b >= MEMORY_SLOTS {
            return Err(SpellError::BadSlot);
        }
        memory.swap(a, b);
        self.set_spell_memory(owner, character, Some(figure), memory);
        Ok(())
    }

    /// Take the spell out of memory slot `slot` (it stays in the book).
    pub fn forget_spell(
        &mut self,
        owner: u16,
        character: u8,
        figure: u16,
        slot: usize,
    ) -> Result<(), SpellError> {
        let mut memory = self.spell_memory(owner, character);
        match memory.get_mut(slot) {
            Some(cell) if *cell != 0 => *cell = 0,
            _ => return Err(SpellError::BadSlot),
        }
        self.set_spell_memory(owner, character, Some(figure), memory);
        Ok(())
    }

    /// Put an item into the spell book directly (a new game's kit, a fixture): a scroll is
    /// installed first. Returns the book item, `None` when it is already known.
    pub fn give_spell_item(&mut self, owner: u16, item: u16, rules: &ItemCatalog) -> Option<u16> {
        let installed = if self.page_of_item(item) == SCROLL_PAGE {
            rules.changed(item).unwrap_or(item)
        } else {
            item
        };
        if self.known_spell_items(owner).contains(&installed) {
            return None;
        }
        let mut inv: Inventory = self.loot.inventory(owner).cloned().unwrap_or_default();
        let _ = inv.put(installed, 1, BOOK_PAGE, |item| self.page_of_item(item));
        self.loot.set_inventory(owner, inv);
        Some(installed)
    }
}
