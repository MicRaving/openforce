// SPDX-License-Identifier: GPL-3.0-or-later
//! A plan-board kind's drawables are built ahead of its placement (placestutter20). The owner's
//! "placing a building causes a short stutter": the placement's tick built the kind's meshes and
//! decoded its textures (`dnb_add_building` 8-220 ms in this lane's rig), while the plan's
//! preview had just decoded the same textures. A warmed kind leaves the placement with only
//! its draped decal to add, the preview's texture loads are the placement's, and a preview
//! leaves the ground's contact shadows alone. Skips without the install and the corpus.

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
use sf_render::objects::{
    add_building, add_objects_adding_contact, add_preview_objects, prepare_building, BuildingNodes,
    DrawableCache, ObjectLibrary, PlacedKind, Placement,
};
use sf_render::{Art, Scene};

fn env_path(name: &str, default: &str) -> PathBuf {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

struct Fixture {
    doc: sf_map::MapDocument,
    world: World,
    art: Art,
    library: ObjectLibrary,
    cell: Cell,
    /// A building kind the corpus ships with no moving part (an animated kind's body is a model
    /// per placement, see `DrawableCache::warm_building`).
    kind: u8,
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
    let Some(kind) =
        (1..=120u8).find(|k| library.building(*k).is_some() && library.building_anim(*k).is_none())
    else {
        println!("skip: the install ships no static building");
        return None;
    };
    Some(Fixture {
        doc,
        world,
        art,
        library,
        cell: Cell::new(190, 280),
        kind,
    })
}

fn place(f: &Fixture, cache: &mut DrawableCache, scene: &mut Scene) -> BuildingNodes {
    let mut base = Vec::new();
    add_building(
        &f.world, &f.art, &f.library, cache, f.kind, f.cell, 0, scene, &mut base,
    )
}

/// The marker the two placement rules below stand on: the shipped shadow level lays **no**
/// contact patch under Greyfell — a building's decal is its darkening and it takes no point
/// shadow (decals23, RENDER-01-29 4h), a decal-bearing object lays none either, and the
/// point-shadow blob plus the outlined objects' footprints stay off by the owner's light-r45
/// look (`terrain::POINT_SHADOW_BLOBS`) — so the map's own build is clear and a test that only
/// compared it before and after a placement would pass with the map rebuilt from nothing. The
/// marker is the Simple shadow level's patch (`ContactShape::Blob`, RENDER-05-B4) at a spot no
/// placement of the fixture stands on; what the two tests hold is that the call does not
/// rebuild the map, not what the map happens to hold.
fn plant_contact_marker(scene: &mut Scene, world: &World) -> Vec<u8> {
    let side = usize::from(world.grid.size());
    let texels = side * sf_render::CONTACT_TEXELS_PER_CELL;
    let surface = scene
        .terrain_surface
        .as_mut()
        .expect("a live scene has its ground");
    assert_eq!(
        surface.contact.len(),
        texels * texels,
        "the build makes the contact map"
    );
    assert!(
        surface.contact.iter().all(|&b| b == 0),
        "the shipped shadow level lays no patch on Greyfell (decals23 + light-r45)"
    );
    let marker = sf_render::contact_map(
        side,
        &[sf_render::ContactPatch::of(
            sf_render::ContactShape::Blob {
                cx: 100.0,
                cz: 100.0,
                radius: 4.0,
            },
            4.0,
        )],
    );
    assert!(
        marker.iter().any(|&b| b != 0),
        "the marker darkens the ground"
    );
    surface.contact.clone_from(&marker);
    marker
}

/// Warming a kind leaves the placement that follows with only the draped decal to add, and the
/// placement draws exactly what an unwarmed one draws.
#[test]
fn a_warmed_kind_places_without_building_its_meshes_again() {
    let Some(f) = fixture("map/campaign/000_Greyfell.map") else {
        return;
    };
    // The same placement on a cache that was not warmed: the reference.
    let mut plain_scene = Scene::empty();
    let mut plain_cache = DrawableCache::default();
    let plain = place(&f, &mut plain_cache, &mut plain_scene);

    // Warm the kind, then place it.
    let mut scene = Scene::empty();
    let mut cache = DrawableCache::default();
    // Built apart, as the worker thread does, then merged.
    let prepared = std::thread::scope(|s| {
        let art = f.art.detached();
        let (library, kind) = (&f.library, f.kind);
        s.spawn(move || prepare_building(&art, library, kind))
            .join()
            .unwrap()
    });
    let shown = cache.adopt(&mut scene, prepared, true);
    assert!(shown.is_some(), "a static kind prepares its preview mesh");
    // Nothing for one frame to upload: every merged texture comes without its texels and with
    // the verdicts the material rules read.
    assert!(!scene.textures.is_empty());
    assert!(scene
        .textures
        .iter()
        .all(|t| t.pixels_released() && t.verdicts.is_some()));
    let warm_meshes = scene.meshes.len();
    let warm_materials = scene.materials.len();
    assert!(
        warm_meshes > 0,
        "building {} has no drawable in the corpus",
        f.kind
    );
    let nodes = place(&f, &mut cache, &mut scene);

    // The placement built no material and no drawable; the one mesh it adds is its own draped
    // decal, which lies on this placement's ground and is never shared.
    assert_eq!(
        scene.materials.len(),
        warm_materials,
        "the placement built materials again"
    );
    assert!(
        scene.meshes.len() <= warm_meshes + 1,
        "the placement added {} meshes to a warmed kind",
        scene.meshes.len() - warm_meshes
    );
    // The body, decal and scaffold nodes are the warmed drawables.
    assert!(nodes.body.is_some() && nodes.decal.is_some());
    assert!(nodes.body.is_some_and(|n| n < warm_meshes));
    if let Some(frame) = nodes.frame {
        assert!(frame < warm_meshes, "the scaffold was built again");
    }

    // The placement draws what an unwarmed one draws: body, decal and scaffold vertices equal.
    let mesh_of = |scene: &Scene, node: Option<usize>| -> Vec<[f32; 3]> {
        node.and_then(|n| scene.nodes.get(n))
            .and_then(|node| scene.meshes.get(node.mesh))
            .map(|m| m.vertices.iter().map(|v| v.position).collect())
            .unwrap_or_default()
    };
    for (warm_part, plain_part) in [
        (nodes.body, plain.body),
        (nodes.decal, plain.decal),
        (nodes.frame, plain.frame),
    ] {
        assert_eq!(
            mesh_of(&scene, warm_part),
            mesh_of(&plain_scene, plain_part),
            "a warmed placement draws a different part than an unwarmed one"
        );
    }
}

/// The plan preview's texture loads are the placement's: after a preview and the warm-up the
/// game does, the placement decodes no texture at all.
#[test]
fn the_previews_textures_are_the_placements() {
    let Some(f) = fixture("map/campaign/000_Greyfell.map") else {
        return;
    };
    let mut scene = Scene::empty();
    // The construction cache lends its texture table to the preview, as the game does.
    let mut construction = DrawableCache::default();
    let mut preview = DrawableCache::without_decals();
    let mut base = Vec::new();
    let placed = add_preview_objects(
        &f.world,
        &f.art,
        &f.library,
        &[Placement {
            kind: PlacedKind::Building(f.kind),
            cell: f.cell,
            angle: 0,
            adorn: None,
        }],
        &mut scene,
        &mut base,
        &mut preview,
        &mut construction,
    );
    assert_eq!(
        placed.buildings_drawn, 1,
        "building {} drew no preview",
        f.kind
    );
    // The background warm-up's merge, after a click built the preview itself.
    let meshes = scene.meshes.len();
    let shown = construction.adopt(
        &mut scene,
        prepare_building(&f.art, &f.library, f.kind),
        false,
    );
    assert!(shown.is_none(), "no second preview mesh was asked for");
    assert!(
        scene.meshes.len() > meshes,
        "the construction drawables were merged"
    );
    // (The scaffold's textures are new: the preview draws no scaffold.)
    let names: std::collections::BTreeSet<&str> =
        scene.textures.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        names.len(),
        scene.textures.len(),
        "the merge added a texture the scene already held by name"
    );
    let built = scene.textures.len();

    // The placement after the click.
    let mut base = Vec::new();
    let _ = add_building(
        &f.world,
        &f.art,
        &f.library,
        &mut construction,
        f.kind,
        f.cell,
        0,
        &mut scene,
        &mut base,
    );
    assert_eq!(
        scene.textures.len(),
        built,
        "the placement decoded a texture the preview or the warm-up had already read"
    );
}

/// A preview stands on no ground: the map's contact shadows are the same after it. (A build
/// rebuilds the contact map from its own call's placements, so the preview's call used to
/// replace the whole map's with one patch; the load-time warm-up runs before the first upload.)
/// The marker stands in for the map's own patches (see [`plant_contact_marker`]): the shipped
/// build leaves Greyfell's map clear since decals23 (RENDER-01-29 4h) and light-r45, and this
/// test holds the preview's call does not rebuild it.
#[test]
fn a_preview_leaves_the_grounds_contact_shadows_alone() {
    let Some(f) = fixture("map/campaign/000_Greyfell.map") else {
        return;
    };
    let art = sf_render::live::LiveArt::from_map(&f.art, &f.doc);
    let mut live = sf_render::live::build_live_scene_with(&f.world, None, Some(&art)).unwrap();
    let before = plant_contact_marker(&mut live.scene, &f.world);
    let mut construction = DrawableCache::default();
    let mut preview = DrawableCache::without_decals();
    let placed = add_preview_objects(
        &f.world,
        &f.art,
        &f.library,
        &[Placement {
            kind: PlacedKind::Building(f.kind),
            cell: f.cell,
            angle: 0,
            adorn: None,
        }],
        &mut live.scene,
        &mut live.base_transforms,
        &mut preview,
        &mut construction,
    );
    assert_eq!(placed.buildings_drawn, 1);
    let after = &live.scene.terrain_surface.as_ref().unwrap().contact;
    assert!(*after == before, "the preview changed the contact map");
}

/// The prepared preview mesh is the one a click's own preview build draws: the same vertices,
/// and per submesh the same material over the same texture.
#[test]
fn the_prepared_preview_is_the_clicks_preview() {
    let Some(f) = fixture("map/campaign/000_Greyfell.map") else {
        return;
    };
    let mut clicked = Scene::empty();
    let mut base = Vec::new();
    let _ = add_preview_objects(
        &f.world,
        &f.art,
        &f.library,
        &[Placement {
            kind: PlacedKind::Building(f.kind),
            cell: f.cell,
            angle: 0,
            adorn: None,
        }],
        &mut clicked,
        &mut base,
        &mut DrawableCache::without_decals(),
        &mut DrawableCache::default(),
    );
    let click_mesh = &clicked.meshes[clicked.nodes[0].mesh];

    let mut merged = Scene::empty();
    let shown = DrawableCache::default()
        .adopt(
            &mut merged,
            prepare_building(&f.art, &f.library, f.kind),
            true,
        )
        .unwrap();
    let mesh = &merged.meshes[shown];
    let positions = |m: &sf_render::Mesh| m.vertices.iter().map(|v| v.position).collect::<Vec<_>>();
    assert_eq!(positions(mesh), positions(click_mesh));
    assert_eq!(mesh.indices, click_mesh.indices);
    let drawn = |scene: &Scene, m: &sf_render::Mesh| {
        m.submeshes
            .iter()
            .map(|sm| {
                let mut material = scene.materials[sm.material].clone();
                let texture = material
                    .texture
                    .take()
                    .map(|t| scene.textures[t].name.clone());
                (
                    format!("{material:?}"),
                    texture,
                    sm.first_index,
                    sm.index_count,
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(drawn(&merged, mesh), drawn(&clicked, click_mesh));
}

/// A kind with a moving part (RENDER-01-31) reads its body model once: a second placement poses
/// the same model into its own mesh and adds no texture (placestutter20).
#[test]
fn an_animated_kind_loads_its_body_once() {
    let Some(f) = fixture("map/campaign/000_Greyfell.map") else {
        return;
    };
    let Some(kind) = (1..=120u8).find(|k| f.library.building_anim(*k).is_some()) else {
        println!("skip: the install ships no building with a moving part");
        return;
    };
    let mut scene = Scene::empty();
    let mut cache = DrawableCache::default();
    let mut base = Vec::new();
    let first = add_building(
        &f.world, &f.art, &f.library, &mut cache, kind, f.cell, 0, &mut scene, &mut base,
    );
    assert!(first.body.is_some());
    let first_models = cache.take_building_anims();
    assert_eq!(first_models.len(), 1, "one body model for the placement");
    let textures = scene.textures.len();
    let other = Cell::new(f.cell.x.saturating_add(24), f.cell.y);
    let mut base = Vec::new();
    let _second = add_building(
        &f.world, &f.art, &f.library, &mut cache, kind, other, 0, &mut scene, &mut base,
    );
    let second_models = cache.take_building_anims();
    assert_eq!(second_models.len(), 1);
    assert!(
        std::sync::Arc::ptr_eq(&first_models[0].model, &second_models[0].model),
        "the second placement read its own body model"
    );
    assert_eq!(
        scene.textures.len(),
        textures,
        "the second placement decoded the body's textures again"
    );
}

/// An object that appears after the map's build (a script's bindstone) adds its contact patch
/// to the ground's map instead of replacing the map's own patches (placestutter20). The marker
/// stands in for the map's own patches (see [`plant_contact_marker`]): the shipped build leaves
/// Greyfell's map clear since decals23 (RENDER-01-29 4h) and light-r45.
#[test]
fn a_runtime_object_adds_its_contact_patch() {
    let Some(f) = fixture("map/campaign/000_Greyfell.map") else {
        return;
    };
    let art = sf_render::live::LiveArt::from_map(&f.art, &f.doc);
    let mut live = sf_render::live::build_live_scene_with(&f.world, None, Some(&art)).unwrap();
    let before = plant_contact_marker(&mut live.scene, &f.world);
    let mut cache = DrawableCache::default();
    let placed = add_objects_adding_contact(
        &f.world,
        &f.art,
        &f.library,
        &[Placement {
            kind: PlacedKind::Object(sf_game::BINDSTONE_OBJECT),
            cell: f.cell,
            angle: 0,
            adorn: None,
        }],
        &mut live.scene,
        &mut live.base_transforms,
        &mut cache,
    );
    assert_eq!(placed.objects_drawn, 1, "the bindstone drew");
    let after = live.scene.terrain_surface.as_ref().unwrap().contact.clone();
    // The bindstone carries no contact patch of its own, so the map's must come out untouched:
    // the old call rebuilt the map from this one placement and zeroed every patch of the map.
    assert_eq!(
        after, before,
        "a runtime object replaced the ground's contact shadows"
    );
}
