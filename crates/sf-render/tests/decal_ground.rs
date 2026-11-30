// SPDX-License-Identifier: GPL-3.0-or-later
//! O5-38: every ground decal lies on the ground that is drawn under it, also after the ground
//! moved. A building placed in play flattens its footprint (0x006D6FB0, MAP-01-07) and the drawn
//! terrain follows (`LiveScene::patch_terrain`); a decal draped earlier over those cells - a
//! neighbour's, a monument's, a tree's - kept the old heights, so the ground came up through it
//! or stood a hair under it, and the two fought in the depth buffer as the view moved. Skips
//! without the install and the corpus.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;
use std::sync::Arc;

use sf_game::footprint::FootprintCatalog;
use sf_game::rts::RtsCatalog;
use sf_game::{Cell, JobTable, MapGrid, World};
use sf_render::math::Vec3;
use sf_render::objects::{
    add_building, add_objects, map_placements, terrain_height_at, DrawableCache, ObjectLibrary,
};
use sf_render::{Art, Scene};

fn env_path(name: &str, default: &str) -> PathBuf {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

fn is_decal_material(scene: &Scene, material: usize) -> bool {
    let m = &scene.materials[material];
    m.texture
        .and_then(|t| scene.textures.get(t))
        .is_some_and(|t| t.name.to_ascii_lowercase().contains("decal"))
}

/// The lowest and highest height of `node`'s decal vertices over the ground drawn under them.
fn decal_gap(scene: &Scene, world: &World, node: usize) -> Option<(f32, f32)> {
    let n = &scene.nodes[node];
    let mesh = &scene.meshes[n.mesh];
    let mut out: Option<(f32, f32)> = None;
    for sm in mesh
        .submeshes
        .iter()
        .filter(|s| is_decal_material(scene, s.material))
    {
        for &i in &mesh.indices[sm.first_index..sm.first_index + sm.index_count] {
            let p = n
                .transform
                .transform_point(Vec3::from_array(mesh.vertices[i as usize].position));
            let gap = p.y - terrain_height_at(world, p.x, p.z);
            out = Some(out.map_or((gap, gap), |(lo, hi)| (lo.min(gap), hi.max(gap))));
        }
    }
    out
}

struct Fixture {
    world: World,
    art: Art,
    library: ObjectLibrary,
    doc: sf_map::MapDocument,
}

fn fixture(map: &str) -> Option<Fixture> {
    let install = env_path(
        "SPELLFORCE_INSTALL",
        r"D:\spellforce_reconstruction\game_data\gamefiles_shard",
    );
    let corpus = env_path(
        "SPELLFORCE_CORPUS",
        r"D:\spellforce_reconstruction\game_data\unpacked",
    );
    let path = corpus.join(map);
    if !install.join("pak").is_dir() || !path.is_file() {
        println!("skip: install or corpus absent");
        return None;
    }
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    let footprints = Arc::new(FootprintCatalog::from_database(&db));
    let doc = sf_map::MapDocument::load(&path).unwrap();
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).unwrap();
    let mut world = World::new(grid, JobTable::from_millis(&[]));
    world.init_rts(
        &doc,
        Some(Arc::new(RtsCatalog::from_database(&db))),
        Some(footprints),
    );
    let library = ObjectLibrary::load(&art);
    Some(Fixture {
        world,
        art,
        library,
        doc,
    })
}

/// The map's own placements: every decal lies the lift above the ground under it.
#[test]
fn every_map_decal_lies_on_its_ground() {
    let Some(f) = fixture("map/campaign/000_Greyfell.map") else {
        return;
    };
    let placements = map_placements(&f.doc);
    let mut scene = Scene::empty();
    let mut base = Vec::new();
    add_objects(
        &f.world,
        &f.art,
        &f.library,
        &placements,
        &mut scene,
        &mut base,
    );
    let mut checked = 0;
    for node in 0..scene.nodes.len() {
        if let Some((lo, hi)) = decal_gap(&scene, &f.world, node) {
            checked += 1;
            assert!(
                lo > 0.005 && hi < 0.015,
                "{}: decal {lo}..{hi} over its ground",
                scene.nodes[node].label
            );
        }
    }
    eprintln!("{checked} map decals on their ground");
    assert!(checked > 10, "only {checked} decals");
}

/// Buildings placed in play one after another, close enough that each one's flattened footprint
/// lies under its neighbours' decals: after every placement every decal drawn so far still lies
/// on the ground the renderer draws (the scene's terrain patched as the game patches it).
#[test]
fn a_neighbours_flatten_keeps_every_decal_on_the_ground() {
    let Some(mut f) = fixture("map/campaign/000_Greyfell.map") else {
        return;
    };
    let player = 1u16;
    f.world.rts.dev_ignore_requirements.insert(player);
    for side in 0..8 {
        for good in 0..20u8 {
            f.world.rts.stocks.get_mut(player).add(side, good, 100_000);
        }
    }
    let mut live = sf_render::live::build_live_scene_with(&f.world, None, None).unwrap();
    let mut cache = DrawableCache::default();
    let mut decals: Vec<usize> = Vec::new();
    let mut worst = (f32::MAX, f32::MIN);
    let mut placed = 0;
    // Human houses (kind 2) on sloping ground, each placed 3..6 cells from the last so each
    // decal reaches over the next footprint. The first site: the free one with the steepest
    // ground in its 5x5 cells (the flatten then moves the most).
    let side = f.world.grid.size();
    let rough = |w: &World, c: Cell| {
        let mut lo = u16::MAX;
        let mut hi = 0u16;
        for dy in 0..5u16 {
            for dx in 0..5u16 {
                let (x, y) = ((c.x + dx).saturating_sub(2), (c.y + dy).saturating_sub(2));
                if x < side && y < side {
                    let h = w.grid.height(Cell::new(x, y));
                    lo = lo.min(h);
                    hi = hi.max(h);
                }
            }
        }
        hi.saturating_sub(lo)
    };
    let mut first: Option<(u16, Cell)> = None;
    for y in (10..side - 10).step_by(3) {
        for x in (10..side - 10).step_by(3) {
            let c = Cell::new(x, y);
            if f.world.site_free(2, c, 0) {
                let r = rough(&f.world, c);
                if r < 300 && first.is_none_or(|(best, _)| r > best) {
                    first = Some((r, c));
                }
            }
        }
    }
    let (_, start) = first.expect("a free site on Greyfell");
    eprintln!(
        "steepest free site {start:?}: drawn height {}",
        sf_render::terrain::drawn_height(f.world.grid.height(start))
    );
    let mut sites = vec![start];
    for k in 0..6usize {
        let mut cell = None;
        'find: for d in 3..7i32 {
            for (ox, oy) in [
                (d, 0),
                (0, d),
                (-d, 0),
                (0, -d),
                (d, d),
                (-d, d),
                (d, -d),
                (-d, -d),
            ] {
                let base = sites[k.min(sites.len() - 1)];
                let (x, y) = (i32::from(base.x) + ox, i32::from(base.y) + oy);
                if !(0..i32::from(side)).contains(&x) || !(0..i32::from(side)).contains(&y) {
                    continue;
                }
                let c = Cell::new(x as u16, y as u16);
                if !sites.contains(&c) && f.world.site_free(2, c, 0) {
                    cell = Some(c);
                    break 'find;
                }
            }
        }
        if let Some(c) = cell {
            sites.push(c);
        }
    }
    for (k, cell) in sites.into_iter().enumerate() {
        let (x, y) = (cell.x, cell.y);
        if let Err(e) = f.world.place_building(player, 2, cell, 0, &[]) {
            eprintln!("site {k} at {x},{y} refused: {e:?}");
            continue;
        }
        eprintln!(
            "site {k} at {x},{y}, ground spread {}",
            rough(&f.world, cell)
        );
        placed += 1;
        let nodes = add_building(
            &f.world,
            &f.art,
            &f.library,
            &mut cache,
            2,
            cell,
            0,
            &mut live.scene,
            &mut live.base_transforms,
        );
        if let Some(d) = nodes.decal {
            decals.push(d);
        }
        let cells: Vec<Cell> = (0..f.world.grid.size())
            .flat_map(|y| (0..f.world.grid.size()).map(move |x| Cell::new(x, y)))
            .filter(|c| c.x.abs_diff(x) < 8 && c.y.abs_diff(y) < 8)
            .collect();
        let _ = live.patch_terrain(&f.world, &cells);
        for &d in &decals {
            if let Some((lo, hi)) = decal_gap(&live.scene, &f.world, d) {
                worst = (worst.0.min(lo), worst.1.max(hi));
            }
        }
    }
    eprintln!("{placed} placed; decal gaps {worst:?}");
    assert!(placed >= 2, "only {placed} sites accepted");
    assert!(
        worst.0 > 0.005 && worst.1 < 0.015,
        "a decal left its ground after a neighbour flattened: {worst:?}"
    );
}
