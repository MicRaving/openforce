// SPDX-License-Identifier: GPL-3.0-or-later
//! The `building_collapse` row of the options dialog (ours, DESTRUCT-01): how a fallen building
//! goes. `Classic` is the engine's own look (the building sinks into the ground over its 6 s
//! fall window, 0x0089D5D0); `Pieces` breaks it into the mesh's own parts that fall and rest
//! (`sf_render::collapse`). **Pieces by default** (the owner's order of round 59); a drawing
//! choice only, the sim, the saves and the replays never read it, and it applies at once.
//!
//! The settings file stores the entry's index: `0` = classic, `1` = pieces.

use crate::options::{Honour, Kind, List, Spec};

/// The row's label id (ours; the engine's UI-2 table has no string for it).
pub const LABEL_COLLAPSE: u16 = 0xF0C8;
/// The "classic" entry's label.
pub const LABEL_CLASSIC: u16 = 0xF0C9;
/// The "pieces" entry's label.
pub const LABEL_PIECES: u16 = 0xF0CA;
/// The row's text.
pub const TEXT: &str = "Building collapse";
/// The settings key: `[Graphic] BuildingCollapse`.
pub const KEY: (&str, &str) = ("Graphic", "BuildingCollapse");

/// The row on the old Enhancements page (mode 6, row 7, before the r70 reorder); the dialog shows
/// it as the Graphics page's `BuildingCollapse` checkbox now, and this table keeps its default.
pub const SPEC: Spec = Spec {
    mode: 6,
    row: 7,
    section: KEY.0,
    key: KEY.1,
    label: LABEL_COLLAPSE,
    tip: 0,
    kind: Kind::Choice(List::Collapse),
    default: 1,
    honour: Honour::Now,
};

/// Whether a stored value means the pieces look (anything but classic).
pub fn is_pieces(value: i32) -> bool {
    value != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classic_is_zero_and_everything_else_is_pieces() {
        assert!(!is_pieces(0));
        assert!(is_pieces(1));
        assert!(is_pieces(7));
    }

    #[test]
    fn the_default_is_pieces() {
        assert!(is_pieces(SPEC.default));
    }
}
