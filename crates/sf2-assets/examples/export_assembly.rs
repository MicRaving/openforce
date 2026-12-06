// SPDX-License-Identifier: GPL-3.0-or-later
//! Export three assembled units as Wavefront `.obj`: a human soldier with sword and shield, the
//! Realm Titan (a large unit out of the older `srrd` container), and the companion Bor (look 66)
//! **dressed** from his starting equipment - the chest's gendered body, the head and hair the look
//! names, and his knife on the main hand's bone (`docs/spec/SF2-ASSETS.md`, SF2-ASSETS-HERO).
//!
//! ```text
//! set SPELLFORCE2_INSTALL=D:\Program Files\Steam\steamapps\common\Spellforce 2 Gold Edition
//! set SF2_ASSETS_OUT=D:\spellforce_reconstruction\Rust\target\sf2_lanes\assets
//! cargo run -p sf2-assets --example export_assembly
//! ```
//!
//! Every part is posed with its own figure's bind pose (a rigid part hangs on its bone's bind
//! transform); the body also gets one frame of its idle clip.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};

use sf2_assets::ams::AnimSet;
use sf2_assets::assemble::{slot_name, Assembly, PartRef, UnitParts};
use sf2_assets::drs::{Drs, Payload};
use sf2_assets::figure::Figure;
use sf2_assets::math::{identity, transform_point};
use sf2_assets::obj::{Document, Mode, Piece};
use sf2_assets::ska::Clip;
use sf2_assets::srrd::Srrd;
use sf2_data::items::{EquipmentSlot, Item};
use sf2_data::{Database, Value};

const UNIT_SOLDIER: u32 = 81; // Realm Soldier (Human)
const UNIT_TITAN: u32 = 80; // Realm Titan
const HERO_LOOK: u32 = 66; // the look of `HeroBor`
const LOOK_CLASS_FALLBACK: &str = "base/gfx/figures/hero/figure_hero_male_body_adventurer_v1";

fn main() {
    let install = std::env::var("SPELLFORCE2_INSTALL").expect("SPELLFORCE2_INSTALL");
    let out = std::env::var("SF2_ASSETS_OUT").map_or_else(
        |_| PathBuf::from(r"D:\spellforce_reconstruction\Rust\target\sf2_lanes\assets"),
        PathBuf::from,
    );
    std::fs::create_dir_all(&out).expect("out");
    let mount = mount(Path::new(&install));

    let db = {
        let bytes = mount.read("base/data/gamedata.cff").expect("database");
        Database::from_bytes(&bytes).expect("database")
    };

    for id in [UNIT_SOLDIER, UNIT_TITAN] {
        match unit_parts(&db, id) {
            Some(unit) => export_unit(&mount, &out, unit),
            None => println!("unit {id} not found"),
        }
    }
    export_hero(&mount, &out);
}

fn export_unit(mount: &sf2_pak::Mount, out: &Path, unit: UnitParts) {
    let Some(body) = unit.body.clone() else {
        println!("unit {} has no body", unit.id);
        return;
    };
    let set = load_set(mount, &body);
    let mut assembly = Assembly::resolve(unit.clone(), set.as_ref());
    let Ok(body_figure) = load_figure(mount, &body) else {
        println!("unit {}: body {body} does not load", unit.id);
        return;
    };
    let missing_bones = assembly.bind_bones(&body_figure.skeleton);
    println!(
        "\nunit {} ({}) body {body}: {} parts, {} bones, missing bones {:?}",
        unit.id,
        unit.name,
        assembly.parts.len(),
        body_figure.skeleton.len(),
        missing_bones
    );

    // The body in its bind pose plus one frame of its idle clip.
    let clip = set.as_ref().and_then(|set| {
        let variant = set.default_variant(0)?;
        let path = variant.path.trim_start_matches("./").replace('/', "\\");
        let bytes = mount.read(&path).ok()?;
        Clip::read(&bytes).ok()
    });
    let identity = identity();
    let mut document = Document::new(&format!("unit {} - {}", unit.id, unit.name));
    document.add(&Piece {
        label: "body",
        figure: &body_figure,
        matrices: &[],
        mode: Mode::Bind,
        transform: &identity,
    });
    let bind_bones = sf2_assets::assemble::bind_matrices(&body_figure.skeleton);
    for part in &assembly.parts {
        let Ok(part_figure) = load_figure(mount, &part.model) else {
            println!("   slot {}: {} does not load", part.slot, part.model);
            continue;
        };
        // Bind frame: the bone's bind world matrix.
        let transform = assembly.part_matrix(part, &bind_bones);
        let label = format!(
            "slot{}_{}",
            part.slot,
            part.model.rsplit('/').next().unwrap_or("part")
        );
        let label: &str = &label;
        println!(
            "   slot {:2} {:?} -> bone {:?} model {}",
            part.slot,
            slot_name(part.slot),
            part.bone,
            part.model.rsplit('/').next().unwrap_or("")
        );
        document.add(&Piece {
            label,
            figure: &part_figure,
            matrices: &[],
            mode: Mode::Bind,
            transform: &transform,
        });
    }
    let name = format!("unit_{:03}_bind.obj", unit.id);
    write(out, &name, document.finish());

    if let Some(clip) = &clip {
        let seconds = clip.duration * 0.4;
        let pose = body_figure.pose(Some(clip), seconds, true);
        let posed = body_figure.skin_matrices(&pose);
        let mut document = Document::new(&format!(
            "unit {} - {} at {seconds:.2} s of {:.2} s",
            unit.id, unit.name, clip.duration
        ));
        document.add(&Piece {
            label: "body",
            figure: &body_figure,
            matrices: &posed,
            mode: Mode::Posed,
            transform: &identity,
        });
        for part in &assembly.parts {
            let Ok(part_figure) = load_figure(mount, &part.model) else {
                continue;
            };
            // Posed frame: the bone's *posed* world matrix (a rigid part's geometry is in its
            // bone's space, so bind world and posed world are the two placements).
            let transform = assembly.part_matrix(part, &pose.bones);
            // The numeric proof for the file: the part's own origin must sit on the bone.
            if let Some(bone) = part.bone_index.and_then(|index| pose.bones.get(index)) {
                let origin = sf2_assets::math::transform_point(&transform, [0.0; 3]);
                let bone_at = [bone[0][3], bone[1][3], bone[2][3]];
                let gap = ((origin[0] - bone_at[0]).powi(2)
                    + (origin[1] - bone_at[1]).powi(2)
                    + (origin[2] - bone_at[2]).powi(2))
                .sqrt();
                println!(
                    "   slot {} attach gap in the posed frame {gap:.6}",
                    part.slot
                );
            }
            let label = format!(
                "slot{}_{}",
                part.slot,
                part.model.rsplit('/').next().unwrap_or("part")
            );
            document.add(&Piece {
                label: &label,
                figure: &part_figure,
                matrices: &[],
                mode: Mode::Bind,
                transform: &transform,
            });
        }
        let name = format!("unit_{:03}_idle.obj", unit.id);
        write(out, &name, document.finish());
    }
}

fn export_hero(mount: &sf2_pak::Mount, out: &Path) {
    let bytes = mount.read("base/data/gamedata.cff").expect("database");
    let db = Database::from_bytes(&bytes).expect("database");
    let Some(look_chunk) = db.chunk(9013) else {
        return;
    };
    let raw = look_chunk.raw();
    let Some(figure_path) = look_animation_figure(mount, raw, HERO_LOOK) else {
        println!("\nlook {HERO_LOOK}: no animation figure");
        return;
    };
    let parts = look_models(raw, HERO_LOOK);
    println!(
        "\nhero look {HERO_LOOK}: animation figure {figure_path}, {} parts",
        parts.len()
    );

    // The campaign record of Bor: look 66, internal name "Bor" (`[rtsmuseum]`: the companions).
    let look_number = u16::try_from(HERO_LOOK).expect("the look id fits a u16");
    let Some(equipment) = hero_equipment(&db, look_number, "Bor") else {
        println!("   no hero record for look {HERO_LOOK} named Bor");
        return;
    };
    // The equipment table (chunk 9001): the chest's body and every attachment the starting
    // equipment names. A hand item (model slot 1) takes its hand from the equipment slot
    // (SF2-DB-ITEM).
    let items: std::collections::BTreeMap<u32, &sf2_data::Record> = db
        .records(9001)
        .unwrap_or(&[])
        .iter()
        .filter_map(|record| Some((Item::equipment(record)?.id()?, record)))
        .collect();
    let mut body_model = None;
    let mut attachments: Vec<(u16, String)> = Vec::new();
    println!("   wears:");
    for (slot_number, item_id) in &equipment {
        let Some(slot) = EquipmentSlot::from_number(*slot_number) else {
            continue;
        };
        let Some(record) = items.get(item_id) else {
            println!("     item {item_id} (slot {slot:?}): not in chunk 9001");
            continue;
        };
        let Some(item) = Item::equipment(record) else {
            continue;
        };
        println!(
            "     {slot:?} item {item_id}: {} [{} / {}]",
            item.name().unwrap_or(""),
            item.category().unwrap_or(""),
            item.subcategory().unwrap_or(""),
        );
        for model in item.models() {
            let model_name = model.model.rsplit('/').next().unwrap_or("");
            if model.is_body() {
                if model.gender == 0 && body_model.is_none() {
                    body_model = Some(model.model.clone());
                }
                println!("       body (gender {}) {model_name}", model.gender);
                continue;
            }
            match model.attachment(slot) {
                Some(attachment) => {
                    println!("       attachment slot {attachment} {model_name}");
                    attachments.push((attachment, model.model.clone()));
                }
                None => println!("       model slot {} has no hand in {slot:?}", model.slot),
            }
        }
    }
    // A chest is the whole body; without one the plain male body stands in (SF2-ASSETS-HERO).
    let body_model = body_model.unwrap_or_else(|| LOOK_CLASS_FALLBACK.to_string());
    println!("   body {body_model}");

    // Load every piece first: a hero body's own skeleton node is empty (its 90 bones live beside
    // it, `[rtsmuseum]`: "each DRS with its own copy ... bones matched by name"), so the pieces
    // share whichever skeleton one of them carries.
    let mut pieces: Vec<(String, Figure)> = Vec::new();
    let body_label = format!("body_{}", body_model.rsplit('/').next().unwrap_or("body"));
    match load_figure(mount, &body_model) {
        Ok(figure) => pieces.push((body_label, figure)),
        Err(error) => println!("   body: {error}"),
    }
    for (slot, model) in &parts {
        match load_figure(mount, model) {
            Ok(figure) => {
                println!("   slot {slot}: {}", model.rsplit('/').next().unwrap_or(""));
                pieces.push((
                    format!("slot{slot}_{}", model.rsplit('/').next().unwrap_or("")),
                    figure,
                ));
            }
            Err(error) => println!("   slot {slot}: {error}"),
        }
    }
    let shared = pieces
        .iter()
        .map(|(_, figure)| figure.skeleton.clone())
        .find(|skeleton| !skeleton.is_empty());

    // The rigid attachments (the knife) resolve against the look's animation set and the shared
    // skeleton; `Assembly` is the rule the unit export uses too.
    let set = load_set(mount, &figure_path);
    let unit = UnitParts {
        id: 0,
        name: format!("hero look {HERO_LOOK}"),
        body: Some(body_model.clone()),
        parts: attachments
            .iter()
            .map(|(slot, model)| PartRef {
                slot: *slot,
                model: model.clone(),
            })
            .collect(),
        effects: Vec::new(),
    };
    let mut assembly = Assembly::resolve(unit, set.as_ref());
    let missing = match &shared {
        Some(skeleton) => assembly.bind_bones(skeleton),
        None => Vec::new(),
    };
    if !missing.is_empty() {
        println!("   missing bones {missing:?}");
    }
    for part in &assembly.parts {
        println!(
            "   attachment slot {} -> bone {:?} model {}",
            part.slot,
            part.bone,
            part.model.rsplit('/').next().unwrap_or("")
        );
    }

    let identity = identity();
    let mut document = Document::new(&format!("hero, look {HERO_LOOK} dressed"));
    let bind_pieces: Vec<Figure> = pieces
        .iter()
        .map(|(_, figure)| with_skeleton(figure, &shared))
        .collect();
    for (index, figure) in bind_pieces.iter().enumerate() {
        let label = pieces[index].0.clone();
        document.add(&Piece {
            label: &label,
            figure,
            matrices: &[],
            mode: Mode::Bind,
            transform: &identity,
        });
    }
    if let Some(skeleton) = &shared {
        let bind = sf2_assets::assemble::bind_matrices(skeleton);
        for part in &assembly.parts {
            let Ok(part_figure) = load_figure(mount, &part.model) else {
                continue;
            };
            let transform = assembly.part_matrix(part, &bind);
            let label = format!(
                "attach{}_{}",
                part.slot,
                part.model.rsplit('/').next().unwrap_or("part")
            );
            document.add(&Piece {
                label: &label,
                figure: &part_figure,
                matrices: &[],
                mode: Mode::Bind,
                transform: &transform,
            });
        }
    }
    write(out, "hero_look066_bind.obj", document.finish());
    println!("   {} skinned pieces written", bind_pieces.len());

    // The hero's idle: the animation figure's own set picks the clip, and every skinned piece is
    // posed with it (each piece carries its own copy of the hero skeleton, `[rtsmuseum]`); a rigid
    // attachment follows its bone's posed world matrix.
    let Some(set) = set else {
        println!("   no animation set for {figure_path}");
        return;
    };
    let Some(clip) = set.default_variant(0).and_then(|variant| {
        let path = variant.path.trim_start_matches("./").replace('/', "\\");
        let bytes = mount.read(&path).ok()?;
        Clip::read(&bytes).ok()
    }) else {
        println!("   no idle clip in {figure_path}.ams");
        return;
    };
    let seconds = clip.duration * 0.4;
    let posed: Vec<Figure> = pieces
        .iter()
        .map(|(_, figure)| with_skeleton(figure, &shared))
        .collect();
    let mut matrices: Vec<Vec<sf2_assets::math::Mat4>> = Vec::new();
    for figure in &posed {
        let pose = figure.pose(Some(&clip), seconds, true);
        matrices.push(figure.skin_matrices(&pose));
    }
    let body_pose = posed[0].pose(Some(&clip), seconds, true);
    let mut document = Document::new(&format!(
        "hero, look {HERO_LOOK} dressed, {seconds:.2} s of {:.2} s",
        clip.duration
    ));
    for (index, figure) in posed.iter().enumerate() {
        let label = pieces[index].0.clone();
        document.add(&Piece {
            label: &label,
            figure,
            matrices: matrices.get(index).map_or(&[], Vec::as_slice),
            mode: Mode::Posed,
            transform: &identity,
        });
    }
    for part in &assembly.parts {
        let Ok(part_figure) = load_figure(mount, &part.model) else {
            continue;
        };
        let transform = assembly.part_matrix(part, &body_pose.bones);
        // The numeric proof for the file: the part's origin must sit on its bone.
        if let Some(bone) = part.bone_index.and_then(|index| body_pose.bones.get(index)) {
            let origin = transform_point(&transform, [0.0; 3]);
            let bone_at = [bone[0][3], bone[1][3], bone[2][3]];
            let gap = ((origin[0] - bone_at[0]).powi(2)
                + (origin[1] - bone_at[1]).powi(2)
                + (origin[2] - bone_at[2]).powi(2))
            .sqrt();
            println!(
                "   attachment slot {} gap in the posed frame {gap:.6}",
                part.slot
            );
        }
        let label = format!(
            "attach{}_{}",
            part.slot,
            part.model.rsplit('/').next().unwrap_or("part")
        );
        document.add(&Piece {
            label: &label,
            figure: &part_figure,
            matrices: &[],
            mode: Mode::Bind,
            transform: &transform,
        });
    }
    write(out, "hero_look066_idle.obj", document.finish());
    println!(
        "   {} posed pieces written (clip {seconds:.2} s)",
        posed.len()
    );
}

/// The starting equipment of the hero with this look and internal name: `(equipment slot, item id)`
/// per entry, in database order (chunk 9049, SF2-DB-HERO).
fn hero_equipment(db: &Database, look: u16, internal: &str) -> Option<Vec<(u16, u32)>> {
    for record in db.records(9049)? {
        let record_look = match record.fields.get(2) {
            Some(Value::U16(value)) => *value,
            _ => continue,
        };
        if record_look != look {
            continue;
        }
        let name = match record.fields.get(6) {
            Some(Value::WStr(value)) => value.as_str(),
            _ => continue,
        };
        if name != internal {
            continue;
        }
        let Some(Value::List(entries)) = record.fields.get(7) else {
            return Some(Vec::new());
        };
        let mut out = Vec::new();
        for entry in entries {
            let slot = match entry.first() {
                Some(Value::U16(value)) => *value,
                _ => continue,
            };
            let id = match entry.get(1) {
                Some(Value::U32(value)) => *value,
                _ => continue,
            };
            out.push((slot, id));
        }
        return Some(out);
    }
    None
}

/// A piece with the shared skeleton when its own is empty.
fn with_skeleton(figure: &Figure, shared: &Option<sf2_assets::Skeleton>) -> Figure {
    if figure.skeleton.is_empty() {
        if let Some(skeleton) = shared {
            if let Some(borrowed) = Figure::new(
                figure.mesh_file.clone(),
                skeleton.clone(),
                figure.skin.clone(),
                figure.geometry.clone(),
            ) {
                return borrowed;
            }
        }
    }
    figure.clone()
}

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

fn unit_parts(db: &Database, id: u32) -> Option<UnitParts> {
    let records = db.records(9006)?;
    for record in records {
        let Value::Group(inner) = record.fields.first()? else {
            continue;
        };
        let unit_id = match inner.first() {
            Some(Value::U32(v)) => *v,
            _ => 0,
        };
        if unit_id != id {
            continue;
        }
        let name = match inner.get(15) {
            Some(Value::Str(s)) => s.clone(),
            _ => String::new(),
        };
        let mut pairs = Vec::new();
        if let Some(Value::List(parts)) = inner.get(20) {
            for part in parts {
                let slot = match part.get(1) {
                    Some(Value::U8(v)) => u16::from(*v),
                    _ => 0,
                };
                if let Some(Value::Str(path)) = part.get(3) {
                    pairs.push((slot, path.clone()));
                }
            }
        }
        return Some(UnitParts::from_parts(unit_id, name, pairs));
    }
    None
}

fn load_figure(mount: &sf2_pak::Mount, model: &str) -> Result<Figure, String> {
    let name = format!("{}.drs", model.replace('/', "\\"));
    let bytes = mount.read(&name).map_err(|e| format!("{name}: {e}"))?;
    if Srrd::is_srrd(&bytes) {
        let srrd = Srrd::parse(&bytes).map_err(|e| format!("{name}: {e}"))?;
        if let Some(figure) = Figure::from_srrd(&srrd) {
            return Ok(figure);
        }
        let meshes = srrd.chunks().iter().find_map(|chunk| match &chunk.payload {
            sf2_assets::srrd::ChunkPayload::MeshFile(mesh_file) => Some(mesh_file.clone()),
            _ => None,
        });
        return meshes
            .and_then(rigid)
            .ok_or_else(|| format!("{name}: no mesh"));
    }
    let drs = Drs::parse(&bytes).map_err(|e| format!("{name}: {e}"))?;
    if let Some(figure) = Figure::from_drs(&drs) {
        return Ok(figure);
    }
    // A rigid part: the meshes without a skeleton still export as one object.
    let meshes = drs.nodes().iter().find_map(|node| match &node.payload {
        Payload::MeshFile(mesh_file) => Some(mesh_file.clone()),
        _ => None,
    });
    meshes
        .and_then(rigid)
        .ok_or_else(|| format!("{name}: no mesh"))
}

/// A rigid model (a weapon or a shield) as a figure without bones: its skin lookup is empty, so
/// every vertex keeps its stored position.
fn rigid(meshes: sf2_assets::mesh::MeshFile) -> Option<Figure> {
    Figure::new(
        meshes,
        sf2_assets::Skeleton {
            magic: sf2_assets::skeleton::SKELETON_MAGIC,
            version: 2,
            poses: Vec::new(),
            bones: Vec::new(),
            tail: Vec::new(),
        },
        sf2_assets::Skin {
            version: 1,
            vertices: Vec::new(),
        },
        sf2_assets::Geometry {
            version: 1,
            indices: Vec::new(),
            vertices: Vec::new(),
        },
    )
}

fn load_set(mount: &sf2_pak::Mount, model: &str) -> Option<AnimSet> {
    let name = format!("{}.ams", model.replace('/', "\\"));
    let bytes = mount.read(&name).ok()?;
    Some(AnimSet::parse(&bytes))
}

fn write(dir: &Path, name: &str, text: &str) {
    let path = dir.join(name);
    std::fs::write(&path, text).expect("write");
    println!("   {} ({})", path.display(), text.len());
}

fn mount(install: &Path) -> sf2_pak::Mount {
    let mut mount = sf2_pak::Mount::new();
    for dir in ["base/pak", "addon1/pak", "addon2/pak", "pak"] {
        let path = install.join(dir);
        if path.is_dir() {
            mount
                .mount_dir(&path)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        }
    }
    mount.mount_loose(install);
    mount
}
