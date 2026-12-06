// SPDX-License-Identifier: GPL-3.0-or-later
//! Which map records own a script, and what the engine's `DoScript` chunk for one carries.
//!
//! The base campaign ships no `<tag>_ScriptList.lua`: its entity scripts are named by the map's
//! own entity records. `src: 0x00988640 [decomp]` (`CScriptMain::RunScripts`, reached from the
//! map open at `0x007F2000`) runs the platform chunk, then calls `src: 0x00986D60 [decomp]`
//! (`CScriptMain::RunEntityScripts`) over the entity ids the map load registered, and only then
//! runs `PostScriptLoad()`.
//!
//! For each id, `0x00986D60` looks the entity up and asks for its **type-1 aspect**
//! (`CGdAspectNPCTag`, `src: 0x007F1680`): an entity without one is skipped, and an entity
//! with one takes the aspect's name as its script tag. From that tag the runner builds
//!
//! ```text
//! <base>\dialog\<tag>.lua          -- only when the file exists (chunk tag "<tag>_Dialog")
//! <base>\script\<tag>.lua          -- only when the file exists
//! ```
//!
//! (`<base>` is the map path without its `.map` and with a trailing separator; `\` becomes `/`
//! before the chunk runs) and runs, for the dialog script first,
//!
//! ```lua
//! DoScript{sScriptFile = "<file>", sScriptTag = "<tag>_Dialog", iX = 0, iY = 0, fAngle = 0,
//!          bPlatformScript = false, iEntityType = 0, bHasDialog = false}
//! ```
//!
//! then, for the entity script,
//!
//! ```lua
//! DoScript{sScriptFile = "<file>", sScriptTag = "<tag>", iX = <x>, iY = <y>, fAngle = <angle>,
//!          bPlatformScript = false, iEntityType = <category>, bHasDialog = <dialog ran>,
//!          iID = <object kind>}
//! ```
//!
//! where `iX` is the record's first position float, `iY` its **third** (the map stores
//! `(x, height, y)`; `src: 0x00816D90` writes the nine floats at object `+0x64`, and the runner
//! reads `+0x64` and `+0x6C`), `fAngle` is the middle float of the record's direction triple
//! (the angle in radians, which `GdsData.InitGlobalVars` turns into degrees), and `iID` is the
//! object record's `kind` word at `+0xC4` (the `ObjectId` GDS's `ObjectSpawn` takes). A
//! category-4 script group carries no positioned block, so it gets `iX = iY = fAngle = 0`.
//!
//! Everything here is a read of the map; the host runs the resulting chunks. See
//! `SF2-SCRIPT-ENTITYSCRIPTS` for the rule and the corpus numbers.

use std::collections::BTreeMap;

use sf2_map::{Buildings, Figures, Map, Objects, ScriptGroups, ScriptZones};

/// The entity categories the engine's `DoScript` chunk names as `iEntityType`
/// (`CGdEntityFactory`'s category, and the map chunks that carry each).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum EntityCategory {
    /// Chunk `1007`, `CGdFigure` (category 1). The engine also registers dialog text for it.
    Figure,
    /// Chunk `1006`, `CGdBuilding` (category 2).
    Building,
    /// Chunk `1001`, `CGdObject` (category 3). Its `iID` is the object's kind word.
    Object,
    /// Chunk `1018`, `CGdScriptGroup` (category 4), the one category without a position.
    ScriptGroup,
    /// Chunk `1022`, `CGdEntityScriptZone` (category 22).
    ScriptZone,
}

impl EntityCategory {
    /// The chunk a category's records live in.
    pub fn chunk(self) -> u16 {
        match self {
            EntityCategory::Figure => 1007,
            EntityCategory::Building => 1006,
            EntityCategory::Object => 1001,
            EntityCategory::ScriptGroup => 1018,
            EntityCategory::ScriptZone => 1022,
        }
    }

    /// The value the engine passes as `iEntityType` (`CGdEntityFactory`'s category).
    pub fn code(self) -> u32 {
        match self {
            EntityCategory::Figure => 1,
            EntityCategory::Building => 2,
            EntityCategory::Object => 3,
            EntityCategory::ScriptGroup => 4,
            EntityCategory::ScriptZone => 22,
        }
    }

    /// The category a map chunk's records belong to.
    pub fn from_chunk(chunk: u16) -> Option<EntityCategory> {
        match chunk {
            1007 => Some(EntityCategory::Figure),
            1006 => Some(EntityCategory::Building),
            1001 => Some(EntityCategory::Object),
            1018 => Some(EntityCategory::ScriptGroup),
            1022 => Some(EntityCategory::ScriptZone),
            _ => None,
        }
    }

    /// Does this category carry the nine-float positioned block?
    pub fn positioned(self) -> bool {
        self != EntityCategory::ScriptGroup
    }
}

/// One entity record that names a script tag.
#[derive(Clone, Debug, PartialEq)]
pub struct EntityScript {
    /// The type-1 aspect's name, verbatim: the machine is keyed by its upper case.
    pub tag: String,
    pub category: EntityCategory,
    /// First position float.
    pub x: f32,
    /// Third position float (the map stores `(x, height, y)`).
    pub y: f32,
    /// Second float of the direction triple: the angle in radians.
    pub angle: f32,
    /// The object kind at `+0xC4`, passed as `iID`; 0 for every other category.
    pub id: u32,
}

/// What a map's records say about its entity scripts.
#[derive(Clone, Debug, Default)]
pub struct MapScripts {
    /// The tagged records, in the map file's chunk order (the order the load registers them).
    pub entities: Vec<EntityScript>,
    /// Tagged records per chunk id.
    pub tagged: BTreeMap<u16, usize>,
    /// Records per chunk id that carry no tag and therefore own no script.
    pub untagged: BTreeMap<u16, usize>,
}

impl MapScripts {
    /// One line per category: how many records name a script tag, and how many do not.
    pub fn summary(&self) -> String {
        let mut out = String::new();
        for (chunk, tagged) in &self.tagged {
            let untagged = self.untagged.get(chunk).copied().unwrap_or(0);
            out.push_str(&format!("{chunk}: {tagged} tagged + {untagged} untagged; "));
        }
        out
    }
}

/// The base path an entity script's file name is appended to: the map path without its
/// extension, with a trailing separator - the base-path argument `0x00986D60` receives from the
/// map-open runner.
pub fn base_path(map_path: &str) -> String {
    let without_ext = map_path
        .strip_suffix(".map")
        .or_else(|| map_path.strip_suffix(".MAP"))
        .unwrap_or(map_path);
    format!("{without_ext}/")
}

/// Parse a `.map` image and read its entity scripts: the entry point a host that has the map
/// bytes uses.
pub fn read_map_scripts_bytes(image: &[u8]) -> Result<MapScripts, String> {
    let map = Map::parse(image).map_err(|e| format!("the map did not parse: {e}"))?;
    read_map_scripts(&map)
}

/// Read every entity record that names a script tag, in the map's chunk order.
pub fn read_map_scripts(map: &Map) -> Result<MapScripts, String> {
    let mut out = MapScripts::default();
    for chunk in map.chunks() {
        let Some(category) = EntityCategory::from_chunk(chunk.id()) else {
            continue;
        };
        let raw = chunk.raw();
        match category {
            EntityCategory::Figure => {
                let figures = Figures::parse(raw).map_err(|e| format!("1007: {e}"))?;
                for f in figures.figures() {
                    let (x, y, angle) = position_of(f.positioned());
                    push(&mut out, category, f.entity(), x, y, angle, 0);
                }
            }
            EntityCategory::Building => {
                let buildings = Buildings::parse(raw).map_err(|e| format!("1006: {e}"))?;
                for b in buildings.buildings() {
                    let (x, y, angle) = position_of(b.positioned());
                    push(&mut out, category, b.entity(), x, y, angle, 0);
                }
            }
            EntityCategory::Object => {
                let objects = Objects::parse(raw).map_err(|e| format!("1001: {e}"))?;
                for o in objects.objects() {
                    let (x, y, angle) = position_of(o.positioned());
                    push(&mut out, category, o.entity(), x, y, angle, o.kind());
                }
            }
            EntityCategory::ScriptGroup => {
                let groups = ScriptGroups::parse(raw).map_err(|e| format!("1018: {e}"))?;
                for g in groups.groups() {
                    // A script group has no positioned block: the engine leaves iX/iY/fAngle at
                    // their zero defaults for it (the `entity[+8] != 4` branch of 0x00986D60).
                    push(&mut out, category, g.entity(), 0.0, 0.0, 0.0, 0);
                }
            }
            EntityCategory::ScriptZone => {
                let zones = ScriptZones::parse(raw).map_err(|e| format!("1022: {e}"))?;
                for z in zones.zones() {
                    let (x, y, angle) = position_of(z.positioned());
                    push(&mut out, category, z.entity(), x, y, angle, 0);
                }
            }
        }
    }
    Ok(out)
}

fn position_of(positioned: &sf2_map::Positioned) -> (f32, f32, f32) {
    let position = positioned.position();
    let direction = positioned.rotation();
    (
        position.first().copied().unwrap_or(0.0),
        position.get(2).copied().unwrap_or(0.0),
        direction.get(1).copied().unwrap_or(0.0),
    )
}

fn push(
    out: &mut MapScripts,
    category: EntityCategory,
    entity: &sf2_map::Entity,
    x: f32,
    y: f32,
    angle: f32,
    id: u32,
) {
    let chunk = category.chunk();
    match entity.tag() {
        Some(tag) if !tag.is_empty() => {
            *out.tagged.entry(chunk).or_insert(0) += 1;
            out.entities.push(EntityScript {
                tag: tag.to_string(),
                category,
                x,
                y,
                angle,
                id,
            });
        }
        _ => {
            *out.untagged.entry(chunk).or_insert(0) += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_base_path_is_the_map_path_without_its_extension_and_with_a_separator() {
        // SF2-SCRIPT-ENTITYSCRIPTS: 0x00986D60 appends `script\<tag>.lua` to the map's own path.
        assert_eq!(
            base_path("base\\map\\campaign\\p300_westguard.map"),
            "base\\map\\campaign\\p300_westguard/"
        );
        assert_eq!(base_path("x/y.map"), "x/y/");
    }

    #[test]
    fn a_script_group_has_no_positioned_block() {
        // SF2-SCRIPT-ENTITYSCRIPTS: category 4 records carry no nine-float block.
        assert!(!EntityCategory::ScriptGroup.positioned());
        for c in [
            EntityCategory::Figure,
            EntityCategory::Building,
            EntityCategory::Object,
            EntityCategory::ScriptZone,
        ] {
            assert!(c.positioned(), "{c:?}");
        }
    }

    #[test]
    fn the_category_codes_are_the_engines_entity_types() {
        // SF2-SCRIPT-ENTITYSCRIPTS: iEntityType is CGdEntityFactory's category.
        assert_eq!(EntityCategory::Figure.code(), 1);
        assert_eq!(EntityCategory::Building.code(), 2);
        assert_eq!(EntityCategory::Object.code(), 3);
        assert_eq!(EntityCategory::ScriptGroup.code(), 4);
        assert_eq!(EntityCategory::ScriptZone.code(), 22);
        for c in [
            EntityCategory::Figure,
            EntityCategory::Building,
            EntityCategory::Object,
            EntityCategory::ScriptGroup,
            EntityCategory::ScriptZone,
        ] {
            assert_eq!(EntityCategory::from_chunk(c.chunk()), Some(c));
        }
    }
}
