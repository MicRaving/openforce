// SPDX-License-Identifier: GPL-3.0-or-later
//! The project-wide History (UX-06): one ordered list of **named steps** across the editors that
//! keep a hook, a cursor naming the steps that are applied, and jump-to-step.
//!
//! Owner's design (2026-11-25, `target/editorux12/REPORT.md` UX-06 and `§5.1`): "project-wide
//! linear history with named entries" in the dock's History tab and behind the title bar's
//! Undo/Redo; the per-tab Undo rows of an editor that joins the history go away.
//!
//! # The hook
//!
//! An editor keeps one undo stack of its own (e-mapview's terrain journal, e-place's placement
//! history, the table document's snapshots). It joins the project history with a [`Hook`]: at the
//! exact moment it pushes an undo entry it calls [`Hook::note`] with the [`Owner`] and a sentence
//! a person can read ("raise: 480 cells"). The shell drains the hook after the frame
//! ([`Hook::take`]) and records each name with [`History::record`]. One edit, one step; an undo or
//! a redo of that editor must not note anything, or the list would count the same edit twice.
//!
//! The table document has a single commit point instead of a per-call hook; it names every commit
//! from the difference it made, and a caller that knows better wraps its edit in
//! `TableDoc::as_step` (the Factions editor names the building it changed).
//!
//! An editor without a hook would keep its own undo row: the history only lists steps it can
//! route back to a stack.
//!
//! # The cursor
//!
//! `cursor` is the number of applied steps, so it is also the index of the first step a redo would
//! bring back. [`History::undo_step`] and [`History::redo_step`] name the one Ctrl+Z / Ctrl+Y takes,
//! and [`History::plan`] says how many undos and redos a click on a row costs. Because every
//! editor's stack is pushed in the same order as the list, jumping is always "take the top steps
//! back one at a time, then redo forwards", never a random access into one editor's stack.

use crate::sections::{Route, Tab};

/// How many steps the list keeps. Older steps fall off the front, as each editor's own history has
/// its bound; the count is larger than the table document's 256 so a long session still shows the
/// map edits around a long data edit.
pub const MAX_STEPS: usize = 400;

/// Which editor's stack a step lives on: what undo routes to, and where a jump takes the reader.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Owner {
    /// e-mapview's terrain journal: heights, tiles and water bodies.
    MapTerrain,
    /// e-place's placement history: start buildings, units, objects, monuments, portals, starts.
    MapPlacements,
    /// The Game data editor's table document.
    GameData,
    /// The Factions editor: the same table document, under the faction's name.
    Faction,
    /// The Factions editor's AI profiles: the mod's `ai/profiles.json`, a document of its own
    /// with its own stack (EDITOR-FACTION-14).
    FactionAi,
    /// The Spells editor's own document (chunk 2002). UX-16 gives the editor a rail item of its
    /// own, so its steps name that editor rather than Game data; the cue register's file write is
    /// not a document commit and keeps its own notice.
    Spells,
    /// The Cutscenes editor: the script patches a timeline edit makes.
    Cutscene,
    /// The Campaign editor: one quest-book or text edit (UX-18).
    Campaign,
    /// The Scripts editor: one committed edit of the open script's buffer (UX-19).
    Scripts,
    /// The Effects editor: one edit of the effect, or one spell cue assignment (EDT-06).
    Effect,
    /// The saved-game quest book (EDAUD-02): one applied edit of the open save, shown on the
    /// Campaign tab like the Campaign editor's own steps.
    SaveGame,
    /// The Assets hub's import records: one licence write (EDAUD-06).
    Assets,
    /// The project file's own fields: name, version, dependencies, Play settings (EDAUD-06).
    Project,
}

impl Owner {
    /// The word the dock's row and the title bar's hover use.
    pub fn title(self) -> &'static str {
        match self {
            Owner::MapTerrain | Owner::MapPlacements => "Map",
            Owner::GameData => "Game data",
            Owner::Faction | Owner::FactionAi => "Factions",
            Owner::Spells => "Spells",
            Owner::Cutscene => "Cutscenes",
            Owner::Campaign => "Campaign",
            Owner::Scripts => "Scripts",
            Owner::Effect => "Effects",
            Owner::SaveGame => "Save game",
            Owner::Assets => "Assets",
            Owner::Project => "Project",
        }
    }

    /// A stable id for tests and logs (`map`, `place`, `data`, `faction`).
    #[allow(dead_code)] // The spec and the tests name an owner by this id; the frame uses `title`.
    pub fn id(self) -> &'static str {
        match self {
            Owner::MapTerrain => "map",
            Owner::MapPlacements => "place",
            Owner::GameData => "data",
            Owner::Faction => "faction",
            Owner::FactionAi => "faction-ai",
            Owner::Spells => "spells",
            Owner::Cutscene => "cutscene",
            Owner::Campaign => "campaign",
            Owner::Scripts => "scripts",
            Owner::Effect => "effect",
            Owner::SaveGame => "save-game",
            Owner::Assets => "assets",
            Owner::Project => "project",
        }
    }

    /// Whether the step belongs to the map (a new map forgets those steps).
    pub fn is_map(self) -> bool {
        matches!(self, Owner::MapTerrain | Owner::MapPlacements)
    }

    /// Where a jump shows the step: the editor whose stack owns it.
    pub fn route(self) -> Route {
        match self {
            Owner::MapTerrain | Owner::MapPlacements => Route::tab(Tab::Map),
            Owner::GameData => Route::tab(Tab::Data),
            // The faction editor has its own rail item (UX-11); a Faction step opens it.
            Owner::Faction | Owner::FactionAi => Route::tab(Tab::Factions),
            // The spell editor has its own rail item (UX-16); a Spells step opens it.
            Owner::Spells => Route::tab(Tab::Spells),
            Owner::Cutscene => Route::tab(Tab::Cinematics),
            Owner::Campaign => Route::tab(Tab::Campaign),
            Owner::Scripts => Route::tab(Tab::Scripts),
            Owner::Effect => Route::tab(Tab::Particles),
            // The book is a fold of the Campaign tab (UX-18); its steps open it there.
            Owner::SaveGame => Route::tab(Tab::Campaign),
            Owner::Assets => Route::tab(Tab::Assets),
            // The project's fields live on the Project rail item (UX-22).
            Owner::Project => Route::tab(Tab::ModSettings),
        }
    }
}

/// One named edit: which editor's stack it is on, and the sentence that names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    owner: Owner,
    name: String,
}

impl Step {
    pub fn new(owner: Owner, name: impl Into<String>) -> Self {
        Self {
            owner,
            name: name.into(),
        }
    }

    pub fn owner(&self) -> Owner {
        self.owner
    }

    pub fn name(&self) -> &str {
        &self.name
    }
}

/// How many undos and redos reach a step. Both zero when that step is already the last applied one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Jump {
    pub undo: usize,
    pub redo: usize,
}

/// The project-wide history: the steps, newest last, and how many of them are applied.
#[derive(Clone, Debug, Default)]
pub struct History {
    steps: Vec<Step>,
    cursor: usize,
}

impl History {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record an edit a hooked editor just committed. A step recorded after an undo drops the
    /// steps that were taken back, exactly as the editor drops its own redo stack.
    pub fn record(&mut self, owner: Owner, name: impl Into<String>) {
        self.steps.truncate(self.cursor);
        self.steps.push(Step::new(owner, name));
        if self.steps.len() > MAX_STEPS {
            let excess = self.steps.len() - MAX_STEPS;
            self.steps.drain(0..excess);
        }
        self.cursor = self.steps.len();
    }

    /// The steps, oldest first.
    pub fn steps(&self) -> &[Step] {
        &self.steps
    }

    /// How many steps are applied: the index of the first step a redo brings back.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    pub fn len(&self) -> usize {
        self.steps.len()
    }

    /// Whether an undo would take a step back.
    pub fn can_undo(&self) -> bool {
        self.cursor > 0
    }

    pub fn can_redo(&self) -> bool {
        self.cursor < self.steps.len()
    }

    /// The step Ctrl+Z would take back.
    pub fn undo_step(&self) -> Option<&Step> {
        self.steps.get(self.cursor.checked_sub(1)?)
    }

    /// The step Ctrl+Y would bring back.
    pub fn redo_step(&self) -> Option<&Step> {
        self.steps.get(self.cursor)
    }

    /// Take the cursor back one step, returning the step whose undo is now owed. The caller has
    /// already undone it on its owner's stack.
    pub fn step_back(&mut self) -> Option<Step> {
        let step = self.undo_step().cloned()?;
        self.cursor -= 1;
        Some(step)
    }

    /// Move the cursor forward one step, returning the step whose redo is now owed.
    pub fn step_forward(&mut self) -> Option<Step> {
        let step = self.redo_step().cloned()?;
        self.cursor += 1;
        Some(step)
    }

    /// How many undos and redos make step `index` the last applied one; `None` when there is no
    /// such step.
    pub fn plan(&self, index: usize) -> Option<Jump> {
        if index >= self.steps.len() {
            return None;
        }
        let target = index + 1;
        Some(match self.cursor.cmp(&target) {
            std::cmp::Ordering::Greater => Jump {
                undo: self.cursor - target,
                redo: 0,
            },
            std::cmp::Ordering::Less => Jump {
                undo: 0,
                redo: target - self.cursor,
            },
            std::cmp::Ordering::Equal => Jump::default(),
        })
    }

    /// Forget everything (a new project, or one opened from a file).
    pub fn forget(&mut self) {
        self.steps.clear();
        self.cursor = 0;
    }

    /// Forget the steps `drop` names (a new map, a reloaded database), keeping the rest in order
    /// and the cursor on the same applied step.
    pub fn forget_where(&mut self, drop: impl Fn(Owner) -> bool) {
        let mut kept = Vec::with_capacity(self.steps.len());
        let mut cursor = 0;
        for (at, step) in self.steps.drain(..).enumerate() {
            if drop(step.owner()) {
                continue;
            }
            if at < self.cursor {
                cursor += 1;
            }
            kept.push(step);
        }
        self.steps = kept;
        self.cursor = cursor;
    }

    /// Forget the map's steps: the open map changed, so its stacks are gone with it.
    pub fn forget_map(&mut self) {
        self.forget_where(Owner::is_map);
    }

    /// Forget the table document's steps (Game data and Factions): a reloaded document has none of
    /// them any more.
    pub fn forget_data(&mut self) {
        self.forget_where(|owner| matches!(owner, Owner::GameData | Owner::Faction));
    }

    /// Forget the script editor's steps: a different script was opened, so its buffer is gone.
    pub fn forget_scripts(&mut self) {
        self.forget_where(|owner| owner == Owner::Scripts);
    }
}

/// The queue an editor fills when it commits an edit, drained by the shell once per frame.
///
/// See the module's "The hook": note exactly when the editor pushes one undo entry, never on an
/// undo or a redo. A refused edit notes nothing.
#[derive(Clone, Debug, Default)]
pub struct Hook {
    steps: Vec<Step>,
}

impl Hook {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record one committed edit.
    pub fn note(&mut self, owner: Owner, name: impl Into<String>) {
        self.steps.push(Step::new(owner, name));
    }

    /// Take everything noted since the last drain, oldest first.
    pub fn take(&mut self) -> Vec<Step> {
        std::mem::take(&mut self.steps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(history: &History) -> Vec<&str> {
        history.steps().iter().map(Step::name).collect()
    }

    #[test]
    fn a_recorded_edit_is_one_named_applied_step() {
        let mut history = History::new();
        assert!(!history.can_undo());
        assert!(!history.can_redo());
        history.record(Owner::MapTerrain, "raise: 4 cells");
        history.record(Owner::GameData, "cost 120 -> 100");
        assert_eq!(names(&history), ["raise: 4 cells", "cost 120 -> 100"]);
        assert_eq!(history.cursor(), 2);
        assert_eq!(history.undo_step().map(Step::name), Some("cost 120 -> 100"));
        assert_eq!(history.undo_step().map(Step::owner), Some(Owner::GameData));
        assert!(history.can_undo());
        assert!(!history.can_redo());
    }

    #[test]
    fn undo_and_redo_move_the_cursor_without_losing_names() {
        let mut history = History::new();
        history.record(Owner::MapTerrain, "one");
        history.record(Owner::Faction, "two");
        let taken = history.step_back().expect("an undo");
        assert_eq!(taken.name(), "two");
        assert_eq!(taken.owner(), Owner::Faction);
        assert_eq!(history.cursor(), 1);
        assert_eq!(history.redo_step().map(Step::name), Some("two"));
        let forward = history.step_forward().expect("a redo");
        assert_eq!(forward.name(), "two");
        assert_eq!(history.cursor(), 2);
        assert!(history.step_forward().is_none());
        assert!(history.step_back().is_some());
        assert!(history.step_back().is_some());
        assert!(history.step_back().is_none());
        assert_eq!(history.steps().len(), 2, "the steps are kept for redo");
    }

    #[test]
    fn an_edit_after_an_undo_drops_the_redo_branch() {
        let mut history = History::new();
        history.record(Owner::MapTerrain, "one");
        history.record(Owner::GameData, "two");
        history.step_back();
        history.record(Owner::Faction, "three");
        assert_eq!(names(&history), ["one", "three"]);
        assert_eq!(history.cursor(), 2);
        assert!(!history.can_redo());
    }

    #[test]
    fn a_jump_plan_counts_the_steps_between() {
        let mut history = History::new();
        for name in ["one", "two", "three"] {
            history.record(Owner::GameData, name);
        }
        assert_eq!(history.plan(0), Some(Jump { undo: 2, redo: 0 }));
        assert_eq!(history.plan(1), Some(Jump { undo: 1, redo: 0 }));
        assert_eq!(history.plan(2), Some(Jump::default()));
        assert_eq!(history.plan(3), None);
        history.step_back();
        history.step_back();
        assert_eq!(history.plan(2), Some(Jump { undo: 0, redo: 2 }));
        assert_eq!(
            history.plan(0),
            Some(Jump::default()),
            "step 0 is the last applied one after two undos"
        );
    }

    #[test]
    fn the_oldest_steps_fall_off_at_the_bound() {
        let mut history = History::new();
        for i in 0..MAX_STEPS {
            history.record(Owner::GameData, format!("step {i}"));
        }
        assert_eq!(history.len(), MAX_STEPS);
        assert_eq!(history.cursor(), MAX_STEPS);
        history.record(Owner::GameData, "newest");
        assert_eq!(history.len(), MAX_STEPS);
        assert_eq!(history.cursor(), MAX_STEPS);
        assert_eq!(history.steps()[0].name(), "step 1");
        assert_eq!(history.steps()[MAX_STEPS - 1].name(), "newest");
        // The cursor still names the same applied step after the front fell off.
        assert_eq!(history.undo_step().map(Step::name), Some("newest"));
    }

    #[test]
    fn forgetting_a_project_empties_the_list() {
        let mut history = History::new();
        history.record(Owner::MapTerrain, "one");
        history.step_back();
        history.forget();
        assert!(history.is_empty());
        assert_eq!(history.cursor(), 0);
        assert!(!history.can_undo());
        assert!(!history.can_redo());
    }

    #[test]
    fn forgetting_the_map_keeps_the_other_steps_and_the_cursor_on_its_step() {
        let mut history = History::new();
        history.record(Owner::MapTerrain, "map one");
        history.record(Owner::GameData, "data one");
        history.record(Owner::MapPlacements, "map two");
        history.record(Owner::Faction, "faction one");
        // Two applied steps are dropped below the cursor: the cursor follows the same step.
        history.forget_map();
        assert_eq!(names(&history), ["data one", "faction one"]);
        assert_eq!(history.cursor(), 2);
        assert_eq!(history.undo_step().map(Step::name), Some("faction one"));
        // A reloaded table document forgets both its owners: the applied data step goes and the
        // undone faction step goes with it (it would have nothing to redo on the new document).
        history.step_back();
        assert_eq!(history.cursor(), 1);
        history.forget_data();
        assert!(history.is_empty());
        assert_eq!(history.cursor(), 0);
        assert!(!history.can_redo());
    }

    #[test]
    fn the_table_documents_steps_are_forgotten_by_owner() {
        let mut history = History::new();
        history.record(Owner::GameData, "data");
        history.record(Owner::Faction, "faction");
        history.record(Owner::MapTerrain, "map");
        history.forget_data();
        assert_eq!(names(&history), ["map"]);
        assert_eq!(history.cursor(), 1);
    }

    #[test]
    fn a_hook_hands_its_steps_over_once_in_order() {
        let mut hook = Hook::new();
        assert!(hook.take().is_empty(), "a fresh hook notes nothing");
        hook.note(Owner::MapTerrain, "first");
        hook.note(Owner::GameData, "second");
        let taken = hook.take();
        assert_eq!(taken.len(), 2);
        assert_eq!(taken[0].name(), "first");
        assert_eq!(taken[1].owner(), Owner::GameData);
        assert!(hook.take().is_empty(), "a drain happens once per frame");
    }

    #[test]
    fn every_owner_is_named_and_points_at_an_editor() {
        for owner in [
            Owner::MapTerrain,
            Owner::MapPlacements,
            Owner::GameData,
            Owner::Faction,
            Owner::FactionAi,
            Owner::Spells,
            Owner::Cutscene,
            Owner::Campaign,
            Owner::Scripts,
            Owner::Effect,
            Owner::SaveGame,
            Owner::Assets,
            Owner::Project,
        ] {
            assert!(!owner.title().is_empty());
            assert!(!owner.id().is_empty());
            assert!(owner.route().tab_of().is_some(), "{}", owner.id());
        }
        assert!(Owner::MapTerrain.is_map() && Owner::MapPlacements.is_map());
        assert!(
            !Owner::GameData.is_map()
                && !Owner::Faction.is_map()
                && !Owner::Spells.is_map()
                && !Owner::Cutscene.is_map()
                && !Owner::Campaign.is_map()
                && !Owner::Scripts.is_map()
                && !Owner::Effect.is_map()
                && !Owner::SaveGame.is_map()
                && !Owner::Assets.is_map()
                && !Owner::Project.is_map()
        );
        assert_eq!(
            Owner::Faction.route(),
            Route::tab(Tab::Factions),
            "a faction step shows the faction editor"
        );
        assert_eq!(
            Owner::Spells.route(),
            Route::tab(Tab::Spells),
            "a spell step shows the spell editor's own rail view"
        );
        assert_eq!(
            Owner::Cutscene.route(),
            Route::tab(Tab::Cinematics),
            "a cutscene step shows the cutscene editor"
        );
        assert_eq!(
            Owner::Campaign.route(),
            Route::tab(Tab::Campaign),
            "a campaign step shows the campaign editor"
        );
        assert_eq!(
            Owner::Scripts.route(),
            Route::tab(Tab::Scripts),
            "a script step shows the script editor"
        );
        assert_eq!(
            Owner::Effect.route(),
            Route::tab(Tab::Particles),
            "an effect step shows the effects editor"
        );
        assert_eq!(Owner::Effect.title(), "Effects");
        assert_eq!(Owner::Cutscene.title(), "Cutscenes");
        assert_eq!(Owner::Campaign.title(), "Campaign");
        assert_eq!(Owner::Scripts.title(), "Scripts");
        assert_eq!(Owner::SaveGame.title(), "Save game");
        assert_eq!(
            Owner::SaveGame.route(),
            Route::tab(Tab::Campaign),
            "a save-game step shows the Campaign tab's book"
        );
        assert_eq!(
            Owner::Assets.route(),
            Route::tab(Tab::Assets),
            "an assets step shows the Assets hub"
        );
        assert_eq!(
            Owner::Project.route(),
            Route::tab(Tab::ModSettings),
            "a project step shows the Project rail item"
        );
    }

    #[test]
    fn forgetting_the_scripts_keeps_the_other_steps_and_the_cursor() {
        let mut history = History::new();
        history.record(Owner::Scripts, "Quest.lua: typed");
        history.record(Owner::MapTerrain, "raise: 4 cells");
        history.record(Owner::Scripts, "Patch.lua: typed");
        assert_eq!(history.cursor(), 3);
        history.forget_scripts();
        assert_eq!(names(&history), ["raise: 4 cells"]);
        assert_eq!(history.cursor(), 1);
        assert_eq!(history.undo_step().map(Step::name), Some("raise: 4 cells"));
    }
}
