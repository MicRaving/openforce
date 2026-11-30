// SPDX-License-Identifier: GPL-3.0-or-later
//! The particle editor's undo journal: the effect document before each edit, so an edit can be
//! taken back and made again.
//!
//! The journal keeps whole snapshots of the [`FxDoc`] (an effect is a few hundred numbers, so a
//! copy per step is cheap and every edit kind - tree add and remove, a copy in, a parameter, a
//! curve - is undone the same way, without a per-edit inverse to get wrong).
//!
//! **One gesture is one step.** A slider drag, a curve drag or a typed name changes the document
//! over many frames while the pointer is held or the text field has focus. The frames that go on
//! changing the document while such a gesture is in progress are joined to the step the gesture
//! began with: [`History::note`] records a step only when a change starts after a frame that did
//! not continue a gesture.
//!
//! A step is either a document snapshot or a spell cue assignment ([`CueStep`]): the register
//! file's own change, so one undo takes the assignment back and nothing else.
//!
//! The state that owns the journal ([`super::state::ParticlesState`]) decides what a frame is;
//! this module only keeps the two stacks.

use super::doc::FxDoc;

/// The most steps the journal keeps; the oldest is dropped past it.
pub const LIMIT: usize = 200;

/// One spell cue assignment: `line`'s `field` named `old` and now names `new`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CueStep {
    pub line: u32,
    pub field: &'static str,
    pub old: Option<String>,
    pub new: String,
    /// The mod's register file as the editor saw it before; `None` when the mod had no copy.
    pub before: Option<Vec<u8>>,
    /// The register file the assignment made.
    pub after: Vec<u8>,
}

/// One step of the journal.
#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    /// The document as it was (on the undo stack) or as it is redone (on the redo stack).
    Doc(Box<FxDoc>),
    Cue(Box<CueStep>),
}

/// The undo and redo stacks of one effect, plus whether a gesture's step is still open.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct History {
    undo: Vec<Entry>,
    redo: Vec<Entry>,
    /// The step the current gesture began is open: later frames of the same gesture join it.
    open: bool,
}

impl History {
    /// An empty journal.
    pub fn new() -> History {
        History::default()
    }

    /// Record one frame. `before` is the document the frame started from (`None` when the editor
    /// had no effect yet), `changed` says whether the frame changed it, and `continuing` says
    /// whether a gesture is still in progress (the pointer is held, or a text field has focus).
    ///
    /// A change starts a new step unless the gesture's step is already open. A frame that is not
    /// continuing closes the gesture, so the next change is a new step.
    ///
    /// Returns whether a new step was pushed (the project History names it).
    pub fn note(&mut self, before: Option<FxDoc>, changed: bool, continuing: bool) -> bool {
        let mut pushed = false;
        if changed {
            if !self.open {
                if let Some(before) = before {
                    self.push(Entry::Doc(Box::new(before)));
                    pushed = true;
                }
            }
            self.open = continuing;
        } else if !continuing {
            self.open = false;
        }
        pushed
    }

    /// Record a whole step made outside a frame (a new effect or a copy replaces the document; a
    /// scripted billboard changes it). The frame that shows it must not record it again, so the
    /// step is left open for that one frame, which then closes it.
    pub fn record_step(&mut self, before: FxDoc) {
        self.push(Entry::Doc(Box::new(before)));
        self.open = true;
    }

    /// Record a spell cue assignment: a whole step that touches no document.
    pub fn record_cue(&mut self, step: CueStep) {
        self.push(Entry::Cue(Box::new(step)));
        self.open = false;
    }

    /// Drop the open gesture (the document was replaced, so the next change is a new step).
    pub fn close(&mut self) {
        self.open = false;
    }

    /// The step an undo would take back.
    pub fn next_undo(&self) -> Option<&Entry> {
        self.undo.last()
    }

    /// The step a redo would make again.
    pub fn next_redo(&self) -> Option<&Entry> {
        self.redo.last()
    }

    /// Take back the last step: a document step needs the `current` document (it goes onto the
    /// redo stack) and answers the one before it; a cue step moves across as it is, and the caller
    /// has already put the file back. `None` when there is nothing to undo.
    pub fn undo(&mut self, current: Option<&FxDoc>) -> Option<Entry> {
        let entry = Self::shift(&mut self.undo, &mut self.redo, current)?;
        self.trim(false);
        self.open = false;
        Some(entry)
    }

    /// The mirror of [`History::undo`].
    pub fn redo(&mut self, current: Option<&FxDoc>) -> Option<Entry> {
        let entry = Self::shift(&mut self.redo, &mut self.undo, current)?;
        self.trim(true);
        self.open = false;
        Some(entry)
    }

    /// Move the top of `from` onto `to`, a document step leaving the current document behind.
    fn shift(from: &mut Vec<Entry>, to: &mut Vec<Entry>, current: Option<&FxDoc>) -> Option<Entry> {
        if matches!(from.last(), Some(Entry::Doc(_))) && current.is_none() {
            return None;
        }
        let entry = from.pop()?;
        match (&entry, current) {
            (Entry::Doc(_), Some(current)) => to.push(Entry::Doc(Box::new(current.clone()))),
            _ => to.push(entry.clone()),
        }
        Some(entry)
    }

    /// Whether an undo would change anything.
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// Whether a redo would change anything.
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// The number of steps that can be undone.
    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }

    /// Forget everything (a fresh start).
    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.open = false;
    }

    /// A new edit ends the redo branch.
    fn push(&mut self, entry: Entry) {
        self.undo.push(entry);
        self.redo.clear();
        self.trim(true);
    }

    /// Keep the stacks within [`LIMIT`], dropping the oldest entries.
    fn trim(&mut self, undo: bool) {
        let stack = if undo { &mut self.undo } else { &mut self.redo };
        if stack.len() > LIMIT {
            let excess = stack.len() - LIMIT;
            stack.drain(0..excess);
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    fn named(name: &str) -> FxDoc {
        FxDoc::scratch(name, None)
    }

    /// The document an undo of `current` answers.
    fn back(history: &mut History, current: &FxDoc) -> Option<FxDoc> {
        match history.undo(Some(current))? {
            Entry::Doc(doc) => Some(*doc),
            Entry::Cue(_) => None,
        }
    }

    /// The document a redo of `current` answers.
    fn forth(history: &mut History, current: &FxDoc) -> Option<FxDoc> {
        match history.redo(Some(current))? {
            Entry::Doc(doc) => Some(*doc),
            Entry::Cue(_) => None,
        }
    }

    fn cue_step() -> CueStep {
        CueStep {
            line: 18,
            field: "hit",
            old: Some("Pain".to_string()),
            new: "Ember".to_string(),
            before: None,
            after: b"x".to_vec(),
        }
    }

    #[test]
    fn a_cue_step_moves_across_without_a_document() {
        let mut history = History::new();
        history.record_cue(cue_step());
        assert!(matches!(history.next_undo(), Some(Entry::Cue(_))));
        assert!(history.undo(None).is_some());
        assert!(matches!(history.next_redo(), Some(Entry::Cue(_))));
        assert!(history.redo(None).is_some());
        // A document step cannot be taken back without a current document.
        history.record_step(named("A"));
        assert!(history.undo(None).is_none());
        assert_eq!(history.undo_len(), 2, "the refused step stays");
    }

    #[test]
    fn a_change_is_one_step_and_undo_returns_the_step_before() {
        let mut history = History::new();
        assert!(!history.can_undo());
        history.note(Some(named("A")), true, false);
        assert!(history.can_undo());
        let back = back(&mut history, &named("B")).expect("one step");
        assert_eq!(back.name, "A");
        assert!(!history.can_undo());
        assert!(history.can_redo());
    }

    #[test]
    fn redo_returns_the_undone_document_and_a_new_edit_ends_it() {
        let mut history = History::new();
        history.note(Some(named("A")), true, false);
        let previous = back(&mut history, &named("B")).expect("undo");
        let forward = forth(&mut history, &previous).expect("redo");
        assert_eq!(forward.name, "B");
        assert!(history.can_undo());
        assert!(!history.can_redo());
        // Undo again, then a new edit: the redo branch is gone.
        let _ = history.undo(Some(&forward));
        history.note(Some(named("A")), true, false);
        assert!(!history.can_redo(), "a new edit ends the redo branch");
    }

    #[test]
    fn a_gesture_of_many_frames_is_one_step() {
        let mut history = History::new();
        // A drag: the press frame changes nothing, the moves change the document, the release
        // does not change it and does not continue.
        history.note(Some(named("A")), false, true);
        history.note(Some(named("A")), true, true);
        history.note(Some(named("A1")), true, true);
        history.note(Some(named("A2")), true, true);
        history.note(Some(named("A3")), false, false);
        assert_eq!(history.undo_len(), 1, "one drag is one step");
        let back = back(&mut history, &named("A3")).expect("the drag");
        assert_eq!(back.name, "A", "the step is the state before the drag");
    }

    #[test]
    fn a_typed_name_is_one_step_and_a_later_click_is_another() {
        let mut history = History::new();
        // Three keystrokes with the field focused, then the click that leaves it.
        history.note(Some(named("A")), true, true);
        history.note(Some(named("Ab")), true, true);
        history.note(Some(named("Abc")), true, true);
        history.note(Some(named("Abc")), false, false);
        // A button press on a later frame: a separate step.
        history.note(Some(named("Abc")), true, false);
        assert_eq!(history.undo_len(), 2);
    }

    #[test]
    fn a_frame_that_only_continues_a_gesture_does_not_record_a_step() {
        let mut history = History::new();
        history.note(Some(named("A")), false, true);
        history.note(Some(named("A")), false, true);
        assert!(!history.can_undo(), "pressing without changing is no edit");
    }

    #[test]
    fn a_recorded_whole_step_is_not_recorded_again_by_its_own_frame() {
        let mut history = History::new();
        // A copy replaces the document outside the frame: recorded, the gesture left open.
        history.record_step(named("Old"));
        assert_eq!(history.undo_len(), 1);
        // The frame that shows the copy sees a change: it must not add a second step.
        history.note(Some(named("Old")), true, false);
        assert_eq!(history.undo_len(), 1);
        // The next frame is closed, so a real edit after it is a step of its own.
        history.note(Some(named("New")), false, false);
        history.note(Some(named("New")), true, false);
        assert_eq!(history.undo_len(), 2);
    }

    #[test]
    fn the_journal_is_bounded_and_clear_forgets_it() {
        let mut history = History::new();
        for index in 0..(LIMIT + 25) {
            history.note(Some(named(&format!("{index}"))), true, false);
        }
        assert_eq!(history.undo_len(), LIMIT);
        history.clear();
        assert!(!history.can_undo());
        assert!(!history.can_redo());
    }

    #[test]
    fn nothing_to_undo_or_redo_says_so() {
        let mut history = History::new();
        assert!(history.undo(Some(&named("X"))).is_none());
        assert!(history.redo(Some(&named("X"))).is_none());
    }
}
