// SPDX-License-Identifier: GPL-3.0-or-later
//! The script editor's keyboard shortcuts as plain data: which Ctrl (Cmd on macOS) combination
//! means which action.
//!
//! The view takes these key presses with egui's `consume_key` before the text widget sees them, so
//! Ctrl+Z is the script's undo and not the widget's, except in a focused Find or Go to field, where
//! [`left_to_field`] hands undo and redo back to that field. The order of [`consumable`] matters: a
//! consume for Ctrl+Z also matches Ctrl+Shift+Z, so the Shift form is tried first. [`shortcut_for`]
//! applies the same first-match rule, so the order is tested without a window. Ctrl+S is not here:
//! it is the editor's one project Save (the command registry's, and rebindable there).

use egui::{Key, Modifiers};

/// What a shortcut asks the editor to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shortcut {
    Undo,
    Redo,
    Find,
    GoTo,
}

/// The shortcuts in the order the view must try them: `(modifiers, key, action)`.
pub fn consumable() -> [(Modifiers, Key, Shortcut); 5] {
    let ctrl = Modifiers::COMMAND;
    let ctrl_shift = Modifiers::COMMAND | Modifiers::SHIFT;
    [
        (ctrl_shift, Key::Z, Shortcut::Redo),
        (ctrl, Key::Z, Shortcut::Undo),
        (ctrl, Key::Y, Shortcut::Redo),
        (ctrl, Key::F, Shortcut::Find),
        (ctrl, Key::G, Shortcut::GoTo),
    ]
}

/// Whether `shortcut` is left to the text field that has the keyboard, instead of taken for the
/// script. Undo and redo belong to a focused single-line field (the Find text, the Go to line):
/// egui's text widget undoes and redoes its own text, so Ctrl+Z in the Find field clears the search
/// text back, not the script. The other shortcuts (find, go to) still act in any field, and
/// the script's undo waits for the code view (`in_field` false).
pub fn left_to_field(shortcut: Shortcut, in_field: bool) -> bool {
    in_field && matches!(shortcut, Shortcut::Undo | Shortcut::Redo)
}

/// The action a press of `key` with `pressed` held down means, if any. This is the first entry of
/// [`consumable`] whose modifiers the press satisfies, the same rule egui applies to a consume.
pub fn shortcut_for(pressed: Modifiers, key: Key) -> Option<Shortcut> {
    consumable()
        .into_iter()
        .find(|(modifiers, k, _)| *k == key && pressed.matches_logically(*modifiers))
        .map(|(_, _, shortcut)| shortcut)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_editor_shortcuts_mean_what_the_user_expects() {
        let ctrl = Modifiers::COMMAND;
        let ctrl_shift = Modifiers::COMMAND | Modifiers::SHIFT;
        assert_eq!(shortcut_for(ctrl, Key::Z), Some(Shortcut::Undo));
        assert_eq!(shortcut_for(ctrl_shift, Key::Z), Some(Shortcut::Redo));
        assert_eq!(shortcut_for(ctrl, Key::Y), Some(Shortcut::Redo));
        // Ctrl+S is not the script editor's: the registry's one project Save answers it.
        assert_eq!(shortcut_for(ctrl, Key::S), None);
        assert_eq!(shortcut_for(ctrl, Key::F), Some(Shortcut::Find));
        assert_eq!(shortcut_for(ctrl, Key::G), Some(Shortcut::GoTo));
    }

    #[test]
    fn plain_keys_and_other_letters_are_left_to_the_editor() {
        assert_eq!(shortcut_for(Modifiers::NONE, Key::Z), None);
        assert_eq!(shortcut_for(Modifiers::NONE, Key::S), None);
        assert_eq!(shortcut_for(Modifiers::COMMAND, Key::A), None);
        assert_eq!(shortcut_for(Modifiers::SHIFT, Key::F), None);
    }

    /// In the Find or Go to field, undo and redo go to the field; in the code view they undo the
    /// script; the other shortcuts keep their meaning in a field.
    #[test]
    fn undo_and_redo_in_a_field_go_to_the_field() {
        assert!(left_to_field(Shortcut::Undo, true));
        assert!(left_to_field(Shortcut::Redo, true));
        assert!(!left_to_field(Shortcut::Undo, false));
        assert!(!left_to_field(Shortcut::Redo, false));
        assert!(!left_to_field(Shortcut::Find, true));
        assert!(!left_to_field(Shortcut::GoTo, true));
    }

    #[test]
    fn the_shift_form_of_undo_is_tried_before_plain_undo() {
        let table = consumable();
        let shift_z = table.iter().position(|(m, k, _)| *k == Key::Z && m.shift);
        let plain_z = table.iter().position(|(m, k, _)| *k == Key::Z && !m.shift);
        assert!(shift_z < plain_z, "Ctrl+Shift+Z must come before Ctrl+Z");
    }
}
