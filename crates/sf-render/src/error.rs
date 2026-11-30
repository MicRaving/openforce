// SPDX-License-Identifier: GPL-3.0-or-later
//! Render-layer error plumbing.
//!
//! The workspace has one error type ([`sf_core::error::Error`]) and every crate returns
//! `sf_core::error::R<T>`; this module re-exports it under the names the renderer uses so a
//! reader does not have to reach through `sf_core` at every call site, and adds the two
//! constructors this crate repeats.

pub use sf_core::error::{Error, ErrorKind, R};

/// The renderer's error type. An alias, not a second type: a failure is a failure
/// (`AGENTS.md`, rule "No panics on input").
pub type RenderError = Error;

/// A failure with a kind and one context line.
pub fn err(kind: ErrorKind, message: impl Into<String>) -> Error {
    Error::new(kind).context(message)
}

/// A failure whose first context line names the path, the second the reason.
pub fn path_err(kind: ErrorKind, path: &std::path::Path, reason: impl std::fmt::Display) -> Error {
    Error::new(kind)
        .context(path.display().to_string())
        .context(reason.to_string())
}
