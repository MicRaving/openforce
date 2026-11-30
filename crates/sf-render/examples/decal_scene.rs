// SPDX-License-Identifier: GPL-3.0-or-later
//! Research probe (decal-r45): the scene meshes that carry a ground decal, their materials and
//! the blend they are drawn with, for one map's placements.
//!
//!     cargo run -p sf-render --example decal_scene -- <install> <corpus> <map> [filter]
#![allow(clippy::indexing_slicing, clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(install), Some(corpus), Some(map)) = (args.next(), args.next(), args.next()) else {
        eprintln!("usage: decal_scene <install> <corpus> <map> [filter]");
        return;
    };
    let filter = args.next().unwrap_or_default().to_ascii_lowercase();
    let install = PathBuf::from(install);
    let corpus = PathBuf::from(corpus);
    let Ok(doc) = sf_map::MapDocument::load(&corpus.join(&map)) else {
        eprintln!("no map");
        return;
    };
    let Ok(db) = sf_data::Database::load(&install.join("data").join("GameData.cff")) else {
        eprintln!("no database");
        return;
    };
    let Ok(art) = sf_render::art::Art::open(&install, &db) else {
        eprintln!("no art");
        return;
    };
    let library = sf_render::objects::ObjectLibrary::load(&art);
    let placements = sf_render::objects::map_placements(&doc);
    let mut scene = sf_render::scene::Scene::empty();
    let mut base = Vec::new();
    let Ok(grid) = sf_game::map::MapGrid::from_map(&doc) else {
        eprintln!("no grid");
        return;
    };
    let world = sf_game::World::new(grid, sf_game::JobTable::from_millis(&[]));
    let report =
        sf_render::objects::add_objects(&world, &art, &library, &placements, &mut scene, &mut base);
    println!("{report:?}");
    for (i, m) in scene.meshes.iter().enumerate() {
        if !m.name.contains("decal") {
            continue;
        }
        if !filter.is_empty() && !m.name.to_ascii_lowercase().contains(&filter) {
            continue;
        }
        println!(
            "mesh {i} {:?}: {} verts, {} tris, {} submeshes",
            m.name,
            m.vertices.len(),
            m.indices.len() / 3,
            m.submeshes.len()
        );
        for sm in &m.submeshes {
            let mat = scene.materials.get(sm.material);
            println!(
                "   submesh mat {} {:?} blend {:?} depth_write {} alpha {:.2} uv_scale {:?} tex {:?}",
                sm.material,
                mat.map(|m| m.name.clone()),
                mat.map(|m| m.blend),
                mat.map(|m| m.depth_write).unwrap_or(false),
                mat.map_or(0.0, |m| m.base_color[3]),
                mat.map(|m| m.uv_scale),
                mat.and_then(|m| m.texture)
                    .and_then(|t| scene.textures.get(t))
                    .map(|t| t.name.clone()),
            );
        }
    }
}
