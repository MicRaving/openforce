// SPDX-License-Identifier: GPL-3.0-or-later
//! The report envelope: what every milestone exit command produces
//! (`docs/PARITY.md` §7 reporting template, `docs/PARITY.md` B.5 corpus identity).

use serde_json::{json, Value};

/// A run report written beside the evidence it came from.
pub struct Report {
    pub tool: &'static str,
    pub command: String,
    pub result: Value,
}

impl Report {
    pub fn new(tool: &'static str, command: impl Into<String>, result: Value) -> Self {
        Self {
            tool,
            command: command.into(),
            result,
        }
    }

    /// To the reporting shape used everywhere: every number carries its read semantics.
    pub fn to_json(&self, semantics: &str, status: &str) -> Value {
        json!({
            "tool": self.tool,
            "command": self.command,
            "result": self.result,
            "read_semantics": semantics,
            "status": status,
        })
    }
}
