// SPDX-License-Identifier: GPL-3.0-or-later
//! The loot classes' handlers (`SF2-LOOT-E-SCRIPT`): `EntityLootAdd`, `EntityLootRemove`,
//! `FigureLootableDirectly`, and the two dialog-visibility conditions
//! (`DialogLootIsVisible`, `TutorialIsLootDialogVisible`, `SF2-LOOT-D-DIALOG`).
//!
//! The parameter lists are the GDS definitions'
//! (`gds\gds\definitions\gdsactionshealthmanaitemsmoneyresourcesxp.lua:320-440`):
//! `EntityLootAdd(Tag, DropChance, ItemType, ItemId, Amount, Level, Skill)` and
//! `EntityLootRemove(Tag, ItemType, ItemId, RemoveAll)`. The add pushes its entry `Amount` times
//! and re-rolls the entity's whole list (`src: 0x00A21B20`, `0x00862D40 [decomp]`); the remove
//! clears the slots, the generic entries or the entries and slots of one item id
//! (`src: 0x00862E30 [decomp]`).
//!
//! `CScriptActionFigureLootableDirectly` is a name in this crate's class list only - the Gold
//! executable has neither the string nor its RTTI descriptor - so what it does is taken from its
//! name: mark the figure lootable while it is alive (`conf: low`, `SF2-LOOT-E-SCRIPT`).
//!
//! The two conditions are pure UI state: the loot window's open flag, which the UI sets through
//! `World::set_loot_window_open` (`SF2-LOOT-D-DIALOG`).

use sf2_game::loot::DEFAULT_CHANCE;
use sf2_game::{EntityId, LootEntry};

use super::GameWorld;
use crate::arg::Arg;

impl GameWorld {
    /// `CScriptActionEntityLootAdd`: push the entry `Amount` times and re-roll the list.
    pub(super) fn loot_add(&mut self, args: &[Arg]) {
        let Some(tag) = args.first().and_then(Arg::as_str) else {
            return;
        };
        let Some(entity) = self.loot_source(tag) else {
            return;
        };
        let chance = chance(args.get(1));
        let kind = byte(args.get(2), 1);
        let id = word(args.get(3));
        let amount = args.get(4).and_then(Arg::as_int).unwrap_or(1);
        let level = level(args.get(5));
        let skill = word(args.get(6));
        self.world.loot_add(
            entity,
            LootEntry::new(chance, kind, id, level, skill),
            amount,
        );
    }

    /// `CScriptActionEntityLootRemove`: `RemoveAll` clears the slots; otherwise the generic
    /// entries (type 2) or the entries and slots of `ItemId` go.
    pub(super) fn loot_remove(&mut self, args: &[Arg]) {
        let Some(tag) = args.first().and_then(Arg::as_str) else {
            return;
        };
        let Some(entity) = self.loot_source(tag) else {
            return;
        };
        let kind = byte(args.get(1), 1);
        let id = word(args.get(2));
        let remove_all = args.get(3).and_then(Arg::as_int).unwrap_or(0) != 0;
        self.world.loot_remove(entity, kind, id, remove_all);
    }

    /// `CScriptActionFigureLootableDirectly`: offer the figure's loot while it is alive.
    pub(super) fn lootable_directly(&mut self, args: &[Arg]) {
        let Some(tag) = args.first().and_then(Arg::as_str) else {
            return;
        };
        if let Some(entity) = self.loot_source(tag) {
            self.world.mark_lootable_directly(entity);
        }
    }

    /// `CScriptConditionDialogLootIsVisible` / `CScriptConditionTutorialIsLootDialogVisible`:
    /// the loot window's open state.
    pub(super) fn loot_dialog_visible(&mut self) -> bool {
        self.world.loot_window_open()
    }

    /// The entity an `Entity...` loot class means by its tag: the first carrier in load order,
    /// dead ones included (a dead figure is the loot source, `SF2-LOOT-C-SOURCE`).
    fn loot_source(&self, tag: &str) -> Option<EntityId> {
        self.world.entities_tagged(tag).next().map(|e| e.id)
    }
}

/// `DropChance`: a percentage, clamped to the definition's 0..=100 (`ktDropChanceParam`), with
/// its default of 100 when the script leaves it out.
fn chance(arg: Option<&Arg>) -> u8 {
    match arg.and_then(Arg::as_int) {
        Some(value) => {
            u8::try_from(value.clamp(0, i32::from(DEFAULT_CHANCE))).unwrap_or(DEFAULT_CHANCE)
        }
        None => DEFAULT_CHANCE,
    }
}

/// A `u8` word (`ItemType`), with a default for a missing argument.
fn byte(arg: Option<&Arg>, default: u8) -> u8 {
    arg.and_then(Arg::as_int)
        .and_then(|value| u8::try_from(value).ok())
        .unwrap_or(default)
}

/// A `u32` word (`ItemId`, `Skill`); a negative script value is not an id and becomes 0.
fn word(arg: Option<&Arg>) -> u32 {
    arg.and_then(Arg::as_int)
        .and_then(|value| u32::try_from(value).ok())
        .unwrap_or(0)
}

/// The generated item's level (`Level`, a `u16`).
fn level(arg: Option<&Arg>) -> u16 {
    arg.and_then(Arg::as_int)
        .and_then(|value| u16::try_from(value).ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    #[test]
    fn the_parameters_keep_their_definition_defaults_and_ranges() {
        assert_eq!(chance(None), 100);
        assert_eq!(chance(Some(&Arg::Int(250))), 100);
        assert_eq!(chance(Some(&Arg::Int(-1))), 0);
        assert_eq!(chance(Some(&Arg::Int(23))), 23);
        assert_eq!(byte(None, 1), 1);
        assert_eq!(byte(Some(&Arg::Int(3)), 1), 3);
        assert_eq!(byte(Some(&Arg::Int(300)), 1), 1);
        assert_eq!(word(None), 0);
        assert_eq!(word(Some(&Arg::Int(259))), 259);
        assert_eq!(word(Some(&Arg::Int(-4))), 0);
        assert_eq!(level(None), 0);
        assert_eq!(level(Some(&Arg::Int(18))), 18);
        assert_eq!(level(Some(&Arg::Int(-4))), 0);
    }
}
