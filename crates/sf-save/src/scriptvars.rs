// SPDX-License-Identifier: GPL-3.0-or-later
//! The player database's `0x07F5` chunk: the **script-variable table**.
//!
//! The player-DB container of a map save holds the engine's SFCFF chunk ids. `0x07F5` is
//! the one the original game prints as `GdsMain:DumpVars()` — the table of named script
//! variables, each with a player number, a type and a value. The rewrite's fixture
//! (`rewrite/tests/fixtures/sav_scriptvars/README.md`, revision `699eb833`) records the
//! record layout from the golden image's own writer (`VA 0x006520e0`) and reader
//! (`VA 0x0064d0bc`), which are mirror images:
//!
//! ```text
//! +0x00  u32   row count
//!         per row:
//!           +0x00  u32  player      (0 for the map, the hero's number for a player)
//!           +0x04  wstr name        (u32 code-unit count + UTF-16LE units, no terminator)
//!           +0x??  u8   type        (0 Nil, 1 int, 2 string)
//!           +0x??  i32  int value
//!           +0x??  wstr string value
//! ```
//!
//! This module re-measures that layout in this crate: the table **closes exactly** on every
//! player-DB container of the wide retail population, and the names it yields are the game's
//! own variable names (`DailyJobSequence - LastWaypoint - 10093`, …).

use sf_core::error::{Error, ErrorKind, R};
use sf_io::bytes::Cursor;

use crate::wstr::WStr;

/// The chunk id of the player database's script-variable table.
pub const SCRIPT_VARS_CHUNK_ID: u16 = 0x07F5;

/// A ceiling on the row count, so a corrupt count cannot drive an allocation.
pub const SCRIPT_VARS_MAX_ROWS: usize = 1 << 22;

/// What kind of value a script variable holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptVarKind {
    /// The row carries no value.
    Nil,
    /// The row carries the integer value.
    Int,
    /// The row carries the string value.
    String,
}

impl ScriptVarKind {
    /// Decode the type byte. A byte the game never writes is a named error, not a guess.
    pub fn from_byte(byte: u8) -> R<Self> {
        match byte {
            0 => Ok(Self::Nil),
            1 => Ok(Self::Int),
            2 => Ok(Self::String),
            other => Err(Error::new(ErrorKind::Parse).context(format!(
                "script-variable type byte {other} is not 0 (Nil), 1 (int) or 2 (string)"
            ))),
        }
    }

    /// The label the report uses.
    pub fn label(self) -> &'static str {
        match self {
            Self::Nil => "nil",
            Self::Int => "int",
            Self::String => "string",
        }
    }
}

/// One row of the script-variable table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptVarRow {
    /// The player the variable belongs to (`0` for the map itself).
    pub player: u32,
    /// The variable's name.
    pub name: String,
    /// The name's raw UTF-16LE units, so a name with an unpaired surrogate survives.
    pub name_units: Vec<u16>,
    /// Which kind of value the row carries.
    pub kind: ScriptVarKind,
    /// The integer value.
    pub int_value: i32,
    /// The string value.
    pub string_value: String,
}

/// A decoded script-variable table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptVarTable {
    /// The rows, in file order.
    pub rows: Vec<ScriptVarRow>,
}

impl ScriptVarTable {
    /// Decode a `0x07F5` payload.
    ///
    /// A row count that does not fit, a string that runs past the end and a type byte the
    /// game never writes are named errors. Nothing is guessed and nothing is truncated.
    pub fn decode(payload: &[u8]) -> R<Self> {
        let mut cursor = Cursor::new(payload);
        let count = cursor.u32()? as usize;
        if count > SCRIPT_VARS_MAX_ROWS {
            return Err(Error::new(ErrorKind::Limit).context(format!(
                "{count} script-variable rows is above the {SCRIPT_VARS_MAX_ROWS} ceiling"
            )));
        }
        let mut rows = Vec::with_capacity(count.min(4096));
        for index in 0..count {
            let player = cursor.u32()?;
            let name = WStr::read(&mut cursor).map_err(|e| {
                e.context(format!(
                    "script-variable row {index}: the name does not decode"
                ))
            })?;
            let kind = ScriptVarKind::from_byte(cursor.u8()?).map_err(|e| {
                e.context(format!(
                    "script-variable row {index}: the type byte does not decode"
                ))
            })?;
            let int_value = cursor.u32()? as i32;
            let string_value = WStr::read(&mut cursor).map_err(|e| {
                e.context(format!(
                    "script-variable row {index}: the string value does not decode"
                ))
            })?;
            rows.push(ScriptVarRow {
                player,
                name: name.text(),
                name_units: name.units,
                kind,
                int_value,
                string_value: string_value.text(),
            });
        }
        Ok(Self { rows })
    }

    /// How many rows the table holds.
    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    /// The rows that belong to one player.
    pub fn rows_of_player(&self, player: u32) -> Vec<&ScriptVarRow> {
        self.rows.iter().filter(|r| r.player == player).collect()
    }

    /// The distinct names in the table, in first-seen order.
    pub fn names(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for row in &self.rows {
            if !out.contains(&row.name.as_str()) {
                out.push(row.name.as_str());
            }
        }
        out
    }
}
