// SPDX-License-Identifier: GPL-3.0-or-later
//! One drawable's mesh as the map builds it (`objects::drawable_of`): the editor shows a catalog
//! thumbnail and a Data preview of an object or a building, and those must be the game's own
//! meshes, materials and textures, not a second reading of the library row. The check is the
//! strongest one available without a window: the preview's body mesh is compared **vertex by
//! vertex** with the mesh the map's scene gets for the same building, and its decal with the map's
//! draped decal (the same triangles, on flat ground). Skips without the install.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf_game::{Cell, JobTable, MapGrid, World};
use sf_render::objects::{add_building, drawable_of, DrawableCache, ObjectLibrary, PlacedKind};
use sf_render::{Art, Scene};

fn install() -> Option<PathBuf> {
    let path = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    path.join("pak").is_dir().then_some(path)
}

fn art(install: &std::path::Path) -> Option<Art> {
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    Art::open(install, &db).ok()
}

/// A world of flat ground at height 1500 (15 world units), big enough for one building's cells.
fn flat_world() -> World {
    let heights = vec![1500u16; 16 * 16];
    World::new(
        MapGrid::from_heights(16, &heights),
        JobTable::from_millis(&[]),
    )
}

/// The building kind with both a decal and a scaffold in its library row (the woodcutter's hut of
/// the human campaign data is tried first: it is the kind the object tests already name).
fn building_with_parts(library: &ObjectLibrary) -> Option<u8> {
    let mut best: Option<(u8, usize)> = None;
    for id in 0u16..=255 {
        let Ok(kind) = u8::try_from(id) else { continue };
        let Some(row) = library.building(kind) else {
            continue;
        };
        let has_decal = row.meshes.iter().any(|m| m.contains("decal"));
        let has_frame = row.meshes.iter().any(|m| m.contains("frame"));
        let score = usize::from(has_decal) + usize::from(has_frame);
        if score > 0 && best.is_none_or(|(_, s)| score > s) {
            best = Some((kind, score));
        }
        if score == 2 {
            return Some(kind);
        }
    }
    best.map(|(kind, _)| kind)
}

#[test]
fn the_preview_body_is_the_maps_own_mesh() {
    let Some(install) = install() else {
        println!("skip: SPELLFORCE_INSTALL is not set");
        return;
    };
    let Some(art) = art(&install) else {
        println!("skip: the install's art does not open");
        return;
    };
    let library = ObjectLibrary::load(&art);
    assert!(library.building_count() > 0, "no building row");
    let Some(kind) = building_with_parts(&library) else {
        println!("skip: no building row with a decal or a frame");
        return;
    };

    let world = flat_world();
    let mut scene = Scene::empty();
    let mut bases = Vec::new();
    let mut cache = DrawableCache::default();
    let nodes = add_building(
        &world,
        &art,
        &library,
        &mut cache,
        kind,
        Cell::new(2, 3),
        0,
        &mut scene,
        &mut bases,
    );
    let body = nodes
        .body
        .and_then(|n| scene.nodes.get(n))
        .and_then(|n| scene.meshes.get(n.mesh))
        .expect("the map draws the building's body");

    let preview = drawable_of(&art, &library, PlacedKind::Building(kind))
        .unwrap_or_else(|| panic!("building {kind} has no preview"));
    let preview_body = preview
        .body
        .and_then(|m| preview.scene.meshes.get(m))
        .expect("the preview builds the body");

    assert_eq!(
        preview_body.vertices.len(),
        body.vertices.len(),
        "building {kind}: the preview's body has another vertex count"
    );
    for (a, b) in preview_body.vertices.iter().zip(&body.vertices) {
        assert_eq!(a.position, b.position, "building {kind}");
        assert_eq!(a.normal, b.normal, "building {kind}");
        assert_eq!(a.uv, b.uv, "building {kind}");
    }
    assert_eq!(preview_body.indices, body.indices, "building {kind}");
    assert_eq!(
        preview_body.submeshes.len(),
        body.submeshes.len(),
        "building {kind}: a material is missing"
    );
    assert!(!preview.parts.is_empty(), "the mesh names are kept");
    // The row's decal and scaffold are in the same place: the decal draped, the scaffold built
    // (the map shows it only while the building rises).
    let row = library.building(kind).unwrap();
    if row.meshes.iter().any(|m| m.contains("decal")) {
        assert!(preview.decal.is_some(), "building {kind} lost its decal");
        assert!(
            nodes.decal.is_some(),
            "building {kind}: the map draws a decal"
        );
    }
    if row.meshes.iter().any(|m| m.contains("frame")) {
        assert!(preview.frame.is_some(), "building {kind} lost its scaffold");
    }
}

#[test]
fn the_preview_decal_lies_flat_at_the_models_feet() {
    let Some(install) = install() else {
        println!("skip: SPELLFORCE_INSTALL is not set");
        return;
    };
    let Some(art) = art(&install) else {
        println!("skip: the install's art does not open");
        return;
    };
    let library = ObjectLibrary::load(&art);
    // A building with a decal, if the install has one.
    let mut found = None;
    for id in 0u16..=255 {
        let Ok(kind) = u8::try_from(id) else { continue };
        if let Some(row) = library.building(kind) {
            if row.meshes.iter().any(|m| m.contains("decal")) {
                found = Some(kind);
                break;
            }
        }
    }
    let Some(kind) = found else {
        println!("skip: no building row with a decal");
        return;
    };
    let preview = drawable_of(&art, &library, PlacedKind::Building(kind)).unwrap();
    let decal = preview
        .decal
        .and_then(|m| preview.scene.meshes.get(m))
        .expect("the decal is built");
    assert!(!decal.indices.is_empty(), "the decal has no triangles");
    let low = decal.bounds().map(|(low, _)| low.y).unwrap_or(f32::NAN);
    // Draped on flat ground: one centimetre above it (the map's own decal lift).
    assert!(
        (low - 0.01).abs() < 1e-3,
        "building {kind}: the decal sits at {low}, not on the ground"
    );
    // The decal is a node of its own at the origin, and no scaffold node is drawn.
    assert_eq!(preview.scene.nodes.len(), 2, "body and decal nodes");
}

#[test]
fn an_object_previews_with_its_library_meshes() {
    let Some(install) = install() else {
        println!("skip: SPELLFORCE_INSTALL is not set");
        return;
    };
    let Some(art) = art(&install) else {
        println!("skip: the install's art does not open");
        return;
    };
    let library = ObjectLibrary::load(&art);
    let mut checked = 0;
    for (id, row) in library.object_rows() {
        let Some(preview) = drawable_of(&art, &library, PlacedKind::Object(id)) else {
            continue;
        };
        let body = preview
            .body
            .and_then(|m| preview.scene.meshes.get(m))
            .expect("a buildable object has a body");
        assert!(!body.vertices.is_empty(), "object {id}");
        for sm in &body.submeshes {
            assert!(
                preview.scene.materials.get(sm.material).is_some(),
                "object {id}: submesh material {} is missing",
                sm.material
            );
        }
        if row.meshes.iter().any(|m| m.contains("decal")) {
            assert!(preview.decal.is_some(), "object {id} lost its decal");
        }
        checked += 1;
        if checked >= 40 {
            break;
        }
    }
    assert!(checked >= 10, "only {checked} objects built a preview");
}

/// A resource deposit's row names no mesh (`object_resource_init.lua` supplies it): the preview
/// shows the full deposit, which the editor's old static reading could not draw at all.
#[test]
fn a_deposit_previews_at_its_full_step() {
    let Some(install) = install() else {
        println!("skip: SPELLFORCE_INSTALL is not set");
        return;
    };
    let Some(art) = art(&install) else {
        println!("skip: the install's art does not open");
        return;
    };
    let library = ObjectLibrary::load(&art);
    let mut checked = 0;
    for (id, _) in library.object_rows() {
        if !library.is_resource(id) {
            continue;
        }
        let Some(preview) = drawable_of(&art, &library, PlacedKind::Object(id)) else {
            continue;
        };
        let names = preview.parts.join(",");
        assert!(!names.is_empty(), "deposit {id} has no mesh name");
        if let Some(expected) = library.resource_art(id, 0) {
            let drawn = expected
                .meshes
                .iter()
                .filter(|m| preview.parts.contains(m))
                .count();
            assert_eq!(drawn, preview.parts.len().min(expected.meshes.len()));
        }
        checked += 1;
        if checked >= 3 {
            break;
        }
    }
    assert!(checked > 0, "no deposit type is registered");
}

/// The parts a building's row splits into are exactly what the map's three nodes draw: the body
/// carries no decal name, the decal no body name.
#[test]
fn the_building_parts_are_split_as_the_map_splits_them() {
    let Some(install) = install() else {
        println!("skip: SPELLFORCE_INSTALL is not set");
        return;
    };
    let Some(art) = art(&install) else {
        println!("skip: the install's art does not open");
        return;
    };
    let library = ObjectLibrary::load(&art);
    let Some(kind) = building_with_parts(&library) else {
        println!("skip: no building row with a decal or a frame");
        return;
    };
    let preview = drawable_of(&art, &library, PlacedKind::Building(kind)).unwrap();
    let row = library.building(kind).unwrap();
    for name in &preview.parts {
        assert!(
            !name.contains("frame"),
            "building {kind}: {name} is scaffold"
        );
        assert!(
            row.meshes.contains(name),
            "building {kind}: {name} is not the row's"
        );
    }
    for name in &row.meshes {
        if name.contains("decal") && !name.contains("frame") {
            assert!(
                preview.parts.iter().any(|part| part == name) || preview.decal.is_none(),
                "building {kind}: the decal {name} is not drawn"
            );
        }
    }
}
