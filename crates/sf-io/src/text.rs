// SPDX-License-Identifier: GPL-3.0-or-later
//! The engine's two string families (`docs/FORMATS.md` §1):
//!
//! * **saved strings** — `u32 wcharCount` + `wcharCount × UTF-16LE`, **no NUL terminator**
//!   (char saves, save-info). Round-trip preserves the raw `u16` units, including
//!   unpaired surrogates that a lossy decode would destroy.
//! * **fixed strings** — NUL-terminated byte strings in ASCII/Windows-1252 (`.des`,
//!   CFF records, MSB material blobs).

use sf_core::error::{Error, ErrorKind, R};

/// The bytes of a NUL-terminated fixed string, excluding the terminator.
pub fn nul_terminated(bytes: &[u8]) -> Option<&[u8]> {
    let end = bytes.iter().position(|&b| b == 0)?;
    bytes.get(..end)
}

/// Decode a NUL-terminated fixed string as Windows-1252 (bytes < 0x80 are ASCII).
/// Returns the string and whether any byte was mapped (vs passed through).
pub fn cp1252_fixed_string(bytes: &[u8]) -> R<(String, bool)> {
    let raw = nul_terminated(bytes).ok_or_else(|| {
        Error::new(ErrorKind::Parse).context("fixed string is not NUL-terminated")
    })?;
    let (cow, _malformed, _unmapped) = encoding_rs::WINDOWS_1252.decode(raw);
    let mapped = !cow.is_ascii();
    Ok((cow.into_owned(), mapped))
}

/// The raw `u16` units of a saved string (`wcharCount × UTF-16LE`, no terminator).
/// Odd-length input is a `Parse` error.
pub fn utf16le_units(bytes: &[u8]) -> R<Vec<u16>> {
    if !bytes.len().is_multiple_of(2) {
        return Err(Error::new(ErrorKind::Parse)
            .context(format!("utf-16le payload of {} bytes is odd", bytes.len())));
    }
    let mut units = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks(2) {
        let lo = pair.first().copied().unwrap_or(0);
        let hi = pair.get(1).copied().unwrap_or(0);
        units.push(u16::from_le_bytes([lo, hi]));
    }
    Ok(units)
}

/// Decode a saved string's units. Unpaired surrogates become U+FFFD in the `String`
/// (reporting that so a caller can flag it) while `units` keeps the exact original bytes.
pub fn utf16le_decode(bytes: &[u8]) -> R<(String, Vec<u16>, bool)> {
    let units = utf16le_units(bytes)?;
    let mut had_unpaired = false;
    let decoded: Vec<char> = char::decode_utf16(units.iter().copied())
        .map(|r| {
            r.unwrap_or_else(|_| {
                had_unpaired = true;
                '\u{FFFD}'
            })
        })
        .collect();
    let s: String = decoded.into_iter().collect();
    Ok((s, units, had_unpaired))
}

/// Encode units back to `UTF-16LE` bytes (the writer half of the round-trip).
pub fn utf16le_encode(units: &[u16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(units.len().saturating_mul(2));
    for u in units {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out
}
