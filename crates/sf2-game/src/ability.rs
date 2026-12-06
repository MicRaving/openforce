// SPDX-License-Identifier: GPL-3.0-or-later
//! Abilities a script adds to or removes from a figure (`GdsActionsAi.lua`).
//!
//! `CScriptActionEntityAbilityAdd(tag, abilityId)` and `CScriptActionEntityAbilityRemove(tag,
//! abilityId)` are the engine's two calls at `0x00862AC0` and `0x00862B50`
//! (`src: 0x00A20B50/0x00A20B70 [decomp]`); the id is a chunk-`9038` ability record
//! (`SF2-DB-FIELD-9038`). The GDS records are `FigureAbilityAdd{Tag, AbilityId}` and
//! `FigureAbilityRemove{Tag, AbilityId}` (`sFunction` in `GdsActionsAi.lua`).
//!
//! The world records the grant per tag because it has no ability list on a figure yet: the stats
//! carry the **hooks** an ability contributes (`FigureStats::grant_ability`, `SF2-RULES-A-HOOKS`),
//! not the ids, and the ability table is not mounted at load. A later lane applies the list.

use std::collections::{BTreeMap, BTreeSet};

/// The ability grants, per script tag.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Abilities {
    grants: BTreeMap<String, BTreeSet<u32>>,
}

impl Abilities {
    /// `FigureAbilityAdd{Tag, AbilityId}`: the tag has the ability from now on.
    pub fn add(&mut self, tag: &str, ability: u32) {
        self.grants
            .entry(tag.to_owned())
            .or_default()
            .insert(ability);
    }

    /// `FigureAbilityRemove{Tag, AbilityId}`: the tag no longer has it. `false` when it did not.
    pub fn remove(&mut self, tag: &str, ability: u32) -> bool {
        self.grants
            .get_mut(tag)
            .is_some_and(|set| set.remove(&ability))
    }

    /// Every ability the tag has, in id order.
    #[must_use]
    pub fn of(&self, tag: &str) -> Option<&BTreeSet<u32>> {
        self.grants.get(tag)
    }

    /// All grants, in tag order, for the world's hash.
    pub fn grants(&self) -> impl Iterator<Item = (&str, &BTreeSet<u32>)> {
        self.grants.iter().map(|(tag, set)| (tag.as_str(), set))
    }
}

// The save format's encodings (`SF2-SAVE-CODEC`).
crate::codec::codec_struct!(Abilities { grants });

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_grant_is_a_set_and_removal_needs_a_grant() {
        let mut abilities = Abilities::default();
        assert!(abilities.of("Pala1").is_none());
        abilities.add("Pala1", 94);
        abilities.add("Pala1", 94);
        abilities.add("Pala1", 91);
        assert_eq!(
            abilities
                .of("Pala1")
                .map(|set| set.iter().copied().collect::<Vec<_>>()),
            Some(vec![91, 94])
        );
        assert!(abilities.remove("Pala1", 94));
        assert!(!abilities.remove("Pala1", 94), "already gone");
        assert!(!abilities.remove("nobody", 94), "never granted");
    }
}
