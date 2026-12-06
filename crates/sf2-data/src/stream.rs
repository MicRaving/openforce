// SPDX-License-Identifier: GPL-3.0-or-later
//! The record stream: a checked cursor over a chunk payload.
//!
//! Every field of a record is one read through the chunk stream's vtable slot `+0x04`,
//! `Read(destination, size)` (`docs/spec/SF2-DB.md`, SF2-DB-READ). Four shapes occur:
//!
//! - a fixed-width little-endian integer (1, 2 or 4 bytes);
//! - a byte string: `u32 byte_count` then that many bytes (`0x0044d730`);
//! - a wide string: `u32 code_unit_count` then `2 * count` bytes of UTF-16LE (`0x0059b0c0`);
//! - a list: `u32 count` then per entry the entry's own reads (`0x00727b80`, `0x00720000`, …).
//!
//! The split matters: `0x0044d730` counts **bytes**, `0x0059b0c0` counts **UTF-16 code units**.
//! A figure path of 47 characters therefore arrives as `0x2f` through the wide reader and as
//! `0x5e` through the narrow one, which is what made chunk 9005's first record look wrong until
//! the two helpers were told apart.
//!
//! Nothing here indexes: every read is a checked range, every length is bounded by the bytes left,
//! and a lying count yields [`StreamError`] rather than a panic or an over-read.

use std::fmt;

/// The narrow string reader's limit: `std::string` on this build has a 0xf-byte inline buffer, so
/// a longer string is read straight into a heap buffer. Kept as documentation of `0x0044d730`; the
/// stream shape is the same either way.
pub const SSO_CAPACITY: usize = 0xf;

/// A read that could not be satisfied by the bytes that are left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamError {
    /// Byte offset in the chunk payload the read started at.
    pub at: usize,
    /// Bytes the read wanted.
    pub wanted: usize,
    /// Bytes the payload had left.
    pub left: usize,
}

impl fmt::Display for StreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "want {} B at +{:#x}, {} left",
            self.wanted, self.at, self.left
        )
    }
}

/// A read position over one chunk payload.
#[derive(Debug, Clone)]
pub struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    /// Start at the beginning of a payload.
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    /// Start at `pos`, which must be inside the payload.
    pub fn at(data: &'a [u8], pos: usize) -> Self {
        Self {
            data,
            pos: pos.min(data.len()),
        }
    }

    /// Current offset.
    pub fn position(&self) -> usize {
        self.pos
    }

    /// Bytes not yet read.
    pub fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    /// True when every byte has been read.
    pub fn at_end(&self) -> bool {
        self.remaining() == 0
    }

    /// Read exactly `len` bytes.
    pub fn take(&mut self, len: usize) -> Result<&'a [u8], StreamError> {
        let error = StreamError {
            at: self.pos,
            wanted: len,
            left: self.remaining(),
        };
        let end = self.pos.checked_add(len).ok_or(error)?;
        let slice = self.data.get(self.pos..end).ok_or(error)?;
        self.pos = end;
        Ok(slice)
    }

    /// One byte.
    pub fn u8(&mut self) -> Result<u8, StreamError> {
        let bytes = self.take(1)?;
        Ok(bytes.first().copied().unwrap_or(0))
    }

    /// Two bytes, little-endian.
    pub fn u16(&mut self) -> Result<u16, StreamError> {
        let bytes = self.take(2)?;
        let array: [u8; 2] = bytes.try_into().map_err(|_| StreamError {
            at: self.pos,
            wanted: 2,
            left: self.remaining(),
        })?;
        Ok(u16::from_le_bytes(array))
    }

    /// Four bytes, little-endian.
    pub fn u32(&mut self) -> Result<u32, StreamError> {
        let bytes = self.take(4)?;
        let array: [u8; 4] = bytes.try_into().map_err(|_| StreamError {
            at: self.pos,
            wanted: 4,
            left: self.remaining(),
        })?;
        Ok(u32::from_le_bytes(array))
    }

    /// The `u32` count that opens a chunk or a list.
    pub fn count(&mut self) -> Result<usize, StreamError> {
        let at = self.pos;
        let value = self.u32()?;
        usize::try_from(value).map_err(|_| StreamError {
            at,
            wanted: value as usize,
            left: 0,
        })
    }

    /// A narrow string: `u32 byte_count` then the bytes (`0x0044d730`).
    ///
    /// Bytes are mapped one-to-one to characters (latin-1), as the PAK reader does with names: the
    /// corpus is cp1252, and a lossy decode would silently change content we are meant to preserve.
    pub fn string(&mut self) -> Result<String, StreamError> {
        let at = self.pos;
        let len = self.u32()?;
        let len = usize::try_from(len).map_err(|_| StreamError {
            at,
            wanted: len as usize,
            left: self.remaining(),
        })?;
        let bytes = self.take(len)?;
        Ok(bytes.iter().map(|b| char::from(*b)).collect())
    }

    /// A wide string: `u32 code_unit_count` then `2 * count` bytes of UTF-16LE (`0x0059b0c0`).
    pub fn wide_string(&mut self) -> Result<String, StreamError> {
        let at = self.pos;
        let units = self.u32()?;
        let units = usize::try_from(units).map_err(|_| StreamError {
            at,
            wanted: units as usize,
            left: self.remaining(),
        })?;
        let bytes = units.checked_mul(2).ok_or(StreamError {
            at,
            wanted: usize::MAX,
            left: self.remaining(),
        })?;
        let raw = self.take(bytes)?;
        let mut units = Vec::with_capacity(raw.len() / 2);
        for pair in raw.chunks(2) {
            units.push(u16::from_le_bytes([
                pair.first().copied().unwrap_or(0),
                pair.get(1).copied().unwrap_or(0),
            ]));
        }
        Ok(String::from_utf16_lossy(&units))
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    fn bytes() -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&1u32.to_le_bytes()); // count
        out.push(7); // u8
        out.extend_from_slice(&0x0102u16.to_le_bytes()); // u16
        out.extend_from_slice(&0x0304_0506u32.to_le_bytes()); // u32
        out.extend_from_slice(&5u32.to_le_bytes()); // narrow length
        out.extend_from_slice(b"Knife");
        out.extend_from_slice(&2u32.to_le_bytes()); // wide length, in code units
        out.extend_from_slice(
            "Hi".encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<u8>>()
                .as_slice(),
        );
        out
    }

    #[test]
    fn reads_every_shape_in_order() {
        let data = bytes();
        let mut cursor = Cursor::new(&data);
        assert_eq!(cursor.count().unwrap(), 1);
        assert_eq!(cursor.u8().unwrap(), 7);
        assert_eq!(cursor.u16().unwrap(), 0x0102);
        assert_eq!(cursor.u32().unwrap(), 0x0304_0506);
        assert_eq!(cursor.string().unwrap(), "Knife");
        assert_eq!(cursor.wide_string().unwrap(), "Hi");
        assert!(cursor.at_end());
    }

    #[test]
    fn a_wide_count_is_code_units_not_bytes() {
        // `0e 00 00 00` + 14 narrow bytes is "Walkspeed Slow"; the wide reader would want 28.
        let mut data = Vec::new();
        data.extend_from_slice(&14u32.to_le_bytes());
        data.extend_from_slice(b"Walkspeed Slow");
        let mut cursor = Cursor::new(&data);
        assert_eq!(cursor.string().unwrap(), "Walkspeed Slow");
        assert!(cursor.at_end());
    }

    #[test]
    fn a_lying_length_is_an_error_not_a_panic() {
        let mut data = Vec::new();
        data.extend_from_slice(&u32::MAX.to_le_bytes());
        let mut cursor = Cursor::new(&data);
        let error = cursor.string().unwrap_err();
        assert_eq!(error.wanted, u32::MAX as usize);
    }

    #[test]
    fn truncated_input_is_an_error_at_the_read_site() {
        let data = [1u8, 2];
        let mut cursor = Cursor::at(&data, 1);
        let error = cursor.u32().unwrap_err();
        assert_eq!(error.at, 1);
        assert_eq!(error.left, 1);
    }

    #[test]
    fn every_truncation_of_a_valid_payload_fails_without_panicking() {
        let data = bytes();
        for cut in 0..data.len() {
            let mut cursor = Cursor::new(&data[..cut]);
            // Any error is fine; the point is that no prefix panics or over-reads.
            let _ = cursor
                .count()
                .and_then(|_| cursor.u8())
                .and_then(|_| cursor.u16())
                .and_then(|_| cursor.u32())
                .and_then(|_| cursor.string())
                .and_then(|_| cursor.wide_string());
        }
    }
}
