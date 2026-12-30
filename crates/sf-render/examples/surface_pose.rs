// SPDX-License-Identifier: GPL-3.0-or-later
//! Figures in motion for the offline surface check (FACE-02-71, lane headmesh194): the mesh with
//! its skin and the bone matrices of real clips, for the shipped mesh, the HD model and a candidate
//! surface, with the cloth each of them gets. A tool, not a gate.
//!
//! `surface_pose list <part of a mesh name>...` names the units that wear a mesh.
//! `surface_pose cloth` counts every unit's cloth particles: shipped mesh, today's HD model.
//! `surface_pose <out> <new|-> <label>=<unit id or mesh name>...` writes `<out>/<label>_<file|today|new>.json/.bin`.
//! `new` holds `<stem>.bin` surfaces (`target/hm`'s `motion.py` writes them); they become HD models
//! in `<new>/gamedata`, so the engine's own loading, cloth and skinning read them.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_assets::gltf::{HdBone, HdMesh, HdSkin, HdSubMesh, HdVertex};
use sf_assets::GamedataDir;
use sf_render::figure_anim::ClipKind;
use sf_render::figure_model::RestPose;
use sf_render::{Art, FigureModel, Recipe};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

const CLIPS: [ClipKind; 9] = [
    ClipKind::Idle,
    ClipKind::Walk,
    ClipKind::Run,
    ClipKind::Attack,
    ClipKind::Cast,
    ClipKind::Resolve,
    ClipKind::Hit,
    ClipKind::Special(1),
    ClipKind::Die,
];
/// Pictures of a clip, evenly over its length.
const STEPS: usize = 12;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let install = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").expect("install"));
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    if args[0] == "list" {
        for unit in 0..4000u16 {
            let Some(r) = art.recipe(unit) else { continue };
            if args[1..]
                .iter()
                .any(|a| r.meshes.iter().any(|m| m.contains(a.as_str())))
            {
                let held: Vec<&str> = r.attachments.iter().map(|a| a.mesh.as_str()).collect();
                println!(
                    "{unit}: {} [{}] {}",
                    r.meshes.join("+"),
                    r.animset,
                    held.join(" ")
                );
            }
        }
        return;
    }
    if args[0] == "cloth" {
        sf_render::hd_models::set_gamedata_dir(GamedataDir::resolve_shard().expect("game folder"));
        sf_render::cloth::set_enabled(true);
        let mut seen = std::collections::BTreeSet::new();
        for unit in 0..4000u16 {
            let Some(r) = art.recipe(unit) else { continue };
            if seen.insert(r.meshes.clone()) {
                println!("{unit} {} {:?}", r.meshes.join("+"), counts(&art, &r));
            }
        }
        return;
    }
    let (out, new) = (PathBuf::from(&args[0]), PathBuf::from(&args[1]));
    std::fs::create_dir_all(&out).unwrap();
    let today = GamedataDir::resolve_shard().expect("game folder");
    art.set_curated_textures(Some(today.clone()));
    sf_render::cloth::set_enabled(true);
    let candidate = GamedataDir::at(new.join("gamedata"));
    for job in &args[2..] {
        let (label, unit) = job.split_once('=').expect("label=unit");
        let recipe = match unit.parse() {
            Ok(id) => art.recipe(id).expect("a figure"),
            Err(_) => alone(&art, unit),
        };
        let mut stems = recipe.meshes.clone();
        stems.extend(recipe.attachments.iter().map(|a| a.mesh.clone()));
        for variant in ["file", "today", "new"] {
            if variant == "new" {
                if args[1] == "-" {
                    continue;
                }
                candidates(&new, &today, &candidate, &stems);
            }
            sf_render::hd_models::set_hd_models(variant != "file");
            let dir = if variant == "new" { &candidate } else { &today };
            sf_render::hd_models::set_gamedata_dir(dir.clone());
            let model = FigureModel::load(&art, &recipe).unwrap();
            dump(&out, label, variant, &model, &stems);
        }
    }
}

/// A mesh alone on the hero's rig (the unit of its sex whose clips it takes), without items.
fn alone(art: &Art, stem: &str) -> Recipe {
    let mut recipe = art
        .recipe(if stem.contains("female") { 1005 } else { 966 })
        .expect("a hero");
    recipe.meshes = vec![stem.to_string()];
    recipe.attachments.clear();
    recipe.carry.clear();
    recipe
}

/// The particles of a recipe's cloth with the shipped mesh and with today's HD model.
fn counts(art: &Art, recipe: &Recipe) -> [Option<usize>; 2] {
    [false, true].map(|hd| {
        sf_render::hd_models::set_hd_models(hd);
        let model = FigureModel::load(art, recipe).ok()?;
        model.cloth_source().map(|c| c.counts().0)
    })
}

/// The candidate surfaces as HD models; what has none keeps today's.
fn candidates(new: &Path, today: &GamedataDir, to: &GamedataDir, stems: &[String]) {
    let folder = to.root().join("models_hd");
    std::fs::create_dir_all(&folder).unwrap();
    let corpus = PathBuf::from(std::env::var_os("SPELLFORCE_CORPUS").expect("corpus"));
    for stem in stems {
        let stem = stem.to_ascii_lowercase();
        if let Ok(raw) = std::fs::read(new.join(format!("{stem}.bin"))) {
            let read = |p: String| std::fs::read(corpus.join(p)).unwrap();
            let msb =
                sf_assets::MsbDocument::parse(&read(format!("skinning/b20/{stem}.msb"))).unwrap();
            let bor =
                sf_assets::BorDocument::parse(&read(format!("animation/{stem}.bor"))).unwrap();
            let mut mesh = surface(&raw);
            mesh.bounds = msb.bounding_box;
            mesh.bones = bor
                .bones()
                .into_iter()
                .map(|b| HdBone { name: b.name })
                .collect();
            for (sm, from) in mesh.submeshes.iter_mut().zip(&msb.submeshes) {
                sm.texture = from.material_texture_name();
            }
            std::fs::write(
                folder.join(format!("{stem}.glb")),
                sf_assets::gltf::write_glb(&mesh),
            )
            .unwrap();
            continue;
        }
        for end in [sf_render::cooked_mesh::EXTENSION, "glb"] {
            if let Some(raw) = today.sources().read(&format!("models_hd/{stem}.{end}")) {
                std::fs::write(folder.join(format!("{stem}.{end}")), raw).unwrap();
            }
        }
    }
}

/// `u32` submeshes; each: `u32` vertices, `u32` triangles, per vertex 12 `f32` (place, normal, uv,
/// weights) and 4 `u8` bones, then the `u32` corners.
fn surface(raw: &[u8]) -> HdMesh {
    let mut at = 0;
    let mut word = || {
        at += 4;
        <[u8; 4]>::try_from(&raw[at - 4..at]).unwrap()
    };
    let submeshes = (0..u32::from_le_bytes(word()))
        .map(|_| {
            let (n, t) = (u32::from_le_bytes(word()), u32::from_le_bytes(word()));
            let (mut vertices, mut skin) = (Vec::new(), Vec::new());
            for _ in 0..n {
                let f: [f32; 12] = std::array::from_fn(|_| f32::from_le_bytes(word()));
                vertices.push(HdVertex {
                    position: [f[0], f[1], f[2]],
                    normal: [f[3], f[4], f[5]],
                    uv: [f[6], f[7]],
                });
                skin.push(HdSkin {
                    bone: word(),
                    weight: [f[8], f[9], f[10], f[11]],
                });
            }
            HdSubMesh {
                vertices,
                indices: (0..t * 3).map(|_| u32::from_le_bytes(word())).collect(),
                texture: None,
                skin: Some(skin),
                file: None,
            }
        })
        .collect();
    HdMesh {
        submeshes,
        bones: Vec::new(),
        bounds: ([0.0; 3], [0.0; 3]),
    }
}

/// The mesh, then per clip and step the palette; and one pose skinned by the engine to check with.
fn dump(out: &Path, label: &str, variant: &str, model: &FigureModel, stems: &[String]) {
    let floats = |raw: &mut Vec<u8>, f: &[f32]| f.iter().for_each(|x| raw.extend(x.to_le_bytes()));
    let mut raw = Vec::new();
    let pose = |kind, at| {
        model
            .skin_pose(Some((kind, at)), None, 0.0, None, RestPose::default())
            .expect("a pose")
    };
    let first = pose(ClipKind::Idle, 0.0);
    for (v, m) in first.source.vertices().iter().zip(&model.mesh.vertices) {
        floats(&mut raw, &v.position);
        floats(&mut raw, &v.normal);
        floats(&mut raw, &m.uv);
        floats(&mut raw, &v.weights.map(|w| w * v.inv_total));
        v.bones.iter().for_each(|b| raw.extend(b.to_le_bytes()));
    }
    model
        .mesh
        .indices
        .iter()
        .for_each(|i| raw.extend(i.to_le_bytes()));
    let (mut clips, mut poses) = (String::new(), 0);
    for kind in CLIPS {
        let long = match model.clip(kind) {
            Some((k, _)) if k == kind => model.clip_duration(kind).unwrap_or(0.0),
            _ => continue,
        };
        for step in 0..STEPS {
            let at = long * step as f32 / (STEPS - 1) as f32 * 0.999;
            for m in &pose(kind, at).palette {
                m.0.iter().for_each(|c| floats(&mut raw, c));
            }
            write!(
                clips,
                "{}[\"{kind:?}\", {at}]",
                if poses > 0 { ", " } else { "" }
            )
            .unwrap();
            poses += 1;
        }
    }
    let last = pose(ClipKind::Walk, 0.3);
    last.palette
        .iter()
        .for_each(|m| m.0.iter().for_each(|c| floats(&mut raw, c)));
    last.cpu_vertices()
        .iter()
        .for_each(|v| floats(&mut raw, &v.position));
    let parts: Vec<String> = model
        .part_vertex_ranges()
        .iter()
        .zip(&last.parts)
        .zip(stems)
        .map(|((r, p), s)| {
            format!(
                "[\"{s}\", {}, {}, {}, {}, {}]",
                r.start, r.end, p.palette, p.bones, p.mode
            )
        })
        .collect();
    let subs: Vec<String> = model
        .mesh
        .submeshes
        .iter()
        .map(|s| {
            let m = &model.materials[s.material];
            let t = m.texture.map_or(-1, |t| t as i64);
            format!(
                "[{}, {}, {t}, {}]",
                s.first_index,
                s.index_count,
                m.blend.alpha_tested()
            )
        })
        .collect();
    for (i, t) in model.textures.iter().enumerate() {
        if let Ok(texels) = t.texels() {
            let mut b = Vec::new();
            b.extend(t.width.to_le_bytes());
            b.extend(t.height.to_le_bytes());
            b.extend(texels.iter());
            std::fs::write(out.join(format!("{label}_t{i}.rgba")), b).unwrap();
        }
    }
    let cloth = model.cloth_source().map(|c| c.counts());
    println!("{label} {variant}: {} vertices, {} triangles, cloth (particles, links, vertices, capsules) {cloth:?}",
        model.mesh.vertices.len(), model.mesh.indices.len() / 3);
    let text = format!(
        "{{\"vertices\": {}, \"indices\": {}, \"palette\": {}, \"poses\": [{clips}], \"parts\": [{}], \"subs\": [{}]}}",
        model.mesh.vertices.len(),
        model.mesh.indices.len(),
        last.palette.len(),
        parts.join(", "),
        subs.join(", ")
    );
    std::fs::write(out.join(format!("{label}_{variant}.json")), text).unwrap();
    std::fs::write(out.join(format!("{label}_{variant}.bin")), raw).unwrap();
}
