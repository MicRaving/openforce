// SPDX-License-Identifier: GPL-3.0-or-later
//! SFSF building footprints — the `buildings/<name>.json` a building mod mounts
//! (`docs/spec/SFSF-COMPAT.md` 3).
//!
//! The Spellforce Spell Framework's building mods ship one JSON per custom building next to the
//! mod's code (`registerBuilding(type)` + `linkBuildingJSON(name)`), and the framework's loader
//! writes the fields into the engine's building arrays. The examples' files
//! (`dwarf_tower/buildings/dwarf_tower_hammer.json`, `orc_lumbermill/buildings/orc_lumbermill.json`)
//! carry: `id`, `name_id`, `description_id`, `race`, `flags`, `health`, `slot_count`,
//! `can_enter`, `building_required`, `center_x`/`center_y`, `collisions` (polygons of points with
//! a `shadow` flag) and `resources` (`list` of `type`/`amount`).
//!
//! This module parses that file into plain records. `crate::sfsf` converts one into the ordinary
//! 2029/2030/2031 overlays at database load, so the parser stays a format reader: bounded counts,
//! exact fields, no engine types. The bounds are SFSF's own (`MAX_COLLISIONS` 5, `MAX_POINTS` 255,
//! `MAX_RESOURCES` 5, `MAX_RESOURCE_TYPE_LEN` 32 in `sf_building_loader.h`); a file over one is
//! refused with the field named, never truncated.

use serde_json::Value;

/// The largest number of collision polygons one file may declare. SFSF's own bound
/// (`MAX_COLLISIONS` in `sf_building_loader.h`): it keeps five outlines and silently drops the
/// rest. A file over the bound is **refused** here rather than truncated, so an author sees the
/// six outlines SFSF would have dropped (`docs/MODS.md` 3a, "refused rather than truncated").
pub const MAX_COLLISIONS: usize = 5;
/// The largest number of points one collision polygon may declare (SFSF's `MAX_POINTS`, 255).
pub const MAX_POINTS: usize = 255;
/// The largest number of resource costs one file may declare (SFSF's `MAX_RESOURCES`, 5).
pub const MAX_RESOURCES: usize = 5;
/// The longest resource type name one line may declare (SFSF's `MAX_RESOURCE_TYPE_LEN` is 32
/// bytes including the terminator, so 31 bytes of text). A longer name is refused: SFSF cuts it,
/// and a cut name no longer matches the goods table.
pub const MAX_RESOURCE_TYPE_BYTES: usize = 31;

/// One collision polygon: the points in file order and whether it also casts a shadow.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CollisionPoly {
    pub points: Vec<(i32, i32)>,
    pub shadow: bool,
}

/// One resource cost line (`{"type": "stone", "amount": 200}`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResourceCost {
    pub kind: String,
    pub amount: u32,
}

/// One parsed building footprint file. The fields are the engine's building row (SFSF-COMPAT
/// 3), in the file's own units: the centre and the polygon points are engine-space offsets
/// (the examples use values like `center_y: -700`), `race` and `flags` the row's bytes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildingFootprint {
    /// The building type id the file is about (`registerBuilding`'s argument).
    pub id: u16,
    pub name_id: u32,
    pub description_id: u32,
    pub race: u8,
    pub flags: u32,
    pub health: u32,
    pub slot_count: u8,
    pub can_enter: bool,
    /// The building type that must exist before this one may be built (0 = none).
    pub building_required: u16,
    pub center: (i32, i32),
    pub collisions: Vec<CollisionPoly>,
    pub resources: Vec<ResourceCost>,
}

impl BuildingFootprint {
    /// Parse one building JSON image. Unknown members are ignored (the framework's files carry
    /// them for its own loader); a wrong type or an over-large count is an error that names the
    /// field.
    pub fn parse(bytes: &[u8]) -> Result<BuildingFootprint, String> {
        let value: Value =
            serde_json::from_slice(bytes).map_err(|e| format!("not valid JSON: {e}"))?;
        let object = value
            .as_object()
            .ok_or_else(|| "a building file must be a single JSON object".to_string())?;
        let number = |field: &str| -> Result<i64, String> {
            match object.get(field) {
                None | Some(Value::Null) => Ok(0),
                Some(Value::Number(n)) => n
                    .as_i64()
                    .ok_or_else(|| format!("\"{field}\" is out of range: {n}")),
                Some(other) => Err(format!("\"{field}\" must be a number, got {other}")),
            }
        };
        let bounded = |field: &str, min: i64, max: i64| -> Result<i64, String> {
            let n = number(field)?;
            if n < min || n > max {
                return Err(format!("\"{field}\" is {n}, outside {min}..={max}"));
            }
            Ok(n)
        };
        if !object.contains_key("id") || object.get("id").is_some_and(Value::is_null) {
            return Err("a building file needs an integer \"id\"".to_string());
        }
        let id = u16::try_from(bounded("id", 0, i64::from(u16::MAX))?)
            .map_err(|_| "\"id\" must fit in 16 bits".to_string())?;
        let boolean = |field: &str| -> Result<bool, String> {
            match object.get(field) {
                None | Some(Value::Null) => Ok(false),
                Some(Value::Bool(value)) => Ok(*value),
                Some(other) => Err(format!("\"{field}\" must be a boolean, got {other}")),
            }
        };
        let collisions = match object.get("collisions") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(polys)) => {
                if polys.len() > MAX_COLLISIONS {
                    return Err(format!(
                        "\"collisions\" has {} polygons; the maximum is {MAX_COLLISIONS}",
                        polys.len()
                    ));
                }
                let mut out = Vec::with_capacity(polys.len());
                for poly in polys {
                    let object = poly
                        .as_object()
                        .ok_or_else(|| "a collision must be an object".to_string())?;
                    let shadow = match object.get("shadow") {
                        None | Some(Value::Null) => false,
                        Some(Value::Bool(value)) => *value,
                        Some(other) => {
                            return Err(format!(
                                "a collision's \"shadow\" must be a boolean, got {other}"
                            ))
                        }
                    };
                    let points = match object.get("points") {
                        Some(Value::Array(points)) => {
                            if points.len() > MAX_POINTS {
                                return Err(format!(
                                    "a collision has {} points; the maximum is {MAX_POINTS}",
                                    points.len()
                                ));
                            }
                            let mut out = Vec::with_capacity(points.len());
                            for point in points {
                                let pair = point
                                    .as_object()
                                    .ok_or("a point must be an object with x and y")?;
                                let read = |axis: &str| -> Result<i32, String> {
                                    pair.get(axis)
                                        .and_then(Value::as_i64)
                                        .ok_or_else(|| {
                                            format!("a point's \"{axis}\" must be an integer")
                                        })
                                        .and_then(|v| {
                                            i32::try_from(v).map_err(|_| {
                                                format!("a point's \"{axis}\" is out of range: {v}")
                                            })
                                        })
                                };
                                out.push((read("x")?, read("y")?));
                            }
                            out
                        }
                        _ => return Err("a collision's \"points\" must be an array".to_string()),
                    };
                    out.push(CollisionPoly { points, shadow });
                }
                out
            }
            Some(other) => return Err(format!("\"collisions\" must be an array, got {other}")),
        };
        let resources = match object.get("resources") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Object(res)) => {
                let list = res
                    .get("list")
                    .and_then(Value::as_array)
                    .ok_or_else(|| "\"resources\" needs a \"list\" array".to_string())?;
                if list.len() > MAX_RESOURCES {
                    return Err(format!(
                        "\"resources\" has {} lines; the maximum is {MAX_RESOURCES}",
                        list.len()
                    ));
                }
                let mut out = Vec::with_capacity(list.len());
                for line in list {
                    let line = line
                        .as_object()
                        .ok_or_else(|| "a resource line must be an object".to_string())?;
                    let kind = line
                        .get("type")
                        .and_then(Value::as_str)
                        .ok_or("a resource line's \"type\" must be a string")?
                        .trim()
                        .to_lowercase();
                    if kind.is_empty() {
                        return Err("a resource line's \"type\" is empty".to_string());
                    }
                    if kind.len() > MAX_RESOURCE_TYPE_BYTES {
                        return Err(format!(
                            "a resource type {kind:?} is {} bytes; the maximum is {MAX_RESOURCE_TYPE_BYTES}",
                            kind.len()
                        ));
                    }
                    let amount = line
                        .get("amount")
                        .and_then(Value::as_u64)
                        .ok_or("a resource line's \"amount\" must be a non-negative integer")?;
                    if amount > u64::from(u16::MAX) {
                        return Err(format!(
                            "a resource amount {amount} is outside 0..={}",
                            u16::MAX
                        ));
                    }
                    out.push(ResourceCost {
                        kind,
                        amount: amount as u32,
                    });
                }
                out
            }
            Some(other) => return Err(format!("\"resources\" must be an object, got {other}")),
        };
        Ok(BuildingFootprint {
            id,
            name_id: u32::try_from(bounded("name_id", 0, i64::from(u16::MAX))?)
                .map_err(|_| "\"name_id\" must fit in 16 bits".to_string())?,
            description_id: u32::try_from(bounded("description_id", 0, i64::from(u16::MAX))?)
                .map_err(|_| "\"description_id\" must fit in 16 bits".to_string())?,
            race: u8::try_from(bounded("race", 0, i64::from(u8::MAX))?)
                .map_err(|_| "\"race\" must fit in 8 bits".to_string())?,
            flags: u32::try_from(bounded("flags", 0, i64::from(u8::MAX))?)
                .map_err(|_| "\"flags\" must fit in 8 bits".to_string())?,
            health: u32::try_from(bounded("health", 0, i64::from(u16::MAX))?)
                .map_err(|_| "\"health\" must fit in 16 bits".to_string())?,
            slot_count: u8::try_from(bounded("slot_count", 0, i64::from(u8::MAX))?)
                .map_err(|_| "\"slot_count\" must fit in 8 bits".to_string())?,
            can_enter: boolean("can_enter")?,
            building_required: u16::try_from(bounded("building_required", 0, i64::from(u16::MAX))?)
                .map_err(|_| "\"building_required\" must fit in 16 bits".to_string())?,
            center: (
                i32::try_from(bounded(
                    "center_x",
                    i64::from(i16::MIN),
                    i64::from(i16::MAX),
                )?)
                .map_err(|_| "\"center_x\" must fit in 16 bits".to_string())?,
                i32::try_from(bounded(
                    "center_y",
                    i64::from(i16::MIN),
                    i64::from(i16::MAX),
                )?)
                .map_err(|_| "\"center_y\" must fit in 16 bits".to_string())?,
            ),
            collisions,
            resources,
        })
    }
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

    /// The shape of the examples' files (dwarf_tower_hammer.json, reduced).
    const DWARF_TOWER: &str = r#"{
      "building_required": 0, "can_enter": true,
      "center_x": 0, "center_y": -700,
      "collision_count": 1,
      "collisions": [{"points": [{"x": -56, "y": -482}, {"x": 41, "y": -586}], "shadow": false}],
      "description_id": 0, "flags": 1, "health": 100, "id": 214,
      "name_id": 11873, "race": 2,
      "resources": {"list": [{"amount": 200, "type": "stone"}], "number": 1},
      "slot_count": 0
    }"#;

    #[test]
    fn an_example_shape_parses_field_for_field() {
        let fp = BuildingFootprint::parse(DWARF_TOWER.as_bytes()).expect("parses");
        assert_eq!(fp.id, 214);
        assert_eq!(fp.name_id, 11873);
        assert_eq!(fp.race, 2);
        assert_eq!(fp.flags, 1);
        assert_eq!(fp.health, 100);
        assert_eq!(fp.slot_count, 0);
        assert!(fp.can_enter);
        assert_eq!(fp.building_required, 0);
        assert_eq!(fp.center, (0, -700));
        assert_eq!(fp.collisions.len(), 1);
        assert_eq!(fp.collisions.first().map(|c| c.points.len()), Some(2));
        assert_eq!(
            fp.collisions.first().and_then(|c| c.points.first()),
            Some(&(-56, -482))
        );
        assert!(!fp.collisions[0].shadow);
        assert_eq!(fp.resources.len(), 1);
        assert_eq!(fp.resources[0].kind, "stone");
        assert_eq!(fp.resources[0].amount, 200);
    }

    #[test]
    fn a_minimal_file_parses_to_defaults() {
        let fp = BuildingFootprint::parse(br#"{"id": 35}"#).expect("parses");
        assert_eq!(fp.id, 35);
        assert_eq!(fp.health, 0);
        assert!(!fp.can_enter);
        assert!(fp.collisions.is_empty());
    }

    #[test]
    fn wrong_types_and_overlarge_counts_are_named_errors() {
        assert!(BuildingFootprint::parse(br#"{"id": "x"}"#)
            .unwrap_err()
            .contains("\"id\""));
        assert!(BuildingFootprint::parse(br#"{"id": 70000}"#).is_err());
        assert!(BuildingFootprint::parse(br#"{}"#).is_err());
        assert!(BuildingFootprint::parse(br#"{"id": 1, "flags": 256}"#).is_err());
        assert!(BuildingFootprint::parse(br#"{"id": 1, "center_x": 32768}"#).is_err());
        assert!(BuildingFootprint::parse(br#"{"id": 1, "can_enter": 1}"#).is_err());
        assert!(BuildingFootprint::parse(
            br#"{"id": 1, "collisions": [{"shadow": 1, "points": []}]}"#
        )
        .is_err());
        assert!(BuildingFootprint::parse(
            br#"{"id": 1, "collisions": [{"points": [{"x": 2147483648, "y": 0}]}]}"#
        )
        .is_err());
        assert!(BuildingFootprint::parse(br#"{"collisions": 3}"#).is_err());
        assert!(
            BuildingFootprint::parse(br#"{"resources": {"list": [{"type": "wood"}]}}"#).is_err()
        );
        // SFSF's `MAX_RESOURCE_TYPE_LEN` keeps 31 bytes of text; a longer name is refused, not cut.
        let long_type = format!(
            r#"{{"id": 1, "resources": {{"list": [{{"type": "{}", "amount": 1}}]}}}}"#,
            "x".repeat(MAX_RESOURCE_TYPE_BYTES + 1)
        );
        assert!(BuildingFootprint::parse(long_type.as_bytes())
            .unwrap_err()
            .contains("the maximum is"));
    }

    /// SFSF's own bounds (`sf_building_loader.h`): five outlines, 255 points each, five resource
    /// lines. A file at the bound loads (the example mods' shapes are far below it, so a legitimate
    /// 255-point outline used to be refused); one over it is an error that names the count, never a
    /// silent cut of the kind SFSF does.
    #[test]
    fn the_bounds_are_sfsfs_five_255_five() {
        assert_eq!(
            (
                MAX_COLLISIONS,
                MAX_POINTS,
                MAX_RESOURCES,
                MAX_RESOURCE_TYPE_BYTES
            ),
            (5, 255, 5, 31)
        );
        let mut at_bound = String::from("{\"id\": 1, \"collisions\": [");
        for i in 0..MAX_COLLISIONS {
            if i > 0 {
                at_bound.push(',');
            }
            at_bound.push_str("{\"points\": [");
            for p in 0..MAX_POINTS {
                if p > 0 {
                    at_bound.push(',');
                }
                at_bound.push_str(&format!("{{\"x\": {p}, \"y\": 0}}"));
            }
            at_bound.push_str("]}");
        }
        at_bound.push_str("], \"resources\": {\"list\": [");
        for r in 0..MAX_RESOURCES {
            if r > 0 {
                at_bound.push(',');
            }
            at_bound.push_str("{\"type\": \"stone\", \"amount\": 1}");
        }
        at_bound.push_str("]}}");
        let fp = BuildingFootprint::parse(at_bound.as_bytes()).expect("255 points load");
        assert_eq!(fp.collisions.len(), MAX_COLLISIONS);
        assert_eq!(fp.collisions[0].points.len(), MAX_POINTS);
        assert_eq!(fp.resources.len(), MAX_RESOURCES);

        // One more of each is refused with the bound in the message.
        let too_many = at_bound.replacen(
            "\"collisions\": [",
            "\"collisions\": [{\"points\": []}, ",
            1,
        );
        assert!(BuildingFootprint::parse(too_many.as_bytes())
            .unwrap_err()
            .contains("the maximum is"));
        let mut points = String::from("{\"id\": 1, \"collisions\": [{\"points\": [");
        for p in 0..=MAX_POINTS {
            if p > 0 {
                points.push(',');
            }
            points.push_str(&format!("{{\"x\": {p}, \"y\": 0}}"));
        }
        points.push_str("]}]}");
        assert!(BuildingFootprint::parse(points.as_bytes())
            .unwrap_err()
            .contains("the maximum is"));
        let over_resources = at_bound.replacen(
            "\"list\": [",
            "\"list\": [{\"type\": \"stone\", \"amount\": 1}, ",
            1,
        );
        assert!(BuildingFootprint::parse(over_resources.as_bytes())
            .unwrap_err()
            .contains("the maximum is"));
    }
}
