// SPDX-License-Identifier: GPL-3.0-or-later
//! The script groups — chunk `1018`, category 4 `CGdScriptGroup`.
//!
//! Chunk `1018` is a run of category-4 records. Its constructor is `src: 0x008BD8B0 [decomp]`, and
//! its assert string names the class and the branch it takes:
//! `CGdScriptGroup::CGdScriptGroup: unhandled version! (Version: … / Current: …)`. It opens with
//! the base entity prefix (`src: 0x007EE000 [decomp]`) and then reads:
//!
//! ```text
//! u32   category                     4 on every record
//! u32   word                         0 on every record
//! u8    entity file version          2
//! u16   aspect count                 exactly one on every shipped record
//! u16   aspect type                  1, `CGdAspectNPCTag` — the group's name
//! u8    aspect version               1
//! str   group name                   `Ore`, `Cutscene_Darkelves`, `TraderSpawnScript`, …
//! u8    script-group version         1 on all 873 shipped records, the only byte it accepts
//! u16   name count                   0 or 3 … 60 over the corpus
//!       names                       that many `str`s, appended to the vector at object +0x64
//! ```
//!
//! There is no positioned block: the constructor never calls `src: 0x00816D90 [decomp]`, it goes
//! from the base prefix straight to its own version byte.
//!
//! The strings are read by `src: 0x0044D730 [decomp]` (the shared `str` reader) and appended by
//! `src: 0x0044AC10 [decomp]` to the `std::vector` at object `+0x64`, which the constructor
//! initialises empty. The last one is the group's member list by content rather than by a consumer:
//! the group `Ore` lists `ORE01` … `ORE04`, `CultCamp1` lists `CULTCAMP1ENEMY01` … and
//! `Cutscene_Darkelves` lists `CUTSCENE_DARKELF_001` …, so they read as the names of the units the
//! group gathers. What consumes the list is open (`docs/spec/SF2-MAP.md` M29).
//!
//! Measured on all 112 distinct maps of the retail install: **873 records on the 88 maps whose
//! `1018` is non-empty** (24 pay a zero-byte payload), at most 53 on one map, 118 of them carrying
//! a non-empty list (1,216 distinct names) and 755 none; the run ends exactly on the chunk's last
//! byte (`crates/sf2-map/tests/corpus.rs`).
//!
//! The other category-4 id, `1014`, never reaches this constructor: the walk hands its five bytes
//! to `src: 0x007DC520 [decomp]`, so it stays raw with its own reason (M11).
//!
//! The shared prefix lives in [`crate::entity`].

use crate::entity::{Cursor, Entity, EntityError};

/// The category the entity factory files a script group under.
pub const SCRIPT_GROUP_CATEGORY: u32 = 4;

/// The only layout version the maps store: the constructor's single branch.
pub const SCRIPT_GROUP_VERSION: u8 = 1;

/// The most records a payload may hold before the reader refuses it (the busiest map carries 53).
const MAX_SCRIPT_GROUPS: usize = 4_096;

/// The most names a group may hold before the reader refuses it (the busiest carries 60).
const MAX_NAMES: usize = 1_024;

/// One `CGdScriptGroup` record: a named group and the names it gathers.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptGroup {
    entity: Entity,
    version: u8,
    names: Vec<String>,
}

impl ScriptGroup {
    /// The record's entity prefix. Its type-1 aspect carries the group's name, which
    /// [`Entity::tag`] returns.
    #[must_use]
    pub fn entity(&self) -> &Entity {
        &self.entity
    }

    /// The layout version: [`SCRIPT_GROUP_VERSION`] on every shipped record.
    #[must_use]
    pub fn version(&self) -> u8 {
        self.version
    }

    /// The strings at object `+0x64`: none on 755 records, 3 … 60 on the other 118. They read as
    /// the names of the units the group gathers (`Ore` → `ORE01` … `ORE04`); no consumer has been
    /// read, so what they select is open (M29).
    #[must_use]
    pub fn names(&self) -> &[String] {
        &self.names
    }
}

/// Chunk `1018`'s payload: the map's script groups, in record order.
#[derive(Debug, Clone, PartialEq)]
pub struct ScriptGroups {
    groups: Vec<ScriptGroup>,
    end: usize,
}

impl ScriptGroups {
    /// Walk the payload from its first byte to its last.
    ///
    /// Fails rather than guesses: a category, prefix field, aspect body, group version or
    /// truncation this reader did not measure is an error, and so is a payload that ends inside a
    /// record.
    ///
    /// # Errors
    ///
    /// [`ScriptGroupError`] names the field that could not be read.
    pub fn parse(raw: &[u8]) -> Result<Self, ScriptGroupError> {
        let mut cursor = Cursor::new(raw);
        let mut groups = Vec::with_capacity(raw.len() / 48);
        while cursor.at() < raw.len() {
            if groups.len() == MAX_SCRIPT_GROUPS {
                return Err(ScriptGroupError::TooMany);
            }
            let entity = Entity::read(&mut cursor, SCRIPT_GROUP_CATEGORY)?;
            let version = cursor.u8()?;
            if version != SCRIPT_GROUP_VERSION {
                return Err(ScriptGroupError::Version(version));
            }
            let count = cursor.u16()?;
            if usize::from(count) > MAX_NAMES {
                return Err(ScriptGroupError::NameCount(count));
            }
            let mut names = Vec::with_capacity(usize::from(count));
            for _ in 0..count {
                names.push(cursor.text()?);
            }
            groups.push(ScriptGroup {
                entity,
                version,
                names,
            });
        }
        Ok(Self {
            groups,
            end: cursor.at(),
        })
    }

    /// The records, in order.
    #[must_use]
    pub fn groups(&self) -> &[ScriptGroup] {
        &self.groups
    }

    /// Byte offset the payload ends at — its length after a successful parse.
    #[must_use]
    pub fn end(&self) -> usize {
        self.end
    }
}

/// Everything that can go wrong while reading the chunk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptGroupError {
    /// The shared entity prefix could not be read.
    Entity(EntityError),
    /// The stored version byte is not [`SCRIPT_GROUP_VERSION`]; the constructor has one branch.
    Version(u8),
    /// More names than a group can hold.
    NameCount(u16),
    /// More records than a payload can hold.
    TooMany,
}

impl From<EntityError> for ScriptGroupError {
    fn from(error: EntityError) -> Self {
        Self::Entity(error)
    }
}

impl std::fmt::Display for ScriptGroupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Entity(error) => write!(f, "{error}"),
            Self::Version(version) => write!(
                f,
                "script-group version {version}, CGdScriptGroup reads 1 on every shipped map"
            ),
            Self::NameCount(count) => {
                write!(f, "{count} names, more than a script group can hold")
            }
            Self::TooMany => write!(
                f,
                "more than {MAX_SCRIPT_GROUPS} script group records in one chunk"
            ),
        }
    }
}

impl std::error::Error for ScriptGroupError {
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
    use crate::entity::{ASPECT_TAG, ASPECT_VERSION, ENTITY_FILE_VERSION};

    fn text(out: &mut Vec<u8>, value: &str) {
        out.extend_from_slice(&u32::try_from(value.len()).unwrap().to_le_bytes());
        out.extend_from_slice(value.as_bytes());
    }

    fn group(out: &mut Vec<u8>, tag: &str, names: &[&str]) {
        out.extend_from_slice(&SCRIPT_GROUP_CATEGORY.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.push(ENTITY_FILE_VERSION);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&ASPECT_TAG.to_le_bytes());
        out.push(ASPECT_VERSION);
        text(out, tag);
        out.push(SCRIPT_GROUP_VERSION);
        out.extend_from_slice(&u16::try_from(names.len()).unwrap().to_le_bytes());
        for name in names {
            text(out, name);
        }
    }

    #[test]
    fn walks_the_run_and_ends_on_the_last_byte() {
        let mut bytes = Vec::new();
        group(&mut bytes, "Ore", &["ORE01", "ORE02", "ORE03", "ORE04"]);
        group(&mut bytes, "CoopHeroQuests", &[]);
        group(&mut bytes, "CultCamp1", &["CULTCAMP1ENEMY01"]);
        let groups = ScriptGroups::parse(&bytes).expect("script groups");
        assert_eq!(groups.end(), bytes.len());
        assert_eq!(groups.groups().len(), 3);
        let first = &groups.groups()[0];
        assert_eq!(first.entity().category(), SCRIPT_GROUP_CATEGORY);
        assert_eq!(first.entity().word(), 0);
        assert_eq!(first.entity().aspects().len(), 1);
        assert_eq!(first.entity().aspects()[0].kind(), ASPECT_TAG);
        assert_eq!(first.entity().tag(), Some("Ore"));
        assert_eq!(first.version(), SCRIPT_GROUP_VERSION);
        assert_eq!(
            first.names().iter().map(String::as_str).collect::<Vec<_>>(),
            ["ORE01", "ORE02", "ORE03", "ORE04"]
        );
        let second = &groups.groups()[1];
        assert_eq!(second.entity().tag(), Some("CoopHeroQuests"));
        assert!(second.names().is_empty());
        assert_eq!(
            groups.groups()[2]
                .names()
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["CULTCAMP1ENEMY01"]
        );
    }

    #[test]
    fn refuses_a_payload_cut_inside_a_record() {
        let mut one = Vec::new();
        group(&mut one, "Ore", &["ORE01", "ORE02"]);
        let first = one.len();
        let mut bytes = one.clone();
        group(&mut bytes, "TraderSpawnScript", &["FREETRADER01"]);
        // A run has no trailer, so an empty payload and a cut on a record boundary are valid runs …
        assert!(ScriptGroups::parse(&[]).expect("empty").groups().is_empty());
        let short = ScriptGroups::parse(&bytes[..first]).expect("one record");
        assert_eq!(short.groups().len(), 1);
        // … and every cut inside the first record fails.
        for cut in 1..first {
            assert!(
                ScriptGroups::parse(&bytes[..cut]).is_err(),
                "a payload cut to {cut} B parsed"
            );
        }
    }

    #[test]
    fn refuses_a_category_or_version_it_did_not_measure() {
        let mut bytes = Vec::new();
        group(&mut bytes, "Ore", &["ORE01"]);
        bytes[0] = 3;
        assert!(matches!(
            ScriptGroups::parse(&bytes),
            Err(ScriptGroupError::Entity(EntityError::Category {
                found: 3,
                ..
            }))
        ));
        // 4 + 4 + 1 + 2 = 11, then the type-1 aspect (2 + 1 + 4 + 3) and its name, then the
        // script-group version.
        let version_at = 11 + 2 + 1 + 4 + 3;
        let mut bytes = Vec::new();
        group(&mut bytes, "Ore", &["ORE01"]);
        bytes[version_at] = 2;
        assert_eq!(
            ScriptGroups::parse(&bytes),
            Err(ScriptGroupError::Version(2))
        );
        let mut bytes = Vec::new();
        group(&mut bytes, "Ore", &["ORE01"]);
        bytes[version_at + 1] = 1;
        bytes[version_at + 2] = 4;
        assert_eq!(
            ScriptGroups::parse(&bytes),
            Err(ScriptGroupError::NameCount(1_025))
        );
        let mut bytes = Vec::new();
        group(&mut bytes, "Ore", &["ORE01"]);
        bytes[8] = 1;
        assert_eq!(
            ScriptGroups::parse(&bytes),
            Err(ScriptGroupError::Entity(EntityError::Version(1)))
        );
    }

    #[test]
    fn an_empty_payload_holds_no_groups() {
        let groups = ScriptGroups::parse(&[]).expect("an empty payload");
        assert!(groups.groups().is_empty());
        assert_eq!(groups.end(), 0);
    }
}
