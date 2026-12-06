// SPDX-License-Identifier: GPL-3.0-or-later
//! The computer player's data: the files of `<install>/base/data/AI/` (`docs/spec/SF2-AI.md`).
//!
//! The engine's AI reads five small XML files and one Lua hook, and keeps the rest of its numbers as
//! code (the ten clan parameters, `SF2-AI-PARAMS`). This module reads the five files into typed
//! values and ships the parameter table as a constant, so a later `sf2-ai` works from data rather
//! than from the reports:
//!
//! - [`Roster`] - `<Faction>Units.xml`: the trainable unit ids with their weights, minus the six
//!   worker ids the engine always skips (`0x00A73730`, SF2-AI-ROSTER);
//! - [`AiCategories`] - `AiUnitCategories.xml`: six named unit lists. No Gold code reads the file
//!   (the categories are flag-derived, SF2-AI-CATEGORIES), so it is read as the editor data it is;
//! - [`AiGroups`] - `AiGroups.xml`: the seven group templates with `Percent`, `Random` and `Stop`
//!   (`0x00A44D20`, SF2-AI-GROUPS);
//! - [`BuildingBlackList`] - `AiBuildingBlackList.xml` (`0x00A41920`, SF2-AI-BLACKLIST);
//! - [`CombatValues`] - `AiCombatValues.xml`: the 18 floats and the third-person mode
//!   (`0x007F6030`, SF2-AI-COMBATVALUES).
//!
//! A missing file is not an error ([`AiData::missing`] names it); a present file that does not parse
//! is refused. Every count is bounded before a vector grows, and an element or attribute this reader
//! does not know is kept in the type's `unknown` list instead of being dropped silently.

use std::error::Error;
use std::fmt;

use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;

use sf2_pak::{PakError, ProductMount};

use crate::factions::{Faction, FACTIONS};

/// The four config files the engine opens at the literal `base\data\AI\` path (SF2-AI-DATA).
pub const GROUPS_FILE: &str = "base/data/AI/AiGroups.xml";
/// The category file: shipped, but read by no Gold code (SF2-AI-CATEGORIES).
pub const CATEGORIES_FILE: &str = "base/data/AI/AiUnitCategories.xml";
/// The buildings the AI never builds.
pub const BLACKLIST_FILE: &str = "base/data/AI/AiBuildingBlackList.xml";
/// The 18 combat values and the third-person mode.
pub const COMBAT_VALUES_FILE: &str = "base/data/AI/AiCombatValues.xml";
/// The empty Lua ranking hook (`0x00A3F1F0`).
pub const RANKING_FILE: &str = "base/data/AI/Ranking.lua";

/// The six worker units the roster loader skips (`0x00A73730`: `0x45 0x52 0x53 0x7D 0x7E 0x9E`,
/// SF2-AI-ROSTER). The list is fixed in code, so the add-on's worker 188 is not skipped.
pub const WORKER_UNIT_IDS: [u16; 6] = [69, 82, 83, 125, 126, 158];

/// Whether a unit id is one of the six fixed worker ids.
#[must_use]
pub fn is_worker(id: u16) -> bool {
    WORKER_UNIT_IDS.contains(&id)
}

/// The largest roster, category, template, member or blacklist count accepted. Gold's largest file
/// has 24 units and 8 ids in one category; a crafted file is refused, not allocated for.
pub const MAX_ENTRIES: usize = 4096;
/// The deepest element nesting accepted. Every shipped file is root + one level.
pub const MAX_DEPTH: usize = 8;

/// The global float block the 18 combat values read into (`0x00CACE00`, SF2-AI-COMBATVALUES).
pub const COMBAT_VALUES_GLOBAL: u32 = 0x00CA_CE00;
/// The third-person mode the combat-values file selects (`0x00D0DAC8`).
pub const AVATAR_THIRD_PERSON_GLOBAL: u32 = 0x00D0_DAC8;

/// The template names the military steps select by (`0x00A5E1E0`, SF2-AI-GROUPS).
pub const RAID_TEMPLATES: [&str; 5] = ["Standard", "Defend", "LongRange", "RiderOnly", "FlyerOnly"];

/// The member name that fills a group to its full size (`0x00A6DC80`).
pub const RANDOM_MEMBER: &str = "Random";
/// The member name that ends a template's row list.
pub const STOP_MEMBER: &str = "Stop";

// ---------------------------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------------------------

/// Everything that can go wrong while reading one of the AI files.
#[derive(Debug)]
pub enum AiError {
    /// The XML itself is malformed.
    Xml {
        /// The file's path or a short name.
        file: String,
        /// Byte offset of the error.
        at: usize,
        /// What quick-xml said.
        message: String,
    },
    /// The root element is not the one the file kind needs.
    WrongRoot {
        /// The file's path or a short name.
        file: String,
        /// The root's tag.
        tag: String,
        /// The tag this file kind needs.
        expected: &'static str,
    },
    /// The file carries no element at all.
    Empty {
        /// The file's path or a short name.
        file: String,
    },
    /// The nesting is deeper than [`MAX_DEPTH`].
    TooDeep {
        /// The file's path or a short name.
        file: String,
        /// The depth reached.
        depth: usize,
    },
    /// An element count is larger than this reader allows.
    TooMany {
        /// The file's path or a short name.
        file: String,
        /// What was being counted.
        what: &'static str,
        /// The count it reached.
        count: usize,
        /// The limit.
        limit: usize,
    },
    /// An element that must carry an attribute does not.
    Missing {
        /// The file's path or a short name.
        file: String,
        /// The tag.
        tag: &'static str,
        /// The attribute.
        attribute: &'static str,
    },
    /// An attribute that must be a number is not.
    NotANumber {
        /// The file's path or a short name.
        file: String,
        /// The tag.
        tag: &'static str,
        /// The attribute.
        attribute: &'static str,
        /// The value as spelled.
        value: String,
    },
    /// A child element outside the parent that gives it meaning.
    Stray {
        /// The file's path or a short name.
        file: String,
        /// The child's tag.
        tag: &'static str,
        /// The parent the child needs.
        parent: &'static str,
    },
    /// The file could not be read from the product mount.
    Pak(PakError),
}

impl fmt::Display for AiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Xml { file, at, message } => write!(f, "{file}: xml at {at}: {message}"),
            Self::WrongRoot {
                file,
                tag,
                expected,
            } => write!(f, "{file}: root element is <{tag}>, not <{expected}>"),
            Self::Empty { file } => write!(f, "{file}: no element"),
            Self::TooDeep { file, depth } => {
                write!(f, "{file}: nested deeper than {depth} levels")
            }
            Self::TooMany {
                file,
                what,
                count,
                limit,
            } => write!(f, "{file}: {what}: {count} above the limit {limit}"),
            Self::Missing {
                file,
                tag,
                attribute,
            } => write!(f, "{file}: <{tag}> without a {attribute}"),
            Self::NotANumber {
                file,
                tag,
                attribute,
                value,
            } => write!(f, "{file}: <{tag}> {attribute}=\"{value}\" is not a number"),
            Self::Stray { file, tag, parent } => {
                write!(f, "{file}: <{tag}> outside its <{parent}>")
            }
            Self::Pak(error) => write!(f, "{error}"),
        }
    }
}

impl Error for AiError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Pak(error) => Some(error),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// XML plumbing
// ---------------------------------------------------------------------------------------------

/// The attributes of one element, in file order.
type Attrs = Vec<(String, String)>;

fn tag_of(start: &BytesStart<'_>) -> String {
    String::from_utf8_lossy(start.name().as_ref()).to_string()
}

fn attrs_of(file: &str, start: &BytesStart<'_>) -> Result<Attrs, AiError> {
    let mut attrs = Vec::new();
    for attribute in start.attributes() {
        let attribute = attribute.map_err(|error| AiError::Xml {
            file: file.to_string(),
            at: 0,
            message: error.to_string(),
        })?;
        let name = String::from_utf8_lossy(attribute.key.as_ref()).to_string();
        // `normalized_value` follows the XML rules (entities resolved, whitespace normalised).
        // A shipped file carries cp1252 bytes in some names elsewhere; a value that is not UTF-8
        // falls back to a lossy decode so the file still reads.
        let value = match attribute.normalized_value(quick_xml::XmlVersion::Implicit1_0) {
            Ok(value) => value.to_string(),
            Err(_) => String::from_utf8_lossy(&attribute.value).to_string(),
        };
        attrs.push((name, value));
    }
    Ok(attrs)
}

/// Visit every element of a file: `visit(tag, attrs)` for the root and every open or empty child.
/// Closing tags only restore the depth; a file this reader accepts is flat.
fn scan_xml<F>(file: &str, bytes: &[u8], root: &'static str, mut visit: F) -> Result<(), AiError>
where
    F: FnMut(&str, &Attrs) -> Result<(), AiError>,
{
    let mut reader = Reader::from_reader(bytes);
    let mut buffer = Vec::new();
    let mut depth = 0usize;
    let mut seen_root = false;
    let mut elements = 0usize;
    loop {
        let event = reader
            .read_event_into(&mut buffer)
            .map_err(|error| AiError::Xml {
                file: file.to_string(),
                at: reader.buffer_position() as usize,
                message: error.to_string(),
            })?;
        match &event {
            Event::Start(start) | Event::Empty(start) => {
                let tag = tag_of(start);
                elements += 1;
                if elements > MAX_ENTRIES {
                    return Err(AiError::TooMany {
                        file: file.to_string(),
                        what: "elements",
                        count: elements,
                        limit: MAX_ENTRIES,
                    });
                }
                if !seen_root {
                    if tag != root {
                        return Err(AiError::WrongRoot {
                            file: file.to_string(),
                            tag,
                            expected: root,
                        });
                    }
                    seen_root = true;
                    depth = 1;
                } else if matches!(&event, Event::Start(_)) {
                    depth += 1;
                    if depth > MAX_DEPTH {
                        return Err(AiError::TooDeep {
                            file: file.to_string(),
                            depth,
                        });
                    }
                }
                let attrs = attrs_of(file, start)?;
                visit(&tag, &attrs)?;
            }
            Event::End(_) => depth = depth.saturating_sub(1),
            Event::Eof => break,
            _ => {}
        }
        buffer.clear();
    }
    if !seen_root {
        return Err(AiError::Empty {
            file: file.to_string(),
        });
    }
    Ok(())
}

fn attr<'a>(attrs: &'a Attrs, name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

fn integer(
    file: &str,
    tag: &'static str,
    attrs: &Attrs,
    name: &'static str,
) -> Result<Option<u32>, AiError> {
    let Some(raw) = attr(attrs, name) else {
        return Ok(None);
    };
    raw.trim()
        .parse::<u32>()
        .map(Some)
        .map_err(|_| AiError::NotANumber {
            file: file.to_string(),
            tag,
            attribute: name,
            value: raw.to_string(),
        })
}

fn required_integer(
    file: &str,
    tag: &'static str,
    attrs: &Attrs,
    name: &'static str,
) -> Result<u32, AiError> {
    integer(file, tag, attrs, name)?.ok_or_else(|| AiError::Missing {
        file: file.to_string(),
        tag,
        attribute: name,
    })
}

fn required_str<'a>(
    file: &str,
    tag: &'static str,
    attrs: &'a Attrs,
    name: &'static str,
) -> Result<&'a str, AiError> {
    attr(attrs, name).ok_or_else(|| AiError::Missing {
        file: file.to_string(),
        tag,
        attribute: name,
    })
}

// ---------------------------------------------------------------------------------------------
// Rosters
// ---------------------------------------------------------------------------------------------

/// One trainable unit of a faction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiUnit {
    /// The 9006 unit id.
    pub id: u16,
    /// The training weight (1–10 in the shipped files).
    pub weight: u16,
    /// The `Name` attribute; the engine does not read it (the display name is 9047).
    pub name: Option<String>,
}

/// Why the roster loader left a unit out (`0x00A73730`, SF2-AI-ROSTER).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    /// The id is 0.
    ZeroId,
    /// The six fixed worker ids.
    Worker,
    /// A weight of 0.
    ZeroWeight,
}

/// One skipped roster row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedUnit {
    /// The row's id.
    pub id: u16,
    /// The row's weight.
    pub weight: u16,
    /// Why it was left out.
    pub reason: SkipReason,
}

/// A faction's roster as the engine keeps it (`0x00A73730`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Roster {
    /// The faction the file belongs to.
    pub faction: Faction,
    /// The mounted path the file was read from.
    pub path: String,
    /// The units the AI may train, in file order.
    pub units: Vec<AiUnit>,
    /// The entries the loader skipped, in file order.
    pub skipped: Vec<SkippedUnit>,
    /// Child tags this reader did not know (the engine reads every child regardless).
    pub unknown: Vec<String>,
}

impl Roster {
    /// The paths the Gold loader probes for a faction's roster, in order: `base`, then `addon1`
    /// (`0x00A73730`). Empty for a faction with no roster file.
    #[must_use]
    pub fn candidates(faction: Faction) -> Vec<String> {
        let Some(path) = faction.info().ai_units else {
            return Vec::new();
        };
        let Some(file) = path.rsplit('/').next() else {
            return Vec::new();
        };
        vec![
            format!("base/data/AI/{file}"),
            format!("addon1/data/AI/{file}"),
        ]
    }

    /// Read one roster file. `path` is only a label for the result and the errors.
    pub fn parse(faction: Faction, path: impl Into<String>, bytes: &[u8]) -> Result<Self, AiError> {
        let path = path.into();
        let mut roster = Self {
            faction,
            path: path.clone(),
            units: Vec::new(),
            skipped: Vec::new(),
            unknown: Vec::new(),
        };
        scan_xml(&path, bytes, "List", |tag, attrs| {
            if tag == "List" {
                return Ok(());
            }
            if tag != "Unit" {
                roster.unknown.push(tag.to_string());
            }
            let id = required_integer(&path, "Unit", attrs, "Id")?;
            let weight = required_integer(&path, "Unit", attrs, "Weight")?;
            let id16 = u16::try_from(id).map_err(|_| AiError::NotANumber {
                file: path.clone(),
                tag: "Unit",
                attribute: "Id",
                value: id.to_string(),
            })?;
            let weight16 = u16::try_from(weight).map_err(|_| AiError::NotANumber {
                file: path.clone(),
                tag: "Unit",
                attribute: "Weight",
                value: weight.to_string(),
            })?;
            let reason = if id16 == 0 {
                Some(SkipReason::ZeroId)
            } else if is_worker(id16) {
                Some(SkipReason::Worker)
            } else if weight16 == 0 {
                Some(SkipReason::ZeroWeight)
            } else {
                None
            };
            if let Some(reason) = reason {
                if roster.skipped.len() >= MAX_ENTRIES {
                    return Err(AiError::TooMany {
                        file: path.clone(),
                        what: "skipped units",
                        count: roster.skipped.len() + 1,
                        limit: MAX_ENTRIES,
                    });
                }
                roster.skipped.push(SkippedUnit {
                    id: id16,
                    weight: weight16,
                    reason,
                });
                return Ok(());
            }
            if roster.units.len() >= MAX_ENTRIES {
                return Err(AiError::TooMany {
                    file: path.clone(),
                    what: "units",
                    count: roster.units.len() + 1,
                    limit: MAX_ENTRIES,
                });
            }
            roster.units.push(AiUnit {
                id: id16,
                weight: weight16,
                name: attr(attrs, "Name").map(str::to_string),
            });
            Ok(())
        })?;
        Ok(roster)
    }

    /// A unit by its 9006 id.
    #[must_use]
    pub fn unit(&self, id: u16) -> Option<&AiUnit> {
        self.units.iter().find(|unit| unit.id == id)
    }

    /// The weight of a unit, or 0 when the faction does not train it.
    #[must_use]
    pub fn weight(&self, id: u16) -> u16 {
        self.unit(id).map_or(0, |unit| unit.weight)
    }
}

// ---------------------------------------------------------------------------------------------
// Unit categories
// ---------------------------------------------------------------------------------------------

/// One named unit category of `AiUnitCategories.xml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitCategory {
    /// The name as the file spells it (SF2-AI-CATEGORIES: `Catapults`, not the code's `Catapult`).
    pub name: String,
    /// The 9006 unit ids, in file order.
    pub units: Vec<u16>,
}

/// The six category lists of `AiUnitCategories.xml`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AiCategories {
    /// The categories, in file order.
    pub categories: Vec<UnitCategory>,
    /// Child tags this reader did not know.
    pub unknown: Vec<String>,
}

impl AiCategories {
    /// Read the category file. The file is editor data: no Gold code reads it (SF2-AI-CATEGORIES).
    pub fn parse(path: impl Into<String>, bytes: &[u8]) -> Result<Self, AiError> {
        let path = path.into();
        let mut categories = Self::default();
        scan_xml(&path, bytes, "AiCategories", |tag, attrs| {
            match tag {
                "AiCategories" => {}
                "Category" => {
                    if categories.categories.len() >= MAX_ENTRIES {
                        return Err(AiError::TooMany {
                            file: path.clone(),
                            what: "categories",
                            count: categories.categories.len() + 1,
                            limit: MAX_ENTRIES,
                        });
                    }
                    let name = required_str(&path, "Category", attrs, "Name")?.to_string();
                    categories.categories.push(UnitCategory {
                        name,
                        units: Vec::new(),
                    });
                }
                "Unit" => {
                    let id = required_integer(&path, "Unit", attrs, "Id")?;
                    let id16 = u16::try_from(id).map_err(|_| AiError::NotANumber {
                        file: path.clone(),
                        tag: "Unit",
                        attribute: "Id",
                        value: id.to_string(),
                    })?;
                    let Some(category) = categories.categories.last_mut() else {
                        return Err(AiError::Stray {
                            file: path.clone(),
                            tag: "Unit",
                            parent: "Category",
                        });
                    };
                    if category.units.len() >= MAX_ENTRIES {
                        return Err(AiError::TooMany {
                            file: path.clone(),
                            what: "category units",
                            count: category.units.len() + 1,
                            limit: MAX_ENTRIES,
                        });
                    }
                    category.units.push(id16);
                }
                other => categories.unknown.push(other.to_string()),
            }
            Ok(())
        })?;
        Ok(categories)
    }

    /// A category by its exact name.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&UnitCategory> {
        self.categories.iter().find(|c| c.name == name)
    }
}

// ---------------------------------------------------------------------------------------------
// Group templates
// ---------------------------------------------------------------------------------------------

/// One `Member` row of a group template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupMember {
    /// The category name, or [`RANDOM_MEMBER`] / [`STOP_MEMBER`].
    pub category: String,
    /// The row's `Percent` (0 when the attribute is absent).
    pub percent: u32,
}

impl GroupMember {
    /// Whether this is the `Random` filler (`0x00A6DC80`).
    #[must_use]
    pub fn is_random(&self) -> bool {
        self.category == RANDOM_MEMBER
    }

    /// Whether this is the `Stop` terminator.
    #[must_use]
    pub fn is_stop(&self) -> bool {
        self.category == STOP_MEMBER
    }
}

/// One group template of `AiGroups.xml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupTemplate {
    /// The template's name (the military selects it by this name).
    pub name: String,
    /// The `Member` rows, in file order.
    pub members: Vec<GroupMember>,
}

impl GroupTemplate {
    /// Whether the five raid steps select this template by name (`0x00A5E1E0`).
    #[must_use]
    pub fn is_raid_template(&self) -> bool {
        RAID_TEMPLATES.contains(&self.name.as_str())
    }
}

/// The seven group templates.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AiGroups {
    /// The templates, in file order.
    pub templates: Vec<GroupTemplate>,
    /// Child tags this reader did not know.
    pub unknown: Vec<String>,
}

impl AiGroups {
    /// Read `AiGroups.xml` (`0x00A44D20`).
    pub fn parse(path: impl Into<String>, bytes: &[u8]) -> Result<Self, AiError> {
        let path = path.into();
        let mut groups = Self::default();
        scan_xml(&path, bytes, "AiGroups", |tag, attrs| {
            if tag == "Group" {
                if groups.templates.len() >= MAX_ENTRIES {
                    return Err(AiError::TooMany {
                        file: path.clone(),
                        what: "group templates",
                        count: groups.templates.len() + 1,
                        limit: MAX_ENTRIES,
                    });
                }
                let name = required_str(&path, "Group", attrs, "Name")?.to_string();
                groups.templates.push(GroupTemplate {
                    name,
                    members: Vec::new(),
                });
                return Ok(());
            }
            if tag == "Member" {
                let category = required_str(&path, "Member", attrs, "Category")?.to_string();
                let percent = integer(&path, "Member", attrs, "Percent")?.unwrap_or(0);
                let Some(template) = groups.templates.last_mut() else {
                    return Err(AiError::Stray {
                        file: path.clone(),
                        tag: "Member",
                        parent: "Group",
                    });
                };
                if template.members.len() >= MAX_ENTRIES {
                    return Err(AiError::TooMany {
                        file: path.clone(),
                        what: "group members",
                        count: template.members.len() + 1,
                        limit: MAX_ENTRIES,
                    });
                }
                template.members.push(GroupMember { category, percent });
            } else if tag != "AiGroups" {
                groups.unknown.push(tag.to_string());
            }
            Ok(())
        })?;
        Ok(groups)
    }

    /// A template by its exact name.
    #[must_use]
    pub fn template(&self, name: &str) -> Option<&GroupTemplate> {
        self.templates.iter().find(|t| t.name == name)
    }
}

// ---------------------------------------------------------------------------------------------
// Building blacklist
// ---------------------------------------------------------------------------------------------

/// The buildings the AI never builds (`0x00A41920`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BuildingBlackList {
    /// The 9008 building ids, in file order (the loader does not de-duplicate).
    pub ids: Vec<u16>,
    /// Child tags this reader did not know.
    pub unknown: Vec<String>,
}

impl BuildingBlackList {
    /// Read `AiBuildingBlackList.xml`. The loader reads `Id` from every child node.
    pub fn parse(path: impl Into<String>, bytes: &[u8]) -> Result<Self, AiError> {
        let path = path.into();
        let mut list = Self::default();
        scan_xml(&path, bytes, "List", |tag, attrs| {
            if tag == "List" {
                return Ok(());
            }
            if tag != "Building" {
                list.unknown.push(tag.to_string());
            }
            let id = required_integer(&path, "Building", attrs, "Id")?;
            let id16 = u16::try_from(id).map_err(|_| AiError::NotANumber {
                file: path.clone(),
                tag: "Building",
                attribute: "Id",
                value: id.to_string(),
            })?;
            if list.ids.len() >= MAX_ENTRIES {
                return Err(AiError::TooMany {
                    file: path.clone(),
                    what: "blacklisted buildings",
                    count: list.ids.len() + 1,
                    limit: MAX_ENTRIES,
                });
            }
            list.ids.push(id16);
            Ok(())
        })?;
        Ok(list)
    }

    /// Whether a building id is blacklisted.
    #[must_use]
    pub fn contains(&self, id: u16) -> bool {
        self.ids.contains(&id)
    }
}

// ---------------------------------------------------------------------------------------------
// Combat values
// ---------------------------------------------------------------------------------------------

/// One of the 18 combat values `0x007F6030` reads, in its read order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CombatValue {
    /// `0x00CACE00`.
    StickinessTarget,
    /// `0x00CACE04`.
    BasepointDistancePlayer,
    /// `0x00CACE08`.
    BasepointDistanceCreep,
    /// `0x00CACE0C`.
    MaxPathlengthPlayer,
    /// `0x00CACE10`.
    MaxPathlengthAi,
    /// `0x00CACE14`.
    MaxPathlengthCreep,
    /// `0x00CACE18`.
    MaxDistanceThirdPersonAvatar,
    /// `0x00CACE1C`.
    Hearrange,
    /// `0x00CACE20`.
    VisrangeUnit,
    /// `0x00CACE24`.
    VisrangeTower,
    /// `0x00CACE28`.
    VisrangeCatapult,
    /// `0x00CACE2C`.
    RankFactorMelee,
    /// `0x00CACE30`.
    RankFactorRanged,
    /// `0x00CACE34`.
    RankFactorStaff,
    /// `0x00CACE38`.
    RankFactorPositiveSpell,
    /// `0x00CACE3C`.
    RankFactorNegativeSpell,
    /// `0x00CACE40`.
    RankFactorAgainstBuildingNotCatapult,
    /// `0x00CACE44`.
    RankFactorCatapultAgainstUnit,
}

impl CombatValue {
    /// Every value, in the order `0x007F6030` reads them.
    pub const ALL: [Self; 18] = [
        Self::StickinessTarget,
        Self::BasepointDistancePlayer,
        Self::BasepointDistanceCreep,
        Self::MaxPathlengthPlayer,
        Self::MaxPathlengthAi,
        Self::MaxPathlengthCreep,
        Self::MaxDistanceThirdPersonAvatar,
        Self::Hearrange,
        Self::VisrangeUnit,
        Self::VisrangeTower,
        Self::VisrangeCatapult,
        Self::RankFactorMelee,
        Self::RankFactorRanged,
        Self::RankFactorStaff,
        Self::RankFactorPositiveSpell,
        Self::RankFactorNegativeSpell,
        Self::RankFactorAgainstBuildingNotCatapult,
        Self::RankFactorCatapultAgainstUnit,
    ];

    /// The attribute name in `AiCombatValues.xml`, which is also its global's meaning.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::StickinessTarget => "StickinessTarget",
            Self::BasepointDistancePlayer => "BasepointDistancePlayer",
            Self::BasepointDistanceCreep => "BasepointDistanceCreep",
            Self::MaxPathlengthPlayer => "MaxPathlengthPlayer",
            Self::MaxPathlengthAi => "MaxPathlengthAi",
            Self::MaxPathlengthCreep => "MaxPathlengthCreep",
            Self::MaxDistanceThirdPersonAvatar => "MaxDistanceThirdPersonAvatar",
            Self::Hearrange => "Hearrange",
            Self::VisrangeUnit => "VisrangeUnit",
            Self::VisrangeTower => "VisrangeTower",
            Self::VisrangeCatapult => "VisrangeCatapult",
            Self::RankFactorMelee => "RankFactorMelee",
            Self::RankFactorRanged => "RankFactorRanged",
            Self::RankFactorStaff => "RankFactorStaff",
            Self::RankFactorPositiveSpell => "RankFactorPositiveSpell",
            Self::RankFactorNegativeSpell => "RankFactorNegativeSpell",
            Self::RankFactorAgainstBuildingNotCatapult => "RankFactorAgainstBuildingNotCatapult",
            Self::RankFactorCatapultAgainstUnit => "RankFactorCatapultAgainstUnit",
        }
    }

    /// The slot the value occupies, 0..17.
    #[must_use]
    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|value| *value == self)
            .unwrap_or(0)
    }

    /// The engine global this value is read into (`0x00CACE00 + 4 x index`).
    #[must_use]
    pub fn global(self) -> u32 {
        COMBAT_VALUES_GLOBAL.wrapping_add(4 * self.index() as u32)
    }

    /// The value whose attribute name this is.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|value| value.name() == name)
    }
}

/// The third-person avatar mode `AvatarThirdPerson` selects (`0x00D0DAC8`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AvatarThirdPerson {
    /// 0: the avatar does not move into a fight.
    NoMoveIntoFight,
    /// 1: the same as the isometric view.
    SameAsIso,
    /// 2: a restricted attack radius.
    RestrictedAttackRadius,
    /// 3: a restricted walk radius; Gold ships this one.
    RestrictedWalkRadius,
}

impl AvatarThirdPerson {
    /// The four modes, in their numeric order.
    pub const ALL: [Self; 4] = [
        Self::NoMoveIntoFight,
        Self::SameAsIso,
        Self::RestrictedAttackRadius,
        Self::RestrictedWalkRadius,
    ];

    /// The number the engine stores at `0x00D0DAC8`.
    #[must_use]
    pub fn code(self) -> u8 {
        match self {
            Self::NoMoveIntoFight => 0,
            Self::SameAsIso => 1,
            Self::RestrictedAttackRadius => 2,
            Self::RestrictedWalkRadius => 3,
        }
    }

    /// The value whose file name this is. An unknown name maps to no value (the engine stores 0).
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|mode| mode.name().eq_ignore_ascii_case(name.trim()))
    }

    /// The file's spelling.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::NoMoveIntoFight => "NoMoveIntoFight",
            Self::SameAsIso => "SameAsIso",
            Self::RestrictedAttackRadius => "RestrictedAttackRadius",
            Self::RestrictedWalkRadius => "RestrictedWalkRadius",
        }
    }
}

/// The 18 combat values and the third-person mode (`0x007F6030`).
#[derive(Debug, Clone, PartialEq)]
pub struct CombatValues {
    values: [f32; 18],
    /// The mode the file selects; 0 when the attribute is absent or unknown.
    pub avatar_third_person: AvatarThirdPerson,
    /// `Value` attributes this reader did not know (the engine ignores them too).
    pub unknown: Vec<String>,
}

impl Default for CombatValues {
    fn default() -> Self {
        Self {
            values: [0.0; 18],
            avatar_third_person: AvatarThirdPerson::NoMoveIntoFight,
            unknown: Vec::new(),
        }
    }
}

impl CombatValues {
    /// Read `AiCombatValues.xml`. Every attribute is read by its name; a missing one stays 0.0, the
    /// engine's own default.
    pub fn parse(path: impl Into<String>, bytes: &[u8]) -> Result<Self, AiError> {
        let path = path.into();
        let mut combat = Self::default();
        scan_xml(&path, bytes, "Combat", |tag, attrs| {
            if tag != "Value" {
                if tag != "Combat" {
                    combat.unknown.push(tag.to_string());
                }
                return Ok(());
            }
            for (name, raw) in attrs {
                if name == "AvatarThirdPerson" {
                    match AvatarThirdPerson::from_name(raw) {
                        Some(mode) => combat.avatar_third_person = mode,
                        None => combat.unknown.push(format!("AvatarThirdPerson={raw}")),
                    }
                    continue;
                }
                let Some(value) = CombatValue::from_name(name) else {
                    combat.unknown.push(name.clone());
                    continue;
                };
                let number = raw.trim().parse::<f32>().map_err(|_| AiError::NotANumber {
                    file: path.clone(),
                    tag: "Value",
                    attribute: CombatValue::name(value),
                    value: raw.clone(),
                })?;
                if let Some(slot) = combat.values.get_mut(value.index()) {
                    *slot = number;
                }
            }
            Ok(())
        })?;
        Ok(combat)
    }

    /// One value; 0.0 when the file did not carry it (the engine's default).
    #[must_use]
    pub fn get(&self, value: CombatValue) -> f32 {
        self.values.get(value.index()).copied().unwrap_or(0.0)
    }

    /// All 18 values, in the engine's read order.
    #[must_use]
    pub fn values(&self) -> &[f32; 18] {
        &self.values
    }
}

// ---------------------------------------------------------------------------------------------
// Clan parameters (code, not a file)
// ---------------------------------------------------------------------------------------------

/// The ten clan parameters (`0x00A49AD0`, SF2-AI-PARAMS).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClanParameter {
    /// 0: attack frequency in minutes.
    AttackFrequency,
    /// 1: troup size.
    TroupSize,
    /// 2: military offensive percent.
    MilitaryOffensivePercent,
    /// 3: construction offensive percent.
    ConstructionOffensivePercent,
    /// 4: level (the player's difficulty in game mode 3).
    Level,
    /// 5: activation kind.
    ActivationKind,
    /// 6: unit timer in seconds (Clockwork waves only).
    UnitTimerSeconds,
    /// 7: troup size at activation.
    TroupSizeAtActivation,
    /// 8: ramp length in minutes.
    RampMinutes,
    /// 9: the attack gate.
    AttackGate,
}

impl ClanParameter {
    /// Every parameter, in id order.
    pub const ALL: [Self; 10] = [
        Self::AttackFrequency,
        Self::TroupSize,
        Self::MilitaryOffensivePercent,
        Self::ConstructionOffensivePercent,
        Self::Level,
        Self::ActivationKind,
        Self::UnitTimerSeconds,
        Self::TroupSizeAtActivation,
        Self::RampMinutes,
        Self::AttackGate,
    ];

    /// The parameter's map id, 0..9.
    #[must_use]
    pub fn id(self) -> u8 {
        self.index() as u8
    }

    /// The slot of the parameter, 0..9.
    #[must_use]
    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|parameter| *parameter == self)
            .unwrap_or(0)
    }

    /// The constructor's default (`0x00A49AD0`).
    #[must_use]
    pub fn default_value(self) -> u32 {
        self.row().map_or(0, |row| row.default)
    }

    /// The table row.
    #[must_use]
    pub fn row(self) -> Option<&'static ClanParameterRow> {
        CLAN_PARAMETERS.get(self.index())
    }
}

/// One row of [`CLAN_PARAMETERS`].
#[derive(Debug, Clone, Copy)]
pub struct ClanParameterRow {
    /// The parameter.
    pub parameter: ClanParameter,
    /// Its map id.
    pub id: u8,
    /// The default `0x00A49AD0` writes.
    pub default: u32,
    /// What its readers do with it.
    pub meaning: &'static str,
    /// The script action that writes it, when one exists.
    pub script_setter: Option<&'static str>,
}

/// The ten defaults `0x00A49AD0` writes at construction, in id order (SF2-AI-PARAMS). No file
/// supplies them; the map's scripts only move them.
pub const CLAN_PARAMETERS: [ClanParameterRow; 10] = [
    ClanParameterRow {
        parameter: ClanParameter::AttackFrequency,
        id: 0,
        default: 1,
        meaning: "attack frequency in minutes; attack every p0 x 600 ticks, 0 attacks at once",
        script_setter: Some("AIAttackFrequencySet"),
    },
    ClanParameterRow {
        parameter: ClanParameter::TroupSize,
        id: 1,
        default: 5,
        meaning: "troup size: the ramp's target, and the Clockwork group size",
        script_setter: Some("AITroupSizeSet"),
    },
    ClanParameterRow {
        parameter: ClanParameter::MilitaryOffensivePercent,
        id: 2,
        default: 100,
        meaning: "military offensive percent: the group threshold max(5, (100 - p2) x value / 100)",
        script_setter: Some("AIMilitaryOffensiveSet"),
    },
    ClanParameterRow {
        parameter: ClanParameter::ConstructionOffensivePercent,
        id: 3,
        default: 50,
        meaning: "construction offensive percent: tech-tree width, 3 slots below 50 and 4 from 50",
        script_setter: Some("AIConstructionOffensiveSet"),
    },
    ClanParameterRow {
        parameter: ClanParameter::Level,
        id: 4,
        default: 5,
        meaning: "level; the player's difficulty in game mode 3",
        script_setter: Some("AILevelSet"),
    },
    ClanParameterRow {
        parameter: ClanParameter::ActivationKind,
        id: 5,
        default: 0,
        meaning: "activation kind: picks the construction and military sub-objects",
        script_setter: None,
    },
    ClanParameterRow {
        parameter: ClanParameter::UnitTimerSeconds,
        id: 6,
        default: 30,
        meaning: "unit timer in seconds, Clockwork waves only",
        script_setter: Some("AIUnitTimerSet"),
    },
    ClanParameterRow {
        parameter: ClanParameter::TroupSizeAtActivation,
        id: 7,
        default: 2,
        meaning: "troup size at activation: the ramp's start",
        script_setter: None,
    },
    ClanParameterRow {
        parameter: ClanParameter::RampMinutes,
        id: 8,
        default: 30,
        meaning: "ramp length in minutes: p8 x 600 ticks",
        script_setter: None,
    },
    ClanParameterRow {
        parameter: ClanParameter::AttackGate,
        id: 9,
        default: 0,
        meaning: "attack gate: non-zero skips forming a new group",
        script_setter: None,
    },
];

// ---------------------------------------------------------------------------------------------
// The whole data set
// ---------------------------------------------------------------------------------------------

/// Every AI data file of one product, read from the product's mount.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AiData {
    /// The faction rosters that exist in the product, in faction-table order.
    pub rosters: Vec<Roster>,
    /// `AiGroups.xml`, when it is mounted.
    pub groups: Option<AiGroups>,
    /// `AiUnitCategories.xml`, when it is mounted.
    pub categories: Option<AiCategories>,
    /// `AiBuildingBlackList.xml`, when it is mounted.
    pub blacklist: Option<BuildingBlackList>,
    /// `AiCombatValues.xml`, when it is mounted.
    pub combat_values: Option<CombatValues>,
    /// The paths this product does not mount (a faction without a roster trains nothing).
    pub missing: Vec<String>,
}

/// Where [`AiData::from_reader`] gets a file: a path's bytes, `Ok(None)` for a file the product
/// does not mount.
pub type AiFileSource<'a> = dyn FnMut(&str) -> Result<Option<Vec<u8>>, AiError> + 'a;

impl AiData {
    /// Mount every AI file of a product. A missing file is listed in [`Self::missing`]; a file that
    /// is there but malformed is refused.
    pub fn from_mount(mount: &ProductMount) -> Result<Self, AiError> {
        Self::from_reader(&mut |path| {
            if !mount.contains(path) {
                return Ok(None);
            }
            mount.read(path).map(Some).map_err(AiError::Pak)
        })
    }

    /// [`Self::from_mount`] over any file source.
    ///
    /// # Errors
    ///
    /// [`AiError`] for a file that is there but malformed, or that `read` cannot read.
    pub fn from_reader(read_file: &mut AiFileSource<'_>) -> Result<Self, AiError> {
        let mut data = Self::default();
        for info in &FACTIONS {
            let Some(path) = info.ai_units else {
                continue;
            };
            let Some(bytes) = read(read_file, path, &mut data.missing)? else {
                continue;
            };
            data.rosters
                .push(Roster::parse(info.faction, path, &bytes)?);
        }
        if let Some(bytes) = read(read_file, CATEGORIES_FILE, &mut data.missing)? {
            data.categories = Some(AiCategories::parse(CATEGORIES_FILE, &bytes)?);
        }
        if let Some(bytes) = read(read_file, GROUPS_FILE, &mut data.missing)? {
            data.groups = Some(AiGroups::parse(GROUPS_FILE, &bytes)?);
        }
        if let Some(bytes) = read(read_file, BLACKLIST_FILE, &mut data.missing)? {
            data.blacklist = Some(BuildingBlackList::parse(BLACKLIST_FILE, &bytes)?);
        }
        if let Some(bytes) = read(read_file, COMBAT_VALUES_FILE, &mut data.missing)? {
            data.combat_values = Some(CombatValues::parse(COMBAT_VALUES_FILE, &bytes)?);
        }
        Ok(data)
    }

    /// A faction's roster, when the product ships one.
    #[must_use]
    pub fn roster(&self, faction: Faction) -> Option<&Roster> {
        self.rosters.iter().find(|r| r.faction == faction)
    }
}

fn read(
    read_file: &mut AiFileSource<'_>,
    path: &str,
    missing: &mut Vec<String>,
) -> Result<Option<Vec<u8>>, AiError> {
    let found = read_file(path)?;
    if found.is_none() {
        missing.push(path.to_string());
    }
    Ok(found)
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    const ROSTER: &str = r#"<?xml version="1.0" encoding="utf-8" ?>
<List Name="Valid">
 <Unit Weight="6" Id="109" Name="Clans Devastator Troll scaled 200"/>
 <Unit Weight="1" Id="158" Name="Shaikan Constructor (Worker Unit)"/>
 <Unit Weight="0" Id="112" Name="never trained"/>
 <Unit Weight="3" Id="0" Name="zero id"/>
</List>"#;

    #[test]
    fn a_roster_skips_the_worker_the_zero_weight_and_the_zero_id() {
        let roster = Roster::parse(Faction::Clan, "ClanUnits.xml", ROSTER.as_bytes()).unwrap();
        assert_eq!(roster.units.len(), 1);
        assert_eq!(roster.units[0].id, 109);
        assert_eq!(roster.units[0].weight, 6);
        assert_eq!(
            roster.units[0].name.as_deref(),
            Some("Clans Devastator Troll scaled 200")
        );
        assert_eq!(roster.skipped.len(), 3);
        assert_eq!(roster.skipped[0].reason, SkipReason::Worker);
        assert_eq!(roster.skipped[1].reason, SkipReason::ZeroWeight);
        assert_eq!(roster.skipped[2].reason, SkipReason::ZeroId);
        assert_eq!(roster.weight(109), 6);
        assert_eq!(roster.weight(158), 0);
    }

    #[test]
    fn a_roster_refuses_a_missing_attribute_a_wrong_root_and_a_bad_number() {
        let missing = r#"<List><Unit Id="5"/></List>"#;
        assert!(matches!(
            Roster::parse(Faction::Clan, "roster", missing.as_bytes()),
            Err(AiError::Missing {
                attribute: "Weight",
                ..
            })
        ));
        let wrong = r#"<Roster><Unit Weight="1" Id="5"/></Roster>"#;
        assert!(matches!(
            Roster::parse(Faction::Clan, "roster", wrong.as_bytes()),
            Err(AiError::WrongRoot { .. })
        ));
        let bad = r#"<List><Unit Weight="heavy" Id="5"/></List>"#;
        assert!(matches!(
            Roster::parse(Faction::Clan, "roster", bad.as_bytes()),
            Err(AiError::NotANumber {
                attribute: "Weight",
                ..
            })
        ));
    }

    #[test]
    fn a_roster_refuses_an_overlarge_file() {
        let mut file = String::from("<List>");
        for id in 0..=MAX_ENTRIES {
            file.push_str(&format!("<Unit Weight=\"1\" Id=\"{id}\"/>"));
        }
        file.push_str("</List>");
        assert!(matches!(
            Roster::parse(Faction::Clan, "roster", file.as_bytes()),
            Err(AiError::TooMany { .. })
        ));
    }

    const CATEGORIES: &str = r#"<AiCategories>
 <Category Name="Catapults"><Unit Id="79"/><Unit Id="91"/></Category>
 <Category Name="Healer"><Unit Id="76"/></Category>
</AiCategories>"#;

    #[test]
    fn categories_keep_the_file_spelling_and_their_ids() {
        let categories =
            AiCategories::parse("AiUnitCategories.xml", CATEGORIES.as_bytes()).unwrap();
        assert_eq!(categories.categories.len(), 2);
        let catapults = categories.get("Catapults").unwrap();
        assert_eq!(catapults.units, vec![79, 91]);
        // The code spells the category `Catapult`; the file's plural name is not that.
        assert!(categories.get("Catapult").is_none());
        assert_eq!(categories.get("Healer").unwrap().units, vec![76]);
    }

    #[test]
    fn a_category_unit_outside_a_category_is_refused() {
        let file = r#"<AiCategories><Unit Id="79"/></AiCategories>"#;
        assert!(matches!(
            AiCategories::parse("categories", file.as_bytes()),
            Err(AiError::Stray { .. })
        ));
    }

    const GROUPS: &str = r#"<AiGroups>
 <Group Name="FlyerOnly">
  <Member Category="Airborn" Percent="100"/>
  <Member Category="Stop"/>
 </Group>
 <Group Name="Standard">
  <Member Category="Healer" Percent="1"/>
  <Member Category="Random"/>
 </Group>
</AiGroups>"#;

    #[test]
    fn groups_keep_percent_random_and_stop() {
        let groups = AiGroups::parse("AiGroups.xml", GROUPS.as_bytes()).unwrap();
        assert_eq!(groups.templates.len(), 2);
        let flyers = groups.template("FlyerOnly").unwrap();
        assert!(flyers.is_raid_template());
        assert_eq!(flyers.members.len(), 2);
        assert_eq!(flyers.members[0].percent, 100);
        assert!(flyers.members[1].is_stop());
        let standard = groups.template("Standard").unwrap();
        assert_eq!(standard.members[1].percent, 0);
        assert!(standard.members[1].is_random());
        assert!(groups.template("Standard").unwrap().is_raid_template());
    }

    #[test]
    fn a_member_outside_a_group_is_refused() {
        let file = r#"<AiGroups><Member Category="Random"/></AiGroups>"#;
        assert!(matches!(
            AiGroups::parse("groups", file.as_bytes()),
            Err(AiError::Stray { .. })
        ));
    }

    #[test]
    fn the_blacklist_keeps_file_order_and_reports_an_unknown_tag() {
        let file = r#"<List Name="Valid"><Building Id="186"/><Building Id="185"/><Tower Id="202"/></List>"#;
        let list = BuildingBlackList::parse("AiBuildingBlackList.xml", file.as_bytes()).unwrap();
        assert_eq!(list.ids, vec![186, 185, 202]);
        assert!(list.contains(185));
        assert!(!list.contains(184));
        assert_eq!(list.unknown, vec!["Tower".to_string()]);
    }

    const COMBAT: &str = r#"<Combat Name="Valid">
 <Value StickinessTarget="0.5"/>
 <Value BasepointDistancePlayer="35.0"/>
 <Value MaxPathlengthAi="80.0"/>
 <Value AvatarThirdPerson="RestrictedWalkRadius"/>
 <Value MadeUp="7"/>
</Combat>"#;

    #[test]
    fn combat_values_read_by_name_and_default_to_zero() {
        let combat = CombatValues::parse("AiCombatValues.xml", COMBAT.as_bytes()).unwrap();
        assert_eq!(combat.get(CombatValue::StickinessTarget), 0.5);
        assert_eq!(combat.get(CombatValue::BasepointDistancePlayer), 35.0);
        assert_eq!(combat.get(CombatValue::MaxPathlengthAi), 80.0);
        // Not in the file: the engine's local is zeroed before the read.
        assert_eq!(combat.get(CombatValue::Hearrange), 0.0);
        assert_eq!(
            combat.avatar_third_person,
            AvatarThirdPerson::RestrictedWalkRadius
        );
        assert_eq!(combat.unknown, vec!["MadeUp".to_string()]);
        assert_eq!(CombatValue::MaxPathlengthAi.global(), 0x00CA_CE10);
    }

    #[test]
    fn the_third_person_mode_maps_its_four_names() {
        assert_eq!(
            AvatarThirdPerson::from_name("RestrictedWalkRadius"),
            Some(AvatarThirdPerson::RestrictedWalkRadius)
        );
        assert_eq!(
            AvatarThirdPerson::from_name("sameasiso"),
            Some(AvatarThirdPerson::SameAsIso)
        );
        assert_eq!(AvatarThirdPerson::from_name("nonsense"), None);
        assert_eq!(AvatarThirdPerson::NoMoveIntoFight.code(), 0);
        assert_eq!(AvatarThirdPerson::RestrictedWalkRadius.code(), 3);
        assert_eq!(
            AvatarThirdPerson::RestrictedWalkRadius.name(),
            "RestrictedWalkRadius"
        );
    }

    #[test]
    fn combat_values_refuse_a_value_that_is_not_a_number() {
        let file = r#"<Combat><Value Hearrange="far"/></Combat>"#;
        assert!(matches!(
            CombatValues::parse("combat", file.as_bytes()),
            Err(AiError::NotANumber {
                attribute: "Hearrange",
                ..
            })
        ));
    }

    #[test]
    fn the_clan_parameter_table_is_the_constructors_ten_defaults() {
        assert_eq!(ClanParameter::ALL.len(), 10);
        for (index, parameter) in ClanParameter::ALL.iter().enumerate() {
            assert_eq!(parameter.id() as usize, index);
            let row = parameter.row().unwrap();
            assert_eq!(row.id as usize, index);
            assert_eq!(*parameter, row.parameter);
            assert!(!row.meaning.is_empty());
            assert_eq!(parameter.default_value(), CLAN_PARAMETERS[index].default);
        }
        assert_eq!(ClanParameter::AttackFrequency.default_value(), 1);
        assert_eq!(ClanParameter::TroupSize.default_value(), 5);
        assert_eq!(ClanParameter::MilitaryOffensivePercent.default_value(), 100);
        assert_eq!(
            ClanParameter::ConstructionOffensivePercent.default_value(),
            50
        );
        assert_eq!(ClanParameter::Level.default_value(), 5);
        assert_eq!(ClanParameter::ActivationKind.default_value(), 0);
        assert_eq!(ClanParameter::UnitTimerSeconds.default_value(), 30);
        assert_eq!(ClanParameter::TroupSizeAtActivation.default_value(), 2);
        assert_eq!(ClanParameter::RampMinutes.default_value(), 30);
        assert_eq!(ClanParameter::AttackGate.default_value(), 0);
        assert_eq!(
            ClanParameter::AttackFrequency
                .row()
                .and_then(|row| row.script_setter),
            Some("AIAttackFrequencySet")
        );
        assert!(ClanParameter::ActivationKind
            .row()
            .and_then(|row| row.script_setter)
            .is_none());
    }

    #[test]
    fn a_worker_id_is_the_six_the_loader_skips() {
        for id in WORKER_UNIT_IDS {
            assert!(is_worker(id));
        }
        assert!(!is_worker(188));
    }

    #[test]
    fn an_empty_file_is_refused() {
        assert!(matches!(
            AiGroups::parse("groups", b""),
            Err(AiError::Empty { .. })
        ));
    }
}
