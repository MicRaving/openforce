// SPDX-License-Identifier: GPL-3.0-or-later
//! The team list — chunk `9000`.
//!
//! Chunk `9000` is not an entity run. The loader hands it to `src: 0x007A1FB0 [decomp]`, which
//! reads a `u32` count and then calls `src: 0x007A09D0 [decomp]` once per count. That one record is
//! the map's whole clan table, and its tail is the settings record chunk `1014` ships on its own
//! (`src: 0x007DC520 [decomp]`, called from the end of `0x007A09D0`):
//!
//! ```text
//! u32   count                      1 on every one of the 112 shipped payloads
//! team (× count):
//!   u8    version                  3 on every payload; the reader also walks 1 and 2
//!   str   name                     `Arena`, `Westguard`, `setup`, `Golden Fields`, `2vs2`, …
//!   u8    entries                  5 … 16
//!   entry (× entries):
//!     str   name                   `tm_Neutral`, `tm_Team1`, `tm_Siebenburg`, `tm_Elfe`, …
//!     u8    kind                   1 … 16
//!     u8    code                   version 3 only: 0x29, 0x2a, 0x2b for kinds 1, 2, 3
//!     u8    links                  0 … 6
//!     link (× links):
//!       u8    slot                 1 … 3
//!       str   player               `pl_Human`, `pl_Pact01`, `pl_Player2`, `pl_Undead`, …
//!       u8    number               1 … 8
//!       u8    code                 version 3 only
//!       str   kit                  `pk_kit1`, `pk_Pact01`, `pk_Human01`, …
//!   settings                       one `0x007DC520` record (SF2-MAP-SETTINGS):
//!     u8    version                4 on every payload; the reader also walks 3
//!     u16   pairs                  how many `(first, second, value)` triples follow
//!     (u8, u8, u8) × pairs         first and second 1 … 16, value 0, 1 or 255
//!     u16   rows                   how many named rows follow
//!     row (× rows):
//!       str   name                 the entry names in capitals, sorted
//!       u8    kind                 the entry's `kind`
//!       u8    code                 the entry's `code`
//!       u32   value                0 on every row
//! ```
//!
//! Measured on all 112 distinct maps of the retail install: one record per payload, **669 entries**,
//! **503 links**, **4,447 triples** and **669 rows**, every payload closing exactly on its last byte
//! (`crates/sf2-map/tests/corpus.rs`). The record closes because each count it reads is followed by
//! exactly that many items — the walk never needs a trailer.
//!
//! Three things the code says about the fields, and one it does not:
//!
//! - `kind` 1, 2 and 3 are the three built-in teams. For those kinds the reader overwrites the
//!   stored `code` byte with **0x29**, **0x2a** and **0x2b** (`0x007A0AFC`…`0x007A0B10`), and the
//!   file agrees: all 336 of those records store the value the reader would write. For every other
//!   kind the byte is used as it stands, so [`TeamEntry::code`] reports the stored value either way.
//! - The settings rows mirror the entries: same count, names in capitals and in sorted order, and
//!   the entry's `kind` and `code` (`0x007DC759`…`0x007DC780` normalises them the same way).
//! - Versions 1 and 2 of the team record store **one byte less** than version 3 on every entry and
//!   every link: [`TeamEntry::code`] and [`TeamLink::code`] are `None` there. Which of a link's two
//!   trailing bytes the older versions keep is not recorded here — the file does not carry it.
//! - The triples are not a grid: `p300_westguard` lists 8 entries but indexes up to 10 while
//!   carrying 64 of them, and the relation is not symmetric — 110 of the 4,447 disagree with the
//!   triple that mirrors them. What `first`, `second` and the three values name is open
//!   (`docs/spec/SF2-MAP.md` M31), as are the link's `slot`, `number` and `code`.

use crate::entity::{Cursor, EntityError};

/// The team version every shipped record stores.
pub const TEAM_VERSION: u8 = 3;

/// The team versions `src: 0x007A09D0 [decomp]` walks: 1 and 2 are the same record without the
/// `code` byte on its entries and links.
pub const TEAM_VERSIONS: [u8; 3] = [1, 2, 3];

/// The settings version every shipped record stores.
pub const SETTINGS_VERSION: u8 = 4;

/// The settings versions this reader accepts. `src: 0x007DC520 [decomp]` reaches the version-4
/// branch at `0x007DC56A` and the version-3 one at `0x007DC89F`, both with the field sequence above;
/// its version-2 and version-1 branches were not read, so they are refused rather than guessed.
pub const SETTINGS_VERSIONS: [u8; 2] = [3, 4];

/// The most team records one payload may hold before the reader refuses it (one on every shipped
/// payload).
const MAX_TEAMS: usize = 64;

/// The most entries one team may hold (the busiest shipped map lists 16).
const MAX_ENTRIES: usize = 4_096;

/// The most links one entry may hold (the busiest shipped entry lists 6).
const MAX_LINKS: usize = 4_096;

/// The most rows one settings record may hold (the busiest lists 16).
const MAX_ROWS: usize = 4_096;

/// Chunk `9000`'s payload: the map's clan table, in record order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Teams {
    teams: Vec<Team>,
    end: usize,
}

impl Teams {
    /// Walk the payload from its first count to its last byte.
    ///
    /// Fails rather than guesses: a version this reader did not measure, a count larger than a
    /// payload can carry, and a payload that ends inside a record are all errors.
    ///
    /// # Errors
    ///
    /// [`TeamError`] names the field that could not be read.
    pub fn parse(raw: &[u8]) -> Result<Self, TeamError> {
        let mut cursor = Cursor::new(raw);
        let count = cursor.u32()?;
        let count = usize::try_from(count).map_err(|_| TeamError::TooMany {
            what: "team records",
        })?;
        if count > MAX_TEAMS {
            return Err(TeamError::TooMany {
                what: "team records",
            });
        }
        let mut teams = Vec::with_capacity(count.min(4));
        for _ in 0..count {
            teams.push(Team::read(&mut cursor)?);
        }
        Ok(Self {
            teams,
            end: cursor.at(),
        })
    }

    /// The records, in file order — one on every shipped payload.
    #[must_use]
    pub fn teams(&self) -> &[Team] {
        &self.teams
    }

    /// Byte offset the payload ends at — its length after a successful parse.
    #[must_use]
    pub fn end(&self) -> usize {
        self.end
    }
}

/// One clan table: its name, its teams and its settings record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Team {
    version: u8,
    name: String,
    entries: Vec<TeamEntry>,
    settings: TeamSettings,
}

impl Team {
    fn read(cursor: &mut Cursor<'_>) -> Result<Self, TeamError> {
        let version = cursor.u8()?;
        if !TEAM_VERSIONS.contains(&version) {
            return Err(TeamError::Version(version));
        }
        let name = cursor.text()?;
        let count = usize::from(cursor.u8()?);
        if count > MAX_ENTRIES {
            return Err(TeamError::TooMany {
                what: "team entries",
            });
        }
        let mut entries = Vec::with_capacity(count.min(16));
        for _ in 0..count {
            entries.push(TeamEntry::read(cursor, version)?);
        }
        let settings = TeamSettings::read(cursor)?;
        Ok(Self {
            version,
            name,
            entries,
            settings,
        })
    }

    /// The record's layout version: [`TEAM_VERSION`] on every shipped payload.
    #[must_use]
    pub fn version(&self) -> u8 {
        self.version
    }

    /// The table's name — `Arena`, `Westguard`, `setup`, `2vs2`, ….
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The teams the table lists, in file order.
    #[must_use]
    pub fn entries(&self) -> &[TeamEntry] {
        &self.entries
    }

    /// The trailing settings record — the payload chunk `1014` ships on its own.
    #[must_use]
    pub fn settings(&self) -> &TeamSettings {
        &self.settings
    }
}

/// One team of the table: a name, a kind and the players that fill it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamEntry {
    name: String,
    kind: u8,
    code: Option<u8>,
    links: Vec<TeamLink>,
}

impl TeamEntry {
    fn read(cursor: &mut Cursor<'_>, version: u8) -> Result<Self, TeamError> {
        let name = cursor.text()?;
        let kind = cursor.u8()?;
        let code = if version == TEAM_VERSION {
            Some(cursor.u8()?)
        } else {
            None
        };
        let count = usize::from(cursor.u8()?);
        if count > MAX_LINKS {
            return Err(TeamError::TooMany {
                what: "player links",
            });
        }
        let mut links = Vec::with_capacity(count.min(8));
        for _ in 0..count {
            links.push(TeamLink::read(cursor, version)?);
        }
        Ok(Self {
            name,
            kind,
            code,
            links,
        })
    }

    /// The team's name — `tm_Neutral`, `tm_Team1`, `tm_Siebenburg`, ….
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The team's kind, 1 … 16 over the corpus.
    #[must_use]
    pub fn kind(&self) -> u8 {
        self.kind
    }

    /// The byte the reader stores next to `kind`: 0x29, 0x2a and 0x2b for kinds 1, 2 and 3 (where
    /// `0x007A0AFC`…`0x007A0B10` writes it over whatever the file stores — and the file stores the
    /// same value), and the stored byte for every other kind. `None` on versions 1 and 2, which do
    /// not carry the byte at all.
    #[must_use]
    pub fn code(&self) -> Option<u8> {
        self.code
    }

    /// The players filling the team, in file order.
    #[must_use]
    pub fn links(&self) -> &[TeamLink] {
        &self.links
    }
}

/// One player of a team: who it is and which kit it plays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamLink {
    slot: u8,
    player: String,
    number: u8,
    code: Option<u8>,
    kit: String,
}

impl TeamLink {
    fn read(cursor: &mut Cursor<'_>, version: u8) -> Result<Self, TeamError> {
        let slot = cursor.u8()?;
        let player = cursor.text()?;
        let number = cursor.u8()?;
        let code = if version == TEAM_VERSION {
            Some(cursor.u8()?)
        } else {
            None
        };
        let kit = cursor.text()?;
        Ok(Self {
            slot,
            player,
            number,
            code,
            kit,
        })
    }

    /// The byte after the entry's link count: 1 … 3 over the corpus. What it selects is open
    /// (`docs/spec/SF2-MAP.md` M31).
    #[must_use]
    pub fn slot(&self) -> u8 {
        self.slot
    }

    /// The player's name — `pl_Human`, `pl_Pact01`, `pl_Undead`, ….
    #[must_use]
    pub fn player(&self) -> &str {
        &self.player
    }

    /// The byte between the player's name and its code: 1 … 8 over the corpus (M31).
    #[must_use]
    pub fn number(&self) -> u8 {
        self.number
    }

    /// The link's second trailing byte, `None` on versions 1 and 2. Unlike the entry's `code` the
    /// reader does not normalise it, so it is whatever the editor wrote (M31).
    #[must_use]
    pub fn code(&self) -> Option<u8> {
        self.code
    }

    /// The kit's name — `pk_kit1`, `pk_Pact01`, `pk_Human01`, ….
    #[must_use]
    pub fn kit(&self) -> &str {
        &self.kit
    }
}

/// The record `0x007DC520` reads: the team table's relation triples and named rows, and — on
/// chunk `1014` — a whole map payload of its own (`docs/spec/SF2-MAP.md` SF2-MAP-SETTINGS).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamSettings {
    version: u8,
    pairs: Vec<SettingsPair>,
    rows: Vec<SettingsRow>,
    end: usize,
}

impl TeamSettings {
    fn read(cursor: &mut Cursor<'_>) -> Result<Self, TeamError> {
        let version = cursor.u8()?;
        if !SETTINGS_VERSIONS.contains(&version) {
            return Err(TeamError::SettingsVersion(version));
        }
        let count = usize::from(cursor.u16()?);
        let mut pairs = Vec::with_capacity(count.min(256));
        for _ in 0..count {
            pairs.push(SettingsPair {
                first: cursor.u8()?,
                second: cursor.u8()?,
                value: cursor.u8()?,
            });
        }
        let count = usize::from(cursor.u16()?);
        if count > MAX_ROWS {
            return Err(TeamError::TooMany {
                what: "settings rows",
            });
        }
        let mut rows = Vec::with_capacity(count.min(16));
        for _ in 0..count {
            rows.push(SettingsRow {
                name: cursor.text()?,
                kind: cursor.u8()?,
                code: cursor.u8()?,
                value: cursor.u32()?,
            });
        }
        Ok(Self {
            version,
            pairs,
            rows,
            end: cursor.at(),
        })
    }

    /// Read a whole chunk-`1014` payload: one settings record that ends on the payload's last byte.
    ///
    /// `1014` is not an entity chunk: `src: 0x007E6590 [decomp]` hands its stream straight to
    /// `0x007DC520` before the entity walk starts, and the record is the same one a `9000` team ends
    /// with. Every shipped map's record is five bytes — version **4** and two **zero** counts — so
    /// the map's own lists are empty while its team table's copy carries both filled
    /// (`docs/spec/SF2-MAP.md` SF2-MAP-SETTINGS).
    ///
    /// # Errors
    ///
    /// [`TeamError`] names an unreadable field, a version this reader did not measure, or bytes the
    /// record does not consume.
    pub fn parse(raw: &[u8]) -> Result<Self, TeamError> {
        let mut cursor = Cursor::new(raw);
        let settings = Self::read(&mut cursor)?;
        if !cursor.rest().is_empty() {
            return Err(TeamError::Trailing { at: cursor.at() });
        }
        Ok(settings)
    }

    /// The settings layout version: [`SETTINGS_VERSION`] on every shipped payload.
    #[must_use]
    pub fn version(&self) -> u8 {
        self.version
    }

    /// The relation triples, in file order — 25 … 256 over the corpus.
    #[must_use]
    pub fn pairs(&self) -> &[SettingsPair] {
        &self.pairs
    }

    /// The named rows, in file order: the table's entries in capitals (M31).
    #[must_use]
    pub fn rows(&self) -> &[SettingsRow] {
        &self.rows
    }

    /// Byte offset the record ends at — its length after a successful parse.
    #[must_use]
    pub fn end(&self) -> usize {
        self.end
    }
}

/// One relation triple: two 1-based indexes (both 1 … 16 over the corpus) and a value that is 0, 1
/// or 255. The relation is directional and not a grid — what it describes is open (M31).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingsPair {
    first: u8,
    second: u8,
    value: u8,
}

impl SettingsPair {
    /// The first index.
    #[must_use]
    pub fn first(&self) -> u8 {
        self.first
    }

    /// The second index.
    #[must_use]
    pub fn second(&self) -> u8 {
        self.second
    }

    /// The relation's value: 0, 1 or 255 on every shipped triple.
    #[must_use]
    pub fn value(&self) -> u8 {
        self.value
    }
}

/// One named row of the settings record: a team name with its kind and code, and a word that is
/// zero on every shipped row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsRow {
    name: String,
    kind: u8,
    code: u8,
    value: u32,
}

impl SettingsRow {
    /// The name — the table's entry names in capitals, sorted.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The kind the matching entry carries.
    #[must_use]
    pub fn kind(&self) -> u8 {
        self.kind
    }

    /// The code the matching entry carries.
    #[must_use]
    pub fn code(&self) -> u8 {
        self.code
    }

    /// The trailing word: 0 on all 669 shipped rows. What it selects is open (M31).
    #[must_use]
    pub fn value(&self) -> u32 {
        self.value
    }
}

/// Everything that can go wrong while reading the chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TeamError {
    /// A field could not be read: the payload ended, or a name was not text.
    Cursor(EntityError),
    /// The team record's version is not 1, 2 or 3.
    Version(u8),
    /// The settings record's version is not 3 or 4.
    SettingsVersion(u8),
    /// A count is larger than this reader accepts.
    TooMany {
        /// What the count counts.
        what: &'static str,
    },
    /// The payload continues past the settings record.
    Trailing {
        /// The byte offset the record ended at.
        at: usize,
    },
}

impl From<EntityError> for TeamError {
    fn from(error: EntityError) -> Self {
        Self::Cursor(error)
    }
}

impl std::fmt::Display for TeamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cursor(error) => write!(f, "{error}"),
            Self::Version(version) => {
                write!(f, "team version {version}, CGdTeam reads 1, 2 or 3")
            }
            Self::SettingsVersion(version) => write!(
                f,
                "team settings version {version}, 0x007DC520 reads 3 or 4"
            ),
            Self::TooMany { what } => write!(f, "too many {what} in one team list"),
            Self::Trailing { at } => write!(f, "bytes after the settings record at {at}"),
        }
    }
}

impl std::error::Error for TeamError {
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

    /// One player link; `code` is written on version 3 only.
    fn link(
        out: &mut Vec<u8>,
        version: u8,
        slot: u8,
        player: &str,
        number: u8,
        code: u8,
        kit: &str,
    ) {
        out.push(slot);
        text(out, player);
        out.push(number);
        if version == TEAM_VERSION {
            out.push(code);
        }
        text(out, kit);
    }

    /// One team entry with its links.
    #[allow(clippy::too_many_arguments)]
    fn entry(
        out: &mut Vec<u8>,
        version: u8,
        name: &str,
        kind: u8,
        code: u8,
        links: &[(u8, &str, u8, u8, &str)],
    ) {
        text(out, name);
        out.push(kind);
        if version == TEAM_VERSION {
            out.push(code);
        }
        out.push(u8::try_from(links.len()).unwrap());
        for (slot, player, number, link_code, kit) in links {
            link(out, version, *slot, player, *number, *link_code, kit);
        }
    }

    /// The table body of a one-section payload shaped like `p465_arena.map`, cut down to two
    /// entries — everything before the settings record.
    fn table(version: u8) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&1u32.to_le_bytes());
        out.push(version);
        text(&mut out, "Arena");
        out.push(2);
        entry(&mut out, version, "tm_Neutral", 1, 0x29, &[]);
        entry(
            &mut out,
            version,
            "tm_Team1",
            4,
            1,
            &[(1, "pl_Human", 1, 1, "pk_Human01")],
        );
        out
    }

    /// The settings record that closes the table: version 4, four triples and two rows.
    fn settings() -> Vec<u8> {
        let mut out = Vec::new();
        out.push(SETTINGS_VERSION);
        out.extend_from_slice(&4u16.to_le_bytes());
        for (first, second, value) in [(1, 1, 1), (1, 2, 0), (2, 1, 0), (2, 2, 255)] {
            out.push(first);
            out.push(second);
            out.push(value);
        }
        out.extend_from_slice(&2u16.to_le_bytes());
        for (name, kind, code) in [("TM_NEUTRAL", 1, 0x29), ("TM_TEAM1", 4, 1)] {
            text(&mut out, name);
            out.push(kind);
            out.push(code);
            out.extend_from_slice(&0u32.to_le_bytes());
        }
        out
    }

    /// A whole payload: the table body and its settings record.
    fn arena(version: u8) -> Vec<u8> {
        let mut out = table(version);
        out.extend(settings());
        out
    }

    #[test]
    fn walks_the_table_and_ends_on_the_last_byte() {
        let bytes = arena(TEAM_VERSION);
        let teams = Teams::parse(&bytes).expect("teams");
        assert_eq!(teams.end(), bytes.len());
        assert_eq!(teams.teams().len(), 1);
        let team = &teams.teams()[0];
        assert_eq!(team.version(), TEAM_VERSION);
        assert_eq!(team.name(), "Arena");
        assert_eq!(team.entries().len(), 2);
        let neutral = &team.entries()[0];
        assert_eq!(neutral.name(), "tm_Neutral");
        assert_eq!(neutral.kind(), 1);
        assert_eq!(neutral.code(), Some(0x29));
        assert!(neutral.links().is_empty());
        let players = &team.entries()[1];
        assert_eq!(players.name(), "tm_Team1");
        assert_eq!(players.code(), Some(1));
        let player = &players.links()[0];
        assert_eq!(player.slot(), 1);
        assert_eq!(player.player(), "pl_Human");
        assert_eq!(player.number(), 1);
        assert_eq!(player.code(), Some(1));
        assert_eq!(player.kit(), "pk_Human01");
        let settings = team.settings();
        assert_eq!(settings.version(), SETTINGS_VERSION);
        assert_eq!(settings.pairs().len(), 4);
        assert_eq!(settings.pairs()[3].first(), 2);
        assert_eq!(settings.pairs()[3].second(), 2);
        assert_eq!(settings.pairs()[3].value(), 255);
        assert_eq!(settings.rows().len(), 2);
        assert_eq!(settings.rows()[0].name(), "TM_NEUTRAL");
        assert_eq!(settings.rows()[0].kind(), 1);
        assert_eq!(settings.rows()[0].code(), 0x29);
        assert_eq!(settings.rows()[0].value(), 0);
    }

    #[test]
    fn versions_1_and_2_store_no_code_byte() {
        // `0x007A0E86` (version 2) and `0x007A11BE` (version 1) read the same names, kind, link
        // count and link fields as version 3, minus the `code` byte on each entry and link.
        for version in [1, 2] {
            let bytes = arena(version);
            let teams = Teams::parse(&bytes).expect("teams");
            assert_eq!(teams.end(), bytes.len(), "version {version}");
            let team = &teams.teams()[0];
            assert_eq!(team.version(), version);
            assert_eq!(team.entries()[0].code(), None);
            assert_eq!(team.entries()[1].code(), None);
            assert_eq!(team.entries()[1].links()[0].code(), None);
            assert_eq!(team.entries()[1].links()[0].kit(), "pk_Human01");
        }
        // The version-3 payload of the same table is longer by one byte per entry and link.
        assert_eq!(arena(TEAM_VERSION).len(), arena(1).len() + 3);
    }

    #[test]
    fn a_whole_settings_payload_is_the_map_own_record() {
        // Every shipped `1014` is five bytes: version 4 and two zero counts (SF2-MAP-SETTINGS).
        let map_record = [SETTINGS_VERSION, 0, 0, 0, 0];
        let record = TeamSettings::parse(&map_record).expect("the settings record");
        assert_eq!(record.version(), SETTINGS_VERSION);
        assert!(record.pairs().is_empty());
        assert!(record.rows().is_empty());
        assert_eq!(record.end(), map_record.len());

        // A full record, as a team table carries it, closes on its last byte.
        let bytes = settings();
        let record = TeamSettings::parse(&bytes).expect("the settings record");
        assert_eq!(record.pairs().len(), 4);
        assert_eq!(record.rows().len(), 2);
        assert_eq!(record.end(), bytes.len());

        // Trailing bytes are an error rather than silently dropped data.
        let mut longer = bytes.clone();
        longer.push(0);
        assert_eq!(
            TeamSettings::parse(&longer),
            Err(TeamError::Trailing { at: bytes.len() })
        );
        assert_eq!(
            TeamError::Trailing { at: 12 }.to_string(),
            "bytes after the settings record at 12"
        );
        // A short payload is an error too.
        assert!(TeamSettings::parse(&[SETTINGS_VERSION, 0]).is_err());
    }

    #[test]
    fn refuses_a_version_it_did_not_measure() {
        let mut bytes = arena(TEAM_VERSION);
        bytes[4] = 4;
        assert_eq!(Teams::parse(&bytes), Err(TeamError::Version(4)));
        let mut bytes = table(TEAM_VERSION);
        let settings_at = bytes.len();
        bytes.extend(settings());
        bytes[settings_at] = 2;
        assert_eq!(Teams::parse(&bytes), Err(TeamError::SettingsVersion(2)));
        assert_eq!(
            TeamError::SettingsVersion(2).to_string(),
            "team settings version 2, 0x007DC520 reads 3 or 4"
        );
    }

    #[test]
    fn refuses_a_payload_cut_inside_a_record() {
        let bytes = arena(TEAM_VERSION);
        for cut in 0..bytes.len() {
            assert!(
                Teams::parse(&bytes[..cut]).is_err(),
                "a payload cut to {cut} B parsed"
            );
        }
        // A count of zero is a legal, empty table — but `9000` always carries one record.
        let empty = Teams::parse(&0u32.to_le_bytes()).expect("an empty table");
        assert!(empty.teams().is_empty());
        assert_eq!(empty.end(), 4);
    }

    #[test]
    fn refuses_a_count_larger_than_a_payload_can_hold() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&u32::try_from(MAX_TEAMS + 1).unwrap().to_le_bytes());
        assert_eq!(
            Teams::parse(&bytes),
            Err(TeamError::TooMany {
                what: "team records"
            })
        );
        // The rows count is a `u16`, the only count besides the payload's own that can exceed the
        // reader's limit (15 = version 1 + pairs count 2 + four triples 12).
        let mut rows = settings();
        rows[15..17].copy_from_slice(&5_000u16.to_le_bytes());
        let mut bytes = table(TEAM_VERSION);
        bytes.extend(rows);
        assert_eq!(
            Teams::parse(&bytes),
            Err(TeamError::TooMany {
                what: "settings rows"
            })
        );
    }
}
