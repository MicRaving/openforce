// SPDX-License-Identifier: GPL-3.0-or-later
//! The game's quest-state rules over the rows a save carries (`QUEST-01-4`).
//!
//! The engine never writes one quest row alone: a begin (message `0x1F7C`, handler `0x0062C500`)
//! also writes the first step chain and the parents, a solve (`0x1F7D`, `0x0062C660`) also counts
//! the solved counter up and opens the step that follows, and a change of state (`0x1F7E`,
//! `0x0062C5E0`) writes only the one row. [`Plan::of`] computes those writes from the quest table
//! (2061) and the book *before* anything changes, so the editor can show what an edit will do
//! before it does it; [`crate::savegame::book::QuestSave::apply`] then performs them, adding the
//! rows the game would add (a new row takes the running index `DB+0x25C` and increments it,
//! `0x00650FD0`).
//!
//! The tree is table 2061's: a row's `ParentQuestID` names the quest it is a step of
//! (`QUEST-01-1`). Children are the book's order, ascending quest id (`QUEST-01-3`).
//!
//! # What the rules are, and where each comes from
//!
//! * `QuestBegin(q, SubQuestActivate)`: `state(q) = active` (the solved counter is left as it
//!   is); then the first child of `q`, and that child's first child, and so on down, are written
//!   **active** when `SubQuestActivate` is set and **unknown** otherwise (helper `0x00631670`;
//!   only the first child of each level, siblings are never reached); then the parent chain: while
//!   the quest has a parent whose state is unknown or solved, the parent is written active
//!   (`0x006315F0`).
//! * `QuestSolve(q, ActivateNextQuest)`: only for a quest whose row table 2061 has (the query
//!   `0x00651090` is asked first; without it nothing happens at all, no notice either). Then
//!   `state(q) = solved` and the solved counter +1 (`0x00650FD0` adds one on every call, so a second
//!   solve counts again); then, when `ActivateNextQuest` is set and `q` is a step, the step that
//!   follows `q` among its parent's steps becomes active. **The parents are not touched**:
//!   `0x0062C660` calls no parent walk.
//! * `QuestChangeState(q, s)`: only `s` in 1..=3 is written; 0 and 4 are ignored. No relative is
//!   touched, the counter is not counted.
//! * The second argument of both messages is 0 when a script omits it (`DIALOG-01-05`; the tolua
//!   constructor `0x008D44A0` stores both arguments verbatim), so the shipped calls
//!   `QuestBegin{QuestId = 490}` and `QuestSolve{QuestId = 247}` send 0. An editor's edit means
//!   "this quest becomes active / solved", so the editor's flags default to set and can be turned
//!   off to reproduce a script's call exactly.
//! * `unknown` (0) has no message at all: the editor's rules-off write is the only way to set it,
//!   and nothing follows it.

use std::collections::{BTreeMap, BTreeSet};

use sf_gamesave::scripts::QuestBook;

use crate::campaign::data::CampaignData;
use crate::savegame::book::QuestState;

/// A parent chain deeper than this is cut: a broken table must not loop the editor.
const MAX_DEPTH: usize = 32;

/// Parent and children of every quest of table 2061.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QuestTree {
    parent: BTreeMap<u32, u32>,
    /// Children in the order the book lists them: ascending quest id (`QUEST-01-3`).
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

    /// The tree of a campaign's table 2061 (`CampaignData::quests`).
    pub fn of(data: &CampaignData) -> QuestTree {
        QuestTree::from_pairs(data.quests.iter().map(|(&quest, row)| (quest, row.parent)))
    }

    /// Whether the table has no row at all (it was not loaded).
    pub fn is_empty(&self) -> bool {
        self.parent.is_empty()
    }

    /// Whether the table has a row for `quest`.
    pub fn knows(&self, quest: u32) -> bool {
        self.parent.contains_key(&quest)
    }

    /// The quest this one is a step of (`None` for a top-level quest and for a quest the table
    /// does not carry).
    pub fn parent(&self, quest: u32) -> Option<u32> {
        self.parent.get(&quest).copied().filter(|&p| p != 0)
    }

    /// The quest's steps, ascending by id.
    pub fn children(&self, quest: u32) -> &[u32] {
        self.children.get(&quest).map_or(&[], Vec::as_slice)
    }
}

/// Which engine message an edit stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edit {
    /// `QuestBegin` (0x1F7C): active, the first step chain, the parents.
    Begin,
    /// `QuestSolve` (0x1F7D): solved, counter +1, the step after it.
    Solve,
    /// `QuestChangeState` (0x1F7E): the row alone, states 1..=3 only.
    ChangeState,
    /// No engine message (state `unknown`, and every word the constants do not name).
    Direct,
}

impl Edit {
    /// The message a target state stands for (`QUEST-01-4`): active is a begin, solved is a
    /// solve, unsolvable and known are a change of state, everything else is a plain write.
    pub fn for_state(target: QuestState) -> Edit {
        match target.0 {
            1 | 2 => Edit::ChangeState,
            3 => Edit::Begin,
            4 => Edit::Solve,
            _ => Edit::Direct,
        }
    }

    /// The message's name for the panel.
    pub fn label(self) -> &'static str {
        match self {
            Edit::Begin => "QuestBegin",
            Edit::Solve => "QuestSolve",
            Edit::ChangeState => "QuestChangeState",
            Edit::Direct => "a plain row write (no engine message)",
        }
    }
}

/// The two flags the begin and solve messages carry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Flags {
    /// `QuestBegin`: open the first step chain (active) instead of writing it unknown.
    pub sub_activate: bool,
    /// `QuestSolve`: open the step that follows.
    pub activate_next: bool,
}

impl Default for Flags {
    fn default() -> Self {
        // An editor's edit means "this quest becomes active / solved"; a script that omits the
        // second argument sends 0 (DIALOG-01-05), which the two checkboxes reproduce.
        Flags {
            sub_activate: true,
            activate_next: true,
        }
    }
}

/// Why a write is in a plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// The quest the edit names.
    Quest,
    /// A link of its first step chain (`0x00631670`).
    FirstStep,
    /// A parent made active (`0x006315F0`).
    Parent,
    /// The step that follows a solved step (`0x0062C660`).
    NextStep,
    /// The editor's own write of one row (rules off, or a state no message writes).
    Direct,
}

impl Why {
    /// The write's role for the panel.
    pub fn label(self) -> &'static str {
        match self {
            Why::Quest => "the quest",
            Why::FirstStep => "its first step chain",
            Why::Parent => "its parent",
            Why::NextStep => "the step after it",
            Why::Direct => "the row",
        }
    }
}

/// Whether a write also counts the solved counter up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Counter {
    /// The counter keeps its value.
    Keep,
    /// The engine's solve adds one (`0x00650FD0`).
    PlusOne,
}

/// One write the rules make to the book.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Write {
    /// The quest row written.
    pub quest: u32,
    /// The state the write leaves.
    pub state: QuestState,
    /// The state the row had before the plan (`None`: the book has no row, so the write adds one at
    /// the next running index).
    pub before: Option<QuestState>,
    /// The counter after the write.
    pub counter: Counter,
    /// Why the write is in the plan.
    pub why: Why,
}

impl Write {
    /// Whether the write adds a row the book does not carry.
    pub fn creates_row(&self) -> bool {
        self.before.is_none()
    }
}

/// What a state edit will do, computed before it is applied.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// The writes in the order the engine makes them (the quest first).
    pub writes: Vec<Write>,
    /// What the rules cannot do here, said rather than discovered after the edit.
    pub notes: Vec<String>,
}

impl Plan {
    /// Whether the plan writes nothing.
    pub fn is_empty(&self) -> bool {
        self.writes.is_empty()
    }

    /// How many rows the plan adds.
    pub fn creates(&self) -> usize {
        self.writes.iter().filter(|w| w.creates_row()).count()
    }

    /// The plan for writing one row directly: the editor with the rules off, and every state no
    /// engine message writes (`unknown`, a word the constants do not name). A book without a row
    /// for the quest is unchanged: the editor adds rows only through a rule.
    pub fn single(book: &QuestBook, player: u32, quest: u32, target: QuestState) -> Plan {
        let before = state_of(book, player, quest);
        let mut plan = Plan::default();
        match before {
            Some(_) => plan.writes.push(Write {
                quest,
                state: target,
                before,
                counter: Counter::Keep,
                why: Why::Direct,
            }),
            None => plan.notes.push(format!(
                "the book has no row for quest {quest}: only the game's rules add one"
            )),
        }
        plan
    }

    /// The plan for one state edit: the message [`Edit::for_state`] names, with `flags`.
    pub fn of(
        book: &QuestBook,
        tree: &QuestTree,
        player: u32,
        quest: u32,
        target: QuestState,
        flags: Flags,
    ) -> Plan {
        let mut plan = Plan::default();
        // The states the writes have made so far, so a later step of the plan sees the earlier
        // write the way the engine's live read does.
        let mut working: BTreeMap<u32, QuestState> = book
            .rows
            .iter()
            .filter(|row| row.player == player)
            .map(|row| (row.quest, QuestState(row.state)))
            .collect();
        let mut seen: BTreeSet<u32> = BTreeSet::new();

        match Edit::for_state(target) {
            Edit::Begin => {
                write(
                    &mut plan,
                    &mut working,
                    quest,
                    QuestState::ACTIVE,
                    Counter::Keep,
                    Why::Quest,
                );
                if tree.is_empty() {
                    plan.notes.push(
                        "the quest table is not loaded: the quest alone changes, no step and \
                         no parent"
                            .to_string(),
                    );
                    return plan;
                }
                seen.insert(quest);
                let chain_state = if flags.sub_activate {
                    QuestState::ACTIVE
                } else {
                    QuestState::UNKNOWN
                };
                let mut at = quest;
                let mut depth = 0;
                while let Some(&first) = tree.children(at).first() {
                    if depth >= MAX_DEPTH || !seen.insert(first) {
                        break;
                    }
                    write(
                        &mut plan,
                        &mut working,
                        first,
                        chain_state,
                        Counter::Keep,
                        Why::FirstStep,
                    );
                    at = first;
                    depth += 1;
                }
                let mut at = quest;
                let mut depth = 0;
                while let Some(parent) = tree.parent(at) {
                    if depth >= MAX_DEPTH || !seen.insert(parent) {
                        break;
                    }
                    let state = working.get(&parent).copied().unwrap_or(QuestState::UNKNOWN);
                    if state != QuestState::UNKNOWN && state != QuestState::SOLVED {
                        break;
                    }
                    write(
                        &mut plan,
                        &mut working,
                        parent,
                        QuestState::ACTIVE,
                        Counter::Keep,
                        Why::Parent,
                    );
                    at = parent;
                    depth += 1;
                }
            }
            Edit::Solve => {
                if tree.is_empty() {
                    plan.notes.push(
                        "the quest table is not loaded: the quest alone changes, no next step"
                            .to_string(),
                    );
                } else if !tree.knows(quest) {
                    plan.notes.push(format!(
                        "the quest table has no quest {quest}: the game's QuestSolve writes \
                         nothing"
                    ));
                    return plan;
                }
                write(
                    &mut plan,
                    &mut working,
                    quest,
                    QuestState::SOLVED,
                    Counter::PlusOne,
                    Why::Quest,
                );
                if !tree.is_empty() && flags.activate_next {
                    if let Some(parent) = tree.parent(quest) {
                        let steps = tree.children(parent);
                        if let Some(at) = steps.iter().position(|&q| q == quest) {
                            if let Some(&next) = steps.get(at + 1) {
                                write(
                                    &mut plan,
                                    &mut working,
                                    next,
                                    QuestState::ACTIVE,
                                    Counter::Keep,
                                    Why::NextStep,
                                );
                            }
                        }
                    }
                }
            }
            Edit::ChangeState => {
                write(
                    &mut plan,
                    &mut working,
                    quest,
                    target,
                    Counter::Keep,
                    Why::Quest,
                );
            }
            Edit::Direct => {
                if working.contains_key(&quest) {
                    write(
                        &mut plan,
                        &mut working,
                        quest,
                        target,
                        Counter::Keep,
                        Why::Direct,
                    );
                } else {
                    plan.notes.push(format!(
                        "the book has no row for quest {quest}: only the game's rules add one"
                    ));
                }
            }
        }
        plan
    }
}

/// Append one write, taking the row's previous state from the plan's working map (`None` when the
/// book has no row yet).
fn write(
    plan: &mut Plan,
    working: &mut BTreeMap<u32, QuestState>,
    quest: u32,
    state: QuestState,
    counter: Counter,
    why: Why,
) {
    let before = working.insert(quest, state);
    plan.writes.push(Write {
        quest,
        state,
        before,
        counter,
        why,
    });
}

/// The state of one row of the book, `None` when the book has no row for it.
fn state_of(book: &QuestBook, player: u32, quest: u32) -> Option<QuestState> {
    book.rows
        .iter()
        .find(|row| row.player == player && row.quest == quest)
        .map(|row| QuestState(row.state))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use sf_gamesave::scripts::{QuestRow, HUMAN_PLAYER};

    /// 41 "From the Deep" -> 42 -> 44, and 42's siblings 43 and 45.
    fn tree() -> QuestTree {
        QuestTree::from_pairs([(41, 0), (42, 41), (43, 41), (44, 42), (45, 42)])
    }

    fn row(quest: u32, state: QuestState) -> QuestRow {
        QuestRow {
            player: HUMAN_PLAYER,
            quest,
            state: state.0,
            counter: 0,
            order: 0,
            spare: 0,
        }
    }

    fn book(rows: &[(u32, QuestState)]) -> QuestBook {
        QuestBook {
            head: rows.len() as u32,
            rows: rows.iter().map(|&(q, s)| row(q, s)).collect(),
        }
    }

    fn states(plan: &Plan) -> Vec<(u32, u32)> {
        plan.writes.iter().map(|w| (w.quest, w.state.0)).collect()
    }

    #[test]
    fn begin_activates_the_first_step_chain_and_the_parents() {
        let plan = Plan::of(
            &book(&[]),
            &tree(),
            HUMAN_PLAYER,
            44,
            QuestState::ACTIVE,
            Flags::default(),
        );
        // The quest, its parent 42 and its grandparent 41; no sibling (43, 45).
        assert_eq!(
            states(&plan),
            vec![(44, 3), (42, 3), (41, 3)],
            "{:?}",
            plan.writes
        );
        assert!(plan.notes.is_empty(), "{:?}", plan.notes);

        // From the top: 41, its first step 42, 42's first step 44; 43 and 45 stay untouched.
        let plan = Plan::of(
            &book(&[]),
            &tree(),
            HUMAN_PLAYER,
            41,
            QuestState::ACTIVE,
            Flags::default(),
        );
        assert_eq!(states(&plan), vec![(41, 3), (42, 3), (44, 3)]);
        assert!(plan.writes.iter().all(|w| w.creates_row()));
    }

    #[test]
    fn begin_without_sub_activate_writes_the_steps_unknown() {
        let plan = Plan::of(
            &book(&[]),
            &tree(),
            HUMAN_PLAYER,
            41,
            QuestState::ACTIVE,
            Flags {
                sub_activate: false,
                activate_next: true,
            },
        );
        assert_eq!(states(&plan), vec![(41, 3), (42, 0), (44, 0)]);
    }

    #[test]
    fn begin_walks_up_only_unknown_and_solved_parents() {
        // A known parent stops the walk: 42 is known, so beginning its step 44 writes 44 alone.
        let plan = Plan::of(
            &book(&[(42, QuestState::KNOWN), (41, QuestState::KNOWN)]),
            &tree(),
            HUMAN_PLAYER,
            44,
            QuestState::ACTIVE,
            Flags::default(),
        );
        assert_eq!(states(&plan), vec![(44, 3)]);

        // A solved parent is written active (`0x006315F0` reads 0 or 4 only).
        let plan = Plan::of(
            &book(&[(41, QuestState::SOLVED)]),
            &tree(),
            HUMAN_PLAYER,
            44,
            QuestState::ACTIVE,
            Flags::default(),
        );
        assert_eq!(states(&plan), vec![(44, 3), (42, 3), (41, 3)]);
    }

    #[test]
    fn solve_counts_the_counter_and_opens_the_next_step_without_the_parent() {
        let plan = Plan::of(
            &book(&[(42, QuestState::ACTIVE), (41, QuestState::ACTIVE)]),
            &tree(),
            HUMAN_PLAYER,
            42,
            QuestState::SOLVED,
            Flags::default(),
        );
        // 42 solved and counted, the next of 41's steps (43) active; parent 41 untouched.
        assert_eq!(states(&plan), vec![(42, 4), (43, 3)]);
        assert_eq!(plan.writes[0].counter, Counter::PlusOne);
        assert_eq!(plan.writes[0].before, Some(QuestState::ACTIVE));
        assert_eq!(plan.writes[1].why, Why::NextStep);

        // Without ActivateNextQuest only the quest changes.
        let plan = Plan::of(
            &book(&[(42, QuestState::ACTIVE)]),
            &tree(),
            HUMAN_PLAYER,
            42,
            QuestState::SOLVED,
            Flags {
                sub_activate: true,
                activate_next: false,
            },
        );
        assert_eq!(states(&plan), vec![(42, 4)]);
    }

    #[test]
    fn a_second_solve_counts_again_but_the_last_step_has_no_next() {
        let plan = Plan::of(
            &book(&[(42, QuestState::SOLVED), (44, QuestState::ACTIVE)]),
            &tree(),
            HUMAN_PLAYER,
            42,
            QuestState::SOLVED,
            Flags::default(),
        );
        assert_eq!(
            states(&plan),
            vec![(42, 4), (43, 3)],
            "the engine writes the solved row again and opens the next step again"
        );
        assert_eq!(plan.writes[0].counter, Counter::PlusOne);
        assert_eq!(plan.writes[0].before, Some(QuestState::SOLVED));

        // 45 is the last step of 42: nothing follows it.
        let plan = Plan::of(
            &book(&[(45, QuestState::ACTIVE)]),
            &tree(),
            HUMAN_PLAYER,
            45,
            QuestState::SOLVED,
            Flags::default(),
        );
        assert_eq!(states(&plan), vec![(45, 4)]);
    }

    #[test]
    fn solve_ignores_a_quest_the_table_lacks() {
        let plan = Plan::of(
            &book(&[]),
            &tree(),
            HUMAN_PLAYER,
            999,
            QuestState::SOLVED,
            Flags::default(),
        );
        assert!(plan.is_empty());
        assert!(plan.notes[0].contains("no quest 999"), "{:?}", plan.notes);
        // The same plan against a book whose table is not loaded writes the row.
        let plan = Plan::of(
            &book(&[]),
            &QuestTree::default(),
            HUMAN_PLAYER,
            999,
            QuestState::SOLVED,
            Flags::default(),
        );
        assert_eq!(states(&plan), vec![(999, 4)]);
        assert!(plan.notes[0].contains("the quest table is not loaded"));
    }

    #[test]
    fn change_of_state_writes_the_one_row() {
        for target in [QuestState::UNSOLVABLE, QuestState::KNOWN] {
            let plan = Plan::of(
                &book(&[(42, QuestState::ACTIVE)]),
                &tree(),
                HUMAN_PLAYER,
                42,
                target,
                Flags::default(),
            );
            assert_eq!(states(&plan), vec![(42, target.0)]);
            assert_eq!(plan.writes[0].counter, Counter::Keep);
        }
    }

    #[test]
    fn unknown_has_no_message_and_needs_a_row() {
        let plan = Plan::of(
            &book(&[(42, QuestState::ACTIVE)]),
            &tree(),
            HUMAN_PLAYER,
            42,
            QuestState::UNKNOWN,
            Flags::default(),
        );
        assert_eq!(plan.writes.len(), 1);
        assert_eq!(plan.writes[0].why, Why::Direct);
        assert_eq!(plan.writes[0].state, QuestState::UNKNOWN);

        let plan = Plan::single(&book(&[]), HUMAN_PLAYER, 42, QuestState::UNKNOWN);
        assert!(plan.is_empty());
        assert!(!plan.notes.is_empty());
    }

    #[test]
    fn a_broken_table_does_not_loop_the_plan() {
        // A cycle: 60 -> 61 -> 60.
        let tree = QuestTree::from_pairs([(60, 61), (61, 60), (62, 61)]);
        let plan = Plan::of(
            &book(&[]),
            &tree,
            HUMAN_PLAYER,
            60,
            QuestState::ACTIVE,
            Flags::default(),
        );
        assert!(plan.writes.len() <= MAX_DEPTH + 1, "{}", plan.writes.len());
        let plan = Plan::of(
            &book(&[]),
            &tree,
            HUMAN_PLAYER,
            62,
            QuestState::SOLVED,
            Flags::default(),
        );
        assert_eq!(states(&plan), vec![(62, 4)]);
    }
}
