// SPDX-License-Identifier: GPL-3.0-or-later
//! The five chunk ids the loader walks that no shipped map gives a byte.
//!
//! `docs/spec/SF2-MAP.md` SF2-MAP-EMPTYRUN records the measurement: `1002`, `1009`, `1013`, `1015`
//! and `1016` occur on **all 181 shipped map entries** and their payload is **zero bytes** on every
//! one of them (the inventory's `payload bytes` column reads `0 … 0` for each).
//!
//! The loader (`src: 0x007E6590 [decomp]`) asks for each id at its tag and, when the chunk is
//! present, gets its stream and loops `while (stream at its end == 0) { entity factory }`. A
//! zero-byte payload is therefore read as **no records at all** — the factory is never entered, and
//! nothing follows the stream. That is the whole layout these five ids have: an empty run, whose
//! record type is the one the unshipped chunk would have held and is **not** known.
//!
//! The chunk is not dropped: [`EmptyEntityRun::parse`] refuses a payload that carries a byte, so a
//! map that starts filling one of these ids fails loudly here instead of silently losing the data it
//! holds. `crates/sf2-map/tests/corpus.rs` checks all 181 entries.

use std::error::Error;
use std::fmt;

/// The five chunk ids whose payload is empty on every shipped map entry.
pub const EMPTY_RUN_IDS: [u16; 5] = [1002, 1009, 1013, 1015, 1016];

/// What chunk `1002`, `1009`, `1013`, `1015` and `1016` report: an empty run, typed by
/// [`EmptyEntityRun`] (`docs/spec/SF2-MAP.md`, SF2-MAP-EMPTYRUN).
pub const EMPTY_RUN_TYPED: &str =
    "typed: the payload is an empty entity run (SF2-MAP-EMPTYRUN), zero records on every map";

/// The payload of one of [`EMPTY_RUN_IDS`]: no records, and therefore no byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EmptyEntityRun {
    end: usize,
}

impl EmptyEntityRun {
    /// Read the payload as an empty run.
    ///
    /// # Errors
    ///
    /// [`EmptyRunError::NotEmpty`] when the payload carries any byte: this reader has no record type
    /// to hand them to, and dropping them is not allowed.
    pub fn parse(raw: &[u8]) -> Result<Self, EmptyRunError> {
        if raw.is_empty() {
            Ok(Self { end: 0 })
        } else {
            Err(EmptyRunError::NotEmpty { len: raw.len() })
        }
    }

    /// How many records the run holds — always zero.
    #[must_use]
    pub fn records(&self) -> usize {
        0
    }

    /// The byte offset the run ends at: the payload's length after a successful parse, so zero.
    #[must_use]
    pub fn end(&self) -> usize {
        self.end
    }
}

/// Everything that can go wrong while reading one of [`EMPTY_RUN_IDS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmptyRunError {
    /// The payload has bytes, and this reader does not know the record they hold.
    NotEmpty {
        /// How many bytes the payload has.
        len: usize,
    },
}

impl fmt::Display for EmptyRunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotEmpty { len } => write!(
                f,
                "{len} bytes where every shipped map has an empty run (M2/SF2-MAP-EMPTYRUN)"
            ),
        }
    }
}

impl Error for EmptyRunError {}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    #[test]
    fn an_empty_payload_is_a_run_of_no_records() {
        let run = EmptyEntityRun::parse(&[]).expect("an empty run");
        assert_eq!(run.records(), 0);
        assert_eq!(run.end(), 0);
        assert_eq!(
            EmptyEntityRun::parse(&[0]).expect_err("not empty"),
            EmptyRunError::NotEmpty { len: 1 }
        );
        assert_eq!(
            EmptyRunError::NotEmpty { len: 1 }.to_string(),
            "1 bytes where every shipped map has an empty run (M2/SF2-MAP-EMPTYRUN)"
        );
    }
}
