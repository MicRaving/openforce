// SPDX-License-Identifier: GPL-3.0-or-later
//! Research probe (decal-r45): the decal meshes of one map that lie partly or wholly over the
//! map's void (raw height 0), with the ground extent of the drawable they belong to. A decal over
//! the void is the round-45 black patch: it hangs above the drawn sea floor.
//!
//!     cargo run -p sf-render --example decal_void -- <install> <corpus> <map>
#![allow(clippy::indexing_slicing, clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(install), Some(corpus), Some(map)) = (args.next(), args.next(), args.next()) else {
        eprintln!("usage: decal_void <install> <corpus> <map>");
        return;
    };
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
    let Ok(grid) = sf_game::map::MapGrid::from_map(&doc) else {
        eprintln!("no grid");
        return;
    };
    let world = sf_game::World::new(grid, sf_game::JobTable::from_millis(&[]));
    let mut scene = sf_render::scene::Scene::empty();
    let mut base = Vec::new();
    sf_render::objects::add_objects(&world, &art, &library, &placements, &mut scene, &mut base);
    let side = f32::from(world.grid.size());
    let mut over_void = 0;
    for (i, m) in scene.meshes.iter().enumerate() {
        if !m.name.contains("decal") {
            continue;
        }
        let transform = base
            .get(i)
            .copied()
            .unwrap_or(sf_render::math::Mat4::IDENTITY);
        let (mut lo, mut hi) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
        let mut void_corners = 0;
        for v in &m.vertices {
            let p = transform.transform_point(sf_render::math::Vec3::from_array(v.position));
            lo[0] = lo[0].min(p.x);
            lo[1] = lo[1].min(p.z);
            hi[0] = hi[0].max(p.x);
            hi[1] = hi[1].max(p.z);
            let cell = sf_game::Cell::new(
                (p.x / 1.4).max(0.0).min(side - 1.0) as u16,
                (p.z / 1.4).max(0.0).min(side - 1.0) as u16,
            );
            if world.grid.height(cell) == 0 {
                void_corners += 1;
            }
        }
        let cells = ((lo[0] / 1.4, lo[1] / 1.4), (hi[0] / 1.4, hi[1] / 1.4));
        let flag = if void_corners > 0 {
            "OVER THE VOID"
        } else {
            ""
        };
        if void_corners > 0 {
            over_void += 1;
        }
        println!(
            "mesh {i} {:?}: cells ({:.1},{:.1})..({:.1},{:.1}) void corners {void_corners}/{} {flag}",
            m.name,
            cells.0 .0,
            cells.0 .1,
            cells.1 .0,
            cells.1 .1,
            m.vertices.len()
        );
    }
    println!("{over_void} decal meshes over the void");
}
