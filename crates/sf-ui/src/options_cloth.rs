// SPDX-License-Identifier: GPL-3.0-or-later
//! The `cloth_physics` row of the options dialog (ours, figure-r41): capes and the skirts of
//! robes swing on the GPU after the figures are skinned (`sf_render::cloth`, RENDER-10).
//! **Off by default** until the owner approves it; a drawing choice only, the sim never reads
//! it, and it applies at once.

use crate::options::{Honour, Kind, List, Spec};

/// The row's label id (ours; the engine's UI-2 table has no string for it).
pub const LABEL_CLOTH: u16 = 0xF0A7;
/// The label's text.
pub const TEXT: &str = "Cloth physics (capes, robes)";
/// The settings key: `[Graphic] ClothPhysics`.
pub const KEY: (&str, &str) = ("Graphic", "ClothPhysics");

/// The row: the Enhancements page (mode 6), row 4, after the classic-look and ragdoll rows.
pub const SPEC: Spec = Spec {
    mode: 6,
    row: 4,
    section: KEY.0,
    key: KEY.1,
    label: LABEL_CLOTH,
    tip: 0,
    kind: Kind::Choice(List::OffOn),
    default: 0,
    honour: Honour::Now,
};
