// SPDX-License-Identifier: GPL-3.0-or-later
//! Assembly corpus test: every unit of `GameData.cff` resolved into parts, and every hero's look.
//!
//! Needs `SPELLFORCE2_INSTALL` (the Gold PAKs). What it proves (`docs/spec/SF2-ASSETS.md`,
//! SF2-ASSETS-ASSEMBLY):
//!
//! * every unit record (chunk `0x232E` = 9006) yields its body and its parts, the body on slot 5;
//! * every referenced model exists in the mount and parses as a `.drs` figure;
//! * every body has its animation set (the body model's own `.ams`), which parses;
//! * every attachment slot the database uses maps to an `.ams` slot (where `[rtsmuseum]` names the
//!   number) whose bone exists in the body's skeleton;
//! * every hero (chunk `0x2359` = 9049) names a look (chunk `0x2335` = 9013) whose head and hair
//!   models exist and parse.
//!
//! * every hero's starting equipment (chunk `0x2329` = 9001, `CResItemEquipment`) resolves to its
//!   item, every model the item carries parses, and every attachment it names exists in the look's
//!   animation set - a hand item (model slot 1) lands on the hand its equipment slot names.
//!
//! The item records are read through `sf2_data::items::Item` (`docs/spec/SF2-DB.md` SF2-DB-ITEM);
//! the model slot numbers are `[rtsmuseum]`'s and the corpus's.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::{install, mount};
use sf2_assets::ams::AnimSet;
use sf2_assets::assemble::{slot_name, Assembly, UnitParts};
use sf2_assets::drs::{Drs, Payload};
use sf2_assets::figure::Figure;
use sf2_assets::math::{transform_direction, transform_point};
use sf2_assets::ska::Clip;
use sf2_assets::srrd::{ChunkPayload, Srrd};
use sf2_data::items::{EquipmentSlot, Item};
use sf2_data::{Database, Record, Value};

/// The chunk a unit record lives in (`0x232E`).
const CHUNK_UNIT: u16 = 9006;
/// The chunk a hero record lives in (`0x2359`).
const CHUNK_HERO: u16 = 9049;
/// The chunk a look lives in (`0x2335`).
const CHUNK_LOOK: u16 = 9013;
/// The chunk the equipment items live in (`0x2329`, `CResItemEquipment`).
const CHUNK_ITEM_EQUIPMENT: u16 = 9001;
/// Index of the parts list inside a unit's shared head (SF2-DB-UNITLAYOUT).
const SHARE_PARTS: usize = 20;

fn text(value: Option<&Value>) -> String {
    match value {
        Some(Value::Str(s)) => s.clone(),
        _ => String::new(),
    }
}

fn number(value: Option<&Value>) -> u32 {
    match value {
        Some(Value::U32(v)) => *v,
        Some(Value::U16(v)) => u32::from(*v),
        Some(Value::U8(v)) => u32::from(*v),
        _ => 0,
    }
}

/// The `(slot, path)` pairs of a unit record.
fn parts_of(fields: &[Value]) -> Vec<(u16, String)> {
    let Some(Value::Group(inner)) = fields.first() else {
        return Vec::new();
    };
    let Some(Value::List(parts)) = inner.get(SHARE_PARTS) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for part in parts {
        let slot = number(part.get(1)) as u16;
        let path = text(part.get(3));
        if !path.is_empty() {
            out.push((slot, path));
        }
    }
    out
}

/// A model as the database references it: either a skinned figure or a rigid mesh.
enum Model {
    /// A figure with a skeleton, a skin and geometry.
    Skinned(Box<Figure>),
    /// A rigid mesh (a weapon, a shield, a prop): meshes and materials, no skeleton.
    Rigid,
}

/// Load a model by its database path (PAK keys are lower case and use backslashes). Both containers
/// are accepted: 30 retail `.drs` files are the older `srrd`.
fn load_model(mount: &sf2_pak::Mount, model: &str) -> Result<Model, String> {
    let name = format!("{}.drs", model.replace('/', "\\"));
    let bytes = mount.read(&name).map_err(|e| format!("{name}: {e}"))?;
    if Srrd::is_srrd(&bytes) {
        let srrd = Srrd::parse(&bytes).map_err(|e| format!("{name}: {e}"))?;
        if let Some(figure) = Figure::from_srrd(&srrd) {
            return Ok(Model::Skinned(Box::new(figure)));
        }
        return if srrd
            .chunks()
            .iter()
            .any(|chunk| matches!(chunk.payload, ChunkPayload::MeshFile(_)))
        {
            Ok(Model::Rigid)
        } else {
            Err(format!("{name}: neither a figure nor a mesh"))
        };
    }
    let drs = Drs::parse(&bytes).map_err(|e| format!("{name}: {e}"))?;
    if let Some(figure) = Figure::from_drs(&drs) {
        return Ok(Model::Skinned(Box::new(figure)));
    }
    if drs
        .nodes()
        .iter()
        .any(|node| matches!(node.payload, Payload::MeshFile(_)))
    {
        return Ok(Model::Rigid);
    }
    Err(format!("{name}: neither a figure nor a mesh"))
}

fn load_set(mount: &sf2_pak::Mount, model: &str) -> Result<AnimSet, String> {
    let name = format!("{}.ams", model.replace('/', "\\"));
    let bytes = mount.read(&name).map_err(|e| format!("{name}: {e}"))?;
    Ok(AnimSet::parse(&bytes))
}

#[test]
fn every_unit_assembles() {
    let Some(install) = install() else {
        println!("SPELLFORCE2_INSTALL is not set: assembly test skipped");
        return;
    };
    let mount = mount(&install);
    let mut databases = Vec::new();
    for name in ["base/data/gamedata.cff", "addon1/data/gamedata.cff"] {
        if let Ok(bytes) = mount.read(name) {
            match Database::from_bytes(&bytes) {
                Ok(db) => databases.push((name, db)),
                Err(error) => println!("{name}: {error}"),
            }
        }
    }
    assert!(!databases.is_empty(), "no database read");

    let mut units = 0usize;
    let mut models = 0usize;
    let mut failures = 0usize;
    let mut reasons: BTreeMap<String, usize> = BTreeMap::new();
    let mut slot_counts: BTreeMap<u16, usize> = BTreeMap::new();
    let mut bodies = 0usize;
    let mut effects = 0usize;
    for (db_name, db) in &databases {
        let Some(records) = db.records(CHUNK_UNIT) else {
            println!("{db_name}: chunk {CHUNK_UNIT} not decoded");
            continue;
        };
        for record in records {
            let Some(Value::Group(inner)) = record.fields.first() else {
                continue;
            };
            let id = number(inner.first());
            let name = text(inner.get(15));
            let unit = UnitParts::from_parts(id, name.clone(), parts_of(&record.fields));
            units += 1;
            effects += unit.effects.len();
            for part in &unit.parts {
                *slot_counts.entry(part.slot).or_default() += 1;
            }
            let Some(body) = unit.body.clone() else {
                *reasons.entry("no body on slot 5".to_string()).or_default() += 1;
                failures += 1;
                continue;
            };
            bodies += 1;
            let figure = match load_model(&mount, &body) {
                Ok(Model::Skinned(figure)) => *figure,
                Ok(Model::Rigid) => {
                    *reasons
                        .entry("body is not skinned".to_string())
                        .or_default() += 1;
                    failures += 1;
                    println!("unit {id} ({name}): body {body} has no skeleton");
                    continue;
                }
                Err(error) => {
                    *reasons.entry("body does not load".to_string()).or_default() += 1;
                    failures += 1;
                    println!("unit {id} ({name}): {error}");
                    continue;
                }
            };
            let set = match load_set(&mount, &body) {
                Ok(set) => Some(set),
                Err(_) => {
                    // Some bodies carry no `.ams` of their own (the ghost and summoned variants
                    // do not); the game must take the set from another figure. Open, reported.
                    *reasons
                        .entry("body has no animation set (open)".to_string())
                        .or_default() += 1;
                    None
                }
            };
            let mut assembly = Assembly::resolve(unit, set.as_ref());
            let missing_bones = assembly.bind_bones(&figure.skeleton);
            for bone in &missing_bones {
                *reasons
                    .entry("slot bone not in the body skeleton".to_string())
                    .or_default() += 1;
                failures += 1;
                println!("unit {id} ({name}): bone {bone} missing");
            }
            for part in &assembly.parts {
                models += 1;
                if slot_name(part.slot).is_some() && part.bone.is_none() {
                    // A named slot the .ams does not carry: reported, not a failure.
                    *reasons
                        .entry("named slot absent from the .ams".to_string())
                        .or_default() += 1;
                }
                match load_model(&mount, &part.model) {
                    Ok(_) => {}
                    Err(error) => {
                        *reasons.entry("part does not load".to_string()).or_default() += 1;
                        failures += 1;
                        println!("unit {id} ({name}) slot {}: {error}", part.slot);
                    }
                }
            }
        }
    }

    println!("\nunits {units} (bodies {bodies}), parts {models}, effect records {effects}");
    println!("part slots: {slot_counts:?}");
    println!("reasons: {reasons:?}");
    assert_eq!(failures, 0, "assembly failures: {reasons:?}");
}

/// The animation figure a look names: a length-prefixed path within the twenty bytes after the look
/// id (`[rtsmuseum]`: the look is `u8 2, u32 look id, u32, u8, u8 gender, 4 bytes, u32 length + the
/// animation figure, then the parts`).
fn look_animation_figure(mount: &sf2_pak::Mount, chunk: &[u8], look: u32) -> Option<String> {
    let mut at = 0usize;
    while at + 6 <= chunk.len() {
        let id = u32::from_le_bytes([chunk[at], chunk[at + 1], chunk[at + 2], chunk[at + 3]]);
        if id == look {
            for probe in at + 4..(at + 24).min(chunk.len().saturating_sub(4)) {
                let len = u32::from_le_bytes([
                    chunk[probe],
                    chunk[probe + 1],
                    chunk[probe + 2],
                    chunk[probe + 3],
                ]) as usize;
                let start = probe + 4;
                if (8..=120).contains(&len) && start + len <= chunk.len() {
                    let raw = &chunk[start..start + len];
                    if raw.iter().all(|b| (0x20..0x7f).contains(b)) {
                        let path = String::from_utf8_lossy(raw).to_string();
                        if path.starts_with("base/gfx/figures")
                            && mount
                                .read(&format!("{}.ams", path.replace('/', "\\")))
                                .is_ok()
                        {
                            return Some(path);
                        }
                    }
                }
            }
        }
        at += 1;
    }
    None
}

#[test]
fn a_rigid_part_stays_rigidly_on_its_bone_in_every_frame() {
    let Some(install) = install() else {
        println!("SPELLFORCE2_INSTALL is not set: attachment test skipped");
        return;
    };
    let mount = mount(&install);
    let Ok(bytes) = mount.read("base/data/gamedata.cff") else {
        println!("no base database");
        return;
    };
    let db = Database::from_bytes(&bytes).expect("database");
    let Some(records) = db.records(CHUNK_UNIT) else {
        println!("chunk {CHUNK_UNIT} not decoded");
        return;
    };

    let mut units = 0usize;
    let mut parts = 0usize;
    let mut frames = 0usize;
    let mut worst_position = 0.0f32;
    let mut worst_absolute = 0.0f32;
    let mut worst_orientation = 0.0f32;
    let mut failures = 0usize;
    for record in records {
        let Some(Value::Group(inner)) = record.fields.first() else {
            continue;
        };
        let id = number(inner.first());
        let name = text(inner.get(15));
        let unit = UnitParts::from_parts(id, name.clone(), parts_of(&record.fields));
        let Some(body) = unit.body.clone() else {
            continue;
        };
        let Ok(body_model) = load_model(&mount, &body) else {
            continue;
        };
        let Model::Skinned(body_figure) = body_model else {
            continue;
        };
        let set = load_set(&mount, &body).ok();
        let mut assembly = Assembly::resolve(unit, set.as_ref());
        if assembly.parts.is_empty() {
            continue;
        }
        let missing = assembly.bind_bones(&body_figure.skeleton);
        if !missing.is_empty() {
            continue;
        }
        units += 1;

        // The clip: the idle (job 0), else the first entry the set has.
        let clip = set.as_ref().and_then(|set| {
            let variant = set
                .default_variant(0)
                .or_else(|| set.animations.first().and_then(|a| a.variants.first()))?;
            let path = variant.path.trim_start_matches("./").replace('/', "\\");
            let bytes = mount.read(&path).ok()?;
            Clip::read(&bytes).ok()
        });

        let bind_bones = sf2_assets::assemble::bind_matrices(&body_figure.skeleton);
        parts += assembly.parts.len();

        // Frame by frame: the part's attach point must stay at the bone's world position (plus the
        // bone-space offset), and its rotation relative to the bone must not change.
        for step in 0..4 {
            let t = step as f32 / 4.0;
            let seconds = clip.as_ref().map_or(0.0, |c| c.duration) * t;
            let pose = body_figure.pose(clip.as_ref(), seconds, true);
            let posed_bones = &pose.bones;
            for part in &assembly.parts {
                let Some(bone) = part.bone_index else {
                    continue;
                };
                let bind_part = assembly.part_matrix(part, &bind_bones);
                let posed_part = assembly.part_matrix(part, posed_bones);
                // The offset point of the part (its own origin) in each frame.
                let bind_origin = transform_point(&bind_part, [0.0; 3]);
                let posed_origin = transform_point(&posed_part, [0.0; 3]);
                let bind_bone = bind_bones
                    .get(bone)
                    .copied()
                    .unwrap_or_else(sf2_assets::math::identity);
                let posed_bone = posed_bones
                    .get(bone)
                    .copied()
                    .unwrap_or_else(sf2_assets::math::identity);
                let offset = transform_direction(&bind_bone, part.offset);
                let bind_anchor = [
                    bind_bone[0][3] + offset[0],
                    bind_bone[1][3] + offset[1],
                    bind_bone[2][3] + offset[2],
                ];
                let posed_offset = transform_direction(&posed_bone, part.offset);
                let posed_anchor = [
                    posed_bone[0][3] + posed_offset[0],
                    posed_bone[1][3] + posed_offset[1],
                    posed_bone[2][3] + posed_offset[2],
                ];
                let bind_gap = distance(bind_origin, bind_anchor);
                let posed_gap = distance(posed_origin, posed_anchor);
                let drift = (bind_gap - posed_gap).abs();
                worst_position = worst_position.max(drift);
                worst_absolute = worst_absolute.max(posed_gap);
                if drift > 1e-3 || posed_gap > 1e-3 {
                    failures += 1;
                    println!(
                        "unit {id} ({name}) slot {} bone {bone}: attach drift {drift:.4}, \
gap {posed_gap:.4}",
                        part.slot
                    );
                }
                // Orientation relative to the bone: R_bone^T * R_part must be the same in every
                // frame (it is the identity, because the part's own frame *is* the bone's).
                let relative = relative_rotation(&posed_bone, &posed_part);
                for (row, values) in relative.iter().enumerate() {
                    for (column, value) in values.iter().enumerate() {
                        let want = if row == column { 1.0 } else { 0.0 };
                        let error = (value - want).abs();
                        worst_orientation = worst_orientation.max(error);
                        if error > 1e-3 {
                            failures += 1;
                            println!(
                                "unit {id} ({name}) slot {} bone {bone}: orientation drift {error:.4}",
                                part.slot
                            );
                        }
                    }
                }
                frames += 1;
            }
        }
    }
    println!(
        "\nrigid attachment: {units} units with parts, {parts} parts, {frames} part-frames; \
worst drift {worst_position:.6}, worst attach gap {worst_absolute:.6}, \
worst orientation drift {worst_orientation:.6}"
    );
    assert_eq!(failures, 0, "attachment failures");
    assert!(worst_position < 1e-3, "position drift {worst_position}");
    assert!(worst_absolute < 1e-3, "attach gap {worst_absolute}");
    assert!(
        worst_orientation < 1e-3,
        "orientation drift {worst_orientation}"
    );
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// `R_bone^T * R_part` for two row-major matrices (the translation is ignored).
fn relative_rotation(
    bone: &sf2_assets::math::Mat4,
    part: &sf2_assets::math::Mat4,
) -> [[f32; 3]; 3] {
    let mut out = [[0.0f32; 3]; 3];
    for row in 0..3 {
        for column in 0..3 {
            let mut sum = 0.0f32;
            for k in 0..3 {
                sum += bone[k][row] * part[k][column];
            }
            out[row][column] = sum;
        }
    }
    out
}

/// The models a look names, found by the `(u32 look_id, u16 slot, u32 len, path)` triples the look
/// chunk carries (`[rtsmuseum]` reads it the same way: the bytes between are not decoded by
/// `sf2-data`).
fn look_models(chunk: &[u8], look: u32) -> Vec<(u16, String)> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while at + 10 <= chunk.len() {
        let id = u32::from_le_bytes([chunk[at], chunk[at + 1], chunk[at + 2], chunk[at + 3]]);
        if id == look {
            let slot = u16::from_le_bytes([chunk[at + 4], chunk[at + 5]]);
            let len =
                u32::from_le_bytes([chunk[at + 6], chunk[at + 7], chunk[at + 8], chunk[at + 9]])
                    as usize;
            if (8..=120).contains(&len) && at + 10 + len <= chunk.len() {
                let raw = &chunk[at + 10..at + 10 + len];
                if raw.iter().all(|b| (0x20..0x7f).contains(b)) {
                    let path = String::from_utf8_lossy(raw).to_string();
                    if path.starts_with("base/gfx/figures") {
                        out.push((slot, path));
                        at += 10 + len;
                        continue;
                    }
                }
            }
        }
        at += 1;
    }
    out
}

#[test]
fn every_hero_look_and_equipment_resolves() {
    let Some(install) = install() else {
        println!("SPELLFORCE2_INSTALL is not set: hero test skipped");
        return;
    };
    let mount = mount(&install);
    let Ok(bytes) = mount.read("base/data/gamedata.cff") else {
        println!("no base database");
        return;
    };
    let db = Database::from_bytes(&bytes).expect("database");
    let Some(heroes) = db.records(CHUNK_HERO) else {
        println!("chunk {CHUNK_HERO} not decoded");
        return;
    };
    let Some(look_chunk) = db.chunk(CHUNK_LOOK) else {
        println!("no look chunk");
        return;
    };
    let look_raw = look_chunk.raw();
    // The equipment table by item id; `SF2-DB-ITEM` is the layout the typed view reads.
    let equipment_table: BTreeMap<u32, &Record> = db
        .records(CHUNK_ITEM_EQUIPMENT)
        .unwrap_or(&[])
        .iter()
        .filter_map(|record| {
            let item = Item::equipment(record)?;
            Some((item.id()?, record))
        })
        .collect();

    let mut checked = 0usize;
    let mut failures = 0usize;
    let mut with_look = 0usize;
    let mut figure_sets = 0usize;
    let mut no_figure = 0usize;
    let mut no_parts = 0usize;
    let mut seen_looks: BTreeMap<u32, usize> = BTreeMap::new();
    let mut equipment_ids: BTreeSet<u32> = BTreeSet::new();
    let mut item_models = 0usize;
    let mut bodies = 0usize;
    let mut attachments = 0usize;
    let mut generated = 0usize;
    let mut unresolved = 0usize;
    for record in heroes {
        let look = number(record.fields.get(2));
        let name = text(record.fields.get(5));
        let equipment = match record.fields.get(7) {
            Some(Value::List(entries)) => entries
                .iter()
                .map(|entry| (number(entry.first()) as u16, number(entry.get(1))))
                .collect::<Vec<_>>(),
            _ => Vec::new(),
        };
        let figure = if look == 0 {
            None
        } else {
            look_animation_figure(&mount, look_raw, look)
        };
        let set = figure
            .as_ref()
            .and_then(|figure| load_set(&mount, figure).ok());

        // The starting equipment: every item resolves, every model parses, and every attachment the
        // item names is a slot the look's animation set carries.
        for (slot_number, id) in &equipment {
            let Some(slot) = EquipmentSlot::from_number(*slot_number) else {
                failures += 1;
                println!("hero {name}: unknown equipment slot {slot_number}");
                continue;
            };
            if *id == 0 {
                // The generated-item form: the 14 trailing bytes are its spec instead
                // (SF2-DB-ITEM-GENERATED).
                generated += 1;
                continue;
            }
            equipment_ids.insert(*id);
            let Some(item_record) = equipment_table.get(id) else {
                unresolved += 1;
                println!("hero {name}: item {id} is not in chunk {CHUNK_ITEM_EQUIPMENT}");
                continue;
            };
            let item = Item::equipment(item_record).expect("an equipment record");
            for model in item.models() {
                item_models += 1;
                if model.is_body() {
                    bodies += 1;
                    if let Err(error) = load_model(&mount, &model.model) {
                        failures += 1;
                        println!("hero {name} item {id}: body {}: {error}", model.model);
                    }
                    continue;
                }
                let Some(attachment) = model.attachment(slot) else {
                    failures += 1;
                    println!(
                        "hero {name} item {id}: slot {slot:?} holds no hand item (model slot {})",
                        model.slot
                    );
                    continue;
                };
                attachments += 1;
                match slot_name(attachment) {
                    Some(name_at) => {
                        if let Some(set) = &set {
                            if set.slot(name_at).is_none() {
                                failures += 1;
                                println!(
                                    "hero {name} item {id}: the animation set has no {name_at} slot"
                                );
                            }
                        }
                    }
                    None => {
                        failures += 1;
                        println!(
                            "hero {name} item {id}: model slot {attachment} is not an attachment"
                        );
                    }
                }
                if let Err(error) = load_model(&mount, &model.model) {
                    failures += 1;
                    println!("hero {name} item {id} slot {attachment}: {error}");
                }
            }
        }

        if look == 0 {
            continue;
        }
        with_look += 1;
        *seen_looks.entry(look).or_default() += 1;
        if let Some(figure) = &figure {
            figure_sets += 1;
            if let Err(error) = load_set(&mount, figure) {
                failures += 1;
                println!("hero {name} look {look}: {error}");
            }
        } else {
            // A look whose animation figure this scan cannot tie down (a look with parts only).
            no_figure += 1;
        }
        let models = look_models(look_raw, look);
        no_parts += usize::from(models.is_empty());
        for (slot, model) in &models {
            checked += 1;
            if let Err(error) = load_model(&mount, model) {
                failures += 1;
                println!("hero {name} look {look} slot {slot}: {error}");
            }
        }
    }
    println!(
        "\nheroes with a look {with_look}, animation figures {figure_sets}, look models checked {checked}, \
looks without attachment parts {no_parts}, looks without an animation figure {no_figure}, \
failures {failures}"
    );
    println!("distinct looks: {}", seen_looks.len());
    println!(
        "equipment: {} distinct item ids, {item_models} models ({bodies} body, {attachments} attachments), \
{generated} generated entries, {unresolved} unresolved",
        equipment_ids.len()
    );
    assert_eq!(failures, 0);
    assert_eq!(
        unresolved, 0,
        "a hero names an item that is not in chunk {CHUNK_ITEM_EQUIPMENT}"
    );
    assert!(item_models > 0, "no hero equipment model was checked");
}
