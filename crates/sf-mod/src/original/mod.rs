// SPDX-License-Identifier: GPL-3.0-or-later
//! Export a mod **for the original SpellForce 1.66** (`docs/MODDING-COMPAT.md` section 2), and
//! check what of it the original would not run.
//!
//! * [`check`] - the "Works in the original?" rules, one per table row that can be decided from
//!   the mod folder (each finding names its row id).
//! * [`folder`] - the mod's files laid out under the original's relative paths, with KTX2
//!   pictures written as DDS and other sounds as WAV (P1, P3, M2, C1, A1, A3).
//! * [`gamedata`] - a whole `data\GameData.cff` with the mod's data edits (D1). It holds the
//!   original game's data: it is for the author's own install and is never part of the mod.
//! * [`stub`] - a C++ stub for an SFSF plugin: the `job =` registrations and the building JSON
//!   (L2, B1).
//! * [`export`] - the parts together: everything is planned first, then written in one go into a
//!   folder the author picks ([`dest`] decides which folders are allowed).
//!
//! A claim here is "the format matches what the original's loader reads"; what was seen in the
//! retail game is listed in `docs/MODDING-COMPAT.md` section 5.

pub mod check;
pub mod dest;
pub mod export;
pub mod folder;
pub mod gamedata;
pub mod stub;
pub mod walk;

pub use export::{export, Outcome, Parts, Request};

/// How much a note matters.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// That part does not reach the original, or the export refuses it.
    Error,
    /// It reaches the original with a loss or a difference.
    Warning,
    /// A fact the author should know.
    Info,
}

impl Level {
    pub fn label(self) -> &'static str {
        match self {
            Level::Error => "error",
            Level::Warning => "warning",
            Level::Info => "info",
        }
    }
}

/// One finding of the check or one line of an export report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub level: Level,
    /// The row id of `docs/MODDING-COMPAT.md` (`D2`, `M2`, .); empty when no row names it.
    pub row: &'static str,
    /// A path in the mod folder (`/`-separated), or what the note is about.
    pub subject: String,
    pub message: String,
}

impl Note {
    pub fn new(
        level: Level,
        row: &'static str,
        subject: impl Into<String>,
        message: impl Into<String>,
    ) -> Note {
        Note {
            level,
            row,
            subject: subject.into(),
            message: message.into(),
        }
    }

    /// `error [M2] maps/x.map: .`
    pub fn line(&self) -> String {
        let row = if self.row.is_empty() {
            String::new()
        } else {
            format!(" [{}]", self.row)
        };
        format!(
            "{}{row} {}: {}",
            self.level.label(),
            self.subject,
            self.message
        )
    }
}

/// How many notes have `level`.
pub fn count(notes: &[Note], level: Level) -> usize {
    notes.iter().filter(|n| n.level == level).count()
}
