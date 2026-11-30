// SPDX-License-Identifier: GPL-3.0-or-later
//! Audit of the figures a map builds (M-A L4): for each model figure, the dressing, the clips
//! that shipped, and whether the idle clip really moves the vertices.
//!
//! `figure_audit [map]` with `SPELLFORCE_INSTALL` and `SPELLFORCE_CORPUS` set. A tool, not a gate.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::footprint::FootprintCatalog;
use sf_game::{JobTable, MapGrid, World};
use sf_render::{build_live_scene_with, Art, ClipKind, HeroLook, LiveArt};
use std::path::PathBuf;

fn env_path(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(name).expect(name))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let install = env_path("SPELLFORCE_INSTALL");
    let corpus = env_path("SPELLFORCE_CORPUS");
    let map_path = args
        .first()
        .map(PathBuf::from)
        .unwrap_or_else(|| corpus.join("map/campaign/000_Greyfell.map"));
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    let doc = sf_map::MapDocument::load(&map_path).unwrap();
    let footprints = FootprintCatalog::from_database(&db);
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).unwrap();
    let mut world = World::new(grid, JobTable::from_millis(&[]));
    let units = sf_game::units::UnitCatalog::from_database(&db);
    world.populate_from_map(&doc, &units);
    // PAKFILE=texture/x.dds: which paks carry a file, and its size and DDS flags in each.
    if let Ok(name) = std::env::var("PAKFILE") {
        let mut paks: Vec<_> = std::fs::read_dir(install.join("pak"))
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "pak"))
            .collect();
        paks.sort();
        for pak in paks {
            let mut vfs = sf_io::vfs::Vfs::new();
            if vfs.add_pak("", &pak).is_err() {
                continue;
            }
            if let Ok(bytes) = vfs.read_virtual(&name) {
                if let Some(dir) = std::env::var_os("DUMPDIR") {
                    let leaf = name.rsplit('/').next().unwrap_or("file");
                    let target = PathBuf::from(dir).join(format!(
                        "{}_{leaf}",
                        pak.file_stem().unwrap().to_string_lossy()
                    ));
                    std::fs::write(target, &bytes).unwrap();
                }
                let word = |o: usize| {
                    bytes
                        .get(o..o + 4)
                        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                };
                if name.ends_with(".msb") {
                    if let Ok(doc) = sf_assets::MsbDocument::parse(&bytes) {
                        let sum: f64 = doc
                            .submeshes
                            .iter()
                            .flat_map(|s| s.vertices.iter())
                            .map(|v| f64::from(v.uv[0]) + 3.0 * f64::from(v.uv[1]))
                            .sum();
                        let first = doc.submeshes.first().and_then(|s| s.vertices.first());
                        println!(
                            "  msb {} verts {} uv-sum {sum:.3} first {:?}",
                            pak.file_name().unwrap().to_string_lossy(),
                            doc.vertex_count(),
                            first.map(|v| (v.position, v.uv))
                        );
                    }
                }
                println!(
                    "{}: {} bytes, dds flags {:x?} linear {:x?}",
                    pak.file_name().unwrap().to_string_lossy(),
                    bytes.len(),
                    word(8),
                    word(20)
                );
            }
        }
    }
    // MESHES=a,b: the submeshes, materials and texture coordinates of skinned meshes.
    for stem in std::env::var("MESHES")
        .unwrap_or_default()
        .split(',')
        .filter(|s| !s.is_empty())
    {
        let Some(bytes) = art
            .read(&format!("skinning/b20/{stem}.msb"))
            .or_else(|| art.read(&format!("mesh/{stem}.msb")))
        else {
            println!("{stem}: not shipped");
            continue;
        };
        let doc = sf_assets::MsbDocument::parse(&bytes).unwrap();
        println!(
            "{stem}: {} vertices, {} submeshes",
            doc.vertex_count(),
            doc.submesh_count()
        );
        for (i, sm) in doc.submeshes.iter().enumerate() {
            let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
            for v in &sm.vertices {
                for k in 0..2 {
                    lo[k] = lo[k].min(v.uv[k]);
                    hi[k] = hi[k].max(v.uv[k]);
                }
            }
            println!(
                "  sub {i}: {} verts {} tris, material {:?} texture {:?} second {:?} uv {lo:?}..{hi:?}",
                sm.vertex_count(),
                sm.triangle_count(),
                sm.material_name(),
                sm.material_texture_name(),
                sm.material_second_texture_name()
            );
        }
    }
    // HEADBOX=1: where every hero head lands on the naked hero body, bind pose and idle pose.
    if std::env::var_os("HEADBOX").is_some() {
        for sex in ["male", "female"] {
            for id in 1..=32u16 {
                let look = HeroLook {
                    head: id,
                    female: sex == "female",
                };
                let avatar = sf_game::Figure {
                    owner: 1,
                    ..sf_game::Figure::default()
                };
                let Some(recipe) = art.dress(&avatar, look) else {
                    continue;
                };
                let Some(head) = recipe.meshes.last().cloned() else {
                    continue;
                };
                let model = sf_render::FigureModel::load(&art, &recipe).unwrap();
                let count = art
                    .read(&format!("skinning/b20/{head}.msb"))
                    .and_then(|b| sf_assets::MsbDocument::parse(&b).ok())
                    .map_or(0, |d| d.vertex_count());
                let bounds = |v: &[sf_render::scene::Vertex]| {
                    let tail = &v[v.len() - count..];
                    let mut lo = [f32::MAX; 3];
                    let mut hi = [f32::MIN; 3];
                    for p in tail {
                        for k in 0..3 {
                            lo[k] = lo[k].min(p.position[k]);
                            hi[k] = hi[k].max(p.position[k]);
                        }
                    }
                    (lo, hi)
                };
                let bind = bounds(&model.pose(None, 0.0, 0.0));
                let idle = bounds(&model.pose(Some(ClipKind::Idle), 0.0, 0.0));
                println!(
                    "head {id} {sex} {head}: {count} verts; bind {:.2?}..{:.2?} idle {:.2?}..{:.2?}",
                    bind.0, bind.1, idle.0, idle.1
                );
            }
        }
    }
    // WEARERS=2577: the units whose equipment rows hold an item.
    for item in std::env::var("WEARERS")
        .unwrap_or_default()
        .split(',')
        .filter_map(|u| u.parse::<u16>().ok())
    {
        let units: Vec<(Option<u16>, Option<u8>)> = db
            .table(2025)
            .map(|t| {
                t.iter()
                    .filter(|r| r.u16("ItemID") == Some(item))
                    .map(|r| (r.u16("UnitID"), r.u8("SlotType")))
                    .collect()
            })
            .unwrap_or_default();
        println!("item {item} is worn by (unit, slot) {units:?}");
    }
    // UNITS=625,2910: the table rows behind a unit's looks.
    for unit in std::env::var("UNITS")
        .unwrap_or_default()
        .split(',')
        .filter_map(|u| u.parse::<u16>().ok())
    {
        let urow = db
            .table(2024)
            .and_then(|t| t.iter().find(|r| r.u16("UnitID") == Some(unit)));
        let creo = urow.as_ref().and_then(|r| r.u16("CreoID"));
        let crow = db
            .table(2005)
            .and_then(|t| t.iter().find(|r| r.u16("CreoID") == creo));
        let items: Vec<(Option<u8>, Option<u16>)> = db
            .table(2025)
            .map(|t| {
                t.iter()
                    .filter(|r| r.u16("UnitID") == Some(unit))
                    .map(|r| (r.u8("SlotType"), r.u16("ItemID")))
                    .collect()
            })
            .unwrap_or_default();
        println!(
            "unit {unit}: creo {creo:?} race {:?} head {:?} scaling {:?} flags {:?} equipmode {:?} items {items:?}",
            crow.as_ref().and_then(|r| r.u8("Race")),
            crow.as_ref().and_then(|r| r.u16("Head")),
            crow.as_ref().and_then(|r| r.u16("Scaling")),
            crow.as_ref().and_then(|r| r.u8("Flags")),
            crow.as_ref().and_then(|r| r.u8("EquipMode")),
        );
    }
    let live_art = LiveArt::from_map(&art, &doc);
    let live = build_live_scene_with(&world, None, Some(&live_art)).unwrap();
    for fig in &live.figures {
        let Some(f) = world.figure(fig.index) else {
            continue;
        };
        let Some(model) = fig.model.and_then(|m| live.models.get(m)) else {
            println!("figure {} unit {}: no model", fig.index, f.unit_id);
            continue;
        };
        let recipe = art.dress(f, HeroLook::default());
        let idle = model.clip(ClipKind::Idle);
        let moves = idle.map(|(_, a)| {
            let a0 = model.pose(Some(ClipKind::Idle), 0.0, 0.0);
            let a1 = model.pose(Some(ClipKind::Idle), a.duration * 0.5, 0.0);
            a0.iter()
                .zip(&a1)
                .map(|(p, q)| {
                    (p.position[0] - q.position[0])
                        .abs()
                        .max((p.position[1] - q.position[1]).abs())
                        .max((p.position[2] - q.position[2]).abs())
                })
                .fold(0.0f32, f32::max)
        });
        println!(
            "figure {} npc {} clan {} cell ({},{}) job {} unit {} {:?}: idle {:?} tracks {:?} max-move {:?} kinds {:?}",
            fig.index,
            f.npc_id,
            f.clan,
            f.cell.x,
            f.cell.y,
            f.job.id.0,
            f.unit_id,
            recipe
                .as_ref()
                .map(|r| (r.animset.clone(), r.meshes.join("+"))),
            idle.map(|(_, a)| a.duration),
            idle.map(|(_, a)| a.track_count()),
            moves,
            model.clip_kinds()
        );
    }
}
