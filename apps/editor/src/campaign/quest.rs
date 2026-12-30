// SPDX-License-Identifier: GPL-3.0-or-later
//! The quest editor's model and what it writes (round 70, `docs/spec/EDITOR-CAMPAIGN.md`).
//!
//! A map maker describes a quest the way the quest book shows it: a name, a description, the
//! objectives in order (talk to, kill, collect, reach, deliver), a reward, and the quests that
//! must be solved first. The game has no such record. A quest is three things the original keeps
//! apart (`QUEST-01`, `DIALOG-01-13`, `GdsQuestRewards.lua`), and this module writes all three:
//!
//! | what | where the game reads it | what is written |
//! |---|---|---|
//! | the quest and its steps | table 2061 (`QUEST-01-1`): a top-level row and one child row per objective | `data/2061.json` rows |
//! | the texts | table 2016: the row's `TitleStringID`/`DetailStringID`, a dialog line's `Tag` | `data/2016.json` row sets |
//! | what moves the quest | the platform's `n0.lua` events, an NPC's `n<id>.lua` dialog | one generated region per file |
//!
//! The script glue follows the original's patterns, call for call:
//!
//! * the quest begins with `QuestBegin{QuestId, SubQuestActivate = TRUE}` once its prerequisites
//!   are `StateSolved` (`QUEST-01-4`: the begin also writes the first step Active);
//! * each objective is an `OnOneTimeEvent` on "this step is Active and the condition holds" whose
//!   action is `QuestSolve{step, ActivateNextQuest = TRUE}` (the next step by ascending id becomes
//!   Active, `QUEST-01-4`); so the steps take the ids after the quest's own, in objective order;
//! * the conditions are the GDS calls the shipped maps use: `FigureDead{NpcId}`,
//!   `PlayerHasItem{ItemId, Amount}`, `FigureInRange{X, Y, Range, NpcId = Avatar}`, and for the
//!   two dialog objectives `IsGlobalFlagTrue{Name}` set by the NPC's answer
//!   (`SetGlobalFlagTrue`, with `TransferItem{TakeItem, Flag = Take}` for a delivery);
//! * the last objective also solves the quest and sets the reward flag
//!   (`SetRewardFlagTrue{Name}`); the reward itself is an entry of the platform's
//!   `QuestRewardsP<platform>` table, which `CreateQuestRewardSystem` (`GdsQuestRewards.lua`)
//!   turns into `TransferItem`/`TransferMoney`/`TransferXP` when the flag is set.
//!
//! The generated text sits between two marker comments, so a write replaces exactly what the
//! last write produced and leaves every other byte of the file alone. The model itself travels
//! as one comment line inside the `n0.lua` region (`-- @openforce-quests {json}`), so a mod
//! folder or an unpacked package is re-opened in the quest editor without a side file; the game
//! reads the line as a comment.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::campaign::data::CampaignData;
use crate::dbedit::model::{DocEdits, FieldEdits};

/// The first line of a generated region.
pub const REGION_BEGIN: &str = "-- >>> OpenForce quest editor";
/// The last line of a generated region.
pub const REGION_END: &str = "-- <<< OpenForce quest editor";
/// The model line's prefix inside the `n0.lua` region.
pub const MODEL_PREFIX: &str = "-- @openforce-quests ";

/// The ids a quest reserves: its own and its steps' (objectives `1..QUEST_BLOCK`).
pub const QUEST_BLOCK: u32 = 16;
/// At most this many objectives per quest (the block's step ids).
pub const MAX_OBJECTIVES: usize = (QUEST_BLOCK - 1) as usize;
/// The first `AnswerId` the generated dialogs use. The shipped scripts use 1..=226; the engine
/// stores the id as given (`DIALOG-01-05`), so the generated answers stay above the corpus's.
pub const FIRST_ANSWER: u32 = 230;
/// The text table's `String` limit (CP1252 bytes).
const TEXT_LIMIT: usize = 511;

/// What an objective asks of the player.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Goal {
    /// Talk to an NPC: its dialog offers `line` and the player's `answer` completes the step.
    TalkTo {
        npc: u32,
        line: String,
        answer: String,
    },
    /// Defeat the figure with the NPC id.
    Kill { npc: u32 },
    /// Carry `amount` of an item (inventory or worn, `EquipmentAll`).
    Collect { item: u16, amount: u16 },
    /// Walk the avatar within `range` cells of a place.
    Reach { x: u16, y: u16, range: u16 },
    /// Bring `amount` of an item to an NPC: the dialog takes it (`TransferItem` Take).
    Deliver {
        npc: u32,
        item: u16,
        amount: u16,
        line: String,
        answer: String,
    },
}

/// The objective kinds, in the order the form offers them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum GoalKind {
    TalkTo,
    Kill,
    Collect,
    Reach,
    Deliver,
}

impl GoalKind {
    pub const ALL: [GoalKind; 5] = [
        GoalKind::TalkTo,
        GoalKind::Kill,
        GoalKind::Collect,
        GoalKind::Reach,
        GoalKind::Deliver,
    ];

    /// The word the form shows.
    pub fn label(self) -> &'static str {
        match self {
            GoalKind::TalkTo => "Talk to",
            GoalKind::Kill => "Defeat",
            GoalKind::Collect => "Collect",
            GoalKind::Reach => "Reach a place",
            GoalKind::Deliver => "Deliver to",
        }
    }

    /// A fresh goal of the kind, with the defaults a map maker most often wants.
    pub fn fresh(self) -> Goal {
        match self {
            GoalKind::TalkTo => Goal::TalkTo {
                npc: 0,
                line: "I have been waiting for you.".to_string(),
                answer: "I am here.".to_string(),
            },
            GoalKind::Kill => Goal::Kill { npc: 0 },
            GoalKind::Collect => Goal::Collect { item: 0, amount: 1 },
            GoalKind::Reach => Goal::Reach {
                x: 0,
                y: 0,
                range: 6,
            },
            GoalKind::Deliver => Goal::Deliver {
                npc: 0,
                item: 0,
                amount: 1,
                line: "Have you brought it?".to_string(),
                answer: "Here it is.".to_string(),
            },
        }
    }
}

impl Goal {
    pub fn kind(&self) -> GoalKind {
        match self {
            Goal::TalkTo { .. } => GoalKind::TalkTo,
            Goal::Kill { .. } => GoalKind::Kill,
            Goal::Collect { .. } => GoalKind::Collect,
            Goal::Reach { .. } => GoalKind::Reach,
            Goal::Deliver { .. } => GoalKind::Deliver,
        }
    }

    /// The NPC the goal names (talk, kill, deliver).
    pub fn npc(&self) -> Option<u32> {
        match self {
            Goal::TalkTo { npc, .. } | Goal::Kill { npc } | Goal::Deliver { npc, .. } => Some(*npc),
            _ => None,
        }
    }

    /// The item the goal names (collect, deliver).
    pub fn item(&self) -> Option<u16> {
        match self {
            Goal::Collect { item, .. } | Goal::Deliver { item, .. } => Some(*item),
            _ => None,
        }
    }

    /// Whether the goal is carried by the NPC's dialog (a line, an answer, a flag).
    pub fn is_dialog(&self) -> bool {
        matches!(self, Goal::TalkTo { .. } | Goal::Deliver { .. })
    }

    /// The dialog's two texts (the NPC's line, the player's answer).
    fn dialog_texts(&self) -> Option<(&str, &str)> {
        match self {
            Goal::TalkTo { line, answer, .. } | Goal::Deliver { line, answer, .. } => {
                Some((line, answer))
            }
            _ => None,
        }
    }
}

/// One objective: a quest step of its own (table 2061 child row).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Objective {
    /// The step's text in the quest book ("Speak to the keeper").
    pub text: String,
    pub goal: Goal,
    /// The text ids the step owns: its book text, and the dialog's line and answer (0 = none
    /// yet; a write gives each a free id).
    #[serde(default)]
    pub text_id: u16,
    #[serde(default)]
    pub line_id: u16,
    #[serde(default)]
    pub answer_id: u16,
}

/// What solving the quest pays (`QuestRewardsP<platform>`'s entry).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reward {
    pub xp: u32,
    pub items: Vec<u16>,
    pub gold: u16,
    pub silver: u16,
    pub copper: u16,
}

impl Reward {
    pub fn is_empty(&self) -> bool {
        self.xp == 0
            && self.items.is_empty()
            && self.gold == 0
            && self.silver == 0
            && self.copper == 0
    }
}

/// One quest as the map maker describes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quest {
    /// The table-2061 key; its steps are `id + 1 ..` in objective order.
    pub id: u32,
    pub name: String,
    pub description: String,
    /// A story quest (`bMainQuestFlag`): the book marks it.
    pub main: bool,
    /// Quests that must be solved before this one begins (any map's, any campaign's). None: it
    /// begins when the map starts.
    pub prerequisites: Vec<u32>,
    pub objectives: Vec<Objective>,
    pub reward: Reward,
    #[serde(default)]
    pub title_id: u16,
    #[serde(default)]
    pub detail_id: u16,
}

impl Quest {
    /// The step id of objective `index`.
    pub fn step_id(&self, index: usize) -> u32 {
        self.id
            .saturating_add(1)
            .saturating_add(u32::try_from(index).unwrap_or(u32::MAX))
    }

    /// The reward flag's name (`SetRewardFlagTrue{Name}` and the rewards table's key).
    pub fn reward_flag(&self) -> String {
        format!("OfQ{}Reward", self.id)
    }

    /// The global flag a dialog objective sets.
    pub fn step_flag(&self, index: usize) -> String {
        format!("OfQ{}Step{}", self.id, index + 1)
    }

    /// The dialog tags of objective `index`: the line and the answer.
    pub fn tags(&self, index: usize) -> (String, String) {
        (
            format!("ofq{}_{}_say", self.id, index + 1),
            format!("ofq{}_{}_answer", self.id, index + 1),
        )
    }
}

/// One finding of the check, shown beside the quest it names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub quest: u32,
    /// Blocks the write (`true`) or only warns.
    pub error: bool,
    pub text: String,
}

/// The check as Problems-dock rows (UX-04). An adapter only: [`QuestBook::check`] stays the one
/// definition of what a quest needs. The platform is where **Go** opens the quest page.
pub fn problems(findings: &[Finding], platform: u32) -> Vec<crate::ui::problems::Problem> {
    use crate::ui::problems::{Jump, Problem as Row, Severity, Source};

    findings
        .iter()
        .map(|finding| {
            let severity = if finding.error {
                Severity::Error
            } else {
                Severity::Warning
            };
            let place = if finding.quest == 0 {
                "quest".to_string()
            } else {
                format!("quest {}", finding.quest)
            };
            let row = Row::new(severity, Source::Quest, place, finding.text.as_str());
            if finding.quest == 0 {
                row
            } else {
                row.going_to(Jump::Quest {
                    platform,
                    id: finding.quest,
                })
            }
        })
        .collect()
}

/// What the check knows about the map: its size, its NPCs and the items the data has.
#[derive(Clone, Debug, Default)]
pub struct MapFacts {
    /// Cells per side (0 when the map was not read).
    pub side: u16,
    /// NPC id -> its cell.
    pub npcs: BTreeMap<u32, (u16, u16)>,
    /// Item ids the database has (empty: not checked).
    pub items: BTreeSet<u16>,
}

/// One platform's quests (the editor's model, saved inside its `n0.lua`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuestBook {
    pub platform: u32,
    pub quests: Vec<Quest>,
}

impl QuestBook {
    pub fn new(platform: u32) -> QuestBook {
        QuestBook {
            platform,
            quests: Vec::new(),
        }
    }

    pub fn quest(&self, id: u32) -> Option<&Quest> {
        self.quests.iter().find(|q| q.id == id)
    }

    pub fn quest_mut(&mut self, id: u32) -> Option<&mut Quest> {
        self.quests.iter_mut().find(|q| q.id == id)
    }

    /// Every table-2061 key the book writes (quests and steps).
    pub fn quest_keys(&self) -> BTreeSet<u32> {
        let mut out = BTreeSet::new();
        for quest in &self.quests {
            out.insert(quest.id);
            for index in 0..quest.objectives.len() {
                out.insert(quest.step_id(index));
            }
        }
        out
    }

    /// A free quest id: the next block of [`QUEST_BLOCK`] above every id the table and the book
    /// use.
    pub fn free_id(&self, table: &BTreeSet<u32>) -> u32 {
        let top = table
            .iter()
            .copied()
            .chain(self.quest_keys())
            .max()
            .unwrap_or(0);
        (top / QUEST_BLOCK + 1).saturating_mul(QUEST_BLOCK)
    }

    /// Add a new quest with **no objective** and return its id: the author adds the first one
    /// (owner 2026-11-28). A prefilled objective was a rule the author had to discover and undo,
    /// and the check then named a character the author had never picked.
    pub fn add_quest(&mut self, table: &BTreeSet<u32>, name: &str) -> u32 {
        let id = self.free_id(table);
        self.quests.push(Quest {
            id,
            name: name.to_string(),
            description: String::new(),
            main: false,
            prerequisites: Vec::new(),
            objectives: Vec::new(),
            reward: Reward {
                xp: 100,
                ..Reward::default()
            },
            title_id: 0,
            detail_id: 0,
        });
        id
    }

    /// Duplicate the quest `id` (the Duplicate command, EDAUD-18): a copy under a fresh id,
    /// named `<name> (copy)`, with the same objectives, reward and prerequisites. The copy has
    /// no book texts of its own yet (`title_id`/`detail_id` 0); returns the new id.
    pub fn duplicate_quest(&mut self, table: &BTreeSet<u32>, id: u32) -> Option<u32> {
        let source = self.quests.iter().find(|q| q.id == id)?.clone();
        let new_id = self.free_id(table);
        let name = format!("{} (copy)", source.name);
        self.quests.push(Quest {
            id: new_id,
            name,
            description: source.description.clone(),
            main: source.main,
            prerequisites: source.prerequisites.clone(),
            objectives: source.objectives.clone(),
            reward: source.reward.clone(),
            title_id: 0,
            detail_id: 0,
        });
        Some(new_id)
    }

    /// Remove a quest; the quests that named it as a prerequisite lose that entry.
    pub fn remove_quest(&mut self, id: u32) -> bool {
        let before = self.quests.len();
        self.quests.retain(|q| q.id != id);
        for quest in &mut self.quests {
            quest.prerequisites.retain(|p| *p != id);
        }
        self.quests.len() != before
    }

    /// The quests of the book that name `id` as a prerequisite: its follow-ups.
    pub fn follow_ups(&self, id: u32) -> Vec<u32> {
        self.quests
            .iter()
            .filter(|q| q.prerequisites.contains(&id))
            .map(|q| q.id)
            .collect()
    }

    /// Make `next` a follow-up of `id` (the same as `id` a prerequisite of `next`). Refuses a
    /// link that would close a loop.
    pub fn link(&mut self, id: u32, next: u32) -> Result<(), String> {
        if id == next {
            return Err("a quest cannot follow itself".to_string());
        }
        if self.depends_on(id, next) {
            return Err(format!(
                "quest {id} already waits for quest {next}; the link would loop"
            ));
        }
        let Some(quest) = self.quest_mut(next) else {
            return Err(format!("quest {next} is not in this map's book"));
        };
        if !quest.prerequisites.contains(&id) {
            quest.prerequisites.push(id);
        }
        Ok(())
    }

    /// Whether `quest` waits (directly or through others of the book) for `on`.
    pub fn depends_on(&self, quest: u32, on: u32) -> bool {
        let mut seen = BTreeSet::new();
        let mut todo = vec![quest];
        while let Some(next) = todo.pop() {
            if !seen.insert(next) {
                continue;
            }
            let Some(q) = self.quest(next) else {
                continue;
            };
            for p in &q.prerequisites {
                if *p == on {
                    return true;
                }
                todo.push(*p);
            }
        }
        false
    }

    /// The flow view's columns: column 0 holds the quests with no prerequisite in the book, a
    /// quest sits one column right of its latest prerequisite. Ids ascending inside a column.
    pub fn layers(&self) -> Vec<Vec<u32>> {
        let mut depth: BTreeMap<u32, usize> = BTreeMap::new();
        // Longest path; a loop (which `link` refuses, but a hand edit could make) is cut by the
        // pass limit.
        for _ in 0..=self.quests.len() {
            let mut changed = false;
            for quest in &self.quests {
                let d = quest
                    .prerequisites
                    .iter()
                    .filter_map(|p| depth.get(p).map(|d| d + 1))
                    .max()
                    .unwrap_or(0)
                    .min(self.quests.len());
                if depth.get(&quest.id) != Some(&d) {
                    depth.insert(quest.id, d);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        let columns = depth.values().copied().max().map_or(0, |d| d + 1);
        let mut out = vec![Vec::new(); columns];
        for quest in &self.quests {
            if let Some(column) = depth.get(&quest.id).and_then(|d| out.get_mut(*d)) {
                column.push(quest.id);
            }
        }
        for column in &mut out {
            column.sort_unstable();
        }
        out
    }

    /// Check the book against the map and the data. An error blocks the write.
    pub fn check(&self, facts: &MapFacts, table: &BTreeSet<u32>) -> Vec<Finding> {
        let mut out = Vec::new();
        let mut push = |quest: u32, error: bool, text: String| {
            out.push(Finding { quest, error, text });
        };
        let own = self.quest_keys();
        let mut ids = BTreeSet::new();
        for quest in &self.quests {
            let q = quest.id;
            if q == 0 {
                push(q, true, "the quest has no id".to_string());
            }
            if !ids.insert(q) {
                push(q, true, format!("quest id {q} is used twice"));
            }
            for index in 0..quest.objectives.len() {
                let step = quest.step_id(index);
                if self.quests.iter().any(|other| other.id == step) {
                    push(
                        q,
                        true,
                        format!("objective {} takes id {step}, which is a quest", index + 1),
                    );
                }
            }
            if quest.name.trim().is_empty() {
                push(q, true, "the quest has no name".to_string());
            }
            if quest.objectives.is_empty() {
                push(
                    q,
                    true,
                    "the quest has no objective; add one so the player can solve it".to_string(),
                );
            }
            if quest.objectives.len() > MAX_OBJECTIVES {
                push(
                    q,
                    true,
                    format!("at most {MAX_OBJECTIVES} objectives per quest"),
                );
            }
            for text in [&quest.name, &quest.description] {
                if text.len() > TEXT_LIMIT {
                    push(q, true, format!("a text is longer than {TEXT_LIMIT} bytes"));
                }
            }
            for p in &quest.prerequisites {
                if !own.contains(p) && !table.contains(p) {
                    push(
                        q,
                        true,
                        format!("prerequisite {p} is no quest of the game or of this map"),
                    );
                }
            }
            if self.depends_on(q, q) {
                push(
                    q,
                    true,
                    "the prerequisites loop back to this quest; it can never begin".to_string(),
                );
            }
            if quest.reward.is_empty() {
                push(q, false, "the quest pays no reward".to_string());
            }
            for (index, objective) in quest.objectives.iter().enumerate() {
                let n = index + 1;
                if objective.text.trim().is_empty() {
                    push(q, false, format!("objective {n} has no text for the book"));
                }
                if let Some(npc) = objective.goal.npc() {
                    if npc == 0 {
                        push(q, true, format!("objective {n}: pick a character"));
                    } else if !facts.npcs.is_empty() && !facts.npcs.contains_key(&npc) {
                        push(
                            q,
                            false,
                            format!("objective {n}: no character with id {npc} stands on this map"),
                        );
                    }
                }
                if let Some(item) = objective.goal.item() {
                    if item == 0 {
                        push(q, true, format!("objective {n}: pick an item"));
                    } else if !facts.items.is_empty() && !facts.items.contains(&item) {
                        push(
                            q,
                            true,
                            format!("objective {n}: item {item} is not in the data"),
                        );
                    }
                }
                match &objective.goal {
                    Goal::Reach { x, y, range } => {
                        if facts.side != 0 && (*x >= facts.side || *y >= facts.side) {
                            push(
                                q,
                                true,
                                format!("objective {n}: the place {x},{y} is off the map"),
                            );
                        }
                        if *range == 0 {
                            push(
                                q,
                                false,
                                format!("objective {n}: a range of 0 needs the exact cell"),
                            );
                        }
                    }
                    Goal::Collect { amount, .. } | Goal::Deliver { amount, .. } if *amount == 0 => {
                        push(q, true, format!("objective {n}: the amount is 0"));
                    }
                    _ => {}
                }
                if let Some((line, answer)) = objective.goal.dialog_texts() {
                    if line.trim().is_empty() || answer.trim().is_empty() {
                        push(
                            q,
                            true,
                            format!("objective {n}: the dialog needs the character's line and the answer"),
                        );
                    }
                }
            }
            for item in &quest.reward.items {
                if *item == 0 || (!facts.items.is_empty() && !facts.items.contains(item)) {
                    push(q, true, format!("reward item {item} is not in the data"));
                }
            }
        }
        out
    }

    /// Give every text a free id of the text table (`taken` = the ids the table has).
    pub fn allocate_texts(&mut self, taken: &BTreeSet<u16>) {
        let mut used: BTreeSet<u16> = taken.clone();
        for quest in &self.quests {
            used.extend([quest.title_id, quest.detail_id]);
            for o in &quest.objectives {
                used.extend([o.text_id, o.line_id, o.answer_id]);
            }
        }
        let mut next = used.iter().copied().max().unwrap_or(0).saturating_add(1);
        let mut fresh = || {
            while used.contains(&next) && next != u16::MAX {
                next = next.saturating_add(1);
            }
            used.insert(next);
            next
        };
        for quest in &mut self.quests {
            if quest.title_id == 0 {
                quest.title_id = fresh();
            }
            if quest.detail_id == 0 {
                quest.detail_id = fresh();
            }
            for o in &mut quest.objectives {
                if o.text_id == 0 {
                    o.text_id = fresh();
                }
                if o.goal.is_dialog() {
                    if o.line_id == 0 {
                        o.line_id = fresh();
                    }
                    if o.answer_id == 0 {
                        o.answer_id = fresh();
                    }
                }
            }
        }
    }

    /// The texts the book writes: `(text id, tag, text)`.
    pub fn texts(&self) -> Vec<(u16, String, String)> {
        let mut out = Vec::new();
        for quest in &self.quests {
            out.push((quest.title_id, String::new(), quest.name.clone()));
            out.push((quest.detail_id, String::new(), quest.description.clone()));
            for (index, o) in quest.objectives.iter().enumerate() {
                out.push((o.text_id, String::new(), o.text.clone()));
                if let Some((line, answer)) = o.goal.dialog_texts() {
                    let (say, reply) = quest.tags(index);
                    out.push((o.line_id, say, line.to_string()));
                    out.push((o.answer_id, reply, answer.to_string()));
                }
            }
        }
        out.retain(|(id, _, _)| *id != 0);
        out
    }

    /// The table-2061 rows: `(id, parent, main, title, detail, sort)`.
    pub fn quest_rows(&self) -> Vec<crate::campaign::edit::QuestRow> {
        let mut out = Vec::new();
        for (order, quest) in self.quests.iter().enumerate() {
            out.push(crate::campaign::edit::QuestRow {
                id: quest.id,
                parent: 0,
                main: quest.main,
                title: quest.title_id,
                detail: quest.detail_id,
                sort: u32::try_from(order).unwrap_or(u32::MAX),
            });
            for (index, o) in quest.objectives.iter().enumerate() {
                out.push(crate::campaign::edit::QuestRow {
                    id: quest.step_id(index),
                    parent: quest.id,
                    main: false,
                    title: o.text_id,
                    detail: o.text_id,
                    sort: u32::try_from(index).unwrap_or(u32::MAX),
                });
            }
        }
        out
    }

    /// The NPCs whose dialog the book writes, with their objectives `(quest, index)`.
    pub fn dialog_npcs(&self) -> BTreeMap<u32, Vec<(u32, usize)>> {
        let mut out: BTreeMap<u32, Vec<(u32, usize)>> = BTreeMap::new();
        for quest in &self.quests {
            for (index, o) in quest.objectives.iter().enumerate() {
                if let (true, Some(npc)) = (o.goal.is_dialog(), o.goal.npc()) {
                    if npc != 0 {
                        out.entry(npc).or_default().push((quest.id, index));
                    }
                }
            }
        }
        out
    }

    /// The `n0.lua` region: the model line, the rewards, the begin and step events.
    pub fn platform_region(&self) -> String {
        let mut s = String::new();
        s.push_str(REGION_BEGIN);
        s.push_str(": made by the Campaign tab's quest editor; a write replaces this block\r\n");
        s.push_str(MODEL_PREFIX);
        s.push_str(&ascii_json(self));
        s.push_str("\r\n");
        let table = format!("QuestRewardsP{}", self.platform);
        let paying: Vec<&Quest> = self
            .quests
            .iter()
            .filter(|q| !q.reward.is_empty())
            .collect();
        if !paying.is_empty() {
            // `CreateQuestRewardSystem` (called by `EndDefinition` for the platform script) reads
            // the global table of the platform; the shipped ones live in GdsQuestRewards.lua.
            s.push_str(&format!("{table} = {table} or {{}}\r\n"));
            for quest in paying {
                s.push_str(&format!(
                    "{table}.{} = {}\r\n",
                    quest.reward_flag(),
                    reward_table(&quest.reward)
                ));
            }
        }
        for quest in &self.quests {
            s.push_str(&format!(
                "\r\n-- quest {}: {}\r\n",
                quest.id,
                comment_text(&quest.name)
            ));
            let mut begin = vec![format!(
                "QuestState{{QuestId = {}, State = StateUnknown, UpdateInterval = 10}}",
                quest.id
            )];
            for p in &quest.prerequisites {
                begin.push(format!(
                    "QuestState{{QuestId = {p}, State = StateSolved, UpdateInterval = 10}}"
                ));
            }
            s.push_str(&event(
                &begin,
                &[format!(
                    "QuestBegin{{QuestId = {}, SubQuestActivate = TRUE}}",
                    quest.id
                )],
            ));
            let last = quest.objectives.len().saturating_sub(1);
            for (index, o) in quest.objectives.iter().enumerate() {
                let step = quest.step_id(index);
                let mut conditions = vec![format!(
                    "QuestState{{QuestId = {step}, State = StateActive, UpdateInterval = 10}}"
                )];
                conditions.push(match &o.goal {
                    Goal::TalkTo { .. } | Goal::Deliver { .. } => {
                        format!("IsGlobalFlagTrue{{Name = \"{}\"}}", quest.step_flag(index))
                    }
                    Goal::Kill { npc } => format!("FigureDead{{NpcId = {npc}}}"),
                    Goal::Collect { item, amount } => {
                        format!("PlayerHasItem{{ItemId = {item}, Amount = {amount}}}")
                    }
                    Goal::Reach { x, y, range } => format!(
                        "FigureInRange{{X = {x}, Y = {y}, Range = {range}, NpcId = Avatar}}"
                    ),
                });
                let mut actions = vec![format!(
                    "QuestSolve{{QuestId = {step}, ActivateNextQuest = TRUE}}"
                )];
                if index == last {
                    actions.push(format!("QuestSolve{{QuestId = {}}}", quest.id));
                    if !quest.reward.is_empty() {
                        actions.push(format!(
                            "SetRewardFlagTrue{{Name = \"{}\"}}",
                            quest.reward_flag()
                        ));
                    }
                }
                s.push_str(&format!(
                    "-- objective {}: {}\r\n",
                    index + 1,
                    comment_text(&o.text)
                ));
                s.push_str(&event(&conditions, &actions));
            }
        }
        s.push_str(REGION_END);
        s.push_str("\r\n");
        s
    }

    /// The region of an NPC's script: one `OnBeginDialog` and one `OnAnswer` per dialog
    /// objective the NPC carries. `None` when the book gives the NPC no dialog.
    pub fn npc_region(&self, npc: u32) -> Option<String> {
        let objectives = self.dialog_npcs().remove(&npc)?;
        let mut s = String::new();
        s.push_str(REGION_BEGIN);
        s.push_str(": the quest dialogs of this character; a write replaces this block\r\n");
        for (slot, (quest_id, index)) in objectives.iter().enumerate() {
            let Some(quest) = self.quest(*quest_id) else {
                continue;
            };
            let Some(o) = quest.objectives.get(*index) else {
                continue;
            };
            let Some((line, answer)) = o.goal.dialog_texts() else {
                continue;
            };
            let answer_id = FIRST_ANSWER + u32::try_from(slot).unwrap_or(0);
            let (say, reply) = quest.tags(*index);
            let mut conditions = vec![format!(
                "QuestState{{QuestId = {}, State = StateActive}}",
                quest.step_id(*index)
            )];
            let mut taken = Vec::new();
            if let Goal::Deliver { item, amount, .. } = &o.goal {
                conditions.push(format!(
                    "PlayerHasItem{{ItemId = {item}, Amount = {amount}}}"
                ));
                taken.push(format!(
                    "TransferItem{{TakeItem = {item}, Flag = Take, Amount = {amount}}}"
                ));
            }
            s.push_str(&format!(
                "-- quest {}, objective {}\r\n",
                quest.id,
                index + 1
            ));
            s.push_str("OnBeginDialog\r\n{\r\n\tConditions = {\r\n");
            for c in &conditions {
                s.push_str(&format!("\t\t{c},\r\n"));
            }
            s.push_str("\t},\r\n\tActions = {\r\n");
            s.push_str(&format!(
                "\t\tSay{{Tag = \"{say}\", String = \"{}\"}},\r\n",
                lua_text(line)
            ));
            s.push_str(&format!(
                "\t\tOfferAnswer{{Tag = \"{reply}\", String = \"{}\", AnswerId = {answer_id}}},\r\n",
                lua_text(answer)
            ));
            s.push_str("\t},\r\n}\r\n\r\n");
            s.push_str(&format!(
                "OnAnswer\r\n{{\r\n\t{answer_id};\r\n\tConditions = {{}},\r\n\tActions = {{\r\n"
            ));
            for t in &taken {
                s.push_str(&format!("\t\t{t},\r\n"));
            }
            s.push_str(&format!(
                "\t\tSetGlobalFlagTrue{{Name = \"{}\"}},\r\n\t\tEndDialog(),\r\n\t}},\r\n}}\r\n\r\n",
                quest.step_flag(*index)
            ));
        }
        s.push_str(REGION_END);
        s.push_str("\r\n");
        Some(s)
    }
}

/// One `OnOneTimeEvent` with its conditions and actions.
fn event(conditions: &[String], actions: &[String]) -> String {
    let mut s = String::from("OnOneTimeEvent\r\n{\r\n\tConditions = {\r\n");
    for c in conditions {
        s.push_str(&format!("\t\t{c},\r\n"));
    }
    s.push_str("\t},\r\n\tActions = {\r\n");
    for a in actions {
        s.push_str(&format!("\t\t{a},\r\n"));
    }
    s.push_str("\t},\r\n}\r\n");
    s
}

/// The rewards table entry in `GdsQuestRewards.lua`'s shape: `{ XP = {n}, Items = {..}, Money =
/// {Gold, Silver, Copper} }` (only the parts that pay).
fn reward_table(reward: &Reward) -> String {
    let mut parts = Vec::new();
    if reward.xp > 0 {
        parts.push(format!("XP = {{{}}}", reward.xp));
    }
    if !reward.items.is_empty() {
        let items: Vec<String> = reward.items.iter().map(u16::to_string).collect();
        parts.push(format!("Items = {{{}}}", items.join(", ")));
    }
    if reward.gold > 0 || reward.silver > 0 || reward.copper > 0 {
        parts.push(format!(
            "Money = {{Gold = {}, Silver = {}, Copper = {}}}",
            reward.gold, reward.silver, reward.copper
        ));
    }
    format!("{{ {} }}", parts.join(", "))
}

/// A Lua string literal's body: quotes, backslashes and line breaks escaped.
pub fn lua_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            c => out.push(c),
        }
    }
    out
}

/// A name inside a `--` comment: one line.
fn comment_text(text: &str) -> String {
    text.replace(['\r', '\n'], " ")
}

/// The model as one line of JSON with every non-ASCII character escaped, so the line survives
/// the CP1252 file encoding byte for byte.
fn ascii_json(book: &QuestBook) -> String {
    let json = serde_json::to_string(book).unwrap_or_else(|_| "{}".to_string());
    let mut out = String::with_capacity(json.len());
    for c in json.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            let mut units = [0u16; 2];
            for unit in c.encode_utf16(&mut units) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    out
}

/// The CP1252 bytes of generated text (the scripts' own encoding).
pub fn cp1252(text: &str) -> Vec<u8> {
    let (bytes, _, _) = encoding_rs::WINDOWS_1252.encode(text);
    bytes.into_owned()
}

/// The byte range of the generated region in `src` (from its first marker line to the end of
/// its last), when the file has one.
pub fn region_span(src: &[u8]) -> Option<std::ops::Range<usize>> {
    let start = find(src, REGION_BEGIN.as_bytes(), 0)?;
    let end_marker = find(src, REGION_END.as_bytes(), start)?;
    let end = src
        .iter()
        .skip(end_marker)
        .position(|b| *b == b'\n')
        .map_or(src.len(), |p| end_marker + p + 1);
    Some(start..end)
}

fn find(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    haystack
        .get(from..)?
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| p + from)
}

/// The start of the line `at` lies on.
fn line_start(src: &[u8], at: usize) -> usize {
    src.get(..at)
        .and_then(|head| head.iter().rposition(|b| *b == b'\n'))
        .map_or(0, |p| p + 1)
}

/// Where a new region goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Anchor {
    /// Before the machine's last `EndDefinition()` (a platform script's events).
    BeforeEnd,
    /// Before the file's first dialog handler, else before `EndDefinition()`: a begin handler
    /// that comes first is consulted first (`dialog.rs` `AddHandler`).
    BeforeDialogs,
}

/// Replace the file's region with `region` (or remove it when `region` is `None`); a file
/// without one gets it at `anchor`. Every byte outside the region is kept.
pub fn splice(src: &[u8], region: Option<&[u8]>, anchor: Anchor) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(src.len() + region.map_or(0, <[u8]>::len));
    if let Some(span) = region_span(src) {
        out.extend_from_slice(src.get(..span.start).unwrap_or_default());
        if let Some(region) = region {
            out.extend_from_slice(region);
        }
        out.extend_from_slice(src.get(span.end..).unwrap_or_default());
        return Ok(out);
    }
    let Some(region) = region else {
        return Ok(src.to_vec());
    };
    let end = rfind(src, b"EndDefinition()").ok_or_else(|| {
        "the script has no EndDefinition(); it is not a state machine".to_string()
    })?;
    let at = match anchor {
        Anchor::BeforeEnd => line_start(src, end),
        Anchor::BeforeDialogs => crate::campaign::dialog::handlers(src)
            .first()
            .map_or_else(|| line_start(src, end), |h| line_start(src, h.span.start)),
    };
    out.extend_from_slice(src.get(..at).unwrap_or_default());
    out.extend_from_slice(region);
    out.extend_from_slice(b"\r\n");
    out.extend_from_slice(src.get(at..).unwrap_or_default());
    Ok(out)
}

fn rfind(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).rposition(|w| w == needle)
}

/// The book a platform script carries in its region, when it has one.
pub fn read_book(src: &[u8]) -> Option<QuestBook> {
    let span = region_span(src)?;
    let region = src.get(span)?;
    let at = find(region, MODEL_PREFIX.as_bytes(), 0)? + MODEL_PREFIX.len();
    let rest = region.get(at..)?;
    let end = rest.iter().position(|b| *b == b'\r' || *b == b'\n')?;
    serde_json::from_slice(rest.get(..end)?).ok()
}

/// The platform machine a new map starts from (nothing but the head and the foot).
pub fn skeleton_platform_script() -> String {
    "function CreateStateMachine(_Type,_PlatformId,_NpcId,_X,_Y)\r\nBeginDefinition(_Type,_PlatformId,_NpcId,_X,_Y)\r\n\r\nEndDefinition()\r\nend\r\n"
        .to_string()
}

/// The script a write starts from: the mod's copy, else the game's (copied), else a skeleton.
fn base_script(data: &CampaignData, platform: u32, npc: u32) -> (PathBuf, Vec<u8>, bool) {
    let name = format!("n{npc}.lua");
    let target = data
        .mod_dir
        .clone()
        .unwrap_or_default()
        .join("script")
        .join(format!("p{platform}"))
        .join(&name);
    if let Some(bytes) = crate::staged::read(&target) {
        return (target, bytes, false);
    }
    let shipped = std::fs::read_dir(data.script_dir(platform))
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .find(|path| {
            path.file_name()
                .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(&name))
        });
    if let Some(bytes) = shipped.and_then(|path| crate::staged::read(&path)) {
        return (target, bytes, true);
    }
    let skeleton = if npc == 0 {
        skeleton_platform_script()
    } else {
        crate::campaign::dialog::skeleton_npc_script()
    };
    (target, skeleton.into_bytes(), true)
}

/// The book a platform has in the mod (its `n0.lua` region), else an empty one.
pub fn load_book(data: &CampaignData, platform: u32) -> QuestBook {
    let (_, bytes, _) = base_script(data, platform, 0);
    read_book(&bytes)
        .filter(|b| b.platform == platform)
        .unwrap_or_else(|| QuestBook::new(platform))
}

/// What a write did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BookWrite {
    pub files: Vec<PathBuf>,
    pub quests: usize,
    pub texts: usize,
}

/// Write the book: the quest and text rows into `data/`, the platform region into `n0.lua`, and
/// the dialog regions into each NPC's script (an NPC the last write gave a dialog and this one
/// does not loses its region). `previous` is the book as it was last written (from
/// [`load_book`]); its rows that the new book no longer has are taken out of the overlays.
pub fn write_book(
    data: &CampaignData,
    book: &mut QuestBook,
    previous: &QuestBook,
    facts: &MapFacts,
) -> Result<BookWrite, String> {
    let Some(mod_dir) = data.mod_dir.clone() else {
        return Err("the project has no mod folder to write the quests into".to_string());
    };
    let table: BTreeSet<u32> = data.quests.keys().copied().collect();
    let own_before = previous.quest_keys();
    // The check must not count the book's own earlier rows as the game's.
    let foreign: BTreeSet<u32> = table.difference(&own_before).copied().collect();
    let findings = book.check(facts, &foreign);
    if let Some(error) = findings.iter().find(|f| f.error) {
        return Err(format!("quest {}: {}", error.quest, error.text));
    }
    for key in book.quest_keys() {
        if foreign.contains(&key) {
            return Err(format!(
                "quest id {key} is the game's own; give the quest a free id"
            ));
        }
    }
    // Texts: the book's previous ids are its own and may be rewritten; every other taken id is
    // left alone.
    let mut own_texts: BTreeSet<u16> = previous.texts().into_iter().map(|t| t.0).collect();
    own_texts.remove(&0);
    let taken: BTreeSet<u16> = data
        .texts
        .keys()
        .copied()
        .filter(|id| !own_texts.contains(id))
        .collect();
    for (id, _, _) in book.texts() {
        if taken.contains(&id) {
            return Err(format!(
                "text id {id} belongs to the game; clear it so the write picks a free one"
            ));
        }
    }
    book.allocate_texts(&taken);

    let mut texts = DocEdits::default();
    let new_texts = book.texts();
    for (id, tag, text) in &new_texts {
        let rows = crate::campaign::edit::NewText {
            text_id: *id,
            tag: tag.clone(),
            text: text.clone(),
            language: data.display_language(),
        }
        .rows_replacing(data)?;
        texts.row_sets.insert((TEXT_TABLE, i64::from(*id)), rows);
    }
    let kept_texts: BTreeSet<u16> = new_texts.iter().map(|t| t.0).collect();
    let dropped_texts: Vec<(u16, i64)> = own_texts
        .difference(&kept_texts)
        .map(|id| (TEXT_TABLE, i64::from(*id)))
        .collect();

    let mut quests = DocEdits::default();
    for row in book.quest_rows() {
        quests
            .rows
            .insert((QUEST_TABLE, i64::from(row.id)), row.fields()?);
    }
    let dropped_quests: Vec<(u16, i64)> = own_before
        .difference(&book.quest_keys())
        .map(|id| (QUEST_TABLE, i64::from(*id)))
        .collect();

    let mut files = Vec::new();
    files.push(crate::campaign::edit::write_merged_dropping(
        &texts,
        &dropped_texts,
        TEXT_TABLE,
        &mod_dir,
    )?);
    files.push(crate::campaign::edit::write_merged_dropping(
        &quests,
        &dropped_quests,
        QUEST_TABLE,
        &mod_dir,
    )?);

    // The platform script.
    let region = cp1252(&book.platform_region());
    files.push(write_region(
        data,
        book.platform,
        0,
        Some(&region),
        Anchor::BeforeEnd,
    )?);
    // The NPC scripts: every NPC of this write, and those of the last one (to clear them).
    let mut npcs: BTreeSet<u32> = book.dialog_npcs().keys().copied().collect();
    npcs.extend(previous.dialog_npcs().keys().copied());
    for npc in npcs {
        let region = book.npc_region(npc).map(|r| cp1252(&r));
        files.push(write_region(
            data,
            book.platform,
            npc,
            region.as_deref(),
            Anchor::BeforeDialogs,
        )?);
    }
    Ok(BookWrite {
        files,
        quests: book.quests.len(),
        texts: new_texts.len(),
    })
}

const TEXT_TABLE: u16 = 2016;
const QUEST_TABLE: u16 = 2061;

/// Splice a region into the mod's copy of a script, check that it parses, and write it.
fn write_region(
    data: &CampaignData,
    platform: u32,
    npc: u32,
    region: Option<&[u8]>,
    anchor: Anchor,
) -> Result<PathBuf, String> {
    let (target, base, _copied) = base_script(data, platform, npc);
    let patched = splice(&base, region, anchor)?;
    let name = format!("n{npc}.lua");
    sf_lua::check(&name, &patched)
        .map_err(|e| format!("{name}: the generated script does not parse: {e}"))?;
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    crate::script::buffer::write_atomic(&target, &patched)
        .map_err(|e| format!("{}: {e}", target.display()))?;
    Ok(target)
}

/// The facts the check reads from a map file (its size and NPC ids) and the item ids the data
/// has.
pub fn map_facts(map: Option<&Path>, items: BTreeSet<u16>) -> MapFacts {
    let mut facts = MapFacts {
        items,
        ..MapFacts::default()
    };
    let Some(bytes) = map.and_then(crate::staged::read) else {
        return facts;
    };
    if let Ok(doc) = sf_map::MapDocument::parse(&bytes) {
        facts.side = map_side(&doc);
    }
    if let Ok(npcs) = crate::campaign::link::npcs_of(&bytes) {
        for (cell, _, npc) in npcs {
            facts.npcs.entry(u32::from(npc)).or_insert(cell);
        }
    }
    facts
}

/// The map's cells per side (the tile layer's `map_size`, as the Map tab reads it).
pub fn map_side(doc: &sf_map::MapDocument) -> u16 {
    doc.views.tile_layer.as_ref().map_or(0, |l| l.map_size)
}

/// The field set of one quest row.
pub fn quest_row_fields(row: &crate::campaign::edit::QuestRow) -> Result<FieldEdits, String> {
    row.fields()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> QuestBook {
        let mut book = QuestBook::new(901);
        let table: BTreeSet<u32> = [1, 2, 1040].into_iter().collect();
        let id = book.add_quest(&table, "The Watchfire");
        let quest = book.quest_mut(id).expect("quest");
        quest.description = "Carry the \"fire\" down the road.".to_string();
        quest.objectives = vec![
            Objective {
                text: "Speak to the keeper".to_string(),
                goal: Goal::TalkTo {
                    npc: 61001,
                    line: "Will you carry it?".to_string(),
                    answer: "I will.".to_string(),
                },
                text_id: 0,
                line_id: 0,
                answer_id: 0,
            },
            Objective {
                text: "Reach the gate".to_string(),
                goal: Goal::Reach {
                    x: 40,
                    y: 50,
                    range: 5,
                },
                text_id: 0,
                line_id: 0,
                answer_id: 0,
            },
        ];
        quest.reward = Reward {
            xp: 150,
            items: vec![532],
            gold: 0,
            silver: 2,
            copper: 0,
        };
        book
    }

    #[test]
    fn a_new_quest_takes_a_free_block_above_the_table() {
        let mut book = QuestBook::new(901);
        let table: BTreeSet<u32> = [5, 1040].into_iter().collect();
        let a = book.add_quest(&table, "A");
        assert_eq!(a, 1056);
        assert_eq!(a % QUEST_BLOCK, 0);
        let b = book.add_quest(&table, "B");
        assert_eq!(
            b,
            a + QUEST_BLOCK,
            "the next quest skips the first one's steps"
        );
        assert_eq!(book.quest(a).map(|q| q.step_id(0)), Some(a + 1));
    }

    #[test]
    fn a_new_quest_starts_without_an_objective() {
        let mut book = QuestBook::new(901);
        let table: BTreeSet<u32> = [5].into_iter().collect();
        let id = book.add_quest(&table, "A");
        let quest = book.quest(id).expect("the quest");
        assert!(
            quest.objectives.is_empty(),
            "the author adds the first objective (owner 2026-11-28)"
        );
        // The check names that next action; it no longer names a character nobody picked.
        let findings = book.check(&MapFacts::default(), &BTreeSet::new());
        let texts: Vec<&str> = findings.iter().map(|f| f.text.as_str()).collect();
        assert!(
            texts.iter().any(|text| text.contains("no objective")),
            "{texts:?}"
        );
        assert!(
            !texts.iter().any(|text| text.contains("pick a character")),
            "{texts:?}"
        );
    }

    #[test]
    fn the_generated_platform_script_parses_and_follows_the_patterns() {
        let mut book = sample();
        book.allocate_texts(&BTreeSet::new());
        let region = book.platform_region();
        let file = splice(
            skeleton_platform_script().as_bytes(),
            Some(region.as_bytes()),
            Anchor::BeforeEnd,
        )
        .expect("splice");
        sf_lua::check("n0.lua", &file).expect("parses");
        let text = String::from_utf8_lossy(&file);
        let q = book.quests.first().expect("quest").id;
        for wanted in [
            format!("QuestBegin{{QuestId = {q}, SubQuestActivate = TRUE}}"),
            format!("QuestState{{QuestId = {}, State = StateActive, UpdateInterval = 10}}", q + 1),
            format!("IsGlobalFlagTrue{{Name = \"OfQ{q}Step1\"}}"),
            format!("QuestSolve{{QuestId = {}, ActivateNextQuest = TRUE}}", q + 2),
            "FigureInRange{X = 40, Y = 50, Range = 5, NpcId = Avatar}".to_string(),
            format!("QuestSolve{{QuestId = {q}}}"),
            format!("SetRewardFlagTrue{{Name = \"OfQ{q}Reward\"}}"),
            format!(
                "QuestRewardsP901.OfQ{q}Reward = {{ XP = {{150}}, Items = {{532}}, Money = {{Gold = 0, Silver = 2, Copper = 0}} }}"
            ),
        ] {
            assert!(text.contains(&wanted), "missing {wanted}\n{text}");
        }
        // The region sits inside the machine, before EndDefinition.
        let region_at = text.find(REGION_BEGIN).expect("region");
        assert!(region_at < text.rfind("EndDefinition()").expect("end"));
        // The model reads back.
        assert_eq!(read_book(&file), Some(book.clone()));
    }

    #[test]
    fn a_second_write_replaces_the_region_and_keeps_the_rest() {
        let mut book = sample();
        book.allocate_texts(&BTreeSet::new());
        let base = "function CreateStateMachine(_Type,_PlatformId,_NpcId,_X,_Y)\r\nBeginDefinition(_Type,_PlatformId,_NpcId,_X,_Y)\r\n-- my own event\r\nOnOneTimeEvent{Conditions = {}, Actions = {}}\r\nEndDefinition()\r\nend\r\n";
        let once = splice(
            base.as_bytes(),
            Some(book.platform_region().as_bytes()),
            Anchor::BeforeEnd,
        )
        .expect("once");
        if let Some(q) = book.quests.first_mut() {
            q.name = "Renamed".to_string();
        }
        let twice = splice(
            &once,
            Some(book.platform_region().as_bytes()),
            Anchor::BeforeEnd,
        )
        .expect("twice");
        let text = String::from_utf8_lossy(&twice);
        assert_eq!(text.matches(REGION_BEGIN).count(), 1);
        assert!(text.contains("Renamed"));
        assert!(text.contains("-- my own event"));
        let removed = splice(&twice, None, Anchor::BeforeEnd).expect("remove");
        assert!(!String::from_utf8_lossy(&removed).contains(REGION_BEGIN));
        sf_lua::check("n0.lua", &removed).expect("parses");
    }

    #[test]
    fn the_npc_dialog_comes_before_the_npcs_own_handlers_and_parses() {
        let mut book = sample();
        if let Some(q) = book.quests.first_mut() {
            q.objectives.push(Objective {
                text: "Bring the ember".to_string(),
                goal: Goal::Deliver {
                    npc: 61001,
                    item: 532,
                    amount: 2,
                    line: "Have you got it?".to_string(),
                    answer: "Take it.".to_string(),
                },
                text_id: 0,
                line_id: 0,
                answer_id: 0,
            });
        }
        let region = book.npc_region(61001).expect("region");
        let base = "function CreateStateMachine(_Type,_PlatformId,_NpcId,_X,_Y)\r\nBeginDefinition(_Type,_PlatformId,_NpcId,_X,_Y)\r\n\tOnBeginDialog\r\n\t{\r\n\t\tConditions = {},\r\n\t\tActions = { Say{Tag = \"x\", String = \"old\"} },\r\n\t}\r\n\tEndDefinition()\r\nend\r\n";
        let file = splice(
            base.as_bytes(),
            Some(region.as_bytes()),
            Anchor::BeforeDialogs,
        )
        .expect("splice");
        sf_lua::check("n61001.lua", &file).expect("parses");
        let text = String::from_utf8_lossy(&file);
        assert!(text.find(REGION_BEGIN) < text.find("String = \"old\""));
        assert!(text.contains("AnswerId = 230"));
        assert!(text.contains("AnswerId = 231"));
        assert!(text.contains("TransferItem{TakeItem = 532, Flag = Take, Amount = 2}"));
        assert!(text.contains("PlayerHasItem{ItemId = 532, Amount = 2}"));
        // The scanner sees the generated handlers as dialog handlers.
        let handlers = crate::campaign::dialog::handlers(&file);
        assert_eq!(handlers.len(), 5, "two begins, two answers, the old begin");
        assert!(book.npc_region(5).is_none());
    }

    #[test]
    fn rows_and_texts_cover_every_step_with_fresh_ids() {
        let mut book = sample();
        let taken: BTreeSet<u16> = [10, 11, 12].into_iter().collect();
        book.allocate_texts(&taken);
        let texts = book.texts();
        let ids: BTreeSet<u16> = texts.iter().map(|t| t.0).collect();
        assert_eq!(ids.len(), texts.len(), "every text has its own id");
        assert!(ids.iter().all(|id| *id > 12));
        let rows = book.quest_rows();
        let q = book.quests.first().expect("quest").id;
        assert_eq!(rows.len(), 3);
        assert_eq!(rows.iter().filter(|r| r.parent == q).count(), 2);
        assert!(texts
            .iter()
            .any(|(_, tag, t)| tag == &format!("ofq{q}_1_say") && t == "Will you carry it?"));
    }

    #[test]
    fn the_check_names_what_blocks_a_write() {
        let mut book = sample();
        let mut facts = MapFacts {
            side: 64,
            npcs: [(61001, (3, 3))].into_iter().collect(),
            items: [532].into_iter().collect(),
        };
        assert!(book
            .check(&facts, &BTreeSet::new())
            .iter()
            .all(|f| !f.error));
        if let Some(q) = book.quests.first_mut() {
            q.objectives.push(Objective {
                text: "Kill".to_string(),
                goal: Goal::Kill { npc: 0 },
                text_id: 0,
                line_id: 0,
                answer_id: 0,
            });
            q.prerequisites.push(77);
        }
        facts.side = 32;
        let findings = book.check(&facts, &BTreeSet::new());
        let errors: Vec<&str> = findings
            .iter()
            .filter(|f| f.error)
            .map(|f| f.text.as_str())
            .collect();
        // The reach goal (40,50) is off a 32-cell map, the kill has no character, 77 is unknown.
        assert_eq!(errors.len(), 3, "{errors:?}");
    }

    #[test]
    fn follow_ups_layers_and_loops() {
        let mut book = QuestBook::new(1);
        let table = BTreeSet::new();
        let a = book.add_quest(&table, "A");
        let b = book.add_quest(&table, "B");
        let c = book.add_quest(&table, "C");
        book.link(a, b).expect("a then b");
        book.link(b, c).expect("b then c");
        book.link(a, c).expect("a then c");
        assert_eq!(book.follow_ups(a), vec![b, c]);
        assert_eq!(book.layers(), vec![vec![a], vec![b], vec![c]]);
        assert!(book.link(c, a).is_err(), "a loop is refused");
        assert!(book.remove_quest(b));
        assert_eq!(
            book.quest(c).map(|q| q.prerequisites.clone()),
            Some(vec![a])
        );
    }

    #[test]
    fn non_ascii_text_survives_the_model_line() {
        let mut book = sample();
        if let Some(q) = book.quests.first_mut() {
            q.name = "Die Wächter – Feuer".to_string();
        }
        let region = cp1252(&book.platform_region());
        let file = splice(
            skeleton_platform_script().as_bytes(),
            Some(&region),
            Anchor::BeforeEnd,
        )
        .expect("splice");
        assert_eq!(
            read_book(&file).and_then(|b| b.quests.first().map(|q| q.name.clone())),
            Some("Die Wächter – Feuer".to_string())
        );
    }
}
