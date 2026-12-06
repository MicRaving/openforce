// SPDX-License-Identifier: GPL-3.0-or-later
//! sf-io — byte-level and encoding primitives for reading the original formats.
//!
//! Layer 1. Every read is bounds-checked and fallible; nothing here indexes a slice
//! directly (`AGENTS.md`, rule "No panics on input"). The containers and archives that use these primitives
//! (ChunkFile v2/v3, PAK) land here as WP-02, and [`vfs`] mounts them into a single
//! resolved view (WP-08 part 1).

/// The read audit (`OPENFORCE_READ_AUDIT`), re-exported so the app logs its own lookups (the
/// cutscene player) without a new dependency.
pub use sf_core::audit;
pub mod av1;
pub mod bik;
pub mod bik_transcode;
pub mod bytes;
pub mod casefs;
pub mod chunkfile;
pub mod h264;
pub mod pak;
pub mod text;
pub mod vfs;

pub use bytes::Cursor;
// The readers in this crate answer with `sf-core`'s error (a kind plus a context line). Re-exported
// so a crate that reads through one of these containers can name the error in its own API without
// a second `sf-core` edge. Additive: no reader changed, and SF1 imports `sf_core::error` directly.
pub use sf_core::error::{Error, ErrorKind, R};
