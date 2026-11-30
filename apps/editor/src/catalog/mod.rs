// SPDX-License-Identifier: GPL-3.0-or-later
//! The catalogue (M-E3, r55): one source for the editor's icon grids, category flyouts and
//! search, shared by the right bar (`place`) and the Data tab (`dbedit`).
//!
//! * [`kinds`] - the entries of the five kinds (buildings, units, objects, items, spells), their
//!   categories derived from the game's tables, and the filter;
//! * [`icons`] - the game's own UI art per entry, decoded off the frame and cached as egui
//!   textures;
//! * [`widget`] - the icon grid, the row list and the category flyout/search header.
//!
//! The rules and their sources are in `docs/spec/EDITOR-CATALOG.md`.

// The shell joins the right bar and the Data tab at merge; until then some of the module's
// surface is reached only from tests and from the temporary `show` panel.
#![allow(dead_code)]
#![allow(unused_imports)]

pub mod icons;
pub mod kinds;
pub mod widget;

pub use kinds::{Catalog, Category, CategorySummary, Entry, Filter, IconSpec, Kind, PlacedSet};
pub use widget::{list, palette, palette_with_placed, CatalogState, Pick};

/// A temporary script hook for a capture: one catalogue step (`load=INSTALL`, `kind=units`,
/// `search=orc`, `category=race:human`, `placed=1`). The shell routes a `catalog:` step here.
pub fn apply_step(state: &mut CatalogState, text: &str) -> Result<(), String> {
    state.apply_step(text)
}
