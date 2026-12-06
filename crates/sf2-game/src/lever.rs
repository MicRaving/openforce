// SPDX-License-Identifier: GPL-3.0-or-later
//! Object levers: the enabled switch and the state word the scripts drive
//! (`SF2-SCRIPT-CMD-PORTALENABLE`'s neighbour in `GdsActionsFx.lua`).
//!
//! A lever is an **object** (the evaluate walks entities whose class word is 3 and reads the
//! object's lever aspect, `src: 0x00A127E0 [decomp]`). Two independent words are kept per lever
//! tag:
//!
//! - `CScriptActionLeverEnable(tag, value)`: `LeverSetEnabled` passes 1 and `LeverSetDisabled` 0;
//!   a non-zero value enables, zero disables (`src: 0x00A20720 [decomp]`, `0x00863780`, which
//!   branches on the value and calls the enable or the disable entry).
//! - `CScriptActionLeverSwitchState(tag, value)`: `LeverSetOn`/`LeverSetOff` pass the lever state
//!   word — `ktLeverOnConstant` 1, `ktLeverOffConstant` 0 (`GdsparamsMisc.lua`); the execute
//!   stores it as the lever aspect's state (`src: 0x00A20760 [decomp]`, `0x008637C0`).
//!
//! `CScriptConditionLeverState(tag, value)` asks the **state word** only, so `GateIsOpen` (which
//! passes the off constant) is "state == 0" (`src: 0x00A127E0 [decomp]` compares the aspect's
//! word at +0x20 with the condition's argument). A lever no script touched has no entry, which
//! reads as the condition's false; whether a placed lever starts enabled or on is **open**
//! (`SF2-SCRIPT-OPEN`).

use std::collections::BTreeMap;

/// The lever store (`SF2-SCRIPT-WORLD-OPEN`: the flags are recorded, nothing moves a gate yet).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Levers {
    enabled: BTreeMap<String, bool>,
    state: BTreeMap<String, i32>,
}

impl Levers {
    /// `LeverSetEnabled` / `LeverSetDisabled`.
    pub fn set_enabled(&mut self, tag: &str, enabled: bool) {
        self.enabled.insert(tag.to_owned(), enabled);
    }

    /// `LeverSetOn` / `LeverSetOff`.
    pub fn set_state(&mut self, tag: &str, state: i32) {
        self.state.insert(tag.to_owned(), state);
    }

    /// The last enabled word of a lever, `None` until a script says (a placed lever's start is
    /// open, `SF2-SCRIPT-OPEN`).
    #[must_use]
    pub fn enabled(&self, tag: &str) -> Option<bool> {
        self.enabled.get(tag).copied()
    }

    /// The last state word of a lever.
    #[must_use]
    pub fn state(&self, tag: &str) -> Option<i32> {
        self.state.get(tag).copied()
    }

    /// The state words, in tag order, for the world's hash.
    pub fn states(&self) -> impl Iterator<Item = (&str, i32)> {
        self.state.iter().map(|(tag, state)| (tag.as_str(), *state))
    }

    /// The enabled words, in tag order, for the world's hash.
    pub fn switches(&self) -> impl Iterator<Item = (&str, bool)> {
        self.enabled
            .iter()
            .map(|(tag, enabled)| (tag.as_str(), *enabled))
    }
}

// The save format's encodings (`SF2-SAVE-CODEC`).
crate::codec::codec_struct!(Levers { enabled, state });

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_two_words_are_independent_and_start_unset() {
        let mut levers = Levers::default();
        assert_eq!(levers.state("Gate3"), None);
        assert_eq!(levers.enabled("Gate3"), None);
        levers.set_enabled("Gate3", false);
        levers.set_state("Gate3", 0);
        assert_eq!(levers.enabled("Gate3"), Some(false));
        assert_eq!(levers.state("Gate3"), Some(0));
        levers.set_state("Gate3", 1);
        assert_eq!(levers.state("Gate3"), Some(1));
    }
}
