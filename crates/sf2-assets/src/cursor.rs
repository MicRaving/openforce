// SPDX-License-Identifier: GPL-3.0-or-later
//! A bounded little-endian reader.
//!
//! Everything the shipped files hold is little-endian and read in file order, so one cursor type is
//! all the decoders need. It never indexes: each read checks the bytes that are left first
//! (`Rust/AGENTS.md`, rule "No panics on input").

use crate::error::{Error, Result, MAX_STRING};

/// The cp1252 code points for `0x80..0x9F`; every other byte is Latin-1. PAK names and DRS node
/// names are ASCII in the retail corpus, but a string is data and is decoded losslessly where it
/// can be (`sf2-pak` reads the same encoding).
const CP1252_HIGH: [u16; 32] = [
    0x20AC, 0x0081, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039,
    0x0152, 0x008D, 0x017D, 0x008F, 0x0090, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014,
    0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0x009D, 0x017E, 0x0178,
];

/// Decode one byte of a cp1252 string.
fn cp1252(byte: u8) -> char {
    match byte {
        0x80..=0x9F => CP1252_HIGH
            .get(usize::from(byte - 0x80))
            .and_then(|cp| char::from_u32(u32::from(*cp)))
            .unwrap_or('\u{fffd}'),
        other => char::from(other),
    }
}

/// A cursor over a byte slice with a hard end.
#[derive(Clone)]
pub struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
    /// The name this cursor's structure is reported under in an error.
    what: &'static str,
}

impl<'a> Cursor<'a> {
    /// A cursor over the whole slice.
    #[must_use]
    pub fn new(data: &'a [u8], what: &'static str) -> Self {
        Self { data, pos: 0, what }
    }

    /// A cursor over `data[at..at + len]`, or [`Error::Truncated`] when the slice is shorter.
    pub fn slice(data: &'a [u8], at: usize, len: usize, what: &'static str) -> Result<Self> {
        let end = at.checked_add(len).ok_or(Error::Truncated {
            what,
            at,
            want: len,
            left: data.len().saturating_sub(at),
        })?;
        let part = data.get(at..end).ok_or(Error::Truncated {
            what,
            at,
            want: len,
            left: data.len().saturating_sub(at),
        })?;
        Ok(Self::new(part, what))
    }

    /// Bytes consumed so far.
    #[must_use]
    pub fn position(&self) -> usize {
        self.pos
    }

    /// Bytes not yet consumed.
    #[must_use]
    pub fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    /// The whole slice this cursor reads from.
    #[must_use]
    pub fn source(&self) -> &'a [u8] {
        self.data
    }

    /// Everything not yet consumed.
    #[must_use]
    pub fn rest(&self) -> &'a [u8] {
        self.data.get(self.pos..).unwrap_or_default()
    }

    /// Fail with [`Error::Truncated`] unless `n` bytes are left.
    fn need(&self, n: usize) -> Result<()> {
        if self.remaining() < n {
            return Err(Error::Truncated {
                what: self.what,
                at: self.pos,
                want: n,
                left: self.remaining(),
            });
        }
        Ok(())
    }

    /// One byte.
    pub fn u8(&mut self) -> Result<u8> {
        self.need(1)?;
        let value = self.data.get(self.pos).copied().unwrap_or_default();
        self.pos += 1;
        Ok(value)
    }

    /// One little-endian `u16`.
    pub fn u16(&mut self) -> Result<u16> {
        self.need(2)?;
        let pair = self.data.get(self.pos..self.pos + 2).unwrap_or_default();
        self.pos += 2;
        match pair {
            [lo, hi] => Ok(u16::from_le_bytes([*lo, *hi])),
            _ => Ok(0),
        }
    }

    /// One little-endian `u32`.
    pub fn u32(&mut self) -> Result<u32> {
        self.need(4)?;
        let quad = self.data.get(self.pos..self.pos + 4).unwrap_or_default();
        self.pos += 4;
        match quad {
            [a, b, c, d] => Ok(u32::from_le_bytes([*a, *b, *c, *d])),
            _ => Ok(0),
        }
    }

    /// One little-endian `i32`.
    pub fn i32(&mut self) -> Result<i32> {
        Ok(self.u32()? as i32)
    }

    /// One little-endian `f32`.
    pub fn f32(&mut self) -> Result<f32> {
        Ok(f32::from_bits(self.u32()?))
    }

    /// `n` raw bytes.
    pub fn bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        self.need(n)?;
        let part = self.data.get(self.pos..self.pos + n).unwrap_or_default();
        self.pos += n;
        Ok(part)
    }

    /// Skip `n` bytes.
    pub fn skip(&mut self, n: usize) -> Result<()> {
        self.need(n)?;
        self.pos += n;
        Ok(())
    }

    /// A `u32` length followed by that many bytes, decoded as cp1252.
    ///
    /// This is the engine's `std::string` serialisation (`src: 0x0044d730 [decomp]`: a `u32` count,
    /// then the characters).
    pub fn string(&mut self) -> Result<String> {
        let len = self.u32()?;
        if len > MAX_STRING {
            return Err(Error::Count {
                what: self.what,
                value: len,
                limit: MAX_STRING,
            });
        }
        let len = len as usize;
        let raw = self.bytes(len)?;
        Ok(raw.iter().map(|b| cp1252(*b)).collect())
    }

    /// `n` little-endian `f32`.
    pub fn f32s(&mut self, n: usize) -> Result<Vec<f32>> {
        let mut out = Vec::with_capacity(n.min(self.remaining() / 4));
        for _ in 0..n {
            out.push(self.f32()?);
        }
        Ok(out)
    }

    /// A `u32` count of `item_bytes`-sized records, checked against the bytes that are left before
    /// anything is reserved.
    pub fn count(&mut self, item_bytes: usize) -> Result<usize> {
        let value = self.u32()?;
        let fits = (value as usize)
            .checked_mul(item_bytes)
            .is_some_and(|need| need <= self.remaining());
        if !fits {
            return Err(Error::Count {
                what: self.what,
                value,
                limit: u32::try_from(self.remaining() / item_bytes.max(1)).unwrap_or(u32::MAX),
            });
        }
        Ok(value as usize)
    }

    /// Require that the cursor consumed everything it was given.
    pub fn finish(self) -> Result<()> {
        if self.remaining() != 0 {
            return Err(Error::Unclosed {
                what: self.what,
                consumed: self.pos,
                declared: self.data.len(),
            });
        }
        Ok(())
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

    #[test]
    fn reads_little_endian_words() {
        let data = [0x01, 0x02, 0x03, 0x04, 0x05, 0x06];
        let mut c = Cursor::new(&data, "test");
        assert_eq!(c.u16(), Ok(0x0201));
        assert_eq!(c.u32(), Ok(0x0605_0403));
        assert_eq!(c.remaining(), 0);
    }

    #[test]
    fn a_short_read_is_an_error_not_a_panic() {
        let data = [0x01, 0x02];
        let mut c = Cursor::new(&data, "test");
        assert!(matches!(
            c.u32(),
            Err(Error::Truncated { what: "test", .. })
        ));
    }

    #[test]
    fn a_string_is_a_length_and_cp1252_bytes() {
        let data = [0x03, 0x00, 0x00, 0x00, b'a', b'b', 0x9C];
        let mut c = Cursor::new(&data, "test");
        assert_eq!(c.string().as_deref(), Ok("ab\u{0153}"));
        assert_eq!(c.finish(), Ok(()));
    }

    #[test]
    fn an_absurd_string_length_is_refused_before_reserving() {
        let data = [0xff, 0xff, 0xff, 0xff];
        let mut c = Cursor::new(&data, "test");
        assert!(matches!(c.string(), Err(Error::Count { .. })));
    }

    #[test]
    fn finish_reports_what_was_left() {
        let data = [0, 0, 0, 0, 7];
        let mut c = Cursor::new(&data, "test");
        assert_eq!(c.u32(), Ok(0));
        assert_eq!(
            c.finish(),
            Err(Error::Unclosed {
                what: "test",
                consumed: 4,
                declared: 5
            })
        );
    }
}
