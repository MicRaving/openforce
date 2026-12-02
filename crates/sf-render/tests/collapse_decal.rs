// SPDX-License-Identifier: GPL-3.0-or-later
//! O2-6: a collapsing building's ground decal is not debris. The node mesh of a map-placed
//! building carries its draped decal as submesh ranges after the body; cut into pieces that
//! sheet was thrown about with the rubble (turned on its edge, 90 degrees, and sunk with it).
//! Skips without the install and the corpus.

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
use sf_game::{JobTable, MapGrid, World};
use sf_render::collapse::{debris_source, pieces};
use sf_render::objects::{add_objects, map_placements, ObjectLibrary};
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

/// Every building of Greyfell: its node mesh holds a decal range (the base's debris source would
/// have cut it), the debris source holds none, and the pieces cut from it use no decal material
/// and keep every piece above the building's own ground: no vertex of a piece lies on the
/// decal's sheet.
#[test]
fn the_debris_of_a_placed_building_holds_no_decal() {
    let install = env_path(
        "SPELLFORCE_INSTALL",
        r"D:\spellforce_reconstruction\game_data\gamefiles_shard",
    );
    let corpus = env_path(
        "SPELLFORCE_CORPUS",
        r"D:\spellforce_reconstruction\game_data\unpacked",
    );
    let map = corpus.join("map/campaign/000_Greyfell.map");
    if !install.join("pak").is_dir() || !map.is_file() {
        println!("skip: install or corpus absent");
        return;
    }
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    let footprints = Arc::new(FootprintCatalog::from_database(&db));
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).unwrap();
    let mut world = World::new(grid, JobTable::from_millis(&[]));
    world.init_rts(
        &doc,
        Some(Arc::new(RtsCatalog::from_database(&db))),
        Some(footprints.clone()),
    );
    let placements = map_placements(&doc);
    let library = ObjectLibrary::load(&art);
    let mut scene = Scene::empty();
    let mut base = Vec::new();
    add_objects(&world, &art, &library, &placements, &mut scene, &mut base);

    let (mut checked, mut with_decal, mut raw_decal_pieces) = (0usize, 0usize, 0usize);
    let mut seen = std::collections::BTreeSet::new();
    for node in scene
        .nodes
        .iter()
        .filter(|n| n.label.starts_with("building "))
    {
        // One mesh per kind is enough: the label is `building <kind> at x,y`.
        let kind = node.label.split_whitespace().nth(1).unwrap().to_string();
        if !seen.insert(kind.clone()) {
            continue;
        }
        let mesh = &scene.meshes[node.mesh];
        let decal_ranges = mesh
            .submeshes
            .iter()
            .filter(|s| is_decal_material(&scene, s.material))
            .count();
        let debris = debris_source(&scene, mesh);
        assert!(
            debris
                .submeshes
                .iter()
                .all(|s| !is_decal_material(&scene, s.material)),
            "kind {kind}: the debris source still holds a decal"
        );
        assert_eq!(
            debris.submeshes.len() + decal_ranges,
            mesh.submeshes.len(),
            "kind {kind}: only the decal ranges were dropped"
        );
        checked += 1;
        if decal_ranges == 0 {
            continue;
        }
        with_decal += 1;
        if let Some(raw) = pieces::extract(mesh, 7) {
            raw_decal_pieces += raw
                .submeshes
                .iter()
                .filter(|s| s.index_count > 0 && is_decal_material(&scene, s.material))
                .count();
        }
        if let Some(table) = pieces::extract(&debris, 7) {
            assert!(
                table
                    .submeshes
                    .iter()
                    .all(|s| !is_decal_material(&scene, s.material)),
                "kind {kind}: a decal range survived into the pieces"
            );
        }
    }
    eprintln!(
        "{checked} kinds checked, {with_decal} with a decal range, {raw_decal_pieces} decal ranges the base cut into pieces"
    );
    assert!(checked >= 5, "only {checked} building kinds on Greyfell");
    assert!(
        with_decal >= 1,
        "no placed building carries its decal in the node mesh: the test checks nothing"
    );
}

/// The slab left on the ground (rend27; `collapse_decal_r64` capture 06): the debris sank a
/// fixed 3.15 units, so a piece taller than that was still standing out of the ground when the
/// debris was taken away. At the last pose before the removal nothing may be above ground.
#[test]
fn no_piece_of_a_collapse_stands_out_of_the_ground_when_the_debris_goes() {
    let install = env_path(
        "SPELLFORCE_INSTALL",
        r"D:\spellforce_reconstruction\game_data\gamefiles_shard",
    );
    let corpus = env_path(
        "SPELLFORCE_CORPUS",
        r"D:\spellforce_reconstruction\game_data\unpacked",
    );
    let map = corpus.join("map/campaign/000_Greyfell.map");
    if !install.join("pak").is_dir() || !map.is_file() {
        println!("skip: install or corpus absent");
        return;
    }
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    let footprints = Arc::new(FootprintCatalog::from_database(&db));
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).unwrap();
    let mut world = World::new(grid, JobTable::from_millis(&[]));
    world.init_rts(
        &doc,
        Some(Arc::new(RtsCatalog::from_database(&db))),
        Some(footprints.clone()),
    );
    let placements = map_placements(&doc);
    let library = ObjectLibrary::load(&art);
    let mut scene = Scene::empty();
    let mut base = Vec::new();
    add_objects(&world, &art, &library, &placements, &mut scene, &mut base);
    let heights = sf_render::live::height_grid(&world);

    // One node of each kind: its label is `building <kind> at <x>,<y>`.
    let mut seen = std::collections::BTreeSet::new();
    let falls: Vec<(u16, u8, sf_game::Cell, u16)> = scene
        .nodes
        .iter()
        .filter_map(|n| {
            let rest = n.label.strip_prefix("building ")?;
            let (kind, at) = rest.split_once(" at ")?;
            let (x, y) = at.split_once(',')?;
            Some((
                kind.parse::<u8>().ok()?,
                sf_game::Cell::new(x.parse().ok()?, y.parse().ok()?),
            ))
        })
        .filter(|(kind, _)| seen.insert(*kind))
        .enumerate()
        .map(|(i, (kind, cell))| {
            let angle = world
                .rts
                .records
                .values()
                .find(|r| r.kind == kind && r.cell == cell)
                .map_or(0, |r| r.angle);
            (u16::try_from(i + 1).unwrap(), kind, cell, angle)
        })
        .collect();
    let (mut fell, mut worst) = (0usize, (0.0f32, 0u8));
    for (id, kind, cell, angle) in falls {
        let tick = world.tick;
        world
            .rts
            .falling
            .insert(id, tick + sf_game::rts::assault::TEARDOWN_DELAY);
        let mut fx = sf_render::collapse::CollapseFx::default();
        let spawn = sf_render::collapse::CollapseSpawn {
            id,
            kind,
            cell,
            angle,
        };
        fx.sync(&mut scene, &mut base, &world, &[spawn], &[]);
        let mut posed = None;
        let mut node = None;
        // One call a tick up to 12.4 s, a tenth before the debris goes at 12.5 s.
        for t in 0..=124 {
            for u in fx.updates(&mut scene, &heights, &mut base, tick + t, 0.0) {
                node = scene.nodes.iter().position(|n| n.mesh == u.mesh);
                posed = Some(u.vertices);
            }
        }
        world.rts.falling.remove(&id);
        let (Some(posed), Some(node)) = (posed, node) else {
            continue;
        };
        fell += 1;
        let transform = scene.nodes[node].transform;
        // The last eight vertices are the bounds guards, never drawn.
        let top = posed[..posed.len() - 8]
            .iter()
            .map(|v| transform.transform_point(sf_render::math::Vec3::from_array(v.position)))
            .map(|p| p.y - heights.world_height(p.x, p.z))
            .fold(f32::MIN, f32::max);
        eprintln!("kind {kind}: highest point over the ground at 12.4 s: {top:.2}");
        if top > worst.0 {
            worst = (top, kind);
        }
    }
    assert!(
        fell >= 3,
        "only {fell} buildings fell: the test checks little"
    );
    assert!(
        worst.0 <= 0.05,
        "kind {} still stands {:.2} out of the ground",
        worst.1,
        worst.0
    );
}
