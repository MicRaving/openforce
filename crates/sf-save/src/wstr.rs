// SPDX-License-Identifier: GPL-3.0-or-later
//! The saved-string family of the save formats.
//!
//! `docs/FORMATS.md` §1: a saved string is `u32 wcharCount` + `wcharCount × UTF-16LE`, with
//! **no NUL terminator**. That is the form of the char-save name and save path and of the
//! save-info campaign path and level name — and it is why the units are kept, not just the
//! decoded text: a name with an unpaired surrogate round-trips through the units but not
//! through a lossy `String`.

use sf_core::error::{Error, ErrorKind, R};
use sf_io::bytes::Cursor;
use sf_io::text::{utf16le_decode, utf16le_units};

/// A saved string: the raw UTF-16LE units plus the count word that precedes them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WStr {
    pub units: Vec<u16>,
    /// Set when decoding the units to text met an unpaired surrogate.
    pub had_unpaired: bool,
}

impl WStr {
    /// Read one from a cursor, advancing past it.
    pub fn read(cursor: &mut Cursor<'_>) -> R<Self> {
        let count = cursor.u32()?;
        let count = usize::try_from(count).map_err(|_| {
            Error::new(ErrorKind::Limit).context("wchar count does not fit this address space")
        })?;
        let bytes_len = count.checked_mul(2).ok_or_else(|| {
            Error::new(ErrorKind::Limit).context("wchar count overflows the byte length")
        })?;
        let bytes = cursor.bytes(bytes_len)?;
        Self::from_bytes(bytes)
    }

    /// Build from the raw unit bytes (the payload after the count word).
    pub fn from_bytes(bytes: &[u8]) -> R<Self> {
        let units = utf16le_units(bytes)?;
        let (_, _, had_unpaired) = utf16le_decode(bytes)?;
        Ok(Self {
            units,
            had_unpaired,
        })
    }

    /// The decoded text. Unpaired surrogates become U+FFFD; [`WStr::had_unpaired`] says so.
    pub fn text(&self) -> String {
        let mut s = String::with_capacity(self.units.len());
        for unit in &self.units {
            let decoded = char::from_u32(u32::from(*unit)).unwrap_or('\u{FFFD}');
            s.push(decoded);
        }
        s
    }

    /// The number of bytes this string occupies on disk: `4 + 2 × units`.
    pub fn encoded_len(&self) -> usize {
        4usize.saturating_add(self.units.len().saturating_mul(2))
    }

    /// The on-disk form: the count word then the units, little-endian.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.encoded_len());
        out.extend_from_slice(&(self.units.len() as u32).to_le_bytes());
        for unit in &self.units {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        out
    }

    /// The units up to the first NUL — the display form of a padded fixed-width string.
    pub fn units_until_nul(&self) -> Vec<u16> {
        self.units.iter().copied().take_while(|u| *u != 0).collect()
    }
}
