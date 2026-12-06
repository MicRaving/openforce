// SPDX-License-Identifier: GPL-3.0-or-later
//! Reading errors. Every count is bounded before it is allocated, every length is checked against
//! the bytes that are left, and nothing in this crate panics on input
//! (`Rust/AGENTS.md`, rule "No panics on input").

use std::fmt;

/// Largest element count any array may declare. The retail corpus' biggest mesh has 12,798
/// indices and 5,216 vertices, and the biggest clip 6,000 keys, so this is two decades of headroom
/// while still refusing a length that would ask for gigabytes.
pub const MAX_ELEMENTS: u32 = 1 << 22;

/// Largest string length accepted, in bytes. The longest name in the corpus is 44 bytes.
pub const MAX_STRING: u32 = 1 << 12;

/// What went wrong. Each variant names the structure and the offset inside it, so a corpus failure
/// can be reported as a group instead of a bare panic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The stream ended before a field could be read.
    Truncated {
        /// Field or structure being read.
        what: &'static str,
        /// Offset at which the read started, from the start of the structure.
        at: usize,
        /// Bytes wanted.
        want: usize,
        /// Bytes left.
        left: usize,
    },
    /// A length or count is larger than the reader allows.
    Count {
        /// Field or structure being read.
        what: &'static str,
        /// The declared value.
        value: u32,
        /// The limit it broke.
        limit: u32,
    },
    /// A fixed word does not hold the value the format requires.
    Marker {
        /// Field or structure being read.
        what: &'static str,
        /// Offset of the word.
        at: usize,
        /// What the format says it must be.
        expected: u32,
        /// What the file says.
        found: u32,
    },
    /// A structure this reader knows of but does not decode yet, with the value that named it.
    Unsupported {
        /// Structure or field.
        what: &'static str,
        /// The value that selected the unsupported branch.
        value: u32,
    },
    /// The bytes left over do not match what the structure says it consumes. A structure is only
    /// "closed" when this never happens.
    Unclosed {
        /// Structure.
        what: &'static str,
        /// Bytes the parse consumed.
        consumed: usize,
        /// Bytes the container declared (or the file holds).
        declared: usize,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated {
                what,
                at,
                want,
                left,
            } => write!(f, "{what}: wanted {want} B at {at}, {left} B left"),
            Self::Count { what, value, limit } => {
                write!(f, "{what}: count {value} above limit {limit}")
            }
            Self::Marker {
                what,
                at,
                expected,
                found,
            } => write!(
                f,
                "{what}: marker at {at} is {found:#010x}, expected {expected:#010x}"
            ),
            Self::Unsupported { what, value } => {
                write!(f, "{what}: unsupported value {value:#010x}")
            }
            Self::Unclosed {
                what,
                consumed,
                declared,
            } => write!(f, "{what}: consumed {consumed} B of {declared} B declared"),
        }
    }
}

impl std::error::Error for Error {}

/// Result of a parse step.
pub type Result<T> = std::result::Result<T, Error>;
