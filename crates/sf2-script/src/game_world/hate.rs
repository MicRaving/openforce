// SPDX-License-Identifier: GPL-3.0-or-later
//! A figure's hate (`SF2-SCRIPT-CMD-HATE`): `FigureHateClear` empties it and `FigureHasHate` asks
//! whether an enemy has hurt the figure.
//!
//! `FigureHateClear{Tag}` builds `CScriptActionClearAllHate(string tag)` (definition
//! `gdsactionsai.lua`, bind site `0x009B29F5 [surface]`); Execute `0x00A21370 [decomp]` passes the
//! tag string to
//! `0x00862670 [decomp]`, which resolves the first entity carrying the tag, empties its hate table
//! (`0x0086F600` on the table at the entity's combat aspect `+8`) and tells the AI so the fight or
//! chase stops (`0x0086EAC0`). `FigureHasHate{Tag}` builds `CScriptConditionScriptTagHasHate`; its
//! Evaluate `0x00A0AC60 [decomp]` walks the entities carrying the tag and reads each one's hate
//! table (`0x0086F940` returns the first non-zero entry), so **any** carrier with hate makes the
//! condition true.
//!
//! This world does not keep the engine's damage table; it keeps the target a figure chose or was
//! given (`SF2-WORLD-AGGRO`), and that memory is what the two classes read here.

use crate::arg::Arg;

use super::GameWorld;

impl GameWorld {
    /// `FigureHateClear{Tag}` (`CScriptActionClearAllHate`, Execute `0x00A21370` → `0x00862670
    /// [decomp]`): the first entity carrying the tag forgets every target and its fight or chase
    /// ends. An unknown tag, or a carrier that is not a living figure, changes nothing.
    pub(crate) fn clear_hate(&mut self, args: &[Arg]) {
        let Some(tag) = args.first().and_then(Arg::as_str) else {
            return;
        };
        if let Some(entity) = self.world.first_tagged(tag) {
            self.world.clear_hate(entity);
        }
    }

    /// `FigureHasHate{Tag}` (`CScriptConditionScriptTagHasHate`, Evaluate `0x00A0AC60 [decomp]`):
    /// true when any entity carrying the tag remembers a target. An unknown tag has nothing to
    /// ask, so the condition reads false.
    pub(crate) fn has_hate(&self, args: &[Arg]) -> bool {
        let Some(tag) = args.first().and_then(Arg::as_str) else {
            return false;
        };
        self.world
            .entities_tagged(tag)
            .any(|entity| self.world.has_hate(entity.id))
    }
}
