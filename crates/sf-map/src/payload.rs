// SPDX-License-Identifier: GPL-3.0-or-later
//! Bounds-checked little-endian field readers.
//!
//! Every read returns `Option`; the view layer turns a `None` into a schema error with the
//! chunk id and offset. Nothing here panics and nothing indexes a slice directly.

/// `u8` at `at`.
pub fn le_u8(bytes: &[u8], at: usize) -> Option<u8> {
    bytes.get(at).copied()
}

/// `u16` little-endian at `at`.
pub fn le_u16(bytes: &[u8], at: usize) -> Option<u16> {
    let b = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([
        b.first().copied().unwrap_or(0),
        b.get(1).copied().unwrap_or(0),
    ]))
}

/// `u32` little-endian at `at`.
pub fn le_u32(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at.checked_add(4)?)?;
    let mut a = [0u8; 4];
    for (dst, src) in a.iter_mut().zip(b) {
        *dst = *src;
    }
    Some(u32::from_le_bytes(a))
}

/// A blank range past the end: the message names the chunk, field and byte count.
pub fn short_read(kind: &str, field: &str, need: usize, have: usize) -> String {
    format!("map {kind} payload too short for {field}: need {need}, have {have}")
}
