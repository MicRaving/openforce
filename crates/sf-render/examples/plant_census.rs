// SPDX-License-Identifier: GPL-3.0-or-later
//! What plants a map has and which of them the renderer draws (RENDER-05-I6).
//!
//! `plant_census <map.map>...` with `SPELLFORCE_INSTALL` set. For each map: the `0x1D` records by
//! type that the loader skips and that name a plant mesh, the scatter grid's cells and the
//! instances the generator places at each strength, and the ids the generator places that have no
//! drawable. A tool, not a gate.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::footprint::world_object_placed;
use sf_render::art::Art;
use sf_render::objects::{map_placements, scatter_placements, ObjectLibrary, PlacedKind};
use std::collections::BTreeMap;
use std::path::PathBuf;

fn plant_like(meshes: &[String]) -> bool {
    meshes.iter().any(|m| {
        [
            "tree", "bush", "grass", "fern", "plant", "flower", "reed", "shroom", "mushroom",
            "cactus", "palm", "vine", "moss",
        ]
        .iter()
        .any(|k| m.contains(k))
    })
}

fn main() {
    let install = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").expect("install"));
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    let library = ObjectLibrary::load(&art);
    for path in std::env::args().skip(1) {
        let doc = sf_map::MapDocument::load(&PathBuf::from(&path)).unwrap();
        println!("== {path}");
        // The records the loader does not place.
        let mut skipped: BTreeMap<u16, usize> = BTreeMap::new();
        let mut by_type: BTreeMap<u16, usize> = BTreeMap::new();
        for o in &doc.views.world_objects {
            *by_type.entry(o.object_type).or_default() += 1;
            if !world_object_placed(o.object_type) {
                *skipped.entry(o.object_type).or_default() += 1;
            }
        }
        println!(
            "0x1D records {}, types {}; skipped types:",
            doc.views.world_objects.len(),
            by_type.len()
        );
        for (t, n) in &skipped {
            let meshes = library
                .object(*t)
                .map(|o| o.meshes.clone())
                .unwrap_or_default();
            println!(
                "  skipped type {t:#x} ({t}) x{n} plant-like {} meshes {meshes:?}",
                plant_like(&meshes)
            );
        }
        let placed = map_placements(&doc);
        println!("map placements {}", placed.len());
        let mut by_id: BTreeMap<u16, usize> = BTreeMap::new();
        for p in &placed {
            if let PlacedKind::Object(id) = p.kind {
                if library.object(id).is_some_and(|o| plant_like(&o.meshes)) {
                    *by_id.entry(id).or_default() += 1;
                }
            }
        }
        println!(
            "map plant objects: {} instances, {} ids",
            by_id.values().sum::<usize>(),
            by_id.len()
        );
        if let (Some(grid), Some(table)) = (
            doc.views.scatter_grid.as_ref(),
            doc.views.scatter_table.as_ref(),
        ) {
            let mut classes: BTreeMap<u8, usize> = BTreeMap::new();
            for c in &grid.cells {
                if *c != 0 {
                    *classes.entry(*c).or_default() += 1;
                }
            }
            println!(
                "scatter grid {}x{} cells, non-zero {}, classes {:?}",
                grid.width,
                grid.cells.len() / grid.width.max(1),
                classes.values().sum::<usize>(),
                classes
            );
            let live = table
                .records
                .iter()
                .enumerate()
                .filter(|(_, r)| r.weights.iter().any(|w| *w != 0))
                .count();
            println!(
                "scatter table: {} records, {} with weights",
                table.records.len(),
                live
            );
            for (i, r) in table.records.iter().enumerate() {
                if classes.contains_key(&(i as u8)) {
                    let live: Vec<_> = r
                        .ids
                        .iter()
                        .zip(r.weights.iter())
                        .filter(|(_, w)| **w != 0)
                        .collect();
                    println!("  class {i}: {live:?}");
                }
            }
        }
        let scatter = scatter_placements(&doc);
        let mut sid: BTreeMap<u16, usize> = BTreeMap::new();
        let mut noart: BTreeMap<u16, usize> = BTreeMap::new();
        for p in &scatter {
            if let PlacedKind::Object(id) = p.kind {
                *sid.entry(id).or_default() += 1;
                let ok = library.object(id).is_some_and(|o| {
                    o.meshes
                        .iter()
                        .any(|m| art.exists(&format!("mesh/{m}.msb")))
                });
                if !ok {
                    *noart.entry(id).or_default() += 1;
                }
            }
        }
        // `REGION=x,y,r`: the ids and mesh names of the map's plant objects and the scattered
        // instances within `r` cells of (x, y), per id.
        if let Some(v) = std::env::var("REGION").ok().map(|v| {
            v.split(',')
                .filter_map(|p| p.parse::<i32>().ok())
                .collect::<Vec<_>>()
        }) {
            if let [rx, ry, rr] = v[..] {
                let near = |c: sf_game::Cell| {
                    (i32::from(c.x) - rx).pow(2) + (i32::from(c.y) - ry).pow(2) <= rr * rr
                };
                let mut table: BTreeMap<u16, (usize, usize)> = BTreeMap::new();
                for p in placed.iter().chain(scatter.iter()) {
                    if let PlacedKind::Object(id) = p.kind {
                        if near(p.cell) && library.object(id).is_some_and(|o| plant_like(&o.meshes))
                        {
                            let e = table.entry(id).or_default();
                            if p.adorn.is_some() {
                                e.1 += 1;
                            } else {
                                e.0 += 1;
                            }
                        }
                    }
                }
                println!("region ({rx},{ry}) r {rr}: id, map objects, scattered, mesh");
                for (id, (m, sc)) in &table {
                    let name = library
                        .object(*id)
                        .map(|o| o.meshes.join("+"))
                        .unwrap_or_default();
                    println!("  {id:5} {m:5} {sc:5}  {name}");
                }
            }
        }
        // `NATURE=1`: every placed object of the map by id with its first mesh and count.
        if std::env::var_os("NATURE").is_some() {
            let mut all: BTreeMap<u16, usize> = BTreeMap::new();
            for p in &placed {
                if let PlacedKind::Object(id) = p.kind {
                    *all.entry(id).or_default() += 1;
                }
            }
            for (id, n) in all {
                let name = library
                    .object(id)
                    .map(|o| o.meshes.join("+"))
                    .unwrap_or_default();
                println!("  obj {id:5} x{n:4} {name}");
            }
        }
        // `INSPECT=1`: every scattered id and map plant id with its meshes' vertex counts and
        // each submesh's texture and whether it resolves (a failed load draws nothing).
        if std::env::var_os("INSPECT").is_some() {
            let mut ids: BTreeMap<u16, &str> = BTreeMap::new();
            for p in placed.iter().chain(scatter.iter()) {
                if let PlacedKind::Object(id) = p.kind {
                    if library.object(id).is_some_and(|o| plant_like(&o.meshes)) {
                        ids.insert(id, if p.adorn.is_some() { "scatter" } else { "map" });
                    }
                }
            }
            for (id, source) in ids {
                let Some(o) = library.object(id) else {
                    continue;
                };
                for m in &o.meshes {
                    let Some(bytes) = art.read(&format!("mesh/{m}.msb")) else {
                        println!("{id:5} {source:7} {m}: NO .msb");
                        continue;
                    };
                    let Ok(doc) = sf_assets::MsbDocument::parse(&bytes) else {
                        println!("{id:5} {source:7} {m}: .msb DOES NOT PARSE");
                        continue;
                    };
                    let verts: usize = doc.submeshes.iter().map(|s| s.vertices.len()).sum();
                    let subs: Vec<String> = doc
                        .submeshes
                        .iter()
                        .map(|s| {
                            let t = s.material_texture_name();
                            let found = t
                                .as_deref()
                                .is_some_and(|t| art.decoded_texture(t).is_some());
                            format!("{:?}{}", t, if found { "" } else { " UNRESOLVED" })
                        })
                        .collect();
                    println!(
                        "{id:5} {source:7} {m}: {} submeshes, {verts} verts, textures {subs:?}",
                        doc.submeshes.len()
                    );
                }
            }
        }
        if std::env::var_os("SCATTER_IDS").is_some() {
            for (id, n) in &sid {
                let name = library
                    .object(*id)
                    .map(|o| o.meshes.join("+"))
                    .unwrap_or_default();
                println!("  scatter id {id:5} x{n:5} {name}");
            }
        }
        println!(
            "scatter instances {} over {} ids; no art: {noart:?}",
            scatter.len(),
            sid.len()
        );
    }
}
