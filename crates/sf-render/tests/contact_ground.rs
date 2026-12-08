// SPDX-License-Identifier: GPL-3.0-or-later
//! The contact ground (RENDER-01-02x): placed things bed into their terrain. The ground decal
//! of a building or tree draws alpha-blended (the engine's decal element rule), the contact map
//! darkens the terrain into every placement's own footprint, and the shipped tree decals'
//! borders — the "odd square" — are exactly the texels that a mode-0 (cut-out) draw paints
//! opaque. Skips without the install and the corpus.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;
use std::sync::Arc;

use sf_game::footprint::{mask_bits, FootprintCatalog};
use sf_game::rts::RtsCatalog;
use sf_game::{Cell, JobTable, MapGrid, World};
use sf_render::objects::{add_objects, map_placements, ObjectLibrary};
use sf_render::{Art, Scene, TerrainSurface, CONTACT_TEXELS_PER_CELL};

fn env_path(name: &str, default: &str) -> PathBuf {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

/// Greyfell's world, footprint catalogue and placements, or `None` without the corpus.
fn greyfell() -> Option<(
    World,
    Arc<FootprintCatalog>,
    Art,
    Vec<sf_render::objects::Placement>,
)> {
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
        return None;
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
    Some((world, footprints, art, placements))
}

/// A ground decal draws alpha-blended, whatever its texture block's mode byte says (the
/// engine's decal element is "alpha-blended, depth-writing", RENDER-01-02) — a mode-0 read
/// paints the skirt opaque, and the tree decals' 2..17-alpha borders made the "odd square".
#[test]
fn ground_decals_draw_alpha_blended() {
    let Some((world, _footprints, art, placements)) = greyfell() else {
        return;
    };
    let library = ObjectLibrary::load(&art);
    let mut scene = Scene::empty();
    let mut base = Vec::new();
    add_objects(&world, &art, &library, &placements, &mut scene, &mut base);
    // Every submesh whose texture names a decal is blended; ordinary opaque materials are not.
    let (mut decals, mut opaque) = (0usize, 0usize);
    for material in &scene.materials {
        let is_decal = material
            .name
            .as_deref()
            .is_some_and(|n| n.contains("decal"))
            || material
                .texture
                .and_then(|t| scene.textures.get(t))
                .is_some_and(|t| t.name.contains("decal"));
        if is_decal {
            decals += 1;
            assert_eq!(
                material.blend,
                sf_render::scene::Blend::Alpha,
                "{} draws as {:?}",
                material.name.as_deref().unwrap_or("?"),
                material.blend
            );
            assert!(
                material.depth_write,
                "{} must still write depth",
                material.name.as_deref().unwrap_or("?")
            );
        } else if material.blend == sf_render::scene::Blend::Opaque {
            opaque += 1;
        }
    }
    assert!(decals >= 10, "the scene draws {decals} decal materials");
    assert!(opaque >= 100, "ordinary materials stayed opaque: {opaque}");
}

/// The contact map follows the placements that bed into the ground (RENDER-01-29 4h): a building
/// lays **none** — its own ground decal, drawn on the terrain, is the darkening, and the engine
/// gives a building no point shadow (`object_building_init.lua` registers only ElementMesh /
/// ElementSkin / ElementDecal); a placement whose drawable carries a `*_decal` element lays none
/// either, for the same reason. The map is still the 4-texels-per-cell square the terrain shader
/// samples.
///
/// Before round 23 every building cell stood at the full `CONTACT_DEPTH` (0.45) *under* its
/// decal's own blend: the owner's "building decals are too prominent". The engine's own record of
/// which cells a building covers is still read here, to prove none of them is darkened.
#[test]
fn the_contact_map_follows_the_placements() {
    let Some((world, footprints, art, placements)) = greyfell() else {
        return;
    };
    let side = usize::from(world.grid.size());
    let mut scene = Scene::empty();
    scene.terrain_surface = Some(TerrainSurface {
        side,
        layers: Vec::new().into(),
        detail_layers: Vec::new().into(),
        normal_layers: Vec::new().into(),
        detail_is_base: Vec::new(),
        mirrored: Vec::new(),
        d_variant_from: 0,
        cell_layers: Vec::new(),
        cell_weights: Vec::new(),
        repeat_cells: 4.0,
        base_repeats: 4.0,
        mesh: 0,
        lightmap: None,
        heights: Vec::new(),
        contact: Vec::new(),
        overlay: Default::default(),
    });
    let library = ObjectLibrary::load(&art);
    let mut base = Vec::new();
    add_objects(&world, &art, &library, &placements, &mut scene, &mut base);
    let surface = scene.terrain_surface.as_ref().unwrap();
    let texels = side * CONTACT_TEXELS_PER_CELL;
    assert_eq!(surface.contact.len(), texels * texels);
    let sample = |cell: Cell| -> u8 {
        let tx = usize::from(cell.x) * CONTACT_TEXELS_PER_CELL + CONTACT_TEXELS_PER_CELL / 2;
        let tz = usize::from(cell.y) * CONTACT_TEXELS_PER_CELL + CONTACT_TEXELS_PER_CELL / 2;
        surface.contact[tz * texels + tx]
    };
    // The orc foodstore (building 111 at 254,162): every solid footprint cell of its own mask
    // stays clear - its decal (`building_human_..._decal`-style dirt patch) is the darkening.
    let placed = placements
        .iter()
        .find(|p| matches!(p.kind, sf_render::objects::PlacedKind::Building(111)))
        .expect("Greyfell places the orc foodstore");
    let mask = footprints.buildings.get(&111).unwrap().mask(placed.angle);
    let solid: Vec<Cell> = mask
        .cells()
        .filter(|&(_, _, b)| b & (mask_bits::SOLID | mask_bits::APRON) != 0)
        .map(|(dx, dy, _)| {
            Cell::new(
                (i32::from(placed.cell.x) + dx).max(0) as u16,
                (i32::from(placed.cell.y) + dy).max(0) as u16,
            )
        })
        .collect();
    assert!(solid.len() >= 10, "the foodstore's outline rasterises");
    for cell in &solid {
        assert_eq!(sample(*cell), 0, "footprint cell {cell:?} must stay clear");
    }
    // Every placement that draws a ground decal stays clear under it, wherever it stands.
    let decal_bearing = placements.iter().filter(|p| {
        library
            .art_of(p.kind)
            .is_some_and(|a| a.meshes.iter().any(|m| m.contains("decal")))
    });
    let mut checked = 0usize;
    for p in decal_bearing {
        assert_eq!(
            sample(p.cell),
            0,
            "{:?} at {:?} draws a decal and must lay no contact patch",
            p.kind,
            p.cell
        );
        checked += 1;
    }
    assert!(
        checked >= 5,
        "Greyfell places decal-bearing things: {checked}"
    );
    // The map is not all dark: most texels stay clear.
    let dark = surface.contact.iter().filter(|&&b| b > 0).count();
    assert!(
        dark < surface.contact.len() / 4,
        "{dark} of {} texels darkened",
        surface.contact.len()
    );
}

/// The shipped tree decals hold their border texels above the alpha test (alpha 2..17 where a
/// cut-out read draws them fully opaque) — the measured origin of the "odd square at the edges
/// of their ground textures".
#[test]
fn the_tree_decal_textures_hold_non_zero_borders() {
    let corpus = env_path(
        "SPELLFORCE_CORPUS",
        r"D:\spellforce_reconstruction\game_data\unpacked",
    );
    for name in [
        "nature_tree_elf3_medium_decal",
        "nature_tree_elf3_small_decal",
    ] {
        let Ok(bytes) = std::fs::read(corpus.join("texture").join(format!("{name}.dds"))) else {
            println!("skip: {name}.dds absent");
            continue;
        };
        let img = sf_image::decode(&bytes).unwrap();
        let (w, h) = (img.width as usize, img.height as usize);
        let alpha = |x: usize, y: usize| img.pixels[(y * w + x) * 4 + 3];
        let corners = [
            alpha(0, 0),
            alpha(w - 1, 0),
            alpha(0, h - 1),
            alpha(w - 1, h - 1),
        ];
        assert!(
            corners.iter().any(|&a| a > 0),
            "{name}: all four corners are alpha 0"
        );
    }
}
