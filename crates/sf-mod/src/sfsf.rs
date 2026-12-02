// SPDX-License-Identifier: GPL-3.0-or-later
//! Read-only SFSF 5.0.2-RC folder compatibility (`docs/spec/SFSF-DATA.md`).
//!
//! The framework reads three data shapes: campaign manifests, the loading-screen map and building
//! JSON. This module reads exactly those paths and converts a building JSON into the ordinary
//! chunk overlays the game already merges. It never loads native code and never invents readers
//! for folders the framework itself does not read.

use crate::campaign::{parse_manifest, CampaignDef, MANIFEST_MAX_BYTES};
use crate::footprint::BuildingFootprint;
use crate::modfiles::ModFiles;
use crate::screens::{parse_screens_json, ScreenEntry, SFSF_SCREENS_FILE};
use crate::textoverlay::{
    FieldSet, FieldValue, OutlineRow, OutlineSet, OverlayRow, RowSet, TextOverlay, MAX_OUTLINES,
    MAX_OUTLINE_POINTS,
};
use std::collections::{BTreeMap, BTreeSet};

/// The SFSF layout's root inside a mod folder.
pub const SFSF_DIR: &str = "sfsf";
/// The most SFSF files one folder reader inspects.
pub const MAX_SFSF_FILES: usize = 4096;
/// A screen or building JSON is tiny; this bound stops a corrupt package before allocation.
pub const SFSF_JSON_MAX_BYTES: u64 = 1024 * 1024;

/// One campaign manifest read from `sfsf/campaigns/`. Registration is the campaign discovery's
/// job; this record keeps the parse result for a folder reader or a tool.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SfsfCampaign {
    /// The path relative to the mod folder.
    pub file: String,
    /// The parsed SFSF campaign definition.
    pub def: CampaignDef,
}

/// What one mod's SFSF folder contains, after validation.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SfsfFolder {
    /// Building JSON converted to 2029/2030/2031 overlays, in sorted file order.
    pub overlays: Vec<TextOverlay>,
    /// Loading-screen entries from `sfsf/screens.json`.
    pub screens: Vec<ScreenEntry>,
    /// Campaign manifests from `sfsf/campaigns/`, in sorted file order.
    pub campaigns: Vec<SfsfCampaign>,
    /// Unknown SFSF JSON formats. Native-plugin warnings are available separately from
    /// [`unknown_format_warnings`], which inspects non-JSON payloads too.
    pub warnings: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum JsonKind {
    Screen,
    Campaign,
    Building,
    Unknown,
}

fn building_group(rel: &str) -> Option<&str> {
    let (_, rest) = rel.split_once('/')?;
    let mut parts = rest.split('/');
    let group = parts.next()?;
    let buildings = parts.next()?;
    let file = parts.next()?;
    (parts.next().is_none()
        && buildings.eq_ignore_ascii_case("buildings")
        && file.to_ascii_lowercase().ends_with(".json"))
    .then_some(group)
}

fn json_kind(rel: &str) -> JsonKind {
    let Some((root, rest)) = rel.split_once('/') else {
        return JsonKind::Unknown;
    };
    if !root.eq_ignore_ascii_case("sfsf") {
        return JsonKind::Unknown;
    }
    if rest.eq_ignore_ascii_case("screens.json") {
        return JsonKind::Screen;
    }
    let parts: Vec<&str> = rest.split('/').collect();
    if parts
        .first()
        .is_some_and(|p| p.eq_ignore_ascii_case("campaigns"))
        && parts.len() == 2
        && parts
            .get(1)
            .is_some_and(|p| p.to_ascii_lowercase().ends_with(".json"))
    {
        return JsonKind::Campaign;
    }
    if building_group(rel).is_some() {
        return JsonKind::Building;
    }
    JsonKind::Unknown
}

fn json_paths(files: &ModFiles, mod_id: &str) -> Result<Vec<String>, String> {
    let mut paths = files
        .files_under(SFSF_DIR, ".json")
        .map_err(|e| format!("mod \"{mod_id}\": {e}"))?;
    if paths.len() > MAX_SFSF_FILES {
        return Err(format!(
            "mod \"{mod_id}\": {} SFSF JSON files; the maximum is {MAX_SFSF_FILES}",
            paths.len()
        ));
    }
    paths.sort_by_key(|path| path.to_ascii_lowercase());
    Ok(paths)
}

fn read_json(files: &ModFiles, mod_id: &str, rel: &str, max: u64) -> Result<Vec<u8>, String> {
    files
        .read_limited(rel, max)
        .map_err(|e| format!("mod \"{mod_id}\": {e}"))?
        .ok_or_else(|| format!("mod \"{mod_id}\": {rel} vanished"))
}

/// Read and validate every SFSF data format in one mod folder.
pub fn read_folder(files: &ModFiles, mod_id: &str) -> Result<SfsfFolder, String> {
    let paths = json_paths(files, mod_id)?;
    let mut out = SfsfFolder {
        warnings: warnings_for_paths(&paths, mod_id)
            .into_iter()
            .map(|warning| format!("mod \"{mod_id}\": {warning}"))
            .collect(),
        ..SfsfFolder::default()
    };
    let mut ids = BTreeSet::new();
    for rel in &paths {
        match json_kind(rel) {
            JsonKind::Screen => {
                let bytes = read_json(files, mod_id, rel, SFSF_JSON_MAX_BYTES)?;
                let screens = parse_screens_json(&bytes)
                    .map_err(|e| format!("mod \"{mod_id}\": {rel}: {e}"))?;
                out.screens.extend(screens);
            }
            JsonKind::Campaign => {
                let bytes = read_json(files, mod_id, rel, MANIFEST_MAX_BYTES)?;
                let def =
                    parse_manifest(&bytes).map_err(|e| format!("mod \"{mod_id}\": {rel}: {e}"))?;
                out.campaigns.push(SfsfCampaign {
                    file: rel.clone(),
                    def,
                });
            }
            JsonKind::Building => {
                if !building_group(rel).is_some_and(|group| group.eq_ignore_ascii_case(mod_id)) {
                    continue;
                }
                let bytes = read_json(files, mod_id, rel, SFSF_JSON_MAX_BYTES)?;
                let footprint = BuildingFootprint::parse(&bytes)
                    .map_err(|e| format!("mod \"{mod_id}\": {rel}: {e}"))?;
                if !ids.insert(footprint.id) {
                    return Err(format!(
                        "mod \"{mod_id}\": {rel}: building id {} is declared by more than one JSON",
                        footprint.id
                    ));
                }
                out.overlays.extend(building_overlays(&footprint, rel)?);
            }
            JsonKind::Unknown => {}
        }
    }
    Ok(out)
}

/// Read only the building JSONs and convert them to database overlays. The database loader calls
/// this per mod so SFSF rows and ordinary `data/` rows share the same load-order precedence.
pub fn read_building_overlays(files: &ModFiles, mod_id: &str) -> Result<Vec<TextOverlay>, String> {
    let mut out = Vec::new();
    let mut ids = BTreeSet::new();
    for rel in json_paths(files, mod_id)? {
        if json_kind(&rel) != JsonKind::Building
            || !building_group(&rel).is_some_and(|group| group.eq_ignore_ascii_case(mod_id))
        {
            continue;
        }
        let bytes = read_json(files, mod_id, &rel, SFSF_JSON_MAX_BYTES)?;
        let footprint = BuildingFootprint::parse(&bytes)
            .map_err(|e| format!("mod \"{mod_id}\": {rel}: {e}"))?;
        if !ids.insert(footprint.id) {
            return Err(format!(
                "mod \"{mod_id}\": {rel}: building id {} is declared by more than one JSON",
                footprint.id
            ));
        }
        out.extend(building_overlays(&footprint, &rel)?);
    }
    Ok(out)
}

/// Read `sfsf/screens.json` from every mod in load order; a later mod's entry for a map wins.
pub fn read_screens(files: &ModFiles, mod_id: &str) -> Result<Vec<ScreenEntry>, String> {
    let Some(rel) = json_paths(files, mod_id)?
        .into_iter()
        .find(|path| path.eq_ignore_ascii_case(SFSF_SCREENS_FILE))
    else {
        return Ok(Vec::new());
    };
    let bytes = read_json(files, mod_id, &rel, SFSF_JSON_MAX_BYTES)?;
    parse_screens_json(&bytes).map_err(|e| format!("mod \"{mod_id}\": {rel}: {e}"))
}

/// Unknown-format warnings for the JSON files under `sfsf/`, plus a clear refusal for native
/// plugins. SFSF 5.0.2-RC has no abilities/heroes/weapon_types reader; nothing is guessed here.
pub fn unknown_format_warnings(files: &ModFiles, mod_id: &str) -> Vec<String> {
    let all = match files.files_under(SFSF_DIR, "") {
        Ok(paths) => paths,
        Err(e) => return vec![format!("mod \"{mod_id}\": cannot inspect {SFSF_DIR}: {e}")],
    };
    let mut warnings = Vec::new();
    if all.len() > MAX_SFSF_FILES {
        warnings.push(format!(
            "mod \"{mod_id}\": {SFSF_DIR} has {} files; only the first {MAX_SFSF_FILES} are inspected",
            all.len()
        ));
    }
    let mut unknown = BTreeSet::new();
    let mut native = false;
    for rel in all.iter().take(MAX_SFSF_FILES) {
        let lower = rel.to_ascii_lowercase();
        if lower.ends_with(".asi") || lower.ends_with(".sfm") {
            native = true;
            continue;
        }
        if lower.ends_with(".json")
            && (json_kind(rel) == JsonKind::Unknown
                || (json_kind(rel) == JsonKind::Building
                    && !building_group(rel)
                        .is_some_and(|group| group.eq_ignore_ascii_case(mod_id))))
        {
            let top = rel.split_once('/').map_or(rel.as_str(), |(_, rest)| {
                rest.split('/').next().unwrap_or(rest)
            });
            unknown.insert(top.to_string());
        }
    }
    for top in unknown {
        warnings.push(format!(
            "mod \"{mod_id}\": unknown SFSF format: sfsf/{top} (not read by SFSF 5.0.2-RC)"
        ));
    }
    if native {
        warnings.push(format!(
            "mod \"{mod_id}\": native SFSF plugin (.sfm/.asi) is not loaded; port its behaviour to \
             Lua or data"
        ));
    }
    warnings
}

fn warnings_for_paths(paths: &[String], mod_id: &str) -> Vec<String> {
    let mut unknown = BTreeSet::new();
    for rel in paths {
        if json_kind(rel) != JsonKind::Unknown
            && !(json_kind(rel) == JsonKind::Building
                && !building_group(rel).is_some_and(|group| group.eq_ignore_ascii_case(mod_id)))
        {
            continue;
        }
        let top = rel.split_once('/').map_or(rel.as_str(), |(_, rest)| {
            rest.split('/').next().unwrap_or(rest)
        });
        unknown.insert(top.to_string());
    }
    unknown
        .into_iter()
        .map(|top| format!("unknown SFSF format: sfsf/{top} (not read by SFSF 5.0.2-RC)"))
        .collect()
}

fn int(field: &'static str, value: impl Into<i64>) -> FieldSet {
    FieldSet {
        field,
        value: FieldValue::Int(value.into()),
    }
}

/// SFSF's own resource-name table (`sf_mod_registry.cpp`, get_resource_id).
fn resource_id(kind: &str) -> u8 {
    match kind {
        "wood" => 1,
        "stone" => 2,
        "moonsilver" => 4,
        "food" => 5,
        "iron" => 7,
        "aria" => 18,
        "lenya" => 19,
        _ => 0,
    }
}

fn building_overlays(
    footprint: &BuildingFootprint,
    source: &str,
) -> Result<Vec<TextOverlay>, String> {
    if footprint.collisions.len() > MAX_OUTLINES {
        return Err(format!(
            "{source}: {} collision polygons; CFF can represent at most {MAX_OUTLINES}",
            footprint.collisions.len()
        ));
    }
    let mut outlines = Vec::with_capacity(footprint.collisions.len());
    for (index, collision) in footprint.collisions.iter().enumerate() {
        if collision.points.len() < 3 || collision.points.len() > MAX_OUTLINE_POINTS {
            return Err(format!(
                "{source}: collision {index} has {} points; the range is 3..={MAX_OUTLINE_POINTS}",
                collision.points.len()
            ));
        }
        let mut points = Vec::with_capacity(collision.points.len());
        for &(x, y) in &collision.points {
            points.push((
                i16::try_from(x)
                    .map_err(|_| format!("{source}: collision {index} x {x} is outside i16"))?,
                i16::try_from(y)
                    .map_err(|_| format!("{source}: collision {index} y {y} is outside i16"))?,
            ));
        }
        let outline = u8::try_from(index.saturating_add(1))
            .map_err(|_| format!("{source}: too many outlines"))?;
        outlines.push(OutlineRow {
            header: OverlayRow {
                key: u64::from(footprint.id),
                fields: vec![
                    int("OutlineID", outline),
                    int("bCastShadow", u8::from(collision.shadow)),
                ],
            },
            points,
        });
    }
    let base = TextOverlay {
        chunk: 2029,
        rows: vec![OverlayRow {
            key: u64::from(footprint.id),
            fields: vec![
                int("BuildingID", footprint.id),
                int("RaceID", footprint.race),
                int("WorkerPlaces", u8::from(footprint.can_enter)),
                int("MaxWorkers", footprint.slot_count),
                int("LifePoints", footprint.health),
                int("StringID", footprint.name_id),
                int("CenterOfRotationX", footprint.center.0),
                int("CenterOfRotationY", footprint.center.1),
                int(
                    "OutlineCount",
                    i64::try_from(outlines.len()).unwrap_or_default(),
                ),
                int("SpecialWalkJobDuration", 0u16),
                int("DependentBuildingID", footprint.building_required),
                int("AngleOffset", 0u16),
                int("UIExtTTId", footprint.description_id),
                int("Flags", footprint.flags),
            ],
        }],
        append_rows: Vec::new(),
        row_sets: Vec::new(),
        outline_sets: Vec::new(),
    };
    let polygon = TextOverlay {
        chunk: 2030,
        rows: Vec::new(),
        append_rows: Vec::new(),
        row_sets: Vec::new(),
        outline_sets: vec![OutlineSet {
            key: u64::from(footprint.id),
            rows: outlines,
        }],
    };
    let costs: Vec<OverlayRow> = footprint
        .resources
        .iter()
        .map(|cost| {
            let good = resource_id(&cost.kind);
            OverlayRow {
                key: u64::from(footprint.id),
                fields: vec![
                    int("GoodID", good),
                    int("Amount", if good == 0 { 0 } else { cost.amount }),
                ],
            }
        })
        .collect();
    let requirements = TextOverlay {
        chunk: 2031,
        rows: Vec::new(),
        append_rows: Vec::new(),
        row_sets: vec![RowSet {
            key: u64::from(footprint.id),
            rows: costs,
        }],
        outline_sets: Vec::new(),
    };
    Ok(vec![base, polygon, requirements])
}

/// Merge screen entries in load order; the later mod's map entry wins.
pub fn merge_screens<'a>(layers: impl IntoIterator<Item = &'a [ScreenEntry]>) -> Vec<ScreenEntry> {
    let mut by_map: BTreeMap<String, String> = BTreeMap::new();
    for layer in layers {
        for entry in layer {
            by_map.insert(entry.map_name.clone(), entry.msb_file.clone());
        }
    }
    by_map
        .into_iter()
        .map(|(map_name, msb_file)| ScreenEntry { map_name, msb_file })
        .collect()
}
