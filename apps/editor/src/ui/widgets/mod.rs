// SPDX-License-Identifier: GPL-3.0-or-later
//! The editor widget kit: shared panes, rows, controls and property editors.
//!
//! The shell owns panels and workflows. These functions only supply the owner-approved visual
//! language and return the same kinds of answers the existing egui controls did.
#![allow(dead_code)] // A complete kit is consumed incrementally by the editor lanes.

pub mod controls;
pub mod glossary;
pub mod pane;
pub mod property;

#[allow(unused_imports)]
pub use controls::{
    badge, badge_colors, browse_button, button, checkbox, chip, combo, icon_button, line_edit,
    plural, plural_es, plural_suffix, search_field, search_matches, section_header, segmented,
    swatch, tabs, toggle, BadgeTone, ButtonKind, ComboWidth, TabItem,
};
#[allow(unused_imports)]
pub use pane::{list_row, pane, pane_header, ListRow, PaneSide};
#[allow(unused_imports)]
pub use property::{
    property_row, property_value, property_wrapped, PropertyField, PropertyResponse, PropertyState,
};
