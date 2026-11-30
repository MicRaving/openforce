// SPDX-License-Identifier: GPL-3.0-or-later
//! The Map tab's edit journal: which of its two histories took the last edit.
//!
//! The map is edited by e-mapview's terrain editor (heights, tiles, water — its own journal walks
//! those in order) and by e-place's placement records (place, move, delete, duplicate — its own
//! history). The shell has to know which one Ctrl+Z should take, and neither editor can see the
//! other's edits: [`Journal`] records the one that just reported an edit, and the shell asks the
//! other only when the recorded one has nothing left to undo.
//!
//! The undo routing itself is in `crate::app`; this is only the bookkeeping, so it is testable.

/// The map history that took the last edit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MapEdit {
    /// e-mapview's terrain journal: heights, tiles or water.
    #[default]
    Terrain,
    /// e-place's placement history.
    Placements,
}

impl MapEdit {
    /// The word the status line and the tooltips use.
    pub fn label(self) -> &'static str {
        match self {
            MapEdit::Terrain => "map",
            MapEdit::Placements => "placement",
        }
    }
}

/// What took the map's last edit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Journal {
    last: MapEdit,
}

impl Journal {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record that an editor took an edit.
    pub fn note(&mut self, edit: MapEdit) {
        self.last = edit;
    }

    /// The editor the next map undo is aimed at.
    pub fn last(&self) -> MapEdit {
        self.last
    }

    /// A new map starts on the terrain history (a fresh map's placements are not an edit).
    pub fn forget(&mut self) {
        self.last = MapEdit::Terrain;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_journal_remembers_which_editor_took_the_edit() {
        let mut journal = Journal::new();
        assert_eq!(journal.last(), MapEdit::Terrain, "a new map starts there");
        journal.note(MapEdit::Placements);
        assert_eq!(journal.last(), MapEdit::Placements);
        journal.note(MapEdit::Terrain);
        assert_eq!(journal.last(), MapEdit::Terrain);
        journal.forget();
        assert_eq!(journal.last(), MapEdit::Terrain);
    }

    #[test]
    fn both_kinds_are_named() {
        for edit in [MapEdit::Terrain, MapEdit::Placements] {
            assert!(!edit.label().is_empty());
        }
    }
}
