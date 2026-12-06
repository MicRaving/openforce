// SPDX-License-Identifier: GPL-3.0-or-later
//! The players — chunk `3000`, the map's per-clan player table.
//!
//! `src: 0x00A445C0 [decomp]` reads the chunk on its map path (the caller's mode argument is 1):
//! it asks `src: 0x008EAB90 [decomp]` for chunk **3000** with tag **1** — the id and the tag the
//! inventory records — and then walks one record per `pl_…` player. `src: 0x00A41290 [decomp]` saves the same
//! table with the same sequence (its per-player part at `src: 0x00A40D10 [decomp]`), so the layout
//! is pinned from both sides:
//!
//! ```text
//! u8    version                 1 on all 112 payloads (`0x00A4464C`)
//! u32   players                 0 … 51 (`0x00A44657`)
//! player × players:
//!   str   name                  `pl_Player 1`, `pl_Undead`, `pl_Beast`, … (4 … 25 characters)
//!   data                        `src: 0x00A42C40 [decomp]`
//! ```
//!
//! The data record — version 2 at `0x00A42D02`, version 1 at `0x00A42FC3`, the older one without
//! the last list:
//!
//! ```text
//! u8    version                     1 (184 records) or 2 (427)
//! u32   values, values × (u32, u32) 7, 9, 10 or 11 pairs: index 0 … 10, value 0 … 300
//! u32   names, names × str          0 … 8 names
//! u32   pairs, pairs × (u32, u32)   0 … 21 pairs: first 15 … 185, second 0 or 1
//! u32   words, words × u32          0 … 11 words: 84 … 155
//! u32   tail, tail × u32            version 2 only: 0 … 11 words: 70 … 180
//! ```
//!
//! Measured on the 112 distinct maps: **611 player records** over 112 payloads — three payloads are
//! the five-byte empty table (`01 00 00 00 00`) and the busiest map lists 51 — with every payload
//! ending exactly on its last byte (`crates/sf2-map/tests/corpus.rs`). Each name is unique within
//! its map, as the sorted map the save routine walks requires, and four names are Latin-1 rather
//! than UTF-8 (`feind bogenschützen`, `pl_ORC_WEST_SCHÜTZEN`) — the fallback [`Cursor::text`]
//! decodes them.
//!
//! What the five lists hold is open (`docs/spec/SF2-MAP.md` M32). One shape detail is measured: a
//! `values` index is a key rather than a position — 19 records skip one (`0 … 8`, then `10`) while
//! the reader inserts them into a sorted map, so a missing slot simply does not appear.

use crate::entity::{Cursor, EntityError};

/// The payload version every shipped map stores.
pub const PLAYERS_VERSION: u8 = 1;

/// The data-record versions `src: 0x00A42C40 [decomp]` walks; version 1 is the same record without
/// the trailing `tail` list.
pub const PLAYER_DATA_VERSIONS: [u8; 2] = [1, 2];

/// The data version that carries the trailing list.
pub const PLAYER_DATA_VERSION: u8 = 2;

/// The most player records one payload may hold before the reader refuses it (the busiest map
/// lists 51).
const MAX_PLAYERS: usize = 4_096;

/// The most `values` one record may hold (the longest lists 11).
const MAX_VALUES: usize = 4_096;

/// The most `names` one record may hold (the longest lists 8).
const MAX_NAMES: usize = 4_096;

/// The most `pairs` one record may hold (the longest lists 21).
const MAX_PAIRS: usize = 4_096;

/// The most `words` one record may hold (the longest lists 11).
const MAX_WORDS: usize = 4_096;

/// The most `tail` words one record may hold (the longest lists 11).
const MAX_TAIL: usize = 4_096;

/// Chunk `3000`'s payload: the map's players, in file order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Players {
    version: u8,
    players: Vec<Player>,
    end: usize,
}

impl Players {
    /// Walk the payload from its version byte to its last byte.
    ///
    /// Fails rather than guesses: a version this reader did not measure and a count larger than a
    /// payload can carry are errors, as is a payload that ends inside a record.
    ///
    /// # Errors
    ///
    /// [`PlayerError`] names the field that could not be read.
    pub fn parse(raw: &[u8]) -> Result<Self, PlayerError> {
        let mut cursor = Cursor::new(raw);
        let version = cursor.u8()?;
        if version != PLAYERS_VERSION {
            return Err(PlayerError::Version(version));
        }
        let count = bounded(&mut cursor, MAX_PLAYERS, "player records")?;
        let mut players = Vec::with_capacity(count.min(64));
        for _ in 0..count {
            players.push(Player::read(&mut cursor)?);
        }
        Ok(Self {
            version,
            players,
            end: cursor.at(),
        })
    }

    /// The payload's version: [`PLAYERS_VERSION`] on every shipped map.
    #[must_use]
    pub fn version(&self) -> u8 {
        self.version
    }

    /// The players, in file order.
    #[must_use]
    pub fn players(&self) -> &[Player] {
        &self.players
    }

    /// Byte offset the payload ends at — its length after a successful parse.
    #[must_use]
    pub fn end(&self) -> usize {
        self.end
    }
}

/// One player: its name and the data record the map stores for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Player {
    name: String,
    data: PlayerData,
}

impl Player {
    fn read(cursor: &mut Cursor<'_>) -> Result<Self, PlayerError> {
        let name = cursor.text()?;
        let data = PlayerData::read(cursor)?;
        Ok(Self { name, data })
    }

    /// The player's name — `pl_Player 1`, `pl_Undead`, `pl_Beast`, ….
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The data record that follows the name.
    #[must_use]
    pub fn data(&self) -> &PlayerData {
        &self.data
    }
}

/// One player's five lists, `src: 0x00A42C40 [decomp]`.
///
/// Nothing reads the lists into a named field yet, so they are named by the shape they store
/// (`docs/spec/SF2-MAP.md` M32).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerData {
    version: u8,
    values: Vec<PlayerValue>,
    names: Vec<String>,
    pairs: Vec<PlayerPair>,
    words: Vec<u32>,
    tail: Vec<u32>,
}

impl PlayerData {
    fn read(cursor: &mut Cursor<'_>) -> Result<Self, PlayerError> {
        let version = cursor.u8()?;
        if !PLAYER_DATA_VERSIONS.contains(&version) {
            return Err(PlayerError::DataVersion(version));
        }
        let count = bounded(cursor, MAX_VALUES, "player values")?;
        let mut values = Vec::with_capacity(count.min(16));
        for _ in 0..count {
            values.push(PlayerValue {
                index: cursor.u32()?,
                value: cursor.u32()?,
            });
        }
        let count = bounded(cursor, MAX_NAMES, "player names")?;
        let mut names = Vec::with_capacity(count.min(8));
        for _ in 0..count {
            names.push(cursor.text()?);
        }
        let count = bounded(cursor, MAX_PAIRS, "player pairs")?;
        let mut pairs = Vec::with_capacity(count.min(8));
        for _ in 0..count {
            pairs.push(PlayerPair {
                first: cursor.u32()?,
                second: cursor.u32()?,
            });
        }
        let count = bounded(cursor, MAX_WORDS, "player words")?;
        let mut words = Vec::with_capacity(count.min(8));
        for _ in 0..count {
            words.push(cursor.u32()?);
        }
        let mut tail = Vec::new();
        if version == PLAYER_DATA_VERSION {
            let count = bounded(cursor, MAX_TAIL, "player tail words")?;
            tail.reserve(count.min(8));
            for _ in 0..count {
                tail.push(cursor.u32()?);
            }
        }
        Ok(Self {
            version,
            values,
            names,
            pairs,
            words,
            tail,
        })
    }

    /// The record's version: 1 or 2 over the corpus.
    #[must_use]
    pub fn version(&self) -> u8 {
        self.version
    }

    /// The `(index, value)` pairs: 7, 9, 10 or 11 of them, index 0 … 10 and value 0 … 300.
    #[must_use]
    pub fn values(&self) -> &[PlayerValue] {
        &self.values
    }

    /// The names: 0 … 8 strings — `pl_Human`, `tm_Team 1`, `horse1`, `Ortbrandt`, ….
    #[must_use]
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// The `(first, second)` pairs: 0 … 21 of them, first 15 … 185 and second 0 or 1.
    #[must_use]
    pub fn pairs(&self) -> &[PlayerPair] {
        &self.pairs
    }

    /// The words: 0 … 11 values between 84 and 155.
    #[must_use]
    pub fn words(&self) -> &[u32] {
        &self.words
    }

    /// The trailing words, empty on a version-1 record: 0 … 11 values between 70 and 180.
    #[must_use]
    pub fn tail(&self) -> &[u32] {
        &self.tail
    }
}

/// One `values` pair: a slot index and its value. The index is a key rather than a position — a
/// record can skip one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayerValue {
    index: u32,
    value: u32,
}

impl PlayerValue {
    /// The slot index: 0 … 10 over the corpus.
    #[must_use]
    pub fn index(&self) -> u32 {
        self.index
    }

    /// The slot's value: 0 … 300 over the corpus.
    #[must_use]
    pub fn value(&self) -> u32 {
        self.value
    }
}

/// One `pairs` pair: two words, the second 0 or 1 on every shipped record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlayerPair {
    first: u32,
    second: u32,
}

impl PlayerPair {
    /// The first word: 15 … 185 over the corpus.
    #[must_use]
    pub fn first(&self) -> u32 {
        self.first
    }

    /// The second word: 0 or 1 on every shipped record.
    #[must_use]
    pub fn second(&self) -> u32 {
        self.second
    }
}

/// Everything that can go wrong while reading the chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlayerError {
    /// A field could not be read: the payload ended, or a name was not text.
    Cursor(EntityError),
    /// The payload's version is not 1.
    Version(u8),
    /// A data record's version is not 1 or 2.
    DataVersion(u8),
    /// A count is larger than this reader accepts.
    TooMany {
        /// What the count counts.
        what: &'static str,
    },
}

impl From<EntityError> for PlayerError {
    fn from(error: EntityError) -> Self {
        Self::Cursor(error)
    }
}

fn bounded(cursor: &mut Cursor<'_>, max: usize, what: &'static str) -> Result<usize, PlayerError> {
    let value = cursor.u32()?;
    let value = usize::try_from(value).map_err(|_| PlayerError::TooMany { what })?;
    if value > max {
        return Err(PlayerError::TooMany { what });
    }
    Ok(value)
}

impl std::fmt::Display for PlayerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cursor(error) => write!(f, "{error}"),
            Self::Version(version) => {
                write!(f, "player table version {version}, 0x00A445C0 reads 1")
            }
            Self::DataVersion(version) => {
                write!(
                    f,
                    "player record version {version}, 0x00A42C40 reads 1 or 2"
                )
            }
            Self::TooMany { what } => write!(f, "too many {what} in one player table"),
        }
    }
}

impl std::error::Error for PlayerError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Cursor(error) => Some(error),
            _ => None,
        }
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

    fn words(out: &mut Vec<u8>, values: &[u32]) {
        out.extend_from_slice(&u32::try_from(values.len()).unwrap().to_le_bytes());
        for value in values {
            out.extend_from_slice(&value.to_le_bytes());
        }
    }

    /// A data record shaped like `pl_Beast`'s on `p410_westguard.map`, cut down.
    fn data(version: u8, values_len: usize) -> Vec<u8> {
        let mut out = Vec::new();
        out.push(version);
        out.extend_from_slice(&u32::try_from(values_len).unwrap().to_le_bytes());
        for index in 0..values_len {
            out.extend_from_slice(&u32::try_from(index).unwrap().to_le_bytes());
            out.extend_from_slice(&80u32.to_le_bytes());
        }
        // No names.
        out.extend_from_slice(&0u32.to_le_bytes());
        // One `(first, second)` pair.
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&18u32.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        words(&mut out, &[127]);
        if version == PLAYER_DATA_VERSION {
            words(&mut out, &[128, 129]);
        }
        out
    }

    /// `pl_Beast`'s own `names` list, which carries one string rather than none.
    fn data_with_name(version: u8) -> Vec<u8> {
        let mut out = Vec::new();
        out.push(version);
        words(&mut out, &[]);
        let mut second = Vec::new();
        text(&mut second, "pl_Human");
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend(second);
        words(&mut out, &[]);
        words(&mut out, &[]);
        if version == PLAYER_DATA_VERSION {
            words(&mut out, &[]);
        }
        out
    }

    fn payload(entries: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut out = Vec::new();
        out.push(PLAYERS_VERSION);
        out.extend_from_slice(&u32::try_from(entries.len()).unwrap().to_le_bytes());
        for (name, body) in entries {
            text(&mut out, name);
            out.extend_from_slice(body);
        }
        out
    }

    #[test]
    fn walks_the_table_and_ends_on_the_last_byte() {
        let bytes = payload(&[
            ("pl_Beast", data(PLAYER_DATA_VERSION, 3)),
            ("feind bogenschützen", data_with_name(PLAYER_DATA_VERSION)),
        ]);
        let players = Players::parse(&bytes).expect("players");
        assert_eq!(players.end(), bytes.len());
        assert_eq!(players.version(), PLAYERS_VERSION);
        assert_eq!(players.players().len(), 2);
        let beast = &players.players()[0];
        assert_eq!(beast.name(), "pl_Beast");
        let body = beast.data();
        assert_eq!(body.version(), PLAYER_DATA_VERSION);
        assert_eq!(body.values().len(), 3);
        assert_eq!(body.values()[2].index(), 2);
        assert_eq!(body.values()[2].value(), 80);
        assert_eq!(body.pairs().len(), 1);
        assert_eq!(body.pairs()[0].first(), 18);
        assert_eq!(body.pairs()[0].second(), 1);
        assert_eq!(body.words(), &[127]);
        assert_eq!(body.tail(), &[128, 129]);
        // The cursor falls back to Latin-1, so a CP1252 name survives as its characters.
        let second = &players.players()[1];
        assert_eq!(second.name(), "feind bogenschützen");
        assert_eq!(second.data().names(), &["pl_Human".to_owned()]);
        assert!(second.data().values().is_empty());
    }

    #[test]
    fn a_version_1_record_stores_no_tail() {
        let bytes = payload(&[("pl_Undead", data(1, 4))]);
        let players = Players::parse(&bytes).expect("players");
        assert_eq!(players.end(), bytes.len());
        let body = players.players()[0].data();
        assert_eq!(body.version(), 1);
        assert_eq!(body.values().len(), 4);
        assert_eq!(body.words(), &[127]);
        assert!(body.tail().is_empty());
        // The version-2 record of the same data is eight bytes longer: one count and two words.
        assert_eq!(data(PLAYER_DATA_VERSION, 4).len(), data(1, 4).len() + 12);
    }

    #[test]
    fn refuses_a_version_it_did_not_measure() {
        let mut bytes = payload(&[("pl_Beast", data(PLAYER_DATA_VERSION, 1))]);
        bytes[0] = 2;
        assert_eq!(Players::parse(&bytes), Err(PlayerError::Version(2)));
        let mut bytes = payload(&[("pl_Beast", data(PLAYER_DATA_VERSION, 1))]);
        // 1 + 4 + 4 + 8 ("pl_Beast") is the data record's version byte.
        let data_at = 1 + 4 + 4 + 8;
        bytes[data_at] = 3;
        assert_eq!(Players::parse(&bytes), Err(PlayerError::DataVersion(3)));
        assert_eq!(
            PlayerError::DataVersion(3).to_string(),
            "player record version 3, 0x00A42C40 reads 1 or 2"
        );
    }

    #[test]
    fn refuses_a_payload_cut_inside_a_record() {
        let bytes = payload(&[
            ("pl_Beast", data(PLAYER_DATA_VERSION, 2)),
            ("pl_Undead", data_with_name(1)),
        ]);
        for cut in 0..bytes.len() {
            assert!(
                Players::parse(&bytes[..cut]).is_err(),
                "a payload cut to {cut} B parsed"
            );
        }
        // A count of zero is the five-byte empty table three maps carry.
        let empty = Players::parse(&[PLAYERS_VERSION, 0, 0, 0, 0]).expect("an empty table");
        assert!(empty.players().is_empty());
        assert_eq!(empty.end(), 5);
    }

    #[test]
    fn refuses_a_count_larger_than_a_payload_can_hold() {
        let mut bytes = vec![PLAYERS_VERSION];
        bytes.extend_from_slice(&1u32.to_le_bytes());
        text(&mut bytes, "pl_Beast");
        bytes.push(PLAYER_DATA_VERSION);
        bytes.extend_from_slice(&(MAX_VALUES as u32 + 1).to_le_bytes());
        assert_eq!(
            Players::parse(&bytes),
            Err(PlayerError::TooMany {
                what: "player values"
            })
        );
    }
}
