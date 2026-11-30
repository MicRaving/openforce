// SPDX-License-Identifier: GPL-3.0-or-later
//! sf-data — `GameData.cff` decoded into typed tables with every raw record retained.
//!
//! Layer 2 (reads `sf-io`'s ChunkFile container and text helpers). The format contract is
//! `docs/FORMATS.md` §4–§5; the byte-offset authority is the C# field map carried in
//! [`fields`]. Preservation-first: an edit path re-encodes unknown bytes verbatim.
//!
//! Gameplay-facing structs (a strongly typed `Item`, `Spell`, …) are WP-10 work built on
//! top of [`Record`]; this crate owns the decode, the retention and the dump/reload
//! contract, which is what milestone M4 tests.

pub mod cff_write;
pub mod database;
pub mod dump;
pub mod fields;
pub mod language;
pub mod oracle;
pub mod strings;

pub use database::{Database, Record, Table, Undecoded};
pub use dump::{census, dump_json, dump_string, from_dump, DbCensus};
pub use fields::Kind;
