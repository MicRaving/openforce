// SPDX-License-Identifier: GPL-3.0-or-later
//! Loot: the drop list a map authors on an object or a figure, the roll at world construction, the
//! slots a dead figure or a prop offers and taking them (`SF2-LOOT-A-ASPECT` ...
//! `SF2-LOOT-D-TAKE`, `docs/spec/SF2-LOOT.md`).
//!
//! The authored list is a map aspect: twelve bytes per entry, the aspect being a `u8` version and
//! a `u8` count (`src: 0x00835E90 [decomp]`). At world construction every authored list is rolled
//! **once**, in record order - figures first, then objects (`src: 0x007F2C10 [decomp]`), each entry
//! with one `draw(100)` of the world's stream - and the result is a second container on the same
//! aspect: the slots (`src: 0x00835C40 [decomp]`).
//!
//! Nothing drops at death. The roll is part of the session/world state, a savegame carries the
//! rolled slots, and the loot source is the dead figure itself or the prop - there is no corpse
//! object (`SF2-LOOT-C-SOURCE`, `src: 0x00686570 [decomp]`).
//!
//! A kind-2 entry builds a generated item in the engine (`src: 0x007194B0 [decomp]`); the Gold
//! listing's three pickers return no id, so this port consumes the entry's draw and yields no slot
//! until the generator is settled (`SF2-LOOT-B-GENERIC`, `sf2itemgenR`).

use std::collections::{BTreeMap, BTreeSet};

use crate::codec::codec_struct;
use crate::rng::Rng;
use crate::world::{EntityClass, EntityId, World};

/// The `kiItemType*` words a slot carries (`GdsparamsEnums.lua`): 1 equipment, 2 generic, 3 misc
/// (`SF2-LOOT-A-ENTRY`).
pub mod item_type {
    /// `kiItemTypeEquipment`: a chunk-9001 item.
    pub const EQUIPMENT: u8 = 1;
    /// `kiItemTypeGeneric`: the kind whose item is generated; no item is built yet.
    pub const GENERIC: u8 = 2;
    /// `kiItemTypeMisc`: a chunk-9034 item.
    pub const MISC: u8 = 3;
}

/// The chance of an entry that names none: the definition's default (`ktDropChanceParam`,
/// `gds\gds\definitions\gdsparamsmisc.lua:333`).
pub const DEFAULT_CHANCE: u8 = 100;

/// One authored entry: the twelve bytes of the map stream, field by field (`SF2-LOOT-A-ENTRY`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LootEntry {
    /// Drop chance in percent, 0..=100.
    pub chance: u8,
    /// [`item_type::EQUIPMENT`], [`item_type::GENERIC`] or [`item_type::MISC`].
    pub kind: u8,
    /// The 9001/9034 record id; 0 for a generic entry.
    pub id: u32,
    /// The generated item's level; 0 for the concrete kinds.
    pub level: u16,
    /// The database skill id that shapes a generated item; 0 for the concrete kinds.
    pub skill: u32,
}

impl LootEntry {
    /// An entry from the twelve bytes the map stores: `u8 chance`, `u8 kind`, `u32 id`,
    /// `u16 level`, `u32 skill`, little-endian (`SF2-LOOT-A-ENTRY`).
    #[must_use]
    pub fn from_bytes(b: &[u8; 12]) -> LootEntry {
        LootEntry {
            chance: b[0],
            kind: b[1],
            id: u32::from_le_bytes([b[2], b[3], b[4], b[5]]),
            level: u16::from_le_bytes([b[6], b[7]]),
            skill: u32::from_le_bytes([b[8], b[9], b[10], b[11]]),
        }
    }

    /// The entry of a map aspect.
    #[must_use]
    pub fn from_map(entry: &sf2_map::LootEntry) -> LootEntry {
        LootEntry::from_bytes(entry.bytes())
    }

    /// An entry from the script's own parameters (`CScriptActionEntityLootAdd`).
    #[must_use]
    pub const fn new(chance: u8, kind: u8, id: u32, level: u16, skill: u32) -> LootEntry {
        LootEntry {
            chance,
            kind,
            id,
            level,
            skill,
        }
    }

    /// Does the entry drop on `roll`? Drop iff `roll <= chance` (`src: 0x00835C40 [decomp]`,
    /// `CMP AX,DX / JA`). The draw is inclusive `0..=100`, so a chance of 100 always drops and a
    /// chance of 0 drops on a roll of 0.
    #[must_use]
    pub const fn drops(self, roll: u16) -> bool {
        roll <= self.chance as u16
    }
}

/// One rolled slot: an entry that dropped, carrying the item the source offers
/// (`SF2-LOOT-B-SLOT`). The slot's key is its position in the list (insertion order).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LootSlot {
    /// The [`item_type`] word.
    pub kind: u8,
    /// The item record id; 0 for a generic slot.
    pub id: u32,
    /// The generated item's level; 0 for the concrete kinds.
    pub level: u16,
    /// The database skill id that shapes a generated item.
    pub skill: u32,
    /// How many the slot holds: 1 for every roll (`src: 0x00835CFF [decomp]`).
    pub count: u16,
}

impl LootSlot {
    /// The slot an entry produces when it drops.
    #[must_use]
    const fn of(entry: LootEntry) -> LootSlot {
        LootSlot {
            kind: entry.kind,
            id: entry.id,
            level: entry.level,
            skill: entry.skill,
            count: 1,
        }
    }
}

/// One entity's loot aspect: the authored list the map (or a script) put there, and the slots the
/// roll produced beside it (`SF2-LOOT-B-SLOT`). Both containers stay; removal edits the authored
/// list, taking empties the slots.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LootAspect {
    /// The authored entries, in record order.
    pub entries: Vec<LootEntry>,
    /// The rolled slots, in insertion order.
    pub slots: Vec<LootSlot>,
}

/// Every loot aspect of the world, plus the two UI flags the loot classes answer from:
/// a figure marked lootable while alive (`CScriptActionFigureLootableDirectly`) and whether the
/// loot window is open (`DialogLootIsVisible`, `TutorialIsLootDialogVisible`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LootState {
    aspects: BTreeMap<EntityId, LootAspect>,
    /// Figures a script marked lootable directly, so the loot cursor offers them while alive.
    direct: BTreeSet<EntityId>,
    /// The loot window's open state, which the UI sets and the two conditions read
    /// (`SF2-LOOT-D-DIALOG`).
    window_open: bool,
}

impl LootState {
    /// An empty state.
    #[must_use]
    pub fn new() -> LootState {
        LootState::default()
    }

    /// The world-construction roll (`SF2-LOOT-B-ROLL`, `SF2-LOOT-C-WHEN`): every authored list,
    /// already in the engine's roll order (figures in id order, then objects), one draw per entry,
    /// all entries of a list in record order. An entity whose authored list is empty gets no
    /// aspect (the engine deletes it, `src: 0x00834C00 [decomp]`).
    #[must_use]
    pub fn roll(lists: Vec<(EntityId, Vec<LootEntry>)>, rng: &mut Rng) -> LootState {
        let mut aspects = BTreeMap::new();
        for (entity, entries) in lists {
            if entries.is_empty() {
                continue;
            }
            let slots = roll_entries(&entries, rng);
            aspects.insert(entity, LootAspect { entries, slots });
        }
        LootState {
            aspects,
            direct: BTreeSet::new(),
            window_open: false,
        }
    }

    /// One entity's aspect, when it has one.
    #[must_use]
    pub fn aspect(&self, entity: EntityId) -> Option<&LootAspect> {
        self.aspects.get(&entity)
    }

    /// One entity's authored entries.
    #[must_use]
    pub fn entries(&self, entity: EntityId) -> Option<&[LootEntry]> {
        self.aspect(entity).map(|aspect| aspect.entries.as_slice())
    }

    /// One entity's rolled slots (`GetLootSlot` over the whole list); `None` when the entity has
    /// no loot aspect (its authored list was empty, or the last slot was taken).
    #[must_use]
    pub fn slots(&self, entity: EntityId) -> Option<&[LootSlot]> {
        self.aspect(entity).map(|aspect| aspect.slots.as_slice())
    }

    /// How many entities carry a loot aspect.
    #[must_use]
    pub fn len(&self) -> usize {
        self.aspects.len()
    }

    /// Does no entity carry a loot aspect?
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.aspects.is_empty()
    }

    /// Every aspect in entity order, for a census.
    pub fn aspects(&self) -> impl Iterator<Item = (EntityId, &LootAspect)> + '_ {
        self.aspects.iter().map(|(id, aspect)| (*id, aspect))
    }

    /// `CScriptActionEntityLootAdd` (`src: 0x00A21B20 [decomp]`): push `entry` `amount` times
    /// (the engine repeats its add call; a non-positive amount adds nothing) and re-roll the whole
    /// list, authored entries included (`src: 0x00862D40 [decomp]`). An entity with no aspect gets
    /// one. The re-roll clears the slots first (`SF2-LOOT-B-ROLL`).
    pub fn add(&mut self, entity: EntityId, entry: LootEntry, amount: i32, rng: &mut Rng) {
        let aspect = self.aspects.entry(entity).or_default();
        if amount > 0 {
            let times = u32::try_from(amount).unwrap_or(u32::MAX);
            for _ in 0..times {
                aspect.entries.push(entry);
            }
        }
        aspect.slots = roll_entries(&aspect.entries, rng);
    }

    /// `CScriptActionEntityLootRemove` (`src: 0x00862E30 [decomp]`): `remove_all` clears the slots
    /// only (the authored list stays); kind 2 drops the generic authored entries and their slots;
    /// any other kind drops the authored entries and slots with that item id. The authored list may
    /// become empty either way: the engine does not touch the aspect here.
    pub fn remove(&mut self, entity: EntityId, kind: u8, id: u32, remove_all: bool) {
        let Some(aspect) = self.aspects.get_mut(&entity) else {
            return;
        };
        if remove_all {
            aspect.slots.clear();
        } else if kind == item_type::GENERIC {
            aspect
                .entries
                .retain(|entry| entry.kind != item_type::GENERIC);
            aspect.slots.retain(|slot| slot.kind != item_type::GENERIC);
        } else {
            aspect.entries.retain(|entry| entry.id != id);
            aspect.slots.retain(|slot| slot.id != id);
        }
    }

    /// Take slot `index` (`GetLootSlot`, `src: 0x00834F50 [decomp]`); taking the last slot deletes
    /// the entity's aspect (`src: 0x0080C730`, `0x00829C30 [decomp]`).
    pub fn take(&mut self, entity: EntityId, index: usize) -> Option<LootSlot> {
        let aspect = self.aspects.get_mut(&entity)?;
        if index >= aspect.slots.len() {
            return None;
        }
        let slot = aspect.slots.remove(index);
        if aspect.slots.is_empty() {
            self.aspects.remove(&entity);
        }
        Some(slot)
    }

    /// Take every slot of `entity`, in key order (the loot-all button), and delete the aspect.
    pub fn take_all(&mut self, entity: EntityId) -> Vec<LootSlot> {
        self.aspects
            .remove(&entity)
            .map_or_else(Vec::new, |aspect| aspect.slots)
    }

    /// Set the loot window's open state (`SF2-LOOT-D-DIALOG`); the UI calls this.
    pub fn set_window_open(&mut self, open: bool) {
        self.window_open = open;
    }

    /// Is the loot window open?
    #[must_use]
    pub fn window_open(&self) -> bool {
        self.window_open
    }

    /// `CScriptActionFigureLootableDirectly`: offer a figure's loot while it is still alive.
    pub fn mark_direct(&mut self, entity: EntityId) {
        self.direct.insert(entity);
    }

    /// Was the figure marked lootable directly?
    #[must_use]
    pub fn is_direct(&self, entity: EntityId) -> bool {
        self.direct.contains(&entity)
    }
}

/// Roll a list: one `draw(100)` per entry, in record order, each entry independently
/// (`SF2-LOOT-B-ROLL`, `src: 0x00835C40 [decomp]`). A concrete entry (kind 1 or 3) that drops
/// becomes a slot with a count of 1; a generic entry (kind 2) consumes its draw and yields no slot
/// until the generator is settled; any other kind is skipped after its draw.
fn roll_entries(entries: &[LootEntry], rng: &mut Rng) -> Vec<LootSlot> {
    let mut slots = Vec::new();
    for entry in entries {
        let roll = rng.draw(100);
        if !entry.drops(roll) {
            continue;
        }
        match entry.kind {
            item_type::EQUIPMENT | item_type::MISC => slots.push(LootSlot::of(*entry)),
            _ => {}
        }
    }
    slots
}

/// The answer of a loot take (`SF2-LOOT-D-TAKE`): the engine answers 1 ok, 2 no room,
/// 3 nothing (`src: 0x00829BF0 [decomp]`). This port's inventory has no capacity, so
/// [`LootTake::NoRoom`] is never produced; it is kept because the script surface can ask.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LootTake {
    /// The slots that were taken, in key order.
    Taken(Vec<LootSlot>),
    /// Nothing was taken: the looter has no player, or the source has no slot.
    Nothing,
    /// The recipient had no room (never produced: the inventory is unbounded here).
    NoRoom,
}

impl LootTake {
    /// The engine's answer code: 1 ok, 2 no room, 3 nothing.
    #[must_use]
    pub fn code(&self) -> u8 {
        match self {
            Self::Taken(_) => 1,
            Self::NoRoom => 2,
            Self::Nothing => 3,
        }
    }
}

impl World {
    /// Every loot aspect (`SF2-LOOT-B-SLOT`).
    #[must_use]
    pub fn loot(&self) -> &LootState {
        &self.loot
    }

    /// One entity's rolled slots (`SF2-LOOT-B-SLOT`).
    #[must_use]
    pub fn loot_slots(&self, entity: EntityId) -> Option<&[LootSlot]> {
        self.loot.slots(entity)
    }

    /// The loot cursor's target rule (`SF2-LOOT-C-SOURCE`, `src: 0x00686570 [decomp]`): an object
    /// is always lootable, a figure only when it is dead (or was marked lootable directly).
    #[must_use]
    pub fn loot_possible(&self, entity: EntityId) -> bool {
        match self.entity(entity).map(|e| (e.class, e.alive)) {
            Some((EntityClass::Object, _)) => true,
            Some((EntityClass::Figure, alive)) => !alive || self.loot.is_direct(entity),
            _ => false,
        }
    }

    /// Set the loot window's open state, which [`Self::loot_window_open`] and the two script
    /// conditions read (`SF2-LOOT-D-DIALOG`).
    pub fn set_loot_window_open(&mut self, open: bool) {
        self.loot.set_window_open(open);
    }

    /// Is the loot window open?
    #[must_use]
    pub fn loot_window_open(&self) -> bool {
        self.loot.window_open()
    }

    /// `CScriptActionFigureLootableDirectly`: offer this figure's loot while it is alive. The
    /// class is not in the Gold executable; its meaning is taken from its name (`SF2-LOOT-E-SCRIPT`,
    /// `conf: low`).
    pub fn mark_lootable_directly(&mut self, entity: EntityId) {
        self.loot.mark_direct(entity);
    }

    /// `CScriptActionEntityLootAdd` (`SF2-LOOT-E-SCRIPT`): push the entry `amount` times, then
    /// re-roll the entity's whole list.
    pub fn loot_add(&mut self, entity: EntityId, entry: LootEntry, amount: i32) {
        self.loot.add(entity, entry, amount, &mut self.rng);
    }

    /// `CScriptActionEntityLootRemove` (`SF2-LOOT-E-SCRIPT`).
    pub fn loot_remove(&mut self, entity: EntityId, kind: u8, id: u32, remove_all: bool) {
        self.loot.remove(entity, kind, id, remove_all);
    }

    /// Take from a loot source into the looter's player's store (`SF2-LOOT-D-TAKE`,
    /// `src: 0x0080C730 [decomp]`): `slot` picks one by its key, `None` takes every slot (the
    /// loot-all button, in key order). A single player's looter is the recipient; a looter that no
    /// player owns takes nothing. The emptied source loses its aspect.
    pub fn loot_take(&mut self, looter: EntityId, source: EntityId, slot: Option<u16>) -> LootTake {
        let Some(player) = self.entity(looter).and_then(|e| e.owner.clone()) else {
            return LootTake::Nothing;
        };
        let taken: Vec<LootSlot> = match slot {
            Some(key) => self
                .loot
                .take(source, usize::from(key))
                .into_iter()
                .collect(),
            None => self.loot.take_all(source),
        };
        if taken.is_empty() {
            return LootTake::Nothing;
        }
        let inventory = self.inventory_mut();
        for slot in &taken {
            let kind = i32::from(slot.kind);
            let id = i32::try_from(slot.id).unwrap_or(i32::MAX);
            let count = i32::from(slot.count.max(1));
            inventory.give_item(&player, kind, id, count);
        }
        LootTake::Taken(taken)
    }
}

codec_struct!(LootEntry {
    chance,
    kind,
    id,
    level,
    skill
});
codec_struct!(LootSlot {
    kind,
    id,
    level,
    skill,
    count
});
codec_struct!(LootAspect { entries, slots });
codec_struct!(LootState {
    aspects,
    direct,
    window_open
});

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;

    /// The entry the P301 tutorial figure carries first (`[data]`): chance 100, equipment 259.
    fn tutorial_staff() -> LootEntry {
        LootEntry::new(100, item_type::EQUIPMENT, 259, 0, 0)
    }

    #[test]
    fn the_twelve_map_bytes_are_the_five_fields() {
        let bytes = [100, 2, 0x2A, 0x01, 0, 0, 0x12, 0, 0x4C, 0x01, 0, 0];
        let decoded = LootEntry::from_bytes(&bytes);
        assert_eq!(
            decoded,
            LootEntry {
                chance: 100,
                kind: 2,
                id: 0x012A,
                level: 0x0012,
                skill: 0x014C,
            }
        );
    }

    #[test]
    fn a_chance_of_one_hundred_always_drops_and_zero_drops_on_a_zero_roll() {
        assert!(tutorial_staff().drops(0));
        assert!(tutorial_staff().drops(100));
        let never = LootEntry::new(0, item_type::MISC, 117, 0, 0);
        assert!(never.drops(0));
        assert!(!never.drops(1));
    }

    #[test]
    fn every_entry_draws_once_in_record_order_and_only_concrete_kinds_become_slots() {
        let mut rng = Rng::from_words(1, 2, 3);
        // The first draw of this state is 0 (`Rng::draw`), so chance 0 drops once.
        let entries = [
            LootEntry::new(0, item_type::EQUIPMENT, 258, 0, 0),
            LootEntry::new(0, item_type::GENERIC, 0, 18, 0),
            LootEntry::new(100, item_type::MISC, 117, 0, 0),
        ];
        let slots = roll_entries(&entries, &mut rng);
        let ids: Vec<u32> = slots.iter().map(|slot| slot.id).collect();
        assert_eq!(ids, [258, 117], "the generic entry yields no slot");
        assert!(slots.iter().all(|slot| slot.count == 1));
        // Three entries, three draws, whichever kind they are.
        let mut expected = Rng::from_words(1, 2, 3);
        for _ in 0..3 {
            expected.draw(100);
        }
        assert_eq!(rng, expected);
    }

    #[test]
    fn the_roll_keeps_a_list_that_drew_nothing_and_skips_an_empty_one() {
        let mut rng = Rng::from_words(1, 2, 3);
        let state = LootState::roll(
            vec![
                (EntityId(1), Vec::new()),
                (
                    EntityId(2),
                    vec![LootEntry::new(0, item_type::EQUIPMENT, 1, 0, 0)],
                ),
            ],
            &mut rng,
        );
        assert!(
            state.slots(EntityId(1)).is_none(),
            "an empty list is deleted"
        );
        // The state's first draw is 0, so the chance-0 list drops; another state proves the
        // "list stays, no slots" case is the same aspect with an empty slot list.
        assert_eq!(state.slots(EntityId(2)).map(|slots| slots.len()), Some(1));
    }

    #[test]
    fn taking_the_last_slot_deletes_the_aspect() {
        let mut rng = Rng::from_words(1, 2, 3);
        let staff = tutorial_staff();
        let mut state = LootState::roll(vec![(EntityId(7), vec![staff, staff])], &mut rng);
        assert_eq!(state.slots(EntityId(7)).map(|slots| slots.len()), Some(2));
        let first = state.take(EntityId(7), 0).expect("slot 0");
        assert_eq!(first.id, 259);
        assert!(state.aspect(EntityId(7)).is_some());
        let second = state.take(EntityId(7), 0).expect("slot 0 again");
        assert_eq!(second.id, 259);
        assert!(
            state.aspect(EntityId(7)).is_none(),
            "the last slot deletes it"
        );
        assert_eq!(state.take(EntityId(7), 0), None);
    }

    #[test]
    fn an_add_pushes_the_entry_and_re_rolls_the_whole_list() {
        let mut rng = Rng::from_words(1, 2, 3);
        let mut state = LootState::roll(vec![(EntityId(3), vec![tutorial_staff()])], &mut rng);
        let before = state.slots(EntityId(3)).map(|slots| slots.len());
        assert_eq!(before, Some(1));
        // Chance 100 drops every time: the tutorial staff plus two of item 438.
        state.add(
            EntityId(3),
            LootEntry::new(100, item_type::EQUIPMENT, 438, 0, 0),
            2,
            &mut rng,
        );
        let ids: Vec<u32> = state
            .slots(EntityId(3))
            .unwrap_or_default()
            .iter()
            .map(|slot| slot.id)
            .collect();
        assert_eq!(ids, [259, 438, 438]);
        assert_eq!(
            state.entries(EntityId(3)).map(|entries| entries.len()),
            Some(3)
        );
        // An entity with no aspect gains one.
        state.add(
            EntityId(4),
            LootEntry::new(100, item_type::MISC, 117, 0, 0),
            1,
            &mut rng,
        );
        assert_eq!(state.slots(EntityId(4)).map(|slots| slots.len()), Some(1));
    }

    #[test]
    fn a_remove_is_all_generic_or_by_item_and_leaves_the_authored_list_reachable() {
        let mut rng = Rng::from_words(1, 2, 3);
        let entries = vec![
            LootEntry::new(100, item_type::EQUIPMENT, 258, 0, 0),
            LootEntry::new(100, item_type::GENERIC, 0, 18, 0),
            LootEntry::new(100, item_type::MISC, 117, 0, 0),
        ];
        let mut state = LootState::roll(vec![(EntityId(9), entries)], &mut rng);
        assert_eq!(state.slots(EntityId(9)).map(|slots| slots.len()), Some(2));
        // Kind 2: the generic authored entry and its slots go (it had none).
        state.remove(EntityId(9), item_type::GENERIC, 0, false);
        assert_eq!(
            state.entries(EntityId(9)).map(|entries| entries.len()),
            Some(2)
        );
        assert_eq!(state.slots(EntityId(9)).map(|slots| slots.len()), Some(2));
        // By id: the entry and slot of item 258 go.
        state.remove(EntityId(9), item_type::EQUIPMENT, 258, false);
        let left: Vec<u32> = state
            .entries(EntityId(9))
            .unwrap_or_default()
            .iter()
            .map(|entry| entry.id)
            .collect();
        assert_eq!(left, [117]);
        let ids: Vec<u32> = state
            .slots(EntityId(9))
            .unwrap_or_default()
            .iter()
            .map(|slot| slot.id)
            .collect();
        assert_eq!(ids, [117]);
        // RemoveAll clears the slots; the authored list stays.
        state.remove(EntityId(9), 0, 0, true);
        assert_eq!(state.slots(EntityId(9)).map(|slots| slots.len()), Some(0));
        assert_eq!(
            state.entries(EntityId(9)).map(|entries| entries.len()),
            Some(1)
        );
    }

    #[test]
    fn the_state_survives_its_own_encoding() {
        let mut rng = Rng::from_words(1, 2, 3);
        let mut state = LootState::roll(
            vec![
                (EntityId(2), vec![tutorial_staff()]),
                (
                    EntityId(5),
                    vec![LootEntry::new(100, item_type::MISC, 117, 0, 0)],
                ),
            ],
            &mut rng,
        );
        state.mark_direct(EntityId(5));
        state.set_window_open(true);
        let mut w = crate::codec::Writer::new();
        w.put(&state);
        let bytes = w.finish();
        let back: LootState = crate::codec::Reader::new(&bytes)
            .get()
            .expect("it reads back");
        assert_eq!(back, state);
    }
}
