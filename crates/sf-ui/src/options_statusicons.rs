// SPDX-License-Identifier: GPL-3.0-or-later
//! The `ExtendedStatusIcons` row of the Game page (ours, icons-r70, UI-01-81b; idea from the mod
//! BetterIcons by Somka): the portrait shows up to 18 buffs and 18 debuffs, each with a bar of its
//! time left and the seconds below ten. **Off by default**: the original's four a side
//! (UI-01-81). A drawing choice only, the sim never reads it, and it applies at once.

use crate::options::{Honour, Kind, List, Spec};

/// The row's label id (ours; the engine's UI-2 table has no string for it).
pub const LABEL_STATUS_ICONS: u16 = 0xF0CE;
/// The label's text.
pub const TEXT: &str = "Extended status icons";
/// The settings key: `[UserInterface] ExtendedStatusIcons`.
pub const KEY: (&str, &str) = ("UserInterface", "ExtendedStatusIcons");

/// The row: the Game page (mode 2), appended after its last row.
pub const SPEC: Spec = Spec {
    mode: 2,
    row: 11,
    section: KEY.0,
    key: KEY.1,
    label: LABEL_STATUS_ICONS,
    tip: 0,
    kind: Kind::Choice(List::OffOn),
    default: 0,
    honour: Honour::Now,
};

/// Whether the settings ask for the extended status icons.
pub fn enabled(settings: &crate::options::Settings) -> bool {
    settings.int(KEY.0, KEY.1, SPEC.default) != 0
}
