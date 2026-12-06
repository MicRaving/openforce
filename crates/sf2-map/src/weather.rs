// SPDX-License-Identifier: GPL-3.0-or-later
//! The weather record — chunk `1019`.
//!
//! `src: 0x0083BFA0 [decomp]` is the constructor whose own assert string names it —
//! `CGdWeatherManager::CGdWeatherManager: map, unhandled version! (Version: … / Current: 1)` — and
//! it is the function that asks the chunk service (`0x008EAB90` / `0x008EAF50`) for id `1019`. On
//! the map path it reads:
//!
//! ```text
//! u8    version        1 on every shipped map
//! u16   entry count    0, 1 or 2 over the 112 maps
//! count x { str path, u8 value }
//! ```
//!
//! A `str` is `u32` byte length then that many bytes and **no terminator** — the same reader the
//! world record uses (`src: 0x0044D730 [decomp]`). Every shipped path names the map's weather
//! definition, `…/Weather/litAtmo_‹map›.xml`, so the chunk is a list of weather sets, not entities;
//! that is why the chunk walk (`0x007E6590`) never asks for it (SF2-MAP-LOADER).
//!
//! `value` is `0`, `1`, `50` or `100` over the corpus and its meaning is **open**: the list entry's
//! constructor `src: 0x0083B4C0 [decomp]` copies it into the entry's byte at `+0x1c` and nothing
//! read here uses it yet.
//!
//! Measured on all 112 distinct maps of the retail install: every record parses **and ends exactly
//! on the chunk's last byte** (`crates/sf2-map/tests/corpus.rs`).

/// The record version every shipped map carries.
pub const WEATHER_VERSION: u8 = 1;

/// The most entries a record may declare before the reader refuses it (shipped: 0, 1 or 2).
const MAX_ENTRIES: u16 = 64;

/// A string longer than this is a corrupt length, not content (the longest shipped path is 143 B).
const MAX_TEXT_BYTES: u32 = 4096;

/// One weather set: the definition's path and the byte the record puts beside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeatherEntry {
    path: String,
    value: u8,
}

impl WeatherEntry {
    /// The weather definition's path, as the record stores it (`…/Weather/litAtmo_….xml`).
    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The byte after the path: `0`, `1`, `50` or `100` over the corpus; its meaning is open.
    #[must_use]
    pub fn value(&self) -> u8 {
        self.value
    }
}

/// Chunk `1019`'s whole record, owned.
///
/// Every shipped map's record parses and [`Self::end`] equals the payload length. Parse it with
/// [`Self::parse`]; every part is available through a method.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeatherRecord {
    version: u8,
    entries: Vec<WeatherEntry>,
    end: usize,
}

impl WeatherRecord {
    /// Walk the record from the first byte of chunk `1019`'s payload.
    ///
    /// Fails rather than guesses: a version, entry count, string encoding or trailing byte this
    /// reader did not measure is an error, and so is a record that does not end on the last byte.
    ///
    /// # Errors
    ///
    /// [`WeatherError`] names the field that could not be read.
    pub fn parse(raw: &[u8]) -> Result<Self, WeatherError> {
        let mut cursor = Cursor { data: raw, at: 0 };
        let version = cursor.u8()?;
        if version != WEATHER_VERSION {
            return Err(WeatherError::Version(version));
        }
        let count = cursor.u16()?;
        if count > MAX_ENTRIES {
            return Err(WeatherError::Entries(count));
        }
        let mut entries = Vec::with_capacity(usize::from(count));
        for _ in 0..count {
            let path = cursor.text()?;
            let value = cursor.u8()?;
            entries.push(WeatherEntry { path, value });
        }
        if cursor.at != raw.len() {
            return Err(WeatherError::Residue {
                at: cursor.at,
                len: raw.len() - cursor.at,
            });
        }
        Ok(Self {
            version,
            entries,
            end: cursor.at,
        })
    }

    /// The record version at `+0x00`: [`WEATHER_VERSION`] on every shipped map.
    #[must_use]
    pub fn version(&self) -> u8 {
        self.version
    }

    /// The weather sets, in record order.
    #[must_use]
    pub fn entries(&self) -> &[WeatherEntry] {
        &self.entries
    }

    /// Byte offset the record ends at — the payload's length on every shipped map.
    #[must_use]
    pub fn end(&self) -> usize {
        self.end
    }
}

/// Everything that can go wrong while reading the record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WeatherError {
    /// The record ended before a field did.
    Short {
        /// Offset the field starts at.
        at: usize,
        /// Bytes the field wants.
        want: usize,
    },
    /// A version this reader does not walk.
    Version(u8),
    /// More weather sets than the record can hold.
    Entries(u16),
    /// A string length that is out of range or bytes that are not UTF-8.
    Text {
        /// Offset of the length word.
        at: usize,
    },
    /// The record did not end on the chunk's last byte.
    Residue {
        /// Offset the walk stopped at.
        at: usize,
        /// Bytes left after it.
        len: usize,
    },
}

impl std::fmt::Display for WeatherError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Short { at, want } => write!(f, "{want} B at {at:#x} past the payload"),
            Self::Version(version) => write!(
                f,
                "weather version {version}, this reader walks {WEATHER_VERSION}"
            ),
            Self::Entries(count) => write!(
                f,
                "{count} weather entries, this reader walks at most {MAX_ENTRIES}"
            ),
            Self::Text { at } => write!(f, "string at {at:#x} is out of range or not UTF-8"),
            Self::Residue { at, len } => write!(f, "{len} B at {at:#x} after the record"),
        }
    }
}

impl std::error::Error for WeatherError {}

/// A bounded, fallible cursor over the chunk's bytes.
struct Cursor<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], WeatherError> {
        let short = WeatherError::Short {
            at: self.at,
            want: len,
        };
        let end = self.at.checked_add(len).ok_or(short)?;
        let bytes = self.data.get(self.at..end).ok_or(WeatherError::Short {
            at: self.at,
            want: len,
        })?;
        self.at = end;
        Ok(bytes)
    }

    fn u8(&mut self) -> Result<u8, WeatherError> {
        let bytes = self.take(1)?;
        <[u8; 1]>::try_from(bytes)
            .map(u8::from_le_bytes)
            .map_err(|_| WeatherError::Short {
                at: self.at.saturating_sub(1),
                want: 1,
            })
    }

    fn u16(&mut self) -> Result<u16, WeatherError> {
        let bytes = self.take(2)?;
        <[u8; 2]>::try_from(bytes)
            .map(u16::from_le_bytes)
            .map_err(|_| WeatherError::Short {
                at: self.at.saturating_sub(2),
                want: 2,
            })
    }

    fn u32(&mut self) -> Result<u32, WeatherError> {
        let bytes = self.take(4)?;
        <[u8; 4]>::try_from(bytes)
            .map(u32::from_le_bytes)
            .map_err(|_| WeatherError::Short {
                at: self.at.saturating_sub(4),
                want: 4,
            })
    }

    fn text(&mut self) -> Result<String, WeatherError> {
        let at = self.at;
        let len = self.u32()?;
        if len > MAX_TEXT_BYTES {
            return Err(WeatherError::Text { at });
        }
        let bytes = self.take(usize::try_from(len).map_err(|_| WeatherError::Text { at })?)?;
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|_| WeatherError::Text { at })
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;

    fn text(out: &mut Vec<u8>, value: &str) {
        out.extend_from_slice(&u32::try_from(value.len()).unwrap().to_le_bytes());
        out.extend_from_slice(value.as_bytes());
    }

    fn record(entries: &[(&str, u8)]) -> Vec<u8> {
        let mut out = Vec::new();
        out.push(WEATHER_VERSION);
        out.extend_from_slice(&u16::try_from(entries.len()).unwrap().to_le_bytes());
        for (path, value) in entries {
            text(&mut out, path);
            out.push(*value);
        }
        out
    }

    #[test]
    fn walks_a_record_and_ends_on_the_last_byte() {
        for entries in [
            &[][..],
            &[("base/map/Campaign/P100/a/Weather/litAtmo_P100.xml", 100)][..],
            &[
                ("base/map/PvP/a/Weather/litAtmo_a.xml", 100),
                ("base/map/PvP/b/Weather/litAtmo_b.xml", 50),
            ][..],
        ] {
            let bytes = record(entries);
            let parsed = WeatherRecord::parse(&bytes).expect("a record");
            assert_eq!(parsed.version(), WEATHER_VERSION);
            assert_eq!(parsed.end(), bytes.len());
            assert_eq!(parsed.entries().len(), entries.len());
            for (parsed, (path, value)) in parsed.entries().iter().zip(entries) {
                assert_eq!(parsed.path(), *path);
                assert_eq!(parsed.value(), *value);
            }
        }
    }

    #[test]
    fn refuses_a_version_it_did_not_measure() {
        let mut bytes = record(&[("a/Weather/x.xml", 100)]);
        bytes[0] = 2;
        assert_eq!(WeatherRecord::parse(&bytes), Err(WeatherError::Version(2)));
    }

    #[test]
    fn refuses_a_record_it_did_not_measure() {
        let bytes = record(&[("base/map/x/Weather/litAtmo_x.xml", 1)]);
        for cut in 0..bytes.len() {
            assert!(
                WeatherRecord::parse(&bytes[..cut]).is_err(),
                "a record cut to {cut} B parsed"
            );
        }
        let mut longer = bytes.clone();
        longer.push(0);
        assert!(matches!(
            WeatherRecord::parse(&longer),
            Err(WeatherError::Residue { .. })
        ));
        let mut bad_count = bytes;
        bad_count[1] = MAX_ENTRIES as u8 + 1;
        assert!(matches!(
            WeatherRecord::parse(&bad_count),
            Err(WeatherError::Entries(_))
        ));
    }
}
