// SPDX-License-Identifier: GPL-3.0-or-later
//! The quest book: one state word per player and quest (`SF2-SCRIPT-CMD-QUESTSTATE`).
//!
//! `CScriptActionSetQuestState(player, quest, state, override)` writes a state word and
//! `CScriptConditionQuestState(player, quest, state)` compares it. The store is per player
//! because GDS names the player on both sides (`QuestSetActive{Player = "pl_Human1", ...}`,
//! `QuestIsSolved{Player = "pl_Human1", ...}`, `GdsConditionsQuestState.lua`,
//! `GdsMapQuestSystem.lua`); a quest is known to a player once it is active, solved or
//! unsolvable and unknown while no state was ever written (the condition's own description
//! "entweder: active ODER solved ODER unsolvable" and the `kiQuestStateKnown` constant, which is
//! the query value 99 and never a stored state).
//!
//! The words are GDS's `tEnums.kiQuestState*` (`GdsparamsEnums.lua`): active 1, solved 2,
//! unsolvable 3, known 99. The quest itself is a chunk-`9025` record - an id, a name and the
//! script tag the action passes (`SF2-DB`, "9025 is a quest") - and the world keys the store by
//! that tag, because it does not hold the database records yet.
//!
//! Two things the store deliberately does not decide, because the shipped data does not:
//! `QuestSetInactive` passes the *unsolvable* constant (3) with the plain override, so an
//! "inactive" quest and an unsolvable one carry the same word; and the `override` argument
//! (0 plain, 1 "reactivate", `ktQuestOverrideConstant`/`ktQuestOverrideReActivateConstant`) is
//! recorded with the state and applied by nobody (`SF2-SCRIPT-OPEN`).

use std::collections::BTreeMap;

/// A stored quest state. The query value "known" (99) is not one: it asks whether any state is
/// there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum QuestState {
    /// `kiQuestStateActive`, 1.
    Active,
    /// `kiQuestStateSolved`, 2.
    Solved,
    /// `kiQuestStateUnsolvable`, 3.
    Unsolvable,
}

impl QuestState {
    /// `tEnums.kiQuestStateActive` (`GdsparamsEnums.lua`).
    pub const ACTIVE: i32 = 1;
    /// `tEnums.kiQuestStateSolved`.
    pub const SOLVED: i32 = 2;
    /// `tEnums.kiQuestStateUnsolvable`.
    pub const UNSOLVABLE: i32 = 3;
    /// `tEnums.kiQuestStateKnown`: the condition's "is the quest known" query, never a stored
    /// word.
    pub const KNOWN_QUERY: i32 = 99;

    /// The state a stored word names, when it names one (1..3).
    #[must_use]
    pub fn from_word(word: i32) -> Option<QuestState> {
        match word {
            Self::ACTIVE => Some(QuestState::Active),
            Self::SOLVED => Some(QuestState::Solved),
            Self::UNSOLVABLE => Some(QuestState::Unsolvable),
            _ => None,
        }
    }

    /// The word GDS stores for this state.
    #[must_use]
    pub fn word(self) -> i32 {
        match self {
            QuestState::Active => Self::ACTIVE,
            QuestState::Solved => Self::SOLVED,
            QuestState::Unsolvable => Self::UNSOLVABLE,
        }
    }
}

/// What one `SetQuestState` wrote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuestEntry {
    /// The state word GDS passed.
    pub state: QuestState,
    /// The `Override` argument: 0 for a plain set, 1 for `QuestSetActiveAgain`'s reactivation.
    /// Recorded, not applied (`SF2-SCRIPT-OPEN`).
    pub reactivate: bool,
}

/// Every player's quest book. Ordered by `(player, quest tag)`, so iteration is deterministic.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuestLog {
    entries: BTreeMap<(String, String), QuestEntry>,
}

impl QuestLog {
    /// An empty book.
    #[must_use]
    pub fn new() -> QuestLog {
        QuestLog::default()
    }

    /// `CScriptActionSetQuestState`: write `state` for `quest` in `player`'s book. A word that is
    /// no state (0, or the query 99) writes nothing and returns `false`; the override word is
    /// kept as a flag beside the state. Re-writing a quest replaces its entry.
    pub fn set(&mut self, player: &str, quest: &str, state: i32, reactivate: bool) -> bool {
        let Some(state) = QuestState::from_word(state) else {
            return false;
        };
        self.entries.insert(
            (player.to_string(), quest.to_string()),
            QuestEntry { state, reactivate },
        );
        true
    }

    /// Replace `player`'s whole book (the data that travels with the player,
    /// `SF2-WORLD-TRAVEL`).
    pub fn replace_player(&mut self, player: &str, quests: &[(String, QuestEntry)]) {
        self.entries.retain(|(owner, _), _| owner != player);
        for (quest, entry) in quests {
            self.entries
                .insert((player.to_string(), quest.clone()), *entry);
        }
    }

    /// The entry `player`'s book holds for `quest`.
    #[must_use]
    pub fn get(&self, player: &str, quest: &str) -> Option<QuestEntry> {
        self.entries
            .get(&(player.to_string(), quest.to_string()))
            .copied()
    }

    /// The stored state, without the override flag.
    #[must_use]
    pub fn state(&self, player: &str, quest: &str) -> Option<QuestState> {
        self.get(player, quest).map(|entry| entry.state)
    }

    /// Is `quest` known to `player` - active, solved or unsolvable
    /// (`CScriptConditionQuestState`, the `kiQuestStateKnown` query)?
    #[must_use]
    pub fn is_known(&self, player: &str, quest: &str) -> bool {
        self.state(player, quest).is_some()
    }

    /// `CScriptConditionQuestState(player, quest, state)`: an exact state compares equal, the
    /// query value 99 asks [`QuestLog::is_known`], and any other word is false.
    #[must_use]
    pub fn matches(&self, player: &str, quest: &str, state: i32) -> bool {
        if state == QuestState::KNOWN_QUERY {
            return self.is_known(player, quest);
        }
        match QuestState::from_word(state) {
            Some(wanted) => self.state(player, quest) == Some(wanted),
            None => false,
        }
    }

    /// How many quest states the book holds, every player together.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Is no quest known to anyone?
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Every entry in `(player, quest)` order.
    pub fn entries(&self) -> impl Iterator<Item = (&str, &str, QuestEntry)> + '_ {
        self.entries
            .iter()
            .map(|((player, quest), entry)| (player.as_str(), quest.as_str(), *entry))
    }
}

// The save format's encodings (`SF2-SAVE-CODEC`).
crate::codec::codec_enum!(QuestState { 0 => Active {}, 1 => Solved {}, 2 => Unsolvable {} });
crate::codec::codec_struct!(QuestEntry { state, reactivate });
crate::codec::codec_struct!(QuestLog { entries });

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_state_word_round_trips_and_no_other_word_is_a_state() {
        for state in [
            QuestState::Active,
            QuestState::Solved,
            QuestState::Unsolvable,
        ] {
            assert_eq!(QuestState::from_word(state.word()), Some(state));
        }
        assert_eq!(QuestState::from_word(0), None);
        assert_eq!(QuestState::from_word(4), None);
        assert_eq!(QuestState::from_word(QuestState::KNOWN_QUERY), None);
    }

    #[test]
    fn a_quest_is_known_only_after_a_state_was_written() {
        let mut log = QuestLog::new();
        assert!(!log.is_known("pl_Human", "Prolog"));
        assert!(!log.matches("pl_Human", "Prolog", QuestState::KNOWN_QUERY));
        assert!(log.set("pl_Human", "Prolog", QuestState::ACTIVE, false));
        assert!(log.is_known("pl_Human", "Prolog"));
        assert!(log.matches("pl_Human", "Prolog", QuestState::KNOWN_QUERY));
        assert!(log.matches("pl_Human", "Prolog", QuestState::ACTIVE));
        assert!(!log.matches("pl_Human", "Prolog", QuestState::SOLVED));
        assert_eq!(log.len(), 1);
    }

    #[test]
    fn the_state_is_per_player_and_a_rewrite_replaces_it() {
        let mut log = QuestLog::new();
        assert!(log.set("pl_Human", "Prolog", QuestState::ACTIVE, false));
        assert!(log.set("pl_Human", "Prolog", QuestState::SOLVED, false));
        assert_eq!(log.state("pl_Human", "Prolog"), Some(QuestState::Solved));
        assert!(
            !log.is_known("pl_Untote", "Prolog"),
            "another player's book"
        );
        assert!(!log.set("pl_Human", "Prolog", 0, false), "0 is no state");
        assert_eq!(log.state("pl_Human", "Prolog"), Some(QuestState::Solved));
    }

    #[test]
    fn the_override_word_is_kept_beside_the_state() {
        let mut log = QuestLog::new();
        assert!(log.set("pl_Human", "x", QuestState::ACTIVE, true));
        assert_eq!(
            log.get("pl_Human", "x"),
            Some(QuestEntry {
                state: QuestState::Active,
                reactivate: true
            })
        );
    }
}
