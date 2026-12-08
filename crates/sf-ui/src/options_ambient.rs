// SPDX-License-Identifier: GPL-3.0-or-later
//! The ambient particles row of the options dialog (ours, RENDER-04 V-07): leaves drifting from
//! the trees that sway, dust in the open air and embers over a fire, all advected by the map's
//! own wind (`sf_render::ambient`). **Off by default** until the owner judges the look; a drawing
//! choice only, the sim never reads it, and it applies at once.

use crate::options::{Honour, Kind, List, Spec};

/// The row's label id (ours; the engine's UI-2 table has no string for it).
pub const LABEL_AMBIENT: u16 = 0xF0C0;
/// The label's text.
pub const TEXT: &str = "Wind-blown leaves and dust";
/// The settings key: `[Graphic] AmbientParticles`.
pub const KEY: (&str, &str) = ("Graphic", "AmbientParticles");
/// The drop-down's entries: Off, Low, High (ours).
pub const LABEL_OFF: u16 = 0xF0C1;
pub const LABEL_LOW: u16 = 0xF0C2;
pub const LABEL_HIGH: u16 = 0xF0C3;

/// The row: the first of the Graphics page's third column.
pub const SPEC: Spec = Spec {
    mode: 1,
    row: 16,
    section: KEY.0,
    key: KEY.1,
    label: LABEL_AMBIENT,
    tip: 0,
    kind: Kind::Choice(List::Ambient),
    default: 0,
    honour: Honour::Now,
};

/// The level a stored value asks for: 0 Off, 1 Low, 2 High (a larger value clamps to High).
pub fn level_of(value: i32) -> sf_render::quality::Ambient {
    match value {
        i32::MIN..=0 => sf_render::quality::Ambient::Off,
        1 => sf_render::quality::Ambient::Low,
        _ => sf_render::quality::Ambient::High,
    }
}
