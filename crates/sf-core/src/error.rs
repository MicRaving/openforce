// SPDX-License-Identifier: GPL-3.0-or-later
//! Errors: one crate-agnostic type; fallible work returns `R<T>`.
//!
//! `AGENTS.md`, rule "No panics on input": failures reach the caller as an error, never as an abort. Context is
//! attached with [`Error::context`] so a corrupted chunk says *where* it was corrupted.

use std::fmt;

/// What kind of failure this is. `core` kinds stay stable; parsers attach `Parse`,
/// feature-free builds attach `Unsupported`, resource bounds attach `Limit`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ErrorKind {
    /// The file system or a stream did something we did not want.
    Io,
    /// Bytes did not match the format we are reading.
    Parse,
    /// Values parsed but do not satisfy the data model.
    Schema,
    /// A format or feature this build deliberately does not implement.
    Unsupported,
    /// A size/count from data exceeded a documented bound.
    Limit,
    /// A bug in our own code: invariants that must hold do not.
    Internal,
}

impl fmt::Display for ErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            ErrorKind::Io => "io",
            ErrorKind::Parse => "parse",
            ErrorKind::Schema => "schema",
            ErrorKind::Unsupported => "unsupported",
            ErrorKind::Limit => "limit",
            ErrorKind::Internal => "internal",
        };
        f.write_str(s)
    }
}

/// An error with a context trail. The trail reads outermost-first.
#[derive(Debug)]
pub struct Error {
    kind: ErrorKind,
    context: Vec<String>,
}

impl Error {
    pub fn new(kind: ErrorKind) -> Self {
        Self {
            kind,
            context: Vec::new(),
        }
    }

    /// Attach context (what we were doing / where). Cheap: renders only at `Display`.
    pub fn context(mut self, msg: impl Into<String>) -> Self {
        self.context.push(msg.into());
        self
    }

    pub fn kind(&self) -> ErrorKind {
        self.kind
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "sf error [{}]", self.kind)?;
        for c in &self.context {
            write!(f, ": {c}")?;
        }
        Ok(())
    }
}

impl std::error::Error for Error {}

/// Convenience alias used everywhere in the workspace.
pub type R<T> = Result<T, Error>;
