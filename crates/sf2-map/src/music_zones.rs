// SPDX-License-Identifier: GPL-3.0-or-later
//! The music zones — chunk `1011`, category 18 `CGdEntityMusicZone`.
//!
//! Chunk `1011` is a run of category-18 records. The entity factory `src: 0x0085DD20 [decomp]`
//! reaches `src: 0x0085D8C0 [decomp]` for `case 0x11`, which constructs `src: 0x0083A560 [decomp]`;
//! the class derives from `CGdEntityPositioned`, and on its map path it reads a version that is
//! **3** on every shipped record:
//!
//! ```text
//! u32   category                     18 on every record
//! u32   word                         0 on every record
//! u8    entity file version          2
//! u16   aspect count                 the shared cases of `crate::entity`
//! u8    positioned version           9
//! f32   position, copy, rotation     9 floats
//! u8    zone version                 3; the constructor also takes 1 and 2, which read fewer slots
//! u32   mode                         object +0x2f; 0 or 1
//! f32   bounds                       6 floats at object +0x30: `-0.5 … 0.5` while mode is 1
//! f32   placement                    4 floats at object +0x36; `(1, 0, 0, 0)` while mode is 0
//! f32   times                        3 floats at object +0x72: fractions of a day
//! str   tracks                       8 tracks at object +0x3a and +0x48: four per layer
//! ```
//!
//! Measured on all 112 distinct maps of the retail install: **203 records**, every one version 3,
//! the run ending exactly on the chunk's last byte (`crates/sf2-map/tests/corpus.rs`). The two
//! layouts are exclusive, as in the atmosphere zones: the 81 mode-0 records carry a real `bounds`
//! and `(1, 0, 0, 0)` in `placement`, the 122 mode-1 records keep the constructor's default
//! `-0.5 … 0.5` bounds and carry a radius and a position in `placement`.
//!
//! The eight tracks are `base/sound/00_music/…mp3` paths; the constructor reads two layers of four
//! (`object +0x3a` and `object +0x48`), and the 5 records that fill only every second slot leave the
//! other four empty. `times` holds day fractions — `(0.0, 1.0, 0.5)` on 161 records, `(0.417,
//! 0.917, 0.5)` on others — and what it times is open (`docs/spec/SF2-MAP.md` M24). The shared
//! blocks live in [`crate::entity`].

use crate::entity::{Cursor, Entity, EntityError, Positioned};

/// The category the entity factory files a music zone under.
pub const MUSIC_ZONE_CATEGORY: u32 = 18;

/// The music zone's own layout version: the one every shipped record carries.
pub const MUSIC_ZONE_VERSION: u8 = 3;

/// The floats the record stores after its bounds.
pub const MUSIC_ZONE_PLACEMENT: usize = 4;

/// The floats the record stores before its tracks.
pub const MUSIC_ZONE_TIMES: usize = 3;

/// The tracks a version-3 record carries: two layers of four.
pub const MUSIC_ZONE_TRACKS: usize = 8;

/// The most records a payload may hold before the reader refuses it.
const MAX_ZONES: usize = 65_536;

/// One `CGdEntityMusicZone` record.
#[derive(Debug, Clone, PartialEq)]
pub struct MusicZone {
    entity: Entity,
    positioned: Positioned,
    version: u8,
    mode: u32,
    bounds: [[f32; 3]; 2],
    placement: [f32; MUSIC_ZONE_PLACEMENT],
    times: [f32; MUSIC_ZONE_TIMES],
    tracks: Vec<String>,
}

impl MusicZone {
    /// The record's entity prefix: category, zero word, file version and the aspects.
    #[must_use]
    pub fn entity(&self) -> &Entity {
        &self.entity
    }

    /// The positioned block every music zone carries.
    #[must_use]
    pub fn positioned(&self) -> &Positioned {
        &self.positioned
    }

    /// The zone's own layout version: [`MUSIC_ZONE_VERSION`] on every record this reader accepts.
    #[must_use]
    pub fn version(&self) -> u8 {
        self.version
    }

    /// The word at object `+0x2f`: 0 selects the zone's own bounds, 1 selects the placement.
    #[must_use]
    pub fn mode(&self) -> u32 {
        self.mode
    }

    /// The six floats at object `+0x30`, as `[min; max]`: a real box while [`Self::mode`] is 0 and
    /// the constructor's `-0.5 … 0.5` default while it is 1.
    #[must_use]
    pub fn bounds(&self) -> [[f32; 3]; 2] {
        self.bounds
    }

    /// The four floats at object `+0x36`: `(1, 0, 0, 0)` while [`Self::mode`] is 0, a radius and a
    /// position while it is 1. What the four numbers are is open (`docs/spec/SF2-MAP.md` M24).
    #[must_use]
    pub fn placement(&self) -> [f32; MUSIC_ZONE_PLACEMENT] {
        self.placement
    }

    /// The three floats at object `+0x72`: day fractions, within 0 … 1 on every shipped record.
    /// What they time is open (`docs/spec/SF2-MAP.md` M24).
    #[must_use]
    pub fn times(&self) -> [f32; MUSIC_ZONE_TIMES] {
        self.times
    }

    /// The eight tracks, in stream order: `base/sound/00_music/…mp3` paths, empty where the record
    /// leaves a slot unfilled. Always [`MUSIC_ZONE_TRACKS`] long.
    #[must_use]
    pub fn tracks(&self) -> &[String] {
        &self.tracks
    }
}

/// Chunk `1011`'s payload: the map's music zones, in record order.
#[derive(Debug, Clone, PartialEq)]
pub struct MusicZones {
    zones: Vec<MusicZone>,
    end: usize,
}

impl MusicZones {
    /// Walk the payload from its first byte to its last.
    ///
    /// Fails rather than guesses: a category, prefix field, aspect body, positioned version or zone
    /// version this reader did not measure is an error, and so is a payload that ends inside a
    /// record.
    ///
    /// # Errors
    ///
    /// [`MusicZoneError`] names the field that could not be read.
    pub fn parse(raw: &[u8]) -> Result<Self, MusicZoneError> {
        let mut cursor = Cursor::new(raw);
        let mut zones = Vec::with_capacity(raw.len() / 256);
        while cursor.at() < raw.len() {
            if zones.len() == MAX_ZONES {
                return Err(MusicZoneError::TooMany);
            }
            let entity = Entity::read(&mut cursor, MUSIC_ZONE_CATEGORY)?;
            let positioned = Positioned::read(&mut cursor)?;
            let version = cursor.u8()?;
            if version != MUSIC_ZONE_VERSION {
                return Err(MusicZoneError::Version(version));
            }
            let mode = cursor.u32()?;
            let mut bounds = [[0.0f32; 3]; 2];
            for corner in &mut bounds {
                for value in corner {
                    *value = cursor.f32()?;
                }
            }
            let mut placement = [0.0f32; MUSIC_ZONE_PLACEMENT];
            for value in &mut placement {
                *value = cursor.f32()?;
            }
            let mut times = [0.0f32; MUSIC_ZONE_TIMES];
            for value in &mut times {
                *value = cursor.f32()?;
            }
            let mut tracks = Vec::with_capacity(MUSIC_ZONE_TRACKS);
            for _ in 0..MUSIC_ZONE_TRACKS {
                tracks.push(cursor.text()?);
            }
            zones.push(MusicZone {
                entity,
                positioned,
                version,
                mode,
                bounds,
                placement,
                times,
                tracks,
            });
        }
        Ok(Self {
            zones,
            end: cursor.at(),
        })
    }

    /// The zones, in record order.
    #[must_use]
    pub fn zones(&self) -> &[MusicZone] {
        &self.zones
    }

    /// Byte offset the payload ends at — its length after a successful parse.
    #[must_use]
    pub fn end(&self) -> usize {
        self.end
    }
}

/// Everything that can go wrong while reading the chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MusicZoneError {
    /// The shared entity prefix or positioned block could not be read.
    Entity(EntityError),
    /// The zone's own version is not [`MUSIC_ZONE_VERSION`].
    Version(u8),
    /// More records than a payload can hold.
    TooMany,
}

impl From<EntityError> for MusicZoneError {
    fn from(error: EntityError) -> Self {
        Self::Entity(error)
    }
}

impl std::fmt::Display for MusicZoneError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Entity(error) => write!(f, "{error}"),
            Self::Version(version) => write!(
                f,
                "music zone version {version}, CGdEntityMusicZone reads {MUSIC_ZONE_VERSION}"
            ),
            Self::TooMany => write!(f, "more than {MAX_ZONES} music zones in one chunk"),
        }
    }
}

impl std::error::Error for MusicZoneError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Entity(error) => Some(error),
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
    use crate::entity::{ENTITY_FILE_VERSION, POSITIONED_VERSION};

    fn text(out: &mut Vec<u8>, value: &str) {
        out.extend_from_slice(&u32::try_from(value.len()).unwrap().to_le_bytes());
        out.extend_from_slice(value.as_bytes());
    }

    fn zone(
        out: &mut Vec<u8>,
        mode: u32,
        bounds: [[f32; 3]; 2],
        placement: [f32; 4],
        times: [f32; 3],
        tracks: [&str; MUSIC_ZONE_TRACKS],
    ) {
        out.extend_from_slice(&MUSIC_ZONE_CATEGORY.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.push(ENTITY_FILE_VERSION);
        out.extend_from_slice(&0u16.to_le_bytes());
        out.push(POSITIONED_VERSION);
        for value in [10.0f32, 20.0, 30.0, 10.0, 20.0, 30.0, 0.0, 0.0, 0.0] {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.push(MUSIC_ZONE_VERSION);
        out.extend_from_slice(&mode.to_le_bytes());
        for corner in bounds {
            for value in corner {
                out.extend_from_slice(&value.to_le_bytes());
            }
        }
        for value in placement {
            out.extend_from_slice(&value.to_le_bytes());
        }
        for value in times {
            out.extend_from_slice(&value.to_le_bytes());
        }
        for track in tracks {
            text(out, track);
        }
    }

    const SILENCE: [&str; MUSIC_ZONE_TRACKS] = [
        "base/sound/00_music/aa_silence_short.mp3",
        "base/sound/00_music/aa_silence.mp3",
        "base/sound/00_music/aa_silence_short.mp3",
        "base/sound/00_music/aa_silence.mp3",
        "base/sound/00_music/aa_silence_short.mp3",
        "base/sound/00_music/aa_silence.mp3",
        "base/sound/00_music/aa_silence_short.mp3",
        "base/sound/00_music/aa_silence.mp3",
    ];

    #[test]
    fn walks_the_run_and_ends_on_the_last_byte() {
        let mut bytes = Vec::new();
        zone(
            &mut bytes,
            0,
            [[-10.0, 0.001, -20.0], [10.0, 5.0, 20.0]],
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.5],
            SILENCE,
        );
        let mut half = SILENCE;
        half[1] = "";
        half[3] = "";
        zone(
            &mut bytes,
            1,
            [[-0.5, -0.5, -0.5], [0.5, 0.5, 0.5]],
            [57.0, 112.251, 48.5, 124.016],
            [0.417, 0.917, 0.5],
            half,
        );
        let zones = MusicZones::parse(&bytes).expect("zones");
        assert_eq!(zones.end(), bytes.len());
        assert_eq!(zones.zones().len(), 2);
        let first = &zones.zones()[0];
        assert_eq!(first.entity().category(), MUSIC_ZONE_CATEGORY);
        assert_eq!(first.version(), MUSIC_ZONE_VERSION);
        assert_eq!(first.mode(), 0);
        assert_eq!(first.bounds()[0], [-10.0, 0.001, -20.0]);
        assert_eq!(first.placement(), [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(first.times(), [0.0, 1.0, 0.5]);
        assert_eq!(first.tracks().len(), MUSIC_ZONE_TRACKS);
        assert_eq!(
            first.tracks()[0],
            "base/sound/00_music/aa_silence_short.mp3"
        );
        assert_eq!(first.positioned().position(), [10.0, 20.0, 30.0]);
        let second = &zones.zones()[1];
        assert_eq!(second.mode(), 1);
        assert_eq!(second.placement()[0], 57.0);
        assert_eq!(second.times()[1], 0.917);
        assert_eq!(second.tracks()[1], "");
    }

    #[test]
    fn refuses_a_payload_cut_inside_a_record() {
        let mut one = Vec::new();
        zone(
            &mut one,
            0,
            [[-10.0, 0.001, -20.0], [10.0, 5.0, 20.0]],
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.5],
            SILENCE,
        );
        let first = one.len();
        let mut bytes = one.clone();
        zone(
            &mut bytes,
            0,
            [[-40.0, 0.001, -40.0], [40.0, 5.0, 40.0]],
            [1.0, 0.0, 0.0, 0.0],
            [0.25, 0.75, 0.5],
            SILENCE,
        );
        // A run has no trailer, so an empty payload and a cut on a record boundary are valid runs …
        assert!(MusicZones::parse(&[]).expect("empty").zones().is_empty());
        let short = MusicZones::parse(&bytes[..first]).expect("one record");
        assert_eq!(short.zones().len(), 1);
        // … and every cut inside the first record fails.
        for cut in 1..first {
            assert!(
                MusicZones::parse(&bytes[..cut]).is_err(),
                "a payload cut to {cut} B parsed"
            );
        }
    }

    #[test]
    fn refuses_a_category_or_version_it_did_not_measure() {
        let mut bytes = Vec::new();
        zone(
            &mut bytes,
            0,
            [[-10.0, 0.001, -20.0], [10.0, 5.0, 20.0]],
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.5],
            SILENCE,
        );
        bytes[0] = 17;
        assert!(matches!(
            MusicZones::parse(&bytes),
            Err(MusicZoneError::Entity(EntityError::Category {
                found: 17,
                ..
            }))
        ));
        let mut bytes = Vec::new();
        zone(
            &mut bytes,
            0,
            [[-10.0, 0.001, -20.0], [10.0, 5.0, 20.0]],
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.5],
            SILENCE,
        );
        // 11 prefix + positioned (37) = 48, then the zone's version byte.
        bytes[48] = 2;
        assert_eq!(MusicZones::parse(&bytes), Err(MusicZoneError::Version(2)));
        let mut bytes = Vec::new();
        zone(
            &mut bytes,
            0,
            [[-10.0, 0.001, -20.0], [10.0, 5.0, 20.0]],
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.5],
            SILENCE,
        );
        bytes[11] = 8;
        assert!(matches!(
            MusicZones::parse(&bytes),
            Err(MusicZoneError::Entity(EntityError::PositionedVersion(8)))
        ));
    }

    #[test]
    fn an_empty_payload_holds_no_zones() {
        let zones = MusicZones::parse(&[]).expect("an empty payload");
        assert!(zones.zones().is_empty());
        assert_eq!(zones.end(), 0);
    }
}
