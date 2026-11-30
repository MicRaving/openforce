// SPDX-License-Identifier: GPL-3.0-or-later
//! A minimal bounds-checked byte reader for the texture containers.
//!
//! The workspace reader lives in `sf-io`, but the texture decoders deliberately do not
//! depend on it: they are a leaf of the asset layer with no other I/O needs, and a reader
//! of four methods is cheaper than coupling to a crate that parallel work is landing in.
//! (`sf-map` keeps the same tiny local readers in `payload.rs` for the same reason.)
//!
//! Every read is fallible. Nothing here indexes a slice directly, and a `None` becomes a
//! `Parse` error naming the offset — never a panic, never a silent zero fill
//! (`AGENTS.md`, rule "No panics on input").

use sf_core::error::{Error, ErrorKind, R};

/// Where a short read happened, for the error trail.
fn short_read(what: &str, at: usize, need: usize, have: usize) -> Error {
    Error::new(ErrorKind::Parse)
        .context(format!("read {what} at offset 0x{at:x}"))
        .context(format!("need {need} bytes, {have} remaining"))
}

/// `u16` little-endian at `at`, without moving anything.
pub fn le_u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    let b = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([
        b.first().copied().unwrap_or(0),
        b.get(1).copied().unwrap_or(0),
    ]))
}

/// `u32` little-endian at `at`, without moving anything.
pub fn le_u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at.checked_add(4)?)?;
    let mut a = [0u8; 4];
    for (dst, src) in a.iter_mut().zip(b) {
        *dst = *src;
    }
    Some(u32::from_le_bytes(a))
}

/// A little-endian reading position over a borrowed slice.
#[derive(Clone, Copy, Debug)]
pub struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    pub fn position(&self) -> usize {
        self.pos
    }

    pub fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    pub fn at_end(&self) -> bool {
        self.remaining() == 0
    }

    /// Borrow `n` bytes and advance past them.
    pub fn bytes(&mut self, n: usize) -> R<&'a [u8]> {
        let end = self.pos.checked_add(n).ok_or_else(|| {
            short_read(
                "bytes",
                self.pos,
                n,
                self.data.len().saturating_sub(self.pos),
            )
        })?;
        let slice = self
            .data
            .get(self.pos..end)
            .ok_or_else(|| short_read("bytes", self.pos, n, self.remaining()))?;
        self.pos = end;
        Ok(slice)
    }

    pub fn u8(&mut self) -> R<u8> {
        Ok(self.bytes(1)?.first().copied().unwrap_or(0))
    }

    pub fn u16(&mut self) -> R<u16> {
        let b = self.bytes(2)?;
        Ok(u16::from_le_bytes([
            b.first().copied().unwrap_or(0),
            b.get(1).copied().unwrap_or(0),
        ]))
    }

    pub fn u32(&mut self) -> R<u32> {
        let b = self.bytes(4)?;
        let mut a = [0u8; 4];
        for (dst, src) in a.iter_mut().zip(b) {
            *dst = *src;
        }
        Ok(u32::from_le_bytes(a))
    }
}
