// SPDX-License-Identifier: GPL-3.0-or-later
//! The script editor (`docs/EDITOR-PLAN.md` M-E2): the Lua tokenizer, syntax colouring, the game's
//! script API for completion, the syntax check, the document buffer and the egui view.
//!
//! [`view::show`] draws the editor into a `Ui`; the host owns a [`view::ScriptEditState`] and
//! hands it the project's script folders.

pub mod api;
pub mod blocks;
pub mod buffer;
pub mod check;
pub mod events;
pub mod highlight;
pub mod keys;
pub mod lexer;
pub mod scan;
pub mod sources;
pub mod view;
