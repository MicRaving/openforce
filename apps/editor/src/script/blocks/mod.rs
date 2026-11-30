// SPDX-License-Identifier: GPL-3.0-or-later
//! The script editor's block view (`docs/EDITOR-PLAN.md` M-E7, decision 3: the common subset
//! first, a code escape hatch for everything else).
//!
//! [`model::Tree`] is the script as blocks: the calls of the shipped dialect with their fields as
//! parameters, assignments, `if`, loops, function definitions and returns. A statement outside
//! that subset is a code block holding its exact text. [`parse::Parser`] builds the tree from Lua
//! text, and the tree prints the text back; while nothing was edited the print is the input, so
//! opening a script in block view never rewrites it.
//!
//! [`view::BlockView`] draws the tree into a `Ui`; its edits go into the script buffer the code
//! view uses, so undo is one history for both views.

pub mod model;
pub mod parse;
pub mod presets;
pub mod schema;
pub mod schema_data;
pub mod view;

pub use view::{BlockView, Mode};
