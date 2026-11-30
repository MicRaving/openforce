// SPDX-License-Identifier: GPL-3.0-or-later
//! What a quest begin or solve does to the related quests (QUEST-01-4).
//!
//! The quest table (GameData chunk 2061) nests quests: a row's `ParentQuestID` names the quest it
//! is a step of. The engine's quest-book server applies a `QuestBegin` (message 0x1F7C, handler
//! 0x0062C500) and a `QuestSolve` (0x1F7D, 0x0062C660) to the named quest and then to its
//! relatives; [`QuestTree::begin`] and [`QuestTree::solve`] state those rules over [`Vars`].

use std::collections::BTreeMap;

use crate::vars::{quest_state, Vars};

/// Parent and children of every quest of the table.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QuestTree {
    parent: BTreeMap<u32, u32>,
    /// Children in the order the book lists them: ascending quest id (QUEST-01-3).
    children: BTreeMap<u32, Vec<u32>>,
}

impl QuestTree {
    /// The tree from `(quest, parent)` pairs (parent 0: a top-level quest).
    pub fn from_pairs(pairs: impl IntoIterator<Item = (u32, u32)>) -> QuestTree {
        let mut tree = QuestTree::default();
        for (quest, parent) in pairs {
            tree.parent.insert(quest, parent);
            if parent != 0 {
                tree.children.entry(parent).or_default().push(quest);
            }
        }
        for list in tree.children.values_mut() {
            list.sort_unstable();
            list.dedup();
        }
        tree
    }

    /// The quest table of a GameData database (chunk 2061); empty when the chunk is missing.
    pub fn from_database(db: &sf_data::Database) -> QuestTree {
        let Some(table) = db.table(2061) else {
            return QuestTree::default();
        };
        QuestTree::from_pairs(
            table
                .iter()
                .filter_map(|r| Some((r.u32("QuestID")?, r.u32("ParentQuestID").unwrap_or(0)))),
        )
    }

    pub fn is_empty(&self) -> bool {
        self.parent.is_empty()
    }

    /// Whether the table has a row for `quest`.
    pub fn knows(&self, quest: u32) -> bool {
        self.parent.contains_key(&quest)
    }

    pub fn parent(&self, quest: u32) -> Option<u32> {
        self.parent.get(&quest).copied().filter(|&p| p != 0)
    }

    pub fn children(&self, quest: u32) -> &[u32] {
        self.children.get(&quest).map_or(&[], Vec::as_slice)
    }

    /// `QuestBegin{QuestId, SubQuestActivate}` (0x0062C500): the quest becomes Active; then the
    /// descent (0x00631670) walks **every** step of it (up to 100): with `sub_activate` set the
    /// first step becomes Active and every other step Unknown, without it all steps become
    /// Unknown; each step's own steps follow by the same rule. The set-state call
    /// (0x00650FD0) always reports success, so a step that already has the state it would be
    /// written does not end the descent. A table whose steps loop back on themselves would never
    /// end; the descent does not enter a quest it has already visited. Then the parents become
    /// Active, going up while a parent is Unknown or Solved (0x006315F0). Without a table row
    /// only the quest changes. (GDS-L, SCRIPT-01-76: the retry's `QuestBegin{15}` takes the
    /// other steps 16 and 17 out of Active - the first-step-only reading kept 16 Active.)
    pub fn begin(&self, vars: &mut Vars, quest: u32, sub_activate: bool) {
        vars.set_quest(quest, quest_state::ACTIVE);
        let mut visited = std::collections::BTreeSet::new();
        visited.insert(quest);
        self.descend(vars, quest, sub_activate, &mut visited);
        let mut at = quest;
        while let Some(parent) = self.parent(at) {
            let state = vars.quest(parent);
            if state != quest_state::UNKNOWN && state != quest_state::SOLVED {
                break;
            }
            vars.set_quest(parent, quest_state::ACTIVE);
            at = parent;
        }
    }

    /// The step walk of [`QuestTree::begin`] (0x00631670).
    fn descend(
        &self,
        vars: &mut Vars,
        at: u32,
        sub_activate: bool,
        visited: &mut std::collections::BTreeSet<u32>,
    ) {
        for (i, &child) in self.children(at).iter().take(100).enumerate() {
            let state = if sub_activate && i == 0 {
                quest_state::ACTIVE
            } else {
                quest_state::UNKNOWN
            };
            vars.set_quest(child, state);
            if visited.insert(child) {
                self.descend(vars, child, sub_activate, visited);
            }
        }
    }
    /// `QuestSolve{QuestId, ActivateNextQuest}` (0x0062C660): the quest becomes Solved (its
    /// solved counter counts up); when that changed something, `activate_next` is set and the quest
    /// is a step, the step that follows it among its parent's steps becomes Active. The parents
    /// are not touched. The engine ignores a quest the table does not have; without a table at
    /// all only the quest changes.
    pub fn solve(&self, vars: &mut Vars, quest: u32, activate_next: bool) {
        if !self.is_empty() && !self.knows(quest) {
            return;
        }
        let changed = vars.quest(quest) != quest_state::SOLVED;
        vars.set_quest(quest, quest_state::SOLVED);
        if !(changed && activate_next) {
            return;
        }
        let Some(parent) = self.parent(quest) else {
            return;
        };
        let steps = self.children(parent);
        if let Some(next) = steps
            .iter()
            .position(|&q| q == quest)
            .and_then(|i| steps.get(i + 1))
        {
            vars.set_quest(*next, quest_state::ACTIVE);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    /// 41 "From the Deep" -> 42 -> 44, and 42's sibling 43.
    fn tree() -> QuestTree {
        QuestTree::from_pairs([(41, 0), (42, 41), (43, 41), (44, 42), (45, 42)])
    }

    #[test]
    fn begin_activates_the_first_step_chain_and_the_parents() {
        let t = tree();
        let mut v = Vars::default();
        t.begin(&mut v, 41, true);
        assert_eq!(
            (v.quest(41), v.quest(42), v.quest(44)),
            (
                quest_state::ACTIVE,
                quest_state::ACTIVE,
                quest_state::ACTIVE
            )
        );
        // Only the first step of each level.
        assert_eq!((v.quest(43), v.quest(45)), (0, 0));

        let mut v = Vars::default();
        v.set_quest(41, quest_state::SOLVED);
        t.begin(&mut v, 44, false);
        assert_eq!(v.quest(44), quest_state::ACTIVE);
        assert_eq!(v.quest(42), quest_state::ACTIVE);
        assert_eq!(v.quest(41), quest_state::ACTIVE);
    }

    /// The descent does not stop at a step that already has the state it would be written: the
    /// engine's set-state call always reports success (QUEST-01-4, 0x00631670 / 0x00650FD0).
    #[test]
    fn begin_descends_past_a_step_that_already_has_the_state() {
        let t = tree();
        // A middle link is already Active; the deeper link is not, and is written anyway.
        let mut v = Vars::default();
        v.set_quest(42, quest_state::ACTIVE);
        t.begin(&mut v, 41, true);
        assert_eq!(v.quest(44), quest_state::ACTIVE);
        assert_eq!(v.quest(45), 0);

        // The same downwards: 42 is already Unknown, 44 follows it down anyway.
        let mut v = Vars::default();
        v.set_quest(42, quest_state::UNKNOWN);
        v.set_quest(44, quest_state::ACTIVE);
        t.begin(&mut v, 41, false);
        assert_eq!((v.quest(42), v.quest(44)), (0, 0));
    }

    /// A table whose first steps are each other's parent would make the unguarded descent run
    /// forever; it stops at the first quest it has already visited.
    #[test]
    fn a_cyclic_step_chain_ends() {
        let t = QuestTree::from_pairs([(1, 2), (2, 1)]);
        let mut v = Vars::default();
        t.begin(&mut v, 1, true);
        assert_eq!(
            (v.quest(1), v.quest(2)),
            (quest_state::ACTIVE, quest_state::ACTIVE)
        );
    }

    #[test]
    fn begin_without_sub_activate_resets_the_first_step() {
        let t = tree();
        let mut v = Vars::default();
        v.set_quest(42, quest_state::ACTIVE);
        v.set_quest(44, quest_state::SOLVED);
        t.begin(&mut v, 41, false);
        assert_eq!((v.quest(42), v.quest(44)), (0, 0));
        // A known parent is left as it is.
        let mut v = Vars::default();
        v.set_quest(41, quest_state::KNOWN);
        t.begin(&mut v, 42, false);
        assert_eq!(v.quest(41), quest_state::KNOWN);
    }

    /// `QuestBegin` writes Active over whatever the quest held, a Solved state included: the
    /// handler 0x0062C500's set-state call (vtable +0x23c -> 0x00650FD0) stores the state word
    /// with no test of the old one and returns 1; only the solve counter (record +0x1a) is gated
    /// by the call's last argument, which `QuestBegin` passes as 0 (SCRIPT-01-63).
    /// GDS-L (SCRIPT-01-76): the retry's `QuestBegin{15}` takes the other steps of quest 15 out
    /// of Active - the descent (0x00631670) writes Unknown to every step but the first one a
    /// `SubQuestActivate` begin activates.
    #[test]
    fn begin_sets_the_other_steps_unknown() {
        let tree = QuestTree::from_pairs([(15, 14), (16, 15), (17, 15), (18, 15)]);
        let mut vars = Vars::default();
        for q in [16, 17, 18] {
            vars.set_quest(q, quest_state::ACTIVE);
        }
        tree.begin(&mut vars, 15, false);
        assert_eq!(
            [16, 17, 18].map(|q| vars.quest(q)),
            [quest_state::UNKNOWN; 3],
            "a plain begin leaves no step active"
        );
        tree.begin(&mut vars, 15, true);
        assert_eq!(
            [16, 17, 18].map(|q| vars.quest(q)),
            [
                quest_state::ACTIVE,
                quest_state::UNKNOWN,
                quest_state::UNKNOWN
            ],
            "a sub-activating begin activates the first step only"
        );
    }
    #[test]
    fn begin_over_a_solved_quest_reopens_it_like_the_engine() {
        let t = tree();
        let mut v = Vars::default();
        t.solve(&mut v, 42, false);
        assert_eq!(v.quest(42), quest_state::SOLVED);
        t.begin(&mut v, 42, false);
        assert_eq!(v.quest(42), quest_state::ACTIVE);
        // Its first step follows it down whether it was begun or not.
        assert_eq!(v.quest(44), quest_state::UNKNOWN);
    }

    #[test]
    fn solve_activates_the_next_step_only_when_asked() {
        let t = tree();
        let mut v = Vars::default();
        t.solve(&mut v, 42, true);
        assert_eq!(
            (v.quest(42), v.quest(43)),
            (quest_state::SOLVED, quest_state::ACTIVE)
        );
        assert_eq!(v.quest(41), 0);
        let mut v = Vars::default();
        t.solve(&mut v, 42, false);
        assert_eq!(v.quest(43), 0);
        // The last step has no next one; an unknown quest is ignored.
        t.solve(&mut v, 45, true);
        assert_eq!(v.quest(45), quest_state::SOLVED);
        t.solve(&mut v, 999, true);
        assert_eq!(v.quest(999), 0);
    }
}
