// SPDX-License-Identifier: GPL-3.0-or-later
//! The `dialog_camera` row of the options dialog (ours, dialog-r44): the dialog camera cuts to the
//! speaker's listener and back (shot / countershot) with a hard cut between the shots (round 47).
//! **On by default** (round 47: the owner's finding; the glide of dialog-r44 is gone). A drawing
//! choice only, the sim never reads it, applied at once.

use crate::options::{Honour, Kind, List, Spec};

/// The row's label id (ours; the engine's UI-2 table has no string for it).
pub const LABEL_DIALOG_CAMERA: u16 = 0xF0A9;
/// The label's text.
pub const TEXT: &str = "Dialog countershot camera";
/// The settings key: `[Graphic] DialogCamera`.
pub const KEY: (&str, &str) = ("Graphic", "DialogCamera");

/// The row: the Enhancements page (mode 6), row 5, after the cloth row.
pub const SPEC: Spec = Spec {
    mode: 6,
    row: 5,
    section: KEY.0,
    key: KEY.1,
    label: LABEL_DIALOG_CAMERA,
    tip: 0,
    kind: Kind::Choice(List::OffOn),
    default: 1,
    honour: Honour::Now,
};
