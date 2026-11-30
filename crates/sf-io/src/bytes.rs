// SPDX-License-Identifier: GPL-3.0-or-later
//! A bounds-checked, fallible cursor over bytes.
//!
//! All original SpellForce formats are little-endian. A reader that runs out of input is
//! a `Parse` error with context (offset + what was being read), never a panic and never a
//! silent zero fill — the failure position is the diagnostic that closes `k`-class bugs.

use sf_core::error::{Error, ErrorKind, R};

/// Read cursor over a borrowed slice.
#[derive(Clone, Copy, Debug)]
pub struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    pub fn position(&self) -> usize {
        self.pos
    }

    pub fn len(&self) -> usize {
        self.data.len()
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    pub fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    pub fn at_end(&self) -> bool {
        self.remaining() == 0
    }

    fn parse(what: &str, at: usize, need: usize, have: usize) -> Error {
        Error::new(ErrorKind::Parse)
            .context(format!("read {what} at offset 0x{at:x}"))
            .context(format!("need {need} bytes, {have} remaining"))
    }

    /// Absolute seek. Seeking beyond the end is an error.
    pub fn seek(&mut self, to: usize) -> R<()> {
        if to > self.data.len() {
            return Err(Self::parse("seek", to, to, self.remaining()));
        }
        self.pos = to;
        Ok(())
    }

    /// Skip forward by `n`; error when it would run past the end.
    pub fn skip(&mut self, n: usize) -> R<()> {
        let end = self.pos.checked_add(n).ok_or_else(|| {
            Self::parse(
                "skip",
                self.pos,
                n,
                self.data.len().saturating_sub(self.pos),
            )
        })?;
        self.seek(end)
    }

    /// Borrow `n` bytes and advance.
    pub fn bytes(&mut self, n: usize) -> R<&'a [u8]> {
        let end = self.pos.checked_add(n).ok_or_else(|| {
            Self::parse(
                "bytes",
                self.pos,
                n,
                self.data.len().saturating_sub(self.pos),
            )
        })?;
        let slice = self
            .data
            .get(self.pos..end)
            .ok_or_else(|| Self::parse("bytes", self.pos, n, self.remaining()))?;
        self.pos = end;
        Ok(slice)
    }

    /// The rest of the input, without advancing.
    pub fn rest(&self) -> &'a [u8] {
        self.data.get(self.pos..).unwrap_or(&[])
    }

    pub fn u8(&mut self) -> R<u8> {
        Ok(self.bytes(1)?.first().copied().unwrap_or(0))
    }

    pub fn u16(&mut self) -> R<u16> {
        let b = self.bytes(2)?;
        let lo = b.first().copied().unwrap_or(0);
        let hi = b.get(1).copied().unwrap_or(0);
        Ok(u16::from_le_bytes([lo, hi]))
    }

    pub fn u32(&mut self) -> R<u32> {
        let b = self.bytes(4)?;
        let mut a = [0u8; 4];
        for (dst, src) in a.iter_mut().zip(b) {
            *dst = *src;
        }
        Ok(u32::from_le_bytes(a))
    }

    pub fn u64(&mut self) -> R<u64> {
        let b = self.bytes(8)?;
        let mut a = [0u8; 8];
        for (dst, src) in a.iter_mut().zip(b) {
            *dst = *src;
        }
        Ok(u64::from_le_bytes(a))
    }

    pub fn i8(&mut self) -> R<i8> {
        Ok(self.u8()? as i8)
    }

    pub fn i16(&mut self) -> R<i16> {
        Ok(self.u16()? as i16)
    }

    pub fn f32(&mut self) -> R<f32> {
        Ok(f32::from_bits(self.u32()?))
    }

    /// `u16` at a fixed absolute offset without moving the cursor (probe helper).
    pub fn peek_u16_at(&self, at: usize) -> Option<u16> {
        let b = self.data.get(at..at.checked_add(2)?)?;
        Some(u16::from_le_bytes([
            b.first().copied().unwrap_or(0),
            b.get(1).copied().unwrap_or(0),
        ]))
    }
}

impl<'a> From<&'a [u8]> for Cursor<'a> {
    fn from(data: &'a [u8]) -> Self {
        Self::new(data)
    }
}
