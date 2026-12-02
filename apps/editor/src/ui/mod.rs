// SPDX-License-Identifier: GPL-3.0-or-later
//! The shell's own chrome: one style, the title bar and rail, the dock and its Problems service,
//! the side bars, the Data tab's glue and the Map tab's slots.
//!
//! The rule the owner's design sets for every editor lane holds here: a panel's content is a free
//! function over its own state (`crate::ui::chrome`, `crate::ui::dock`, `crate::ui::problems`,
//! `crate::ui::bars`, `data_tab`, `map_tab`); the shell ([`crate::app`]) owns every `Panel`, every
//! bar and the status line, so no editor module creates a panel of its own.
//!
//! The Map and Data tabs are joined from the lanes: e-mapview's `viewport` and its undo journal,
//! e-data's `data_tab` and `entity_details`, e-catalog's `palette`; the Map tab's own three panes
//! (toolbar, palette, inspector) and its floating controls are in [`map_tab`] (UX-15).

pub mod bars;
pub mod chrome;
pub mod commands;
pub mod data_tab;
pub mod dialog;
pub mod dock;
pub mod first_run;
pub mod history;
pub mod icons;
pub mod journal;
pub mod language;
pub mod map_tab;
pub mod palette;
pub mod paths;
pub mod problems;
pub mod scene_life;
pub mod settings;
pub mod shortcuts;
pub mod start;
pub mod style;
pub mod tile_watch;
pub mod widgets;

pub use language::language_name;
