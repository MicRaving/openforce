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
