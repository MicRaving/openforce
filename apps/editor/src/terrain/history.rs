// SPDX-License-Identifier: GPL-3.0-or-later
//! The undo history: strokes, not cells.
//!
//! One entry is one stroke — everything a pointer drag (or one scripted step) changed — as a
//! list of [`CellChange`]s. Undo replays the changes backwards (`after` -> `before`), redo
//! forwards. A stroke that changed no cell is not recorded, so Ctrl+Z always undoes something
//! visible.
//!
//! The history is bounded ([`MAX_ENTRIES`]): the oldest stroke is dropped when a new one pushes
//! past the cap, so a long session cannot grow without bound.

use super::brush::CellChange;

/// How many strokes the history keeps.
pub const MAX_ENTRIES: usize = 256;

/// The undo and redo stacks.
#[derive(Default)]
pub struct History {
    undo: Vec<Vec<CellChange>>,
    redo: Vec<Vec<CellChange>>,
}

impl History {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a finished stroke. A new stroke clears the redo stack (the branch is abandoned).
    pub fn push(&mut self, stroke: Vec<CellChange>) {
        if stroke.is_empty() {
            return;
        }
        self.redo.clear();
        self.undo.push(stroke);
        if self.undo.len() > MAX_ENTRIES {
            self.undo.remove(0);
        }
    }

    /// The stroke Ctrl+Z undoes, taken off the undo stack.
    pub fn take_undo(&mut self) -> Option<Vec<CellChange>> {
        let stroke = self.undo.pop()?;
        self.redo.push(stroke.clone());
        Some(stroke)
    }

    /// The stroke Ctrl+Y redoes, taken off the redo stack.
    pub fn take_redo(&mut self) -> Option<Vec<CellChange>> {
        let stroke = self.redo.pop()?;
        self.undo.push(stroke.clone());
        Some(stroke)
    }

    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }

    pub fn redo_len(&self) -> usize {
        self.redo.len()
    }

    /// Forget everything (a new map was opened).
    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(x: u16, before: u16, after: u16) -> CellChange {
        CellChange {
            x,
            y: 0,
            before,
            after,
        }
    }

    #[test]
    fn undo_and_redo_walk_the_strokes_in_order() {
        let mut h = History::new();
        h.push(vec![change(1, 10, 20)]);
        h.push(vec![change(2, 30, 40)]);
        assert_eq!(h.undo_len(), 2);
        assert_eq!(h.take_undo().map(|s| s[0].after), Some(40));
        assert_eq!(h.take_undo().map(|s| s[0].after), Some(20));
        assert_eq!(h.take_undo(), None);
        assert_eq!(h.redo_len(), 2);
        assert_eq!(h.take_redo().map(|s| s[0].after), Some(20));
        assert_eq!(h.take_redo().map(|s| s[0].after), Some(40));
        assert_eq!(h.take_redo(), None);
    }

    #[test]
    fn an_empty_stroke_is_not_recorded_and_a_new_stroke_drops_the_redo_branch() {
        let mut h = History::new();
        h.push(Vec::new());
        assert_eq!(h.undo_len(), 0);
        h.push(vec![change(1, 1, 2)]);
        h.take_undo();
        assert_eq!(h.redo_len(), 1);
        h.push(vec![change(3, 3, 4)]);
        assert_eq!(h.redo_len(), 0, "the abandoned branch is gone");
    }

    #[test]
    fn the_history_is_bounded() {
        let mut h = History::new();
        for i in 0..(MAX_ENTRIES + 10) {
            h.push(vec![change(i as u16, 0, 1)]);
        }
        assert_eq!(h.undo_len(), MAX_ENTRIES);
    }
}
