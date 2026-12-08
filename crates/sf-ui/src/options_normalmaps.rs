// SPDX-License-Identifier: GPL-3.0-or-later
//! The normal-map row of the options dialog (ours, `RENDER-01-R26-visnorm31-2`; owner decision
//! 2026-12-06): the relief the generated normal maps give the building textures, Off / Low /
//! Medium / High (strength 0.6 / 1.0 / 1.5). **Off by default**; a drawing choice only. The map's
//! art reads it as the scene is built, so a change lands on the next map.

use crate::options::{Honour, Kind, List, Spec};

/// The row's label id (ours; the engine's UI-2 table has no string for it).
pub const LABEL_NORMAL_MAPS: u16 = 0xF0C4;
/// The label's text.
pub const TEXT: &str = "Surface relief";
/// The "Medium" entry (Off, Low and High are the ambient row's labels).
pub const LABEL_MEDIUM: u16 = 0xF0C5;
/// The settings key: `[Graphic] NormalMaps` (0 off, 1 low, 2 medium, 3 high).
pub const KEY: (&str, &str) = ("Graphic", "NormalMaps");

/// The row: the Graphics page's third column, after the snow row.
pub const SPEC: Spec = Spec {
    mode: 1,
    row: 23,
    section: KEY.0,
    key: KEY.1,
    label: LABEL_NORMAL_MAPS,
    tip: 0,
    kind: Kind::Choice(List::NormalMaps),
    default: 0,
    honour: Honour::Now,
};
