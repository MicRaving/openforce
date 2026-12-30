// SPDX-License-Identifier: GPL-3.0-or-later
//! Feet review (TRACES-01-10, feet236 step 1): the foot of one representative mesh per walking
//! kind, alone, with its real texture (HD model and HD textures when the game folder holds
//! them), evenly lit, seen from above-front and from the side, 300 x 300 each; plus a manifest
//! line per foot (mesh, unit, race, length and width in cm).
//!
//!     feet_review OUT_DIR [--hd GAMEDATA_DIR]
//!
//! A tool, not a gate; reads SPELLFORCE_INSTALL, SPELLFORCE_CORPUS.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use sf_render::figure_model::BoneLookup;
use sf_render::gpu::{Frame, GpuContext, GpuRenderer};
use sf_render::math::{Mat4, Vec3};
use sf_render::scene::{Mesh, Node, NodeKind, Scene, SubMeshRange, Vertex};
use sf_render::{Art, Camera, FigureModel, HeroLook};

/// One representative figure of a walking kind: slug, unit id, an equipment item worn in the legs
/// slot (the hero only; 0 = none), and a note for the manifest.
struct Case {
    slug: &'static str,
    kind: &'static str,
    unit: u16,
    legs: u16,
    limb: [&'static str; 2],
}

const CASES: &[Case] = &[
    Case {
        slug: "goblin",
        kind: "goblin",
        unit: 783,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "orc",
        kind: "orc",
        unit: 390,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "troll",
        kind: "troll",
        unit: 449,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "ogre",
        kind: "ogre",
        unit: 190,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "giant",
        kind: "giant",
        unit: 129,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "skeleton",
        kind: "skeleton",
        unit: 605,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "zombie",
        kind: "zombie",
        unit: 227,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "minotaur",
        kind: "minotaur",
        unit: 269,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "ghoul",
        kind: "undead (ghoul)",
        unit: 164,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "spectre",
        kind: "undead (spectre)",
        unit: 153,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "wraith",
        kind: "undead (wraith)",
        unit: 160,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "mummy",
        kind: "undead (mummy)",
        unit: 2087,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "goblin_undead",
        kind: "undead goblin",
        unit: 161,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "saurian",
        kind: "saurian (undead)",
        unit: 2662,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "reptileman",
        kind: "reptile man",
        unit: 2079,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "gargoyle",
        kind: "gargoyle",
        unit: 326,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "demon",
        kind: "demon",
        unit: 178,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "dwarf",
        kind: "dwarf",
        unit: 400,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "elf",
        kind: "elf",
        unit: 454,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "darkelf",
        kind: "dark elf",
        unit: 1242,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "soldier",
        kind: "human soldier",
        unit: 475,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "hero_bare",
        kind: "hero, bare",
        unit: 0,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "hero_boots",
        kind: "hero, boots (legs item 533)",
        unit: 0,
        legs: 533,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "wolf",
        kind: "wolf",
        unit: 349,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "wolf_front",
        kind: "wolf front paw (L Hand)",
        unit: 349,
        legs: 0,
        limb: ["L Hand", ""],
    },
    Case {
        slug: "bear",
        kind: "bear",
        unit: 344,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "deer",
        kind: "deer",
        unit: 354,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "cow",
        kind: "cow",
        unit: 356,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "lizard",
        kind: "lizard (small dragon)",
        unit: 1857,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "spider",
        kind: "spider",
        unit: 202,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "rabbit",
        kind: "rabbit",
        unit: 343,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "wildboar",
        kind: "wild boar",
        unit: 348,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "swine",
        kind: "swine",
        unit: 1045,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "buffalo",
        kind: "buffalo",
        unit: 352,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "sabretooth",
        kind: "sabretooth",
        unit: 1354,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "toad",
        kind: "toad",
        unit: 1496,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "ape",
        kind: "monkey (giant ape)",
        unit: 2611,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "manticore",
        kind: "manticore",
        unit: 197,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "griffon",
        kind: "griffon",
        unit: 1388,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "basilisk",
        kind: "basilisk",
        unit: 319,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "beetle",
        kind: "giant rock beetle",
        unit: 211,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "werewolf",
        kind: "werewolf",
        unit: 1639,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "beastman",
        kind: "beastman",
        unit: 215,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "medusa",
        kind: "medusa",
        unit: 126,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "titan_orc",
        kind: "orc titan",
        unit: 1047,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "titan_troll",
        kind: "troll titan",
        unit: 1098,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "titan_human",
        kind: "human titan",
        unit: 1099,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "titan_dwarf",
        kind: "dwarf titan",
        unit: 1100,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "titan_darkelf",
        kind: "darkelf titan",
        unit: 1101,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "titan_elf",
        kind: "elf titan",
        unit: 1079,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "succubus",
        kind: "succubus",
        unit: 337,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "golem_stone",
        kind: "stone golem",
        unit: 123,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "elemental_air",
        kind: "air elemental",
        unit: 588,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "elemental_earth",
        kind: "earth elemental",
        unit: 589,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "elemental_fire",
        kind: "fire elemental",
        unit: 590,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "elemental_ice",
        kind: "ice elemental",
        unit: 807,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "swarm_bat",
        kind: "vampire swarm bat (race 221)",
        unit: 2989,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
    Case {
        slug: "darkelf_swarm_bat",
        kind: "dark elf swarm bat body",
        unit: 2220,
        legs: 0,
        limb: ["L Foot", "L Toe0"],
    },
];

const TILE: u32 = 300;

fn write_png(path: &Path, frame: &Frame) {
    let file = std::fs::File::create(path).expect("create tile");
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), frame.width, frame.height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .and_then(|mut w| w.write_image_data(&frame.rgba8))
        .expect("write tile");
}

/// One tile: the foot mesh oriented by `dir` (renderer space, from the centre to the eye).
fn render_with(context: &GpuContext, scene: &mut Scene, dir: Vec3, out: &Path) -> Frame {
    // Bounds of the foot node's mesh (renderer space).
    let mut lo = Vec3::new(f32::MAX, f32::MAX, f32::MAX);
    let mut hi = Vec3::new(f32::MIN, f32::MIN, f32::MIN);
    for v in &scene.meshes[0].vertices {
        let p = Vec3::from_array(v.position);
        lo = Vec3::new(lo.x.min(p.x), lo.y.min(p.y), lo.z.min(p.z));
        hi = Vec3::new(hi.x.max(p.x), hi.y.max(p.y), hi.z.max(p.z));
    }
    let centre = (lo + hi).scale(0.5);
    let radius = scene.meshes[0]
        .vertices
        .iter()
        .map(|v| (Vec3::from_array(v.position) - centre).length())
        .fold(0.05f32, f32::max);
    let fov = 28.0f32;
    let dist = radius / (fov.to_radians() * 0.5).sin() * 1.02;
    let dir = dir.normalize_or(Vec3::Y);
    let eye = centre + dir.scale(dist);
    let mut camera = Camera::look_at(eye, centre, Vec3::Y).with_clip(dist * 0.02, dist * 4.0);
    camera.fov_y_degrees = fov;
    scene.camera = sf_render::CameraSpec::named("foot", camera);
    // Even light from the camera's side and above, no shadows.
    let sun = (dir + Vec3::new(-0.25, 0.45, 0.0)).normalize_or(Vec3::Y);
    let mut light = sf_render::SceneLight::neutral();
    light.sun_dir = sun.to_array();
    light.ambient = [0.72; 3];
    light.directed = [0.38; 3];
    light.shadows = false;
    scene.light = Some(light);
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    // A fresh renderer per tile, drawn twice: the first frame settles its state.
    let r = GpuRenderer::new(context, scene, format).unwrap();
    let _ = r
        .render_offscreen(&context.device, &context.queue, scene, TILE, TILE, format)
        .unwrap();
    let frame = r
        .render_offscreen(&context.device, &context.queue, scene, TILE, TILE, format)
        .unwrap();
    write_png(out, &frame);
    frame
}

fn main() {
    let mut args = std::env::args().skip(1);
    let outdir = PathBuf::from(
        args.next()
            .unwrap_or_else(|| "target/review/feet236/tiles".into()),
    );
    let mut hd_dir = None;
    while let Some(arg) = args.next() {
        if arg == "--hd" {
            hd_dir = args.next().map(PathBuf::from);
        }
    }
    std::fs::create_dir_all(&outdir).unwrap();
    let install =
        PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").expect("SPELLFORCE_INSTALL"));
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    let mut hd_textures = false;
    if let Some(dir) = hd_dir.clone() {
        let gamedata = sf_assets::GamedataDir::at(dir);
        art.set_curated_textures(Some(gamedata.clone()));
        art.set_hd_textures(true);
        sf_render::hd_models::set_gamedata_dir(gamedata);
        sf_render::hd_models::set_hd_models(true);
        hd_textures = true;
    }
    // Race number (creature Race = low byte of racevalues CreoID) -> the 2022 name.
    let mut race_name: BTreeMap<u8, String> = BTreeMap::new();
    if let Some(t) = db.table(2022) {
        for r in t.iter() {
            let key = r.u8("CreoID").unwrap_or(0);
            let sid = r.u16("StringID").unwrap_or(0);
            let name = db
                .text(sid, 1)
                .or_else(|| db.text(sid, 0))
                .unwrap_or_default();
            race_name.insert(key, name);
        }
    }
    // Creature table: unit's CreoID -> (race, scaling).
    let mut creos: BTreeMap<u16, (u8, u16)> = BTreeMap::new();
    if let Some(t) = db.table(2005) {
        for r in t.iter() {
            creos.insert(
                r.u16("CreoID").unwrap_or(0),
                (r.u8("Race").unwrap_or(0), r.u16("Scaling").unwrap_or(0)),
            );
        }
    }
    let mut unit_row: BTreeMap<u16, (u16, String, u16, String, String)> = BTreeMap::new();
    if let Some(t) = db.table(2024) {
        for r in t.iter() {
            let u = r.u16("UnitID").unwrap_or(0);
            let sid = r.u16("StringID").unwrap_or(0);
            let name = db
                .text(sid, 1)
                .or_else(|| db.text(sid, 0))
                .unwrap_or_default();
            let creo = r.u16("CreoID").unwrap_or(0);
            let desc = r.string("Description").unwrap_or_default();
            unit_row.insert(u, (creo, name, sid, desc, String::new()));
        }
    }
    let _ = unit_row.len();
    // Which race numbers wear each body mesh file (units of the table).
    let mut mesh_races: BTreeMap<String, BTreeSet<u8>> = BTreeMap::new();
    let mut mesh_units: BTreeMap<String, Vec<u16>> = BTreeMap::new();
    if let Some(t) = db.table(2024) {
        for r in t.iter() {
            let u = r.u16("UnitID").unwrap_or(0);
            let creo = r.u16("CreoID").unwrap_or(0);
            let Some(&(race, _)) = creos.get(&creo) else {
                continue;
            };
            let recipe = art.dress(
                &sf_game::Figure {
                    unit_id: u,
                    ..Default::default()
                },
                HeroLook::default(),
            );
            let Some(rec) = recipe else { continue };
            for mesh in &rec.meshes {
                if mesh.starts_with("figure_") {
                    mesh_races.entry(mesh.clone()).or_default().insert(race);
                    mesh_units.entry(mesh.clone()).or_default().push(u);
                }
            }
        }
    }
    let context = GpuContext::create().unwrap().expect("a wgpu adapter");
    let mut manifest = String::new();
    manifest.push_str("slug\tkind\tunit\tunit_name\trace\trace_name\tcreo\tscaling\tmesh_stems\tlimb\tlength_cm\twidth_cm\tvertices\ttriangles\thd_mesh\thd_textures\tother_races_same_mesh\tweight\n");
    for case in CASES {
        let mut figure = sf_game::Figure {
            unit_id: case.unit,
            ..Default::default()
        };
        if case.legs != 0 {
            figure.equipment[5] = case.legs;
        }
        let recipe = art
            .dress(&figure, HeroLook::default())
            .unwrap_or_else(|| panic!("{}: no recipe", case.slug));
        let before_hd = sf_render::hd_models::hd_models_loaded();
        let model =
            FigureModel::load(&art, &recipe).unwrap_or_else(|e| panic!("{}: {e}", case.slug));
        let hd_mesh = sf_render::hd_models::hd_models_loaded() > before_hd;
        let lookups: Vec<BoneLookup<'_>> = case
            .limb
            .iter()
            .filter(|n| !n.is_empty())
            .map(|n| BoneLookup::Name(n))
            .collect();
        let mut share_used = 0.5f32;
        let mut ids: Vec<u32> = Vec::new();
        for share in [0.5f32, 0.35, 0.25, 0.15] {
            ids = model.bind_limb_vertex_ids(&lookups, share);
            if !ids.is_empty() {
                share_used = share;
                break;
            }
        }
        let mut how = format!("lookup {share_used:.2}");
        if ids.is_empty() {
            // No bone carries the foot's name (the saurian's and the spider's skeletons have
            // generic bone names, the spectre's legs end at the calf): the lowest bones of one
            // side of the bind mesh, within 6 % of the mesh height above its floor and within a
            // twelfth of the height of the lowest of them, with every vertex they carry.
            let all = &model.mesh.vertices;
            let zmin = all.iter().map(|v| v.position[2]).fold(f32::MAX, f32::min);
            let zmax = all.iter().map(|v| v.position[2]).fold(f32::MIN, f32::max);
            let h = (zmax - zmin).max(1e-3);
            let mut by_bone: BTreeMap<String, Vec<u32>> = BTreeMap::new();
            for (id, bone) in model.bind_vertex_bones() {
                by_bone.entry(bone).or_default().push(id);
            }
            let mut info: Vec<(String, f32, [f32; 2], Vec<u32>)> = Vec::new();
            for (bone, ids) in by_bone {
                let mut low = f32::MAX;
                let mut mean = [0.0f32; 2];
                for id in &ids {
                    let p = all[*id as usize].position;
                    low = low.min(p[2]);
                    mean[0] += p[0];
                    mean[1] += p[1];
                }
                let n = ids.len().max(1) as f32;
                info.push((bone, low, [mean[0] / n, mean[1] / n], ids));
            }
            let floor = info.iter().map(|b| b.1).fold(f32::MAX, f32::min);
            let mut pick: Option<(String, [f32; 2])> = None;
            for (bone, low, mean, _) in &info {
                if *low <= floor + 0.06 * h
                    && mean[0] > 0.0
                    && pick.as_ref().is_none_or(|(_, m)| mean[1] > m[1])
                {
                    pick = Some((bone.clone(), *mean));
                }
            }
            if let Some((_, m0)) = pick {
                let bones: Vec<String> = info
                    .iter()
                    .filter(|(_, low, mean, _)| {
                        *low <= floor + 0.06 * h
                            && mean[0] > 0.0
                            && (mean[0] - m0[0]).hypot(mean[1] - m0[1]) <= 0.12 * h
                    })
                    .map(|(bone, _, _, _)| bone.clone())
                    .collect();
                for (bone, _, _, vids) in &info {
                    if bones.contains(bone) {
                        ids.extend(vids.iter().copied());
                    }
                }
            }
            how = "geometry (lowest bones, no foot bone name)".into();
            eprintln!(
                "{}: no named foot bone at any weight; lowest side bones -> {} vertices",
                case.slug,
                ids.len()
            );
        }
        if ids.is_empty() {
            eprintln!("{}: no foot; skipped", case.slug);
            continue;
        }
        // The limb's bind mesh in renderer space (x, z up -> y up), times the model's scale.
        let scale = model.scale();
        let mut remap: BTreeMap<u32, u32> = BTreeMap::new();
        for id in &ids {
            remap.insert(*id, remap.len() as u32);
        }
        let mut vertices = Vec::new();
        let (mut xmin, mut xmax, mut ymin, mut ymax) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
        for id in &ids {
            let v = &model.mesh.vertices[*id as usize];
            let p = v.position;
            xmin = xmin.min(p[0]);
            xmax = xmax.max(p[0]);
            ymin = ymin.min(p[1]);
            ymax = ymax.max(p[1]);
            vertices.push(Vertex {
                position: [p[0] * scale, p[2] * scale, p[1] * scale],
                normal: [v.normal[0], v.normal[2], v.normal[1]],
                uv: v.uv,
            });
        }
        let length_cm = (ymax - ymin) * scale * 100.0;
        let width_cm = (xmax - xmin) * scale * 100.0;
        let mut indices: Vec<u32> = Vec::new();
        let mut submeshes: Vec<SubMeshRange> = Vec::new();
        for sub in &model.mesh.submeshes {
            let first = indices.len();
            let range = sub.first_index..sub.first_index + sub.index_count;
            for tri in model.mesh.indices[range].as_chunks::<3>().0 {
                let (Some(a), Some(b), Some(c)) =
                    (remap.get(&tri[0]), remap.get(&tri[1]), remap.get(&tri[2]))
                else {
                    continue;
                };
                indices.extend_from_slice(&[*a, *b, *c]);
            }
            let count = indices.len() - first;
            if count > 0 {
                submeshes.push(SubMeshRange {
                    first_index: first,
                    index_count: count,
                    material: sub.material,
                });
            }
        }
        let mesh = Mesh {
            name: format!("{} foot", case.slug),
            vertices,
            indices: indices.clone(),
            submeshes,
            skin: None,
        };
        let mut scene = Scene::empty();
        scene.meshes.push(std::sync::Arc::new(mesh));
        scene.materials = model.materials.clone();
        scene.textures = model.textures.clone();
        scene.nodes.push(Node {
            mesh: 0,
            transform: Mat4::IDENTITY,
            kind: NodeKind::Object,
            label: format!("{} foot", case.slug),
            skinned: false,
        });
        for (view, dir) in [
            ("above", Vec3::new(0.22, 0.80, 0.56)),
            ("side", Vec3::new(0.97, 0.20, 0.08)),
        ] {
            let out = outdir.join(format!("{}_{}.png", case.slug, view));
            let _ = render_with(&context, &mut scene, dir, &out);
        }
        let (creo, name, _, _, _) = unit_row.get(&case.unit).cloned().unwrap_or((
            0,
            if case.unit == 0 {
                "Hero (avatar)".into()
            } else {
                String::new()
            },
            0,
            String::new(),
            String::new(),
        ));
        let (race, scaling) = if case.unit == 0 {
            (0u8, 100u16)
        } else {
            creos.get(&creo).copied().unwrap_or((255, 0))
        };
        let rname = race_name.get(&race).cloned().unwrap_or_default();
        // Other race numbers that wear the body mesh (first figure mesh of the recipe).
        let body = recipe
            .meshes
            .iter()
            .find(|m| m.starts_with("figure_"))
            .cloned()
            .unwrap_or_default();
        let others: Vec<String> = mesh_races
            .get(&body)
            .map(|set| {
                set.iter()
                    .map(|r| format!("{r} {}", race_name.get(r).map(String::as_str).unwrap_or("")))
                    .collect()
            })
            .unwrap_or_default();
        let unitcount = mesh_units.get(&body).map_or(0, Vec::len);
        manifest.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{:.1}\t{:.1}\t{}\t{}\t{}\t{}\t{} ({} units)\t{}\n",
            case.slug,
            case.kind,
            case.unit,
            name,
            race,
            rname,
            creo,
            scaling,
            recipe.meshes.join("+"),
            case.limb
                .iter()
                .filter(|s| !s.is_empty())
                .cloned()
                .collect::<Vec<_>>()
                .join("+"),
            length_cm,
            width_cm,
            ids.len(),
            indices.len() / 3,
            hd_mesh,
            hd_textures,
            others.join(", "),
            unitcount,
            how,
        ));
        println!(
            "{}: {} verts, {} tris, {:.1} x {:.1} cm, hd mesh {hd_mesh}",
            case.slug,
            ids.len(),
            indices.len() / 3,
            length_cm,
            width_cm
        );
    }
    let _ = TILE;
    std::fs::write(outdir.join("manifest.tsv"), manifest).unwrap();
    println!("wrote {}", outdir.join("manifest.tsv").display());
}
