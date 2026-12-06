// SPDX-License-Identifier: GPL-3.0-or-later
//! The figures — chunk `1007`, category 1 `CGdFigure`.
//!
//! Chunk `1007` is the largest run of the loader's walk: the entity factory `src: 0x0085DD20
//! [decomp]` reaches `src: 0x0085D7E0 [decomp]` for `case 0`, which constructs `src: 0x00813140
//! [decomp]` (its assert strings live in `.\GdFigure.cpp`). That class derives from
//! `CGdEntityPositioned`, whose constructor `src: 0x00816D90 [decomp]` runs first, and after it the
//! figure reads a version byte that is **4** on every shipped record, then twelve bytes of its own.
//!
//! ```text
//! u32   category                     1 on every record
//! u32   word                         0 on every record
//! u8    entity file version          2
//! u16   aspect count                 0 … 11 on the shipped maps
//!       aspects                      the shared cases of `crate::entity`
//! u8    positioned version           9
//! f32   position, copy, rotation     9 floats
//! u8    figure version               4 on every shipped record
//!       tail                         11 bytes (`FIGURE_TAIL_BYTES`)
//! ```
//!
//! Measured on all 112 distinct maps of the retail install: **21,040 records** over the 108 maps
//! whose `1007` is non-empty, every one of them version 4 with a version-9 positioned block, and the
//! run ends exactly on the chunk's last byte (`crates/sf2-map/tests/corpus.rs`). The eleven tail
//! bytes have a stable internal shape — a `u32` running 1…1,636, a `u32` that is only 1 or 2, a byte
//! with sixteen values and a `u16` with thirty — but no consumer names those fields yet, so the tail
//! is kept as the bytes it is and its layout is open (`docs/spec/SF2-MAP.md` M20).
//!
//! The two shared blocks live in [`crate::entity`].

use crate::entity::{Cursor, Entity, EntityError, Positioned};

/// The category the entity factory files a figure under.
pub const FIGURE_CATEGORY: u32 = 1;

/// The figure's own layout version — the one every shipped record carries. `src: 0x00813140
/// [decomp]` also branches on versions 1…3; no shipped map record carries them.
pub const FIGURE_VERSION: u8 = 4;

/// The figure's own bytes after its version byte, as measured.
pub const FIGURE_TAIL_BYTES: usize = 11;

/// The most records a payload may hold before the reader refuses it (no payload comes near it).
const MAX_FIGURES: usize = 65_536;

/// One `CGdFigure` record.
#[derive(Debug, Clone, PartialEq)]
pub struct Figure {
    entity: Entity,
    positioned: Positioned,
    version: u8,
    tail: FigureTail,
}

impl Figure {
    /// The record's entity prefix: category, zero word, file version and the aspects.
    #[must_use]
    pub fn entity(&self) -> &Entity {
        &self.entity
    }

    /// The positioned block every figure carries.
    #[must_use]
    pub fn positioned(&self) -> &Positioned {
        &self.positioned
    }

    /// The figure's own layout version: [`FIGURE_VERSION`] on every record this reader accepts.
    #[must_use]
    pub fn version(&self) -> u8 {
        self.version
    }

    /// The figure's own bytes after its version — measured, but with unnamed fields.
    #[must_use]
    pub fn tail(&self) -> &FigureTail {
        &self.tail
    }
}

/// The figure's eleven own bytes, unread field by field.
///
/// Their shape is stable over the 21,040 shipped records — a `u32`, a `u32`, a byte and a `u16` —
/// but nothing that consumes them has been read yet, so the block stays the bytes it is
/// (`docs/spec/SF2-MAP.md` M20).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FigureTail {
    bytes: [u8; FIGURE_TAIL_BYTES],
}

impl FigureTail {
    /// The eleven bytes, as stored.
    #[must_use]
    pub fn bytes(&self) -> &[u8; FIGURE_TAIL_BYTES] {
        &self.bytes
    }

    /// The unit record's id: the first word of the `CResUnitID` the constructor reads
    /// (`src: 0x007197C0 [decomp]` reads id then category; `src: 0x00813140 [decomp]` map branch).
    #[must_use]
    pub fn unit_id(&self) -> u32 {
        let [a, b, c, d, ..] = self.bytes;
        u32::from_le_bytes([a, b, c, d])
    }

    /// The unit's class word, the second half of the `CResUnitID`: 1 selects the NPC table
    /// (`src: 0x006F2160 [decomp]`), 2 the RTS table (`src: 0x006F21B0 [decomp]`); any other value
    /// hits the constructor's assert (`SF2-MAP-FIGURES`, `SF2-DB-UNITID`).
    #[must_use]
    pub fn unit_category(&self) -> u32 {
        let [_, _, _, _, a, b, c, d, ..] = self.bytes;
        u32::from_le_bytes([a, b, c, d])
    }

    /// The team the figure belongs to: the byte stored at object `+0xc9` (initialised 1). It is
    /// the `kind` of one entry of the map's clan table (`SF2-MAP-TEAMS`): measured on all 112
    /// maps, every one of the 21,040 records names a kind its own map's table has
    /// (`[data]`, `crates/sf2-game/tests/westguard.rs`). The engine's consumer of the byte was
    /// not read, so the reading is by data (`SF2-MAP-FIGURES`, M20).
    #[must_use]
    pub fn team(&self) -> u8 {
        let [_, _, _, _, _, _, _, _, byte, ..] = self.bytes;
        byte
    }

    /// The level stored at object `+0xca`: `src: 0x008102D0 [decomp]` recomputes the same field
    /// as the figure's level (0 becomes 1) and scales its base stats by it.
    #[must_use]
    pub fn level(&self) -> u16 {
        let [.., a, b] = self.bytes;
        u16::from_le_bytes([a, b])
    }
}

/// Chunk `1007`'s payload: the map's figures, in record order.
#[derive(Debug, Clone, PartialEq)]
pub struct Figures {
    figures: Vec<Figure>,
    end: usize,
}

impl Figures {
    /// Walk the payload from its first byte to its last.
    ///
    /// Fails rather than guesses: a category, prefix field, aspect body, positioned version or
    /// figure version this reader did not measure is an error, and so is a payload that ends inside
    /// a record.
    ///
    /// # Errors
    ///
    /// [`FigureError`] names the field that could not be read.
    pub fn parse(raw: &[u8]) -> Result<Self, FigureError> {
        let mut cursor = Cursor::new(raw);
        let mut figures = Vec::with_capacity(raw.len() / 64);
        while cursor.at() < raw.len() {
            if figures.len() == MAX_FIGURES {
                return Err(FigureError::TooMany);
            }
            let entity = Entity::read(&mut cursor, FIGURE_CATEGORY)?;
            let positioned = Positioned::read(&mut cursor)?;
            let version = cursor.u8()?;
            if version != FIGURE_VERSION {
                return Err(FigureError::Version(version));
            }
            let mut bytes = [0u8; FIGURE_TAIL_BYTES];
            for byte in &mut bytes {
                *byte = cursor.u8()?;
            }
            figures.push(Figure {
                entity,
                positioned,
                version,
                tail: FigureTail { bytes },
            });
        }
        Ok(Self {
            figures,
            end: cursor.at(),
        })
    }

    /// The figures, in record order.
    #[must_use]
    pub fn figures(&self) -> &[Figure] {
        &self.figures
    }

    /// Byte offset the payload ends at — its length after a successful parse.
    #[must_use]
    pub fn end(&self) -> usize {
        self.end
    }
}

/// Everything that can go wrong while reading the chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FigureError {
    /// The shared entity prefix or positioned block could not be read.
    Entity(EntityError),
    /// The figure's own version is not [`FIGURE_VERSION`].
    Version(u8),
    /// More records than a payload can hold.
    TooMany,
}

impl From<EntityError> for FigureError {
    fn from(error: EntityError) -> Self {
        Self::Entity(error)
    }
}

impl std::fmt::Display for FigureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Entity(error) => write!(f, "{error}"),
            Self::Version(version) => write!(
                f,
                "figure version {version}, CGdFigure reads {FIGURE_VERSION}"
            ),
            Self::TooMany => write!(f, "more than {MAX_FIGURES} figures in one chunk"),
        }
    }
}

impl std::error::Error for FigureError {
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
    use crate::entity::{ASPECT_LOOT, ENTITY_FILE_VERSION, LOOT_VERSION, POSITIONED_VERSION};

    fn figure(out: &mut Vec<u8>, aspects: &[u16], tail: [u8; FIGURE_TAIL_BYTES]) {
        out.extend_from_slice(&FIGURE_CATEGORY.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.push(ENTITY_FILE_VERSION);
        out.extend_from_slice(&u16::try_from(aspects.len()).unwrap().to_le_bytes());
        for kind in aspects {
            out.extend_from_slice(&kind.to_le_bytes());
            if *kind == ASPECT_LOOT {
                out.push(LOOT_VERSION);
                out.push(0);
            }
        }
        out.push(POSITIONED_VERSION);
        for value in [10.0f32, 20.0, 30.0, 10.0, 20.0, 30.0, 0.0, 0.0, 0.0] {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.push(FIGURE_VERSION);
        out.extend_from_slice(&tail);
    }

    #[test]
    fn walks_the_run_and_ends_on_the_last_byte() {
        let mut bytes = Vec::new();
        figure(&mut bytes, &[], [4, 118, 0, 0, 0, 1, 0, 0, 0, 3, 12]);
        figure(
            &mut bytes,
            &[10, ASPECT_LOOT],
            [4, 0, 1, 0, 0, 2, 0, 0, 0, 5, 18],
        );
        let figures = Figures::parse(&bytes).expect("figures");
        assert_eq!(figures.end(), bytes.len());
        assert_eq!(figures.figures().len(), 2);
        assert_eq!(figures.figures()[0].entity().category(), FIGURE_CATEGORY);
        assert_eq!(figures.figures()[0].version(), FIGURE_VERSION);
        assert_eq!(
            figures.figures()[0].positioned().position(),
            [10.0, 20.0, 30.0]
        );
        assert_eq!(figures.figures()[0].tail().bytes()[1], 118);
        // tail 4,118,0,0 | 0,1,0,0 | 0 | 3,12: id 0x7604, category word 0x100, team 0, level 0x0c03.
        assert_eq!(figures.figures()[0].tail().unit_id(), 0x0000_7604);
        assert_eq!(figures.figures()[0].tail().unit_category(), 0x100);
        assert_eq!(figures.figures()[0].tail().team(), 0);
        assert_eq!(figures.figures()[0].tail().level(), 0x0c03);
        let loot = figures.figures()[1].entity().aspects()[1]
            .loot()
            .expect("loot");
        assert!(loot.entries().is_empty());
        assert_eq!(loot.version(), LOOT_VERSION);
    }

    #[test]
    fn refuses_a_payload_cut_inside_a_record() {
        let mut one = Vec::new();
        figure(&mut one, &[], [4, 118, 0, 0, 0, 1, 0, 0, 0, 3, 12]);
        let first = one.len();
        let mut bytes = one.clone();
        figure(&mut bytes, &[], [4, 0, 0, 0, 0, 1, 0, 0, 0, 1, 1]);
        // A run has no trailer, so an empty payload and a cut on a record boundary are valid runs …
        assert!(Figures::parse(&[]).expect("empty").figures().is_empty());
        let short = Figures::parse(&bytes[..first]).expect("one record");
        assert_eq!(short.figures().len(), 1);
        // … and every cut inside the first record fails.
        for cut in 1..first {
            assert!(
                Figures::parse(&bytes[..cut]).is_err(),
                "a payload cut to {cut} B parsed"
            );
        }
    }

    #[test]
    fn refuses_a_category_or_version_it_did_not_measure() {
        let mut bytes = Vec::new();
        figure(&mut bytes, &[], [4, 0, 0, 0, 0, 1, 0, 0, 0, 1, 1]);
        bytes[0] = 2;
        assert!(matches!(
            Figures::parse(&bytes),
            Err(FigureError::Entity(EntityError::Category { found: 2, .. }))
        ));
        let mut bytes = Vec::new();
        figure(&mut bytes, &[], [4, 0, 0, 0, 0, 1, 0, 0, 0, 1, 1]);
        let last = bytes.len() - FIGURE_TAIL_BYTES - 1;
        bytes[last] = 3;
        assert_eq!(Figures::parse(&bytes), Err(FigureError::Version(3)));
        let mut bytes = Vec::new();
        figure(&mut bytes, &[], [4, 0, 0, 0, 0, 1, 0, 0, 0, 1, 1]);
        bytes[11] = 8;
        assert!(matches!(
            Figures::parse(&bytes),
            Err(FigureError::Entity(EntityError::PositionedVersion(8)))
        ));
    }

    #[test]
    fn an_empty_payload_holds_no_figures() {
        let figures = Figures::parse(&[]).expect("an empty payload");
        assert!(figures.figures().is_empty());
        assert_eq!(figures.end(), 0);
    }
}
