// SPDX-License-Identifier: GPL-3.0-or-later
//! The structured event log — the channel acceptance markers are read from
//! (`docs/PLAN.md` M8, `docs/PARITY.md` §5).
//!
//! Rules from `docs/AGENT_SURFACE.md` §4: markers are **caused** (emitted by the systems
//! they name, never printed around them), and each line carries the tick so a trace can be
//! normalised and diffed against a retail trace.

use serde_json::{json, Value};
use sf_core::error::{Error, ErrorKind, R};
use std::fs::File;
use std::io::{BufWriter, Write};

/// Append-only JSONL event log.
pub struct EventLog {
    writer: BufWriter<File>,
    lines: u64,
}

impl EventLog {
    /// Create (truncating) at `path`. Parent directories are not created: the run's own
    /// directory is the caller's responsibility (`docs/PARITY.md` B.6).
    pub fn create(path: &std::path::Path) -> R<Self> {
        let file = File::create(path).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("create event log {}", path.display()))
                .context(e.to_string())
        })?;
        Ok(Self {
            writer: BufWriter::new(file),
            lines: 0,
        })
    }

    /// Append one event. `fields` is merged into the line; the line always carries
    /// `event` and `tick`.
    pub fn emit(&mut self, event: &str, tick: u64, fields: &Value) -> R<()> {
        let mut line = json!({ "event": event, "tick": tick });
        if let Some(map) = line.as_object_mut() {
            if let Some(f) = fields.as_object() {
                for (k, v) in f {
                    map.insert(k.clone(), v.clone());
                }
            }
        }
        let text = serde_json::to_string(&line).map_err(|e| {
            Error::new(ErrorKind::Internal)
                .context("serialise event line")
                .context(e.to_string())
        })?;
        self.writer
            .write_all(text.as_bytes())
            .and_then(|()| self.writer.write_all(b"\n"))
            .map_err(|e| {
                Error::new(ErrorKind::Io)
                    .context("write event line")
                    .context(e.to_string())
            })?;
        self.lines = self.lines.saturating_add(1);
        Ok(())
    }

    pub fn lines(&self) -> u64 {
        self.lines
    }

    pub fn flush(&mut self) -> R<()> {
        self.writer.flush().map_err(|e| {
            Error::new(ErrorKind::Io)
                .context("flush event log")
                .context(e.to_string())
        })
    }
}

impl Drop for EventLog {
    fn drop(&mut self) {
        // Best-effort flush; a failing flush cannot be propagated from Drop.
        let _ = self.writer.flush();
    }
}
