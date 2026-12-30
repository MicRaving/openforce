// SPDX-License-Identifier: GPL-3.0-or-later
//! The viewport's scene: the opened map drawn the way the game draws it.
//!
//! # What the scene is
//!
//! The editor does not run the game's simulation to draw a map (it has no figures, no jobs and
//! no script state — those are `sf-game`'s), so it builds the scene the live view builds for the
//! map's *static* part, from the same public pieces and with the same rules:
//!
//! * the ground — one mesh over the height field at the engine's scale
//!   (`sf_render::terrain::terrain_mesh_from_height_field`), with the game's own per-cell ground
//!   mix: each cell's tile id through `sf_render::terrain_blend::tile_mix` (MAP-01-T2: the tile
//!   table's texture slots and weights, chunk `0x4`'s slot -> landscape table), the tile-0 fill
//!   pass and the four-nearest-cell smoothstep weights the live view uses. The editor repeats
//!   `sf-render`'s `surface_terrain` rule here because that function is private to the live view
//!   and takes a `sf_game::World`; the numbers it uses are the same (`terrain_blend`'s own
//!   `tile_mix`/`encode_mix`, `live::ground_periods`).
//! * the water — the map's own `0x28` sources flooded by the engine's rule
//!   (`sf_render::water::lakes`, which takes the water sources directly) and its mesh
//!   (`sf_render::water::water_mesh`), with the lake and sea materials.
//! * the map's objects and buildings — `sf_render::objects::map_placements` and `add_objects`.
//!
//! Anything the editor cannot draw without the simulation (the scattered ground foliage, the
//! figures) is left out and named in the scene's notes, so a reviewer sees what is missing.
//!
//! # The overlay
//!
//! The tiling view ([`super::overlay`]) draws each cell's tile type as a flat colour over the
//! ground. It is a scene of its own (the same ground mesh, flat-coloured per tile id, and the
//! water), so switching modes never touches the textured scene.

use sf_game::job::JobTable;
use sf_game::map::MapGrid;
use sf_game::{Cell, World};
use sf_map::MapDocument;
use sf_render::art::Art;
use sf_render::lighting::Lightmap;
use sf_render::live::ground_periods;
use sf_render::math::Mat4;
use sf_render::objects::{add_objects, map_placements, object_transform, ObjectLibrary};
use sf_render::scene::{
    Blend, Material, Mesh, Node, NodeKind, Scene, SubMeshRange, TextureData, TexturePixels, Vertex,
};
use sf_render::std_camera::{CELL_SIZE, HEIGHT_UNIT};
use sf_render::terrain::{terrain_mesh_from_height_field, TerrainScale};
use sf_render::terrain_blend::{encode_mix, resample_square, tile_mix, Ground, GroundImage};
use sf_render::water::environment as water_environment;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::terrain::passability::{PassabilityGrid, Reason};
use crate::terrain::startbuildings::StartBuilding;

/// Passes of the tile-0 fill (the live view's `FILL_PASSES`).
const FILL_PASSES: usize = 6;
/// The largest side a ground layer is kept at. The editor's layers are decoded texels, four times
/// the game's blocks (the arrays grow with a painted ground), so an HD ground stays at the 512 px
/// it had: 1024 would be 0.7 GB on Greyfell.
const MAX_GROUND_SIDE: usize = 512;
/// The key a water cell shades under in the flat (overlay) terrain.
const WATER_KEY: usize = 256;

/// What the scene was built from, for the panel and the notes.
#[derive(Clone, Debug, Default)]
pub struct SceneReport {
    pub side: u16,
    pub grounds: usize,
    pub water_cells: usize,
    /// The scene's first water material (the lake's; the sea's follows): what a replaced water
    /// surface ([water_surface]) offsets its submeshes by. None without a water node.
    pub water_first_material: Option<usize>,
    pub objects: usize,
    pub buildings: usize,
    pub notes: Vec<String>,
    /// How many tile ids the ground's table holds (the map's tile table's textured ids plus the
    /// void), each of them paintable without a rebuild.
    pub tile_ids: usize,
    /// The ground's tile id → data texels, for **every** tile id the map's table names (not only
    /// the ones its cells used). The live tile stroke writes a painted cell from this table
    /// (`crate::ui::tile_watch::GroundWatch::set_tile_texels`), so a ground the map lacked at
    /// build shows at once instead of after a scene rebuild.
    pub tile_texels: Option<TileTexels>,
    /// What registering a ground on its first use needs ([`GroundBook`]); `None` for a scene
    /// without a textured ground.
    pub ground_book: Option<GroundBook>,
}

/// Per tile id, the two data texels a cell of that tile draws: its ground mix and, for an edge
/// tile, its under ground in the fourth channel (`docs/spec/MAP-01.md` MAP-01-T2). Every cell of
/// one tile id carries the same bytes, so the table is one entry per id.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TileTexels {
    entries: Vec<Option<([u8; 4], [u8; 4])>>,
}

impl TileTexels {
    /// The texels of `tile`; `None` for an id the map's table does not name.
    pub fn cell(&self, tile: u8) -> Option<([u8; 4], [u8; 4])> {
        self.entries.get(usize::from(tile)).copied().flatten()
    }

    /// How many tile ids hold texels.
    pub fn named(&self) -> usize {
        self.entries.iter().flatten().count()
    }

    /// A table from explicit entries (the tile stroke's tests).
    #[cfg(test)]
    pub(crate) fn for_test(entries: Vec<Option<([u8; 4], [u8; 4])>>) -> Self {
        Self { entries }
    }
}

/// The water node's label: the ground is the other terrain node ([`terrain_mesh_index`]).
pub const WATER_LABEL: &str = "water";

/// The editor's scene for one map: the textured ground plus its water and objects, and the
/// light the map's hour gives it.
///
/// `library` is the object library the objects draw from — the caller's ([`crate::place::scene::
/// map_library`], the install's scripts with the project mod's own rows over them), so a map
/// opened after the library was re-read draws what the files now say.
pub fn build(
    doc: &MapDocument,
    heights: &[u16],
    art: Option<&Art>,
    library: &ObjectLibrary,
) -> (Scene, SceneReport) {
    let Some(side) = doc.views.tile_layer.as_ref().map(|l| l.map_size) else {
        let mut scene = Scene::empty();
        scene.notes.push("the map has no tile layer".to_string());
        return (scene, SceneReport::default());
    };
    if side == 0 || heights.len() < usize::from(side) * usize::from(side) {
        let mut scene = Scene::empty();
        scene
            .notes
            .push("the height field does not cover the map".to_string());
        return (scene, SceneReport::default());
    }
    let mut report = SceneReport {
        side,
        ..SceneReport::default()
    };
    let mut scene = Scene::empty();
    let base = match terrain_mesh_from_height_field(side, heights, TerrainScale::ENGINE) {
        Ok(mesh) => mesh,
        Err(e) => {
            scene.notes.push(format!("the ground mesh: {e}"));
            return (scene, report);
        }
    };
    let tiles: Vec<u8> = doc
        .views
        .tile_layer
        .as_ref()
        .map(|l| l.tiles.clone())
        .unwrap_or_default();
    let (mesh, surface, note, palette) = match art {
        Some(art) => surface_terrain(doc, side, &tiles, base, art, &mut report),
        None => {
            let (mesh, materials) = flat_terrain(side, &tiles, base);
            scene.materials.extend(materials);
            (
                mesh,
                None,
                "no install art: flat ground colours".to_string(),
                PaletteClimate::default(),
            )
        }
    };
    scene.notes.push(note);
    scene.climate = palette.climate;
    scene.tile_climate = palette.tiles;
    scene.weather_slots = doc
        .views
        .byte_list
        .as_ref()
        .map(|list| list.values.clone())
        .unwrap_or_default();
    let day = crate::terrain::climate::day_fraction(doc);
    let weather_type = crate::terrain::climate::map_type(doc).unwrap_or(0);
    let effective = palette.climate.with_tiles(palette.tiles);
    scene.notes.push(crate::terrain::climate::describe(
        weather_type,
        effective,
        day,
    ));
    let terrain_mesh = scene.meshes.len();
    scene.meshes.push(mesh.into());
    if let Some(surface) = surface {
        // The terrain pipeline draws the ground with the material of the mesh's first submesh
        // (the live view's own single white `terrain` material); the ground's texture is the
        // surface's, not the material's.
        scene.materials.push(Material::flat(
            Some("terrain".to_string()),
            [1.0, 1.0, 1.0, 1.0],
        ));
        scene.terrain_surface = Some(sf_render::terrain_blend::TerrainSurface {
            mesh: terrain_mesh,
            ..surface
        });
        // The map's climate lights it: the weather type's own sky, fog and light tables at the
        // map's time of day, and the light map computed from those tables (RENDER-01-05,
        // RENDER-03-14).
        let (light, params) = crate::terrain::climate::light_of_type(weather_type, effective, day);
        if let Some(surface) = scene.terrain_surface.as_mut() {
            surface.lightmap = Some(Lightmap::compute(heights, usize::from(side), &params));
            surface.heights = heights.to_vec();
        }
        scene.light = Some(light);
    }
    scene.nodes.push(Node {
        mesh: terrain_mesh,
        transform: Mat4::IDENTITY,
        kind: NodeKind::Terrain,
        label: "terrain".to_string(),
        skinned: false,
    });
    let mut base_transforms = vec![Mat4::IDENTITY];

    // The water: the map's own sources, flooded by the engine's rule over the height field.
    let (water_cells, water_first) =
        add_editor_water(doc, side, heights, art, &mut scene, &mut base_transforms);
    report.water_cells = water_cells;
    report.water_first_material = water_first;

    // The map's objects and buildings: `sf_render::objects::add_objects` reads a `sf_game::World`
    // for the cells, the deposits and the footprints, so the editor builds the world's own grid
    // from the map (`MapGrid::from_map_with`, the engine's load rule) and hands it over. The grid
    // is built for the drawing only: the editor never steps it.
    if let Some(art) = art {
        let placements = map_placements(doc);
        match MapGrid::from_map(doc) {
            Ok(grid) => {
                // The job table is empty: the editor never steps the world, and the drawing
                // reads none of it.
                let mut world = World::new(grid, JobTable::from_millis(&[]));
                let objects = add_objects(
                    &world,
                    art,
                    library,
                    &placements,
                    &mut scene,
                    &mut base_transforms,
                );
                world.clear_figures();
                report.objects = objects.objects_drawn;
                report.buildings = objects.buildings_drawn;
                scene.notes.push(format!(
                    "objects: {} placed, {} objects and {} buildings drawn, {} without art",
                    objects.placed,
                    objects.objects_drawn,
                    objects.buildings_drawn,
                    objects.without_art
                ));
            }
            Err(e) => scene
                .notes
                .push(format!("objects: the grid does not build: {e}")),
        }
        scene.notes.push(
            "the scattered ground foliage and the figures are not drawn: they need the game's \
             simulation (the editor draws the map's static part)"
                .to_string(),
        );
    }
    report.notes = scene.notes.clone();
    scene.stats.terrain_cells = u64::from(side) * u64::from(side);
    // The height brush's footprint, drawn on the ground by the frame's own sync
    // (`brush_overlay::sync`); hidden until the pointer is over the map.
    super::brush_overlay::add(&mut scene);
    super::refusal_overlay::add(&mut scene, side);
    (scene, report)
}

/// The tiling view's scene: the same ground mesh, flat-coloured per cell by tile id, plus the
/// water. No textures, no objects — the overlay is about the tile layer.
pub fn build_tiles(doc: &MapDocument, heights: &[u16]) -> (Scene, SceneReport) {
    let Some(side) = doc.views.tile_layer.as_ref().map(|l| l.map_size) else {
        return (Scene::empty(), SceneReport::default());
    };
    if side == 0 || heights.len() < usize::from(side) * usize::from(side) {
        return (Scene::empty(), SceneReport::default());
    }
    let tiles = doc
        .views
        .tile_layer
        .as_ref()
        .map(|l| l.tiles.clone())
        .unwrap_or_default();
    let mut report = SceneReport {
        side,
        ..SceneReport::default()
    };
    let mut scene = Scene::empty();
    let Ok(base) = terrain_mesh_from_height_field(side, heights, TerrainScale::ENGINE) else {
        return (scene, report);
    };
    let (mesh, materials) = flat_terrain(side, &tiles, base);
    scene.materials.extend(materials);
    let mesh_index = scene.meshes.len();
    scene.meshes.push(mesh.into());
    // The light of the map's climate, as the textured view has it: the tile colours are lit by
    // the same tables, so the overlay reads as a map and not as a flat poster. The terrain
    // pipeline draws only a surface with a light map; the tile view's ground is drawn by the
    // ordinary material pipeline instead, so it takes the light and no surface. Without art the
    // map's palette class is not readable, so the climate is the scene's own (temperate) and the
    // type byte's tables still decide the sky, fog and light.
    let day = crate::terrain::climate::day_fraction(doc);
    let weather_type = crate::terrain::climate::map_type(doc).unwrap_or(0);
    let (light, _params) = crate::terrain::climate::light_of_type(
        weather_type,
        sf_render::weather::Climate::default(),
        day,
    );
    scene.light = Some(light);
    scene.notes.push(crate::terrain::climate::describe(
        weather_type,
        sf_render::weather::Climate::default(),
        day,
    ));
    scene.terrain_surface = None;
    scene.nodes.push(Node {
        mesh: mesh_index,
        transform: Mat4::IDENTITY,
        kind: NodeKind::Terrain,
        label: "tiles".to_string(),
        skinned: false,
    });
    let mut base_transforms = vec![Mat4::IDENTITY];
    (report.water_cells, report.water_first_material) =
        add_editor_water(doc, side, heights, None, &mut scene, &mut base_transforms);
    report.notes = scene.notes.clone();
    super::brush_overlay::add(&mut scene);
    super::refusal_overlay::add(&mut scene, side);
    (scene, report)
}

/// The map as the game draws it, with the passability grid painted over the ground.
///
/// The overlay is one extra mesh: a quad per cell that is not [`Reason::Open`], at the terrain's
/// own four corner heights plus a small lift, alpha-blended in the reason's colour
/// ([`Reason::colour`], the palette `terrain::passability` documents). The ground beneath is the
/// textured view (with art) or the tile-coloured one (without), so a blocked cell reads as the
/// map's own ground with a tint rather than as a second map.
///
/// Called by the shell when the terrain editor's overlay is
/// [`crate::terrain::ui::OverlayMode::Passability`]; `build` stays the plain view.
pub fn build_with_passability(
    doc: &MapDocument,
    heights: &[u16],
    art: Option<&Art>,
    library: &ObjectLibrary,
    pass: &PassabilityGrid,
) -> (Scene, SceneReport) {
    let (mut scene, mut report) = build(doc, heights, art, library);
    let cells = add_passability_overlay(&mut scene, heights, pass);
    if cells > 0 {
        scene.notes.push(format!(
            "passability overlay: {cells} non-open cell{}",
            crate::ui::widgets::plural_suffix(cells)
        ));
        report.notes = scene.notes.clone();
    }
    (scene, report)
}

/// The overlay's world lift above the ground, in the renderer's units (one raw height unit is
/// [`HEIGHT_UNIT`] = 0.01). Ours: an editor overlay floats a little above the surface it tints,
/// so it does not fight the ground's depth test on a slope.
pub const PASSABILITY_LIFT: f32 = 0.06;

/// Append the passability overlay to `scene`; returns how many cells it tinted.
///
/// One quad per non-open cell, four vertices at the cell's own corner heights (so the tint
/// follows the ground), one submesh and one alpha material per [`Reason`] (the legend order).
fn add_passability_overlay(scene: &mut Scene, heights: &[u16], pass: &PassabilityGrid) -> usize {
    let side = usize::from(pass.side());
    let quads = side.saturating_sub(1);
    if quads == 0 || heights.len() < side.saturating_mul(side) {
        return 0;
    }
    let height_at = |x: usize, y: usize| -> f32 {
        heights
            .get(y.saturating_mul(side).saturating_add(x))
            .map_or(0.0, |h| f32::from(*h) * HEIGHT_UNIT + PASSABILITY_LIFT)
    };
    let mut vertices: Vec<Vertex> = Vec::new();
    let mut per_reason: Vec<(Reason, Vec<u32>)> = Reason::ALL
        .iter()
        .map(|&reason| (reason, Vec::new()))
        .collect();
    let mut cells = 0usize;
    for y in 0..quads {
        for x in 0..quads {
            let (Ok(cx), Ok(cy)) = (u16::try_from(x), u16::try_from(y)) else {
                continue;
            };
            let reason = pass.reason(cx, cy);
            if reason == Reason::Open {
                continue;
            }
            let base = u32::try_from(vertices.len()).unwrap_or(u32::MAX);
            for (dx, dy) in [(0usize, 0usize), (1, 0), (0, 1), (1, 1)] {
                vertices.push(Vertex {
                    position: [
                        (x + dx) as f32 * CELL_SIZE,
                        height_at(x + dx, y + dy),
                        (y + dy) as f32 * CELL_SIZE,
                    ],
                    normal: [0.0, 1.0, 0.0],
                    uv: [(x + dx) as f32, (y + dy) as f32],
                });
            }
            // The terrain mesh's own alternating diagonal (the engine's height query).
            let quad: [u32; 6] = if (x + y) % 2 == 0 {
                [0, 2, 3, 0, 3, 1]
            } else {
                [0, 2, 1, 2, 3, 1]
            };
            if let Some((_, list)) = per_reason.iter_mut().find(|(r, _)| *r == reason) {
                list.extend(quad.iter().map(|i| base.saturating_add(*i)));
            }
            cells = cells.saturating_add(1);
        }
    }
    let mut indices = Vec::new();
    let mut materials = Vec::new();
    let mut submeshes = Vec::new();
    let first_material = scene.materials.len();
    for (reason, list) in &per_reason {
        if list.is_empty() {
            continue;
        }
        submeshes.push(SubMeshRange {
            first_index: indices.len(),
            index_count: list.len(),
            material: first_material.saturating_add(materials.len()),
        });
        let mut material = Material::flat(
            Some(format!("passability: {}", reason.label())),
            reason.colour(),
        );
        material.blend = Blend::Alpha;
        material.depth_write = false;
        material.unlit = true;
        materials.push(material);
        indices.extend_from_slice(list);
    }
    if indices.is_empty() {
        return 0;
    }
    let mesh = scene.meshes.len();
    scene.meshes.push(
        Mesh {
            name: "passability".to_string(),
            vertices,
            indices,
            submeshes,
            skin: None,
        }
        .into(),
    );
    scene.materials.extend(materials);
    scene.nodes.push(Node {
        mesh,
        transform: Mat4::IDENTITY,
        kind: NodeKind::Object,
        label: "passability".to_string(),
        skinned: false,
    });
    cells
}

/// How far above the ground the owner's outline band floats, in renderer units (ours, like the\n/// passability overlay: a band must not fight the ground's depth test on a slope).\npub const OUTLINE_LIFT: f32 = 0.05;\n\n/// The 2030 footprint outlines of one building, in cells relative to its anchor (one ring per\n/// outline): what the owner's ground band is drawn from.\ntype OutlineRings = Vec<Vec<(f32, f32)>>;\n\n/// How far above the ground the owner's outline band floats, in renderer units (ours, like the\n/// passability overlay: a band must not fight the ground's depth test on a slope).\npub const OUTLINE_LIFT: f32 = 0.05;\n\n/// How far above the ground the owner's outline band floats, in renderer units (ours, like the
/// passability overlay: a band must not fight the ground's depth test on a slope).
pub const OUTLINE_LIFT: f32 = 0.05;

/// The 2030 footprint outlines of one building, in cells relative to its anchor (one ring per
/// outline): what the owner's ground band is drawn from.
type OutlineRings = Vec<Vec<(f32, f32)>>;

/// A starting building's placeholder column: half its side and its height, in renderer units. The
/// fallback when the install has no model for the type (or no install is open): a column one and a
/// half cells across, tall enough to stand out of the trees at the default camera.
const START_MARKER_HALF: f32 = CELL_SIZE * 0.75;
const START_MARKER_HEIGHT: f32 = 6.0;

/// The marker colour of an owner. Ours, an editor palette: 0 (neutral) is grey, the players
/// cycle through six distinct hues; the selected building is drawn white and twice as tall.
fn start_marker_colour(owner: u16) -> [f32; 4] {
    const PLAYERS: [[f32; 4]; 6] = [
        [0.20, 0.45, 0.95, 1.0],
        [0.90, 0.25, 0.20, 1.0],
        [0.25, 0.80, 0.30, 1.0],
        [0.95, 0.80, 0.15, 1.0],
        [0.70, 0.30, 0.85, 1.0],
        [0.15, 0.80, 0.85, 1.0],
    ];
    if owner == 0 {
        return [0.62, 0.62, 0.62, 1.0];
    }
    let slot = usize::from(owner.saturating_sub(1)) % PLAYERS.len();
    PLAYERS.get(slot).copied().unwrap_or([1.0, 0.0, 1.0, 1.0])
}

thread_local! {
    /// The install's building art, kept for the viewport: a brush stroke rebuilds the scene, and
    /// opening the database and the paks again on every stroke would stall the editor. The editor
    /// draws one install at a time, on its own thread.
    static BUILDING_ART: std::cell::RefCell<Option<(PathBuf, std::rc::Rc<crate::terrain::startbuildings::BuildingArt>)>> =
        const { std::cell::RefCell::new(None) };
}

/// The building art of `install`, opened once and kept (`BUILDING_ART`).
fn building_art(
    install: &Path,
) -> Option<std::rc::Rc<crate::terrain::startbuildings::BuildingArt>> {
    BUILDING_ART.with(|slot| {
        let mut slot = slot.borrow_mut();
        if let Some((path, art)) = slot.as_ref() {
            if path == install {
                return Some(art.clone());
            }
        }
        let art = std::rc::Rc::new(crate::terrain::startbuildings::BuildingArt::open(install)?);
        *slot = Some((install.to_path_buf(), art.clone()));
        Some(art)
    })
}

/// Append the starting buildings (chunk `0xB`, RTS-01-41) to `scene`: the **real building model**
/// on its cell and at its angle when the install's art has one (the type is a `sql_building.lua`
/// row, the mesh stands at the anchor turned by `turn(-CenterOfRotation)`, RTS-01-18), with its
/// **footprint outline** (chunk 2030) drawn flat on the ground in the owner's colour (the selected
/// row bright white and wider); the placeholder column stays for a type without a model.
/// `selected` is the panel's row.
///
/// `install` names the install to read the models from; `None` draws the columns only (the marker
/// drawing's fallback, which is also what a map whose tree has no `data/GameData.cff` gets).
/// Returns how many buildings it drew.
pub fn add_start_buildings(
    scene: &mut Scene,
    heights: &[u16],
    side: u16,
    buildings: &[StartBuilding],
    selected: Option<usize>,
    install: Option<&Path>,
) -> usize {
    let art = install.and_then(building_art);
    let mut models = 0usize;
    // `(index, record, footprint radius in cells)` of the buildings that drew a model.
    let mut outlined: Vec<(usize, StartBuilding, OutlineRings)> = Vec::new();
    let mut missing: Vec<usize> = Vec::new();
    if let Some(art) = &art {
        // One mesh per type: a map repeats a hut a dozen times and the vertex data is shared.
        let mut loaded: BTreeMap<u8, Option<usize>> = BTreeMap::new();
        for (index, building) in buildings.iter().enumerate() {
            if building.x >= side || building.y >= side {
                continue;
            }
            let mesh = *loaded
                .entry(building.building_type)
                .or_insert_with(|| art.add_model(scene, building.building_type));
            let Some(mesh) = mesh else {
                missing.push(index);
                continue;
            };
            let ground = drawn_height(
                heights
                    .get(usize::from(building.y) * usize::from(side) + usize::from(building.x))
                    .copied()
                    .unwrap_or(0),
            );
            let mut transform =
                object_transform(Cell::new(building.x, building.y), ground, building.angle);
            if let Some((dx, dy)) = art.mesh_offset(building.building_type, building.angle) {
                // Renderer x is game x, renderer z is game y (as `building_transform` does).
                transform.0[3][0] += dx * CELL_SIZE;
                transform.0[3][2] += dy * CELL_SIZE;
            }
            scene.nodes.push(Node {
                mesh,
                transform,
                kind: NodeKind::Object,
                label: format!("start building {index} at {},{}", building.x, building.y),
                skinned: false,
            });
            models += 1;
            outlined.push((
                index,
                *building,
                art.outline(building.building_type, building.angle),
            ));
        }
    } else {
        missing.extend((0..buildings.len()).filter(|index| {
            buildings
                .get(*index)
                .is_some_and(|b| b.x < side && b.y < side)
        }));
    }
    let columns = add_start_building_columns(scene, heights, side, buildings, selected, &missing);
    add_start_building_outlines(scene, heights, side, &outlined, selected);
    models + columns
}

/// The placeholder columns of the buildings `only` lists (the ones no model was drawn for).
fn add_start_building_columns(
    scene: &mut Scene,
    heights: &[u16],
    side: u16,
    buildings: &[StartBuilding],
    selected: Option<usize>,
    only: &[usize],
) -> usize {
    let side_cells = usize::from(side);
    let mut vertices: Vec<Vertex> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    let mut submeshes = Vec::new();
    let mut materials = Vec::new();
    let first_material = scene.materials.len();
    for &index in only {
        let Some(building) = buildings.get(index) else {
            continue;
        };
        if building.x >= side || building.y >= side {
            continue;
        }
        let ground = heights
            .get(usize::from(building.y) * side_cells + usize::from(building.x))
            .map_or(0.0, |h| f32::from(*h) * HEIGHT_UNIT);
        let is_selected = selected == Some(index);
        let top = ground
            + if is_selected {
                START_MARKER_HEIGHT * 2.0
            } else {
                START_MARKER_HEIGHT
            };
        let (cx, cz) = (
            f32::from(building.x) * CELL_SIZE,
            f32::from(building.y) * CELL_SIZE,
        );
        let h = START_MARKER_HALF;
        let first_index = indices.len();
        // Four sides and the top, each face its own four vertices so the flat normals are right.
        let faces: [([f32; 3], [[f32; 3]; 4]); 5] = [
            (
                [0.0, 0.0, -1.0],
                [
                    [cx - h, ground, cz - h],
                    [cx + h, ground, cz - h],
                    [cx - h, top, cz - h],
                    [cx + h, top, cz - h],
                ],
            ),
            (
                [0.0, 0.0, 1.0],
                [
                    [cx + h, ground, cz + h],
                    [cx - h, ground, cz + h],
                    [cx + h, top, cz + h],
                    [cx - h, top, cz + h],
                ],
            ),
            (
                [-1.0, 0.0, 0.0],
                [
                    [cx - h, ground, cz + h],
                    [cx - h, ground, cz - h],
                    [cx - h, top, cz + h],
                    [cx - h, top, cz - h],
                ],
            ),
            (
                [1.0, 0.0, 0.0],
                [
                    [cx + h, ground, cz - h],
                    [cx + h, ground, cz + h],
                    [cx + h, top, cz - h],
                    [cx + h, top, cz + h],
                ],
            ),
            (
                [0.0, 1.0, 0.0],
                [
                    [cx - h, top, cz - h],
                    [cx + h, top, cz - h],
                    [cx - h, top, cz + h],
                    [cx + h, top, cz + h],
                ],
            ),
        ];
        for (normal, corners) in faces {
            let base = u32::try_from(vertices.len()).unwrap_or(u32::MAX);
            for (i, position) in corners.into_iter().enumerate() {
                vertices.push(Vertex {
                    position,
                    normal,
                    uv: [(i % 2) as f32, (i / 2) as f32],
                });
            }
            // Both windings: the marker is seen from every side, whatever the cull mode.
            for q in [0u32, 2, 3, 0, 3, 1, 0, 3, 2, 0, 1, 3] {
                indices.push(base.saturating_add(q));
            }
        }
        submeshes.push(SubMeshRange {
            first_index,
            index_count: indices.len() - first_index,
            material: first_material.saturating_add(materials.len()),
        });
        let colour = if is_selected {
            [1.0, 1.0, 1.0, 1.0]
        } else {
            start_marker_colour(building.owner)
        };
        let mut material = Material::flat(Some(format!("start building {index}")), colour);
        material.unlit = true;
        materials.push(material);
    }
    if submeshes.is_empty() {
        return 0;
    }
    let count = submeshes.len();
    let mesh = scene.meshes.len();
    scene.meshes.push(
        Mesh {
            name: "start buildings".to_string(),
            vertices,
            indices,
            submeshes,
            skin: None,
        }
        .into(),
    );
    scene.materials.extend(materials);
    scene.nodes.push(Node {
        mesh,
        transform: Mat4::IDENTITY,
        kind: NodeKind::Object,
        label: "start buildings".to_string(),
        skinned: false,
    });
    count
}

/// The owner's mark under every building that drew a model: **its footprint outline** from chunk
/// 2030 (`BuildingArt::outline`), drawn as a flat band on the ground in the owner's colour
/// (`start_marker_colour`) — bright white and wider for the selected row. Ours: the model has no
/// player colour of its own (the engine tints a figure's cloth, not a building), so the outline is
/// what says whose the building is. A type with no 2030 shape gets no band (its column or model
/// still marks it), rather than an invented circle.
fn add_start_building_outlines(
    scene: &mut Scene,
    heights: &[u16],
    side: u16,
    outlined: &[(usize, StartBuilding, OutlineRings)],
    selected: Option<usize>,
) {
    if outlined.is_empty() {
        return;
    }
    let side_cells = usize::from(side);
    let mut vertices: Vec<Vertex> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    let mut submeshes: Vec<SubMeshRange> = Vec::new();
    let mut materials: Vec<Material> = Vec::new();
    let first_material = scene.materials.len();
    for (index, building, rings) in outlined {
        if rings.is_empty() {
            continue;
        }
        let picked = selected == Some(*index);
        // The band's half width, in cells: a hairline normally, a visible border when selected.
        let half_width = if picked { 0.09 } else { 0.045 };
        let anchor = (
            f32::from(building.x) * CELL_SIZE,
            f32::from(building.y) * CELL_SIZE,
        );
        let first_index = indices.len();
        for ring in rings {
            let count = ring.len();
            for edge in 0..count {
                let a = ring.get(edge).copied().unwrap_or((0.0, 0.0));
                let b = ring.get((edge + 1) % count).copied().unwrap_or(a);
                let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                let length = (dx * dx + dy * dy).sqrt();
                if length < 1e-4 {
                    continue;
                }
                // The edge's normal, in cells, times the half width.
                let (nx, ny) = (-dy / length * half_width, dx / length * half_width);
                let corners = [
                    (a.0 + nx, a.1 + ny),
                    (b.0 + nx, b.1 + ny),
                    (b.0 - nx, b.1 - ny),
                    (a.0 - nx, a.1 - ny),
                ];
                let base = u32::try_from(vertices.len()).unwrap_or(u32::MAX);
                for (corner, (cx, cy)) in corners.iter().enumerate() {
                    // Each corner sits on its own cell's ground, so the band follows a slope.
                    let (wx, wy) = (f32::from(building.x) + cx, f32::from(building.y) + cy);
                    let ground = ground_at(heights, side_cells, side, wx, wy) + OUTLINE_LIFT;
                    vertices.push(Vertex {
                        position: [anchor.0 + cx * CELL_SIZE, ground, anchor.1 + cy * CELL_SIZE],
                        normal: [0.0, 1.0, 0.0],
                        uv: [(corner % 2) as f32, (corner / 2) as f32],
                    });
                }
                // Both windings, as the columns: the ground is seen from above, and the band must
                // not vanish where an outline runs clockwise.
                for q in [0u32, 2, 3, 0, 3, 1, 0, 3, 2, 0, 1, 3] {
                    indices.push(base.saturating_add(q));
                }
            }
        }
        if indices.len() == first_index {
            continue;
        }
        submeshes.push(SubMeshRange {
            first_index,
            index_count: indices.len() - first_index,
            material: first_material.saturating_add(materials.len()),
        });
        let colour = if picked {
            [1.0, 1.0, 1.0, 1.0]
        } else {
            start_marker_colour(building.owner)
        };
        let mut material = Material::flat(Some(format!("start building outline {index}")), colour);
        material.unlit = true;
        materials.push(material);
    }
    if submeshes.is_empty() {
        return;
    }
    let mesh = scene.meshes.len();
    scene.meshes.push(
        Mesh {
            name: "start building outlines".to_string(),
            vertices,
            indices,
            submeshes,
            skin: None,
        }
        .into(),
    );
    scene.materials.extend(materials);
    scene.nodes.push(Node {
        mesh,
        transform: Mat4::IDENTITY,
        kind: NodeKind::Object,
        label: "start building outlines".to_string(),
        skinned: false,
    });
}

/// The drawn ground of a cell given in fractional cell coordinates, rounded to the nearest cell;
/// 0 outside the map.
fn ground_at(heights: &[u16], side_cells: usize, side: u16, x: f32, y: f32) -> f32 {
    let (cx, cy) = (x.round(), y.round());
    if cx < 0.0 || cy < 0.0 || cx >= f32::from(side) || cy >= f32::from(side) {
        return 0.0;
    }
    heights
        .get(cy as usize * side_cells + cx as usize)
        .map_or(0.0, |raw| drawn_height(*raw))
}

/// A stand-in for the water's lake shape (`sf_render::water`'s `Lake` is built from a
/// `sf_game::World`; the editor floods the map's `0x28` sources over its own height field).
struct LakeCells {
    level: u32,
    cells: std::collections::BTreeSet<(u16, u16)>,
}

/// The water of the map drawn as the game draws it: the `0x28` sources flooded over the height
/// field, the lakes' and the sea's meshes and materials.
fn add_editor_water(
    doc: &MapDocument,
    side: u16,
    heights: &[u16],
    art: Option<&Art>,
    scene: &mut Scene,
    base_transforms: &mut Vec<Mat4>,
) -> (usize, Option<usize>) {
    let flooded = flood_sources(doc, side, heights);
    if flooded.is_empty() {
        return (0, None);
    }
    let mesh = lake_mesh(&flooded, side, heights);
    if mesh.indices.is_empty() {
        return (0, None);
    }
    if let Some(art) = art {
        scene.environment = Some(water_environment(art));
    }
    let cells: usize = flooded.iter().map(|l| l.cells.len()).sum();
    scene.notes.push(format!(
        "water: {} lake{}, {cells} cell{}",
        flooded.len(),
        crate::ui::widgets::plural_suffix(flooded.len()),
        crate::ui::widgets::plural_suffix(cells)
    ));
    let first = scene.materials.len();
    scene.materials.push(water_material(true));
    scene.materials.push(water_material(false));
    let mut mesh = mesh;
    for sm in &mut mesh.submeshes {
        sm.material += first;
    }
    scene.meshes.push(mesh.into());
    scene.nodes.push(Node {
        mesh: scene.meshes.len() - 1,
        transform: Mat4::IDENTITY,
        kind: NodeKind::Terrain,
        label: WATER_LABEL.to_string(),
        skinned: false,
    });
    base_transforms.push(Mat4::IDENTITY);
    (cells, Some(first))
}

/// The map's water sources as lakes: each `0x28` source's level (`height + depth`) and the
/// 8-connected cells below it, clipped to the map. The rule lives in [`super::water::flood`], so
/// the panel's counts and this picture cannot disagree.
fn flood_sources(doc: &MapDocument, side: u16, heights: &[u16]) -> Vec<LakeCells> {
    let mut list = crate::terrain::water::WaterList::default();
    for seed in &doc.views.region_seeds {
        let _ = list.add(seed.w0, seed.w1, seed.w2, seed.b0, side);
    }
    crate::terrain::water::flood(&list, side, heights)
        .into_iter()
        .flatten()
        .map(|body| LakeCells {
            level: body.level,
            cells: body.cells,
        })
        .collect()
}

/// The water's surface mesh: the live view's `sf_render::water::water_mesh` rule (each lake's
/// covered cells and two rings around them, cut into `fluid::LAKE_SUBDIVISION`² quads at the
/// lake's level; the sea as one quad around the whole map), built from the editor's own lakes.
fn lake_mesh(lakes: &[LakeCells], side: u16, heights: &[u16]) -> Mesh {
    use sf_render::std_camera::CELL_SIZE;
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for lake in lakes {
        let mut covered: std::collections::BTreeSet<(u16, u16)> = std::collections::BTreeSet::new();
        for (cx, cy) in &lake.cells {
            for dy in -2i32..=2 {
                for dx in -2i32..=2 {
                    let (x, y) = (i32::from(*cx) + dx, i32::from(*cy) + dy);
                    if (0..i32::from(side) - 1).contains(&x)
                        && (0..i32::from(side) - 1).contains(&y)
                    {
                        covered.insert((x as u16, y as u16));
                    }
                }
            }
        }
        let h = lake.level as f32 * HEIGHT_UNIT;
        let n = sf_render::fluid::LAKE_SUBDIVISION;
        let row = u32::from(n) + 1;
        for (x, y) in covered {
            let base = vertices.len() as u32;
            for j in 0..=n {
                for i in 0..=n {
                    let gx = f32::from(x) + f32::from(i) / f32::from(n);
                    let gy = f32::from(y) + f32::from(j) / f32::from(n);
                    vertices.push(Vertex {
                        position: [gx * CELL_SIZE, h, gy * CELL_SIZE],
                        normal: [0.0, 1.0, 0.0],
                        uv: [gx, gy],
                    });
                }
            }
            for j in 0..u32::from(n) {
                for i in 0..u32::from(n) {
                    let a = base + j * row + i;
                    let (b, c, d) = (a + 1, a + row, a + row + 1);
                    indices.extend_from_slice(&[a, c, b, b, c, d]);
                }
            }
        }
    }
    let lake_indices = indices.len();
    let size = f32::from(side) * CELL_SIZE;
    let far = size * 4.0;
    let h = sf_render::fluid::sea_level();
    let base = vertices.len() as u32;
    for (x, z) in [
        (-far, -far),
        (size + far, -far),
        (-far, size + far),
        (size + far, size + far),
    ] {
        vertices.push(Vertex {
            position: [x, h, z],
            normal: [0.0, 1.0, 0.0],
            uv: [x / CELL_SIZE, z / CELL_SIZE],
        });
    }
    indices.extend_from_slice(&[base, base + 2, base + 1, base + 1, base + 2, base + 3]);
    let mut submeshes = Vec::new();
    if lake_indices > 0 {
        submeshes.push(SubMeshRange {
            first_index: 0,
            index_count: lake_indices,
            material: 0,
        });
    }
    // The sea plane is the game's own sea (its distant water): it is drawn when the map's
    // ground reaches it. A map whose ground stands far above the sea (Greyfell's hills) would
    // otherwise be seen through the sea's own pixels, and the sea's shader reads the scene's
    // depth and colour, which a map-sized picture does not provide at its edges.
    let sea_raw = sf_render::water::SEA_LEVEL;
    let reaches_sea = (0..usize::from(side)).any(|y| {
        heights
            .get(y * usize::from(side)..(y + 1) * usize::from(side))
            .is_some_and(|row| row.iter().any(|&h| h <= sea_raw))
    });
    if reaches_sea {
        submeshes.push(SubMeshRange {
            first_index: lake_indices,
            index_count: indices.len() - lake_indices,
            material: 1,
        });
    }
    Mesh {
        name: "water".to_string(),
        submeshes,
        vertices,
        indices,
        skin: None,
    }
}

/// The lake material (`true`) or the sea's (`false`): the water shading, alpha, no depth write.
fn water_material(lake: bool) -> Material {
    use sf_render::scene::{Blend, Shading};
    let body = if lake {
        sf_render::scene::WaterBody::Lake
    } else {
        sf_render::scene::WaterBody::Sea
    };
    let colour = if lake {
        [0.20, 0.36, 0.42, 1.0]
    } else {
        [0.10, 0.22, 0.30, 1.0]
    };
    Material {
        blend: Blend::Alpha,
        depth_write: false,
        shading: Shading::Water(body),
        ..Material::flat(Some(if lake { "lake" } else { "sea" }.to_string()), colour)
    }
}

/// Terrain without art: one flat-coloured submesh per tile id (water cells blue).
fn flat_terrain(side: u16, tiles: &[u8], mut terrain: Mesh) -> (Mesh, Vec<Material>) {
    let side_usize = usize::from(side);
    let quads = side_usize.saturating_sub(1);
    let mut buckets: BTreeMap<usize, Vec<u32>> = BTreeMap::new();
    for y in 0..quads {
        for x in 0..quads {
            let first = (y * quads + x) * 6;
            let Some(six) = terrain.indices.get(first..first + 6) else {
                continue;
            };
            let key = usize::from(tiles.get(y * side_usize + x).copied().unwrap_or(0));
            buckets.entry(key).or_default().extend_from_slice(six);
        }
    }
    let mut indices = Vec::with_capacity(terrain.indices.len());
    let mut submeshes = Vec::new();
    let mut materials = Vec::new();
    for (key, bucket) in &buckets {
        submeshes.push(SubMeshRange {
            first_index: indices.len(),
            index_count: bucket.len(),
            material: materials.len(),
        });
        materials.push(Material::flat(
            Some(format!("tile {key}")),
            super::overlay::tile_colour(*key),
        ));
        indices.extend_from_slice(bucket);
    }
    terrain.indices = indices;
    terrain.submeshes = submeshes;
    (terrain, materials)
}

/// The map's climate as the scene found it: the ground palette's class and the cells' class
/// (RENDER-03-09, RENDER-09-06). The default is a temperate map without a palette or cells.
#[derive(Clone, Copy, Debug)]
struct PaletteClimate {
    climate: sf_render::weather::Climate,
    tiles: sf_render::tile_climate::TileClimate,
}

impl Default for PaletteClimate {
    fn default() -> Self {
        PaletteClimate {
            climate: sf_render::weather::Climate::default(),
            tiles: sf_render::tile_climate::TileClimate {
                lava: 0.0,
                snow: 0.0,
                ground: 0.0,
            },
        }
    }
}

/// `Surface`'s companion: the map's climate from the same tile table the ground is built from.
fn palette_climate(
    side: u16,
    tiles: &[u8],
    mixes: &[Vec<(Ground, f32)>],
    rows: &GroundRows,
) -> PaletteClimate {
    use sf_render::tile_climate::{self, TileClimate};
    let name = |g: &Ground| -> String {
        match g {
            Ground::Landscape(n) | Ground::LandscapeD(n) => rows
                .name(*n)
                .map(str::to_ascii_lowercase)
                .unwrap_or_else(|| format!("ground {n}")),
            Ground::Flat(n) => format!("flat {n}"),
            other => format!("{other:?}").to_ascii_lowercase(),
        }
    };
    let side_usize = usize::from(side);
    let mut shares: BTreeMap<String, f32> = BTreeMap::new();
    let mut snowy = 0.0f32;
    let mut textured = 0.0f32;
    for i in 0..side_usize.saturating_mul(side_usize) {
        let tile = tiles.get(i).copied().unwrap_or(0);
        let mix = mixes.get(usize::from(tile)).cloned().unwrap_or_default();
        let has = mix.iter().any(|(g, _)| {
            matches!(
                g,
                Ground::Landscape(_) | Ground::LandscapeD(_) | Ground::Flat(_)
            )
        });
        if !has {
            continue;
        }
        textured += 1.0;
        for (g, w) in mix {
            let n = name(&g);
            if sf_render::weather::Climate::snowy_name(&n) {
                snowy += w;
            }
            *shares.entry(n).or_insert(0.0) += w;
        }
    }
    let share_list: Vec<(String, f32)> = shares
        .into_iter()
        .map(|(n, s)| (n, s / textured.max(1.0)))
        .collect();
    let refs: Vec<(&str, f32)> = share_list.iter().map(|(n, s)| (n.as_str(), *s)).collect();
    let climate = sf_render::weather::Climate::from_grounds(&refs, snowy / textured.max(1.0));
    let classes = tile_climate::cell_classes_of(tiles, side_usize, mixes, |g| name(&g));
    let tiles = TileClimate::from_cells(&classes, side_usize);
    PaletteClimate { climate, tiles }
}

/// The textured ground: the live view's `surface_terrain` rule over the map's tile layer.
fn surface_terrain(
    doc: &MapDocument,
    side: u16,
    tiles: &[u8],
    base: Mesh,
    art: &Art,
    report: &mut SceneReport,
) -> (
    Mesh,
    Option<sf_render::terrain_blend::TerrainSurface>,
    String,
    PaletteClimate,
) {
    let side_usize = usize::from(side);
    let quads = side_usize.saturating_sub(1);
    let numbers: Vec<u8> = doc
        .chunks_with(4)
        .into_iter()
        .next()
        .map(|c| c.payload.iter().take(63).copied().collect())
        .unwrap_or_default();
    let table = doc.chunks_with(3).into_iter().next();
    let entry = |tile: u8| -> [u8; 14] {
        let mut bytes = [0u8; 14];
        if let Some(chunk) = table {
            let at = usize::from(tile) * 14;
            if let Some(src) = chunk.payload.get(at..at + 14) {
                bytes.copy_from_slice(src);
            }
        }
        bytes
    };
    let mixes: Vec<Vec<(Ground, f32)>> = (0..=255u8)
        .map(|t| tile_mix(t, &entry(t), &numbers))
        .collect();
    let filled = fill_empty_tiles(tiles, side_usize);
    let rows = GroundRows::load(art);
    // The ground an **edge tile** (224+) replaces: the tile table's byte 7 names the base tile
    // whose ground the `...D` overlay is cut against (MAP-01-T2; the live view's rule). The
    // shader shows it where the strip is clear.
    let under_of_tile: Vec<Option<Ground>> = (0..=255u8)
        .map(|t| {
            (t >= 224)
                .then(|| {
                    let base = entry(t)[7];
                    mixes
                        .get(usize::from(base))
                        .and_then(|m| m.first())
                        .map(|(g, _)| *g)
                })
                .flatten()
        })
        .collect();
    // Only the grounds the map's own cells use are registered. A tile stroke that paints another
    // ground of the table registers it on first use: `GpuRenderer::grow_ground_layers` makes the
    // arrays larger, keeps the layers built, and the [`GroundBook`] below renumbers the tile
    // texels (r60 ed-residue; before, every ground of the table was built, 132.6 MB per layer
    // pair on Greyfell's larger table, or a stroke on a missing one rebuilt the scene).
    let mut grounds: BTreeMap<Ground, [Option<GroundImage>; 2]> = BTreeMap::new();
    // The grounds the map's own cells use, flat stand-ins included: a cell of such a tile must
    // draw its colour.
    for i in 0..side_usize * side_usize {
        let tile = filled.get(i).copied().unwrap_or(0);
        if let Some(under @ (Ground::Landscape(_) | Ground::LandscapeD(_))) =
            under_of_tile.get(usize::from(tile)).copied().flatten()
        {
            register_ground(&mut grounds, under, &rows, art);
        }
        for (g, _) in mixes.get(usize::from(tile)).cloned().unwrap_or_default() {
            register_ground(&mut grounds, g, &rows, art);
        }
    }
    report.grounds = grounds.len();
    let layer_side = grounds
        .values()
        .flatten()
        .flatten()
        .map(|img| img.width.max(img.height))
        .max()
        .unwrap_or(4)
        .clamp(4, MAX_GROUND_SIDE);
    let mut layers = Vec::with_capacity(grounds.len());
    let mut detail_layers = Vec::with_capacity(grounds.len());
    // Which layers have no second stage of their own (their second layer repeats the base's
    // texels): the renderer binds one array to both (PERF-01-RAM).
    let mut detail_is_base: Vec<bool> = Vec::with_capacity(grounds.len());
    let mut d_variants = 0usize;
    for (g, images) in &grounds {
        if matches!(g, Ground::LandscapeD(_)) {
            d_variants += 1;
        }
        let (base_layer, second_layer, has_own_second) = ground_layer(*g, images, layer_side);
        detail_is_base.push(!has_own_second);
        layers.push(base_layer);
        detail_layers.push(second_layer);
    }
    // The grounds collect in `Ground` order and `LandscapeD` is the last variant, so the
    // `D`-variant layers are the array's tail.
    let book = GroundBook {
        mixes: mixes.clone(),
        under_of_tile: under_of_tile.clone(),
        defined: (0..=255u8)
            .map(|t| t == 0 || !entry(t).iter().all(|b| *b == 0))
            .collect(),
        rows: rows.clone(),
        layer_side,
        order: grounds.keys().copied().collect(),
        d_from: layers.len() - d_variants,
    };
    let layer_of = book.layer_of();
    let mut cell_layers = Vec::with_capacity(side_usize * side_usize);
    let mut cell_weights = Vec::with_capacity(side_usize * side_usize);
    for i in 0..side_usize * side_usize {
        let tile = filled.get(i).copied().unwrap_or(0);
        let (l, w) = encode_cell(&mixes, &under_of_tile, &layer_of, tile);
        cell_layers.push(l);
        cell_weights.push(w);
    }
    // The texels per tile id the built layers can show: the live tile stroke writes a painted
    // cell from this table ([`crate::ui::tile_watch::GroundWatch`]). A tile whose ground has no
    // layer yet has no entry; the stroke registers the ground ([`GroundBook::register_tiles`])
    // and the table is read again.
    let texels = book.tile_texels();
    report.tile_ids = texels.named();
    report.tile_texels = Some(texels);
    report.ground_book = Some(book);
    // One submesh of every quad that has ground (a tile-0 quad is left out); uv = cell position.
    let mut vertices = base.vertices;
    for (i, v) in vertices.iter_mut().enumerate() {
        v.uv = [(i % side_usize) as f32, (i / side_usize) as f32];
    }
    let mut indices = Vec::with_capacity(base.indices.len());
    for y in 0..quads {
        for x in 0..quads {
            if tiles.get(y * side_usize + x).copied().unwrap_or(0) == 0 {
                continue;
            }
            let first = (y * quads + x) * 6;
            if let Some(six) = base.indices.get(first..first + 6) {
                indices.extend_from_slice(six);
            }
        }
    }
    let mesh = Mesh {
        name: base.name,
        submeshes: vec![SubMeshRange {
            first_index: 0,
            index_count: indices.len(),
            material: 0,
        }],
        vertices,
        indices,
        skin: None,
    };
    // The grounds collect in `Ground` order and `LandscapeD` is the last variant, so the
    // `D`-variant layers are the array's tail.
    let d_variant_from = layers.len() - d_variants;
    let surface = sf_render::terrain_blend::TerrainSurface {
        side: side_usize,
        layers: layers.into(),
        detail_layers: detail_layers.into(),
        normal_layers: Vec::new().into(),
        detail_is_base,
        mirrored: Vec::new(),
        d_variant_from,
        cell_layers,
        cell_weights,
        repeat_cells: rows.repeat_cells,
        base_repeats: rows.base_repeats,
        mesh: 0,
        lightmap: None,
        heights: Vec::new(),
        contact: Vec::new(),
        overlay: Default::default(),
    };
    let note = format!(
        "ground: {} ground{} for the {} tile id{} the table names ({} in use), {}x{} layer texels",
        grounds.len(),
        crate::ui::widgets::plural_suffix(grounds.len()),
        report.tile_ids,
        crate::ui::widgets::plural_suffix(report.tile_ids),
        mixes
            .iter()
            .enumerate()
            .filter(|(t, _)| *t > 0 && tiles.iter().any(|c| usize::from(*c) == *t))
            .count(),
        layer_side,
        layer_side
    );
    let palette = palette_climate(side, tiles, &mixes, &rows);
    (mesh, Some(surface), note, palette)
}

/// The tile a void cell takes from its neighbours in one fill pass: the first textured cell of
/// its 4-neighbourhood in the fixed order left, right, up, down, `0` when none of them has one.
/// One rule for the scene build and the live paint ([`crate::ui::tile_watch::GroundWatch`]).
pub(crate) fn first_ground_neighbour(layer: &[u8], side: usize, x: usize, y: usize) -> u8 {
    let around = [
        x.checked_sub(1).map(|x| (x, y)),
        Some((x + 1, y)).filter(|p| p.0 < side),
        y.checked_sub(1).map(|y| (x, y)),
        Some((x, y + 1)).filter(|p| p.1 < side),
    ];
    around
        .into_iter()
        .flatten()
        .filter_map(|(nx, ny)| layer.get(ny * side + nx).copied())
        .find(|t| *t != 0)
        .unwrap_or(0)
}

/// The two data texels a cell of `tile` draws: its mix encoded as up to three (layer, weight)
/// entries, and — for an edge tile — its under ground in the free fourth channel (round 47 round
/// 2): the shader cuts the cell's `...D` picture by the strip and shows the under ground where
/// the strip is clear, with 255 in the weights' fourth byte as the flag.
///
/// A ground with no layer is dropped from the mix (a cell can only name grounds the scene
/// registered); the table asks [`tile_texels_of`] first and keeps only complete entries.
pub(crate) fn encode_cell(
    mixes: &[Vec<(Ground, f32)>],
    under_of_tile: &[Option<Ground>],
    layer_of: &BTreeMap<Ground, usize>,
    tile: u8,
) -> ([u8; 4], [u8; 4]) {
    let mix: Vec<(usize, f32)> = mixes
        .get(usize::from(tile))
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(g, w)| Some((*layer_of.get(&g)?, w)))
        .collect();
    let (mut l, mut w) = encode_mix(&mix);
    if let Some(under) = under_of_tile
        .get(usize::from(tile))
        .copied()
        .flatten()
        .and_then(|g| layer_of.get(&g))
    {
        l[3] = *under as u8;
        w[3] = 255;
    }
    (l, w)
}

/// [`encode_cell`] for the tile table: `None` when the tile's mix names a ground the scene has no
/// layer for (a flat stand-in of an id no cell uses), so a stroke that paints one rebuilds.
pub(crate) fn tile_texels_of(
    mixes: &[Vec<(Ground, f32)>],
    under_of_tile: &[Option<Ground>],
    layer_of: &BTreeMap<Ground, usize>,
    tile: u8,
) -> Option<([u8; 4], [u8; 4])> {
    let mix = mixes.get(usize::from(tile))?;
    if mix.iter().any(|(g, _)| !layer_of.contains_key(g)) {
        return None;
    }
    if under_of_tile
        .get(usize::from(tile))
        .copied()
        .flatten()
        .is_some_and(|g| !layer_of.contains_key(&g))
    {
        return None;
    }
    Some(encode_cell(mixes, under_of_tile, layer_of, tile))
}

/// `tiles` (`side x side`) with every tile-0 cell within [`FILL_PASSES`] cells of a textured one
/// replaced by that neighbour's tile (4-neighbourhood, left, right, up, down order) — the live
/// view's rule, so the ground at the border does not blend towards a flat colour.
///
/// [`crate::ui::tile_watch::GroundWatch`] applies the same rule to a stroke, so a painted coast
/// keeps the texels the build would have given it.
pub(crate) fn fill_empty_tiles(tiles: &[u8], side: usize) -> Vec<u8> {
    let mut cur = tiles.to_vec();
    for _ in 0..FILL_PASSES {
        let prev = cur.clone();
        for y in 0..side {
            for x in 0..side {
                if prev.get(y * side + x).copied().unwrap_or(1) != 0 {
                    continue;
                }
                let t = first_ground_neighbour(&prev, side, x, y);
                if let (true, Some(slot)) = (t != 0, cur.get_mut(y * side + x)) {
                    *slot = t;
                }
            }
        }
    }
    cur
}

/// The landscape rows of `mesh/landscape_island_textures.msb` (the live view's `GroundRows`):
/// row -> (base texture, second stage), and the base map's repeats per second-stage repeat.
#[derive(Clone, Debug)]
struct GroundRows {
    rows: BTreeMap<u8, (String, Option<String>)>,
    repeat_cells: f32,
    base_repeats: f32,
}

impl GroundRows {
    fn load(art: &Art) -> Self {
        let mut rows = BTreeMap::new();
        let mut tiling: BTreeMap<String, f32> = BTreeMap::new();
        let doc = art
            .read("mesh/landscape_island_textures.msb")
            .and_then(|b| sf_assets::MsbDocument::parse(&b).ok());
        for (i, block) in doc.iter().flat_map(|d| d.submeshes.iter().enumerate()) {
            let Some(name) = block.material_texture_name() else {
                continue;
            };
            let m = Material::from_block(None, None, &block.material_raw);
            tiling.insert(name.to_ascii_lowercase(), m.uv_scale[0]);
            if let Ok(n) = u8::try_from(i) {
                rows.insert(n, (name, block.material_second_texture_name()));
            }
        }
        // A block's tiling is the cells one repeat covers (MAP-01-T2, round 48): the game's
        // own rule, so the editor's ground matches the game's.
        let (repeat_cells, base_repeats) = rows
            .values()
            .find_map(|(base, second)| {
                let b = tiling.get(&base.to_ascii_lowercase())?;
                let d = tiling.get(&second.as_ref()?.to_ascii_lowercase())?;
                Some(ground_periods(*b, *d))
            })
            .unwrap_or_else(|| ground_periods(f32::NAN, f32::NAN));
        Self {
            rows,
            repeat_cells,
            base_repeats,
        }
    }

    /// Ground `n`'s base map's name (the landscape row's texture stem).
    fn name(&self, n: u8) -> Option<&str> {
        self.rows.get(&n).map(|(base, _)| base.as_str())
    }

    /// Ground `n`'s base map (falling back to the `texture/` file) and second stage.
    fn images(&self, art: &Art, n: u8) -> [Option<GroundImage>; 2] {
        let (base, second) = match self.rows.get(&n) {
            Some((base, second)) => (
                terrain_image(art, base),
                second.as_deref().and_then(|s| terrain_image(art, s)),
            ),
            None => (None, None),
        };
        let base = base.or_else(|| {
            let path = art.landscape_texture(u16::from(n))?;
            GroundImage::from_texture(&art.texture_at(path)?)
        });
        [base, second]
    }

    /// Ground `n`'s `...D` map (the `D`-variant rows, block `n + 0x77`): the picture an edge cell
    /// draws (round 47, MAP-01-T2). Its second stage repeats itself, so the shader's single-scale
    /// `D` branch sees one texture at one repeat.
    fn d_image(&self, art: &Art, n: u8) -> Option<GroundImage> {
        let (d, _) = self.rows.get(&n.checked_add(0x77)?)?;
        terrain_image(art, d)
    }
}

/// Record a ground's two images in `grounds` (once): a `D`-variant layer's picture is its
/// `...D` map alone (round 47), so both stages are that picture.
fn register_ground(
    grounds: &mut BTreeMap<Ground, [Option<GroundImage>; 2]>,
    g: Ground,
    rows: &GroundRows,
    art: &Art,
) {
    grounds
        .entry(g)
        .or_insert_with(|| ground_images(g, rows, art));
}

/// A ground's two pictures (base, second stage), loaded from the install.
fn ground_images(g: Ground, rows: &GroundRows, art: &Art) -> [Option<GroundImage>; 2] {
    match g {
        Ground::LandscapeD(n) => {
            let img = rows.d_image(art, n);
            [img.clone(), img]
        }
        Ground::Landscape(n) => rows.images(art, n),
        _ => [None, None],
    }
}

/// One ground's base and second-stage layers at `layer_side`, and whether it has a second stage
/// of its own. A ground with no picture is its tile colour; a missing second stage repeats the
/// base.
fn ground_layer(
    g: Ground,
    [base_img, second]: &[Option<GroundImage>; 2],
    layer_side: usize,
) -> (TextureData, TextureData, bool) {
    let flat = || {
        let key = match g {
            Ground::Landscape(n) | Ground::Flat(n) => usize::from(n),
            Ground::LandscapeD(n) => usize::from(n) + 0x100,
            Ground::Water => WATER_KEY,
        };
        let c = super::overlay::tile_colour(key);
        let px = c.map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
        px.repeat(layer_side * layer_side)
    };
    let base_px = base_img
        .as_ref()
        .map_or_else(flat, |img| resample_square(img, layer_side));
    let second_px = second
        .as_ref()
        .map_or_else(|| base_px.clone(), |img| resample_square(img, layer_side));
    let make = |px: Vec<u8>, kind: &str| TextureData {
        name: format!("ground {g:?}{kind}"),
        width: layer_side as u32,
        height: layer_side as u32,
        pixels: TexturePixels::rgba(px),
        verdicts: None,
    };
    (make(base_px, ""), make(second_px, " D"), second.is_some())
}

/// Layers a stroke asks the built ground to take ([`GroundBook::register_tiles`]), in the form
/// `sf_render::GroundGrowth` takes.
#[derive(Clone, Debug, PartialEq)]
pub struct LayerGrowth {
    pub insert_at: usize,
    /// The new layers are `...D` grounds (they join the tail).
    pub d_variant: bool,
    pub base: Vec<TextureData>,
    pub detail: Vec<TextureData>,
}

/// What the build of the ground leaves behind so that a ground the map did not use is registered
/// on its first use (a tile stroke that paints it): the table's mixes, the layer order, and the
/// size and rows to load a picture at. The layers are the renderer's; this is the editor's view
/// of them, in step with `GpuRenderer::grow_ground_layers`.
#[derive(Clone, Debug)]
pub struct GroundBook {
    mixes: Vec<Vec<(Ground, f32)>>,
    under_of_tile: Vec<Option<Ground>>,
    /// The tile ids the map's table names (and the void).
    defined: Vec<bool>,
    rows: GroundRows,
    layer_side: usize,
    /// Layer index = position: the base grounds, then the `...D` tail from `d_from`.
    order: Vec<Ground>,
    d_from: usize,
}

impl GroundBook {
    fn layer_of(&self) -> BTreeMap<Ground, usize> {
        self.order
            .iter()
            .enumerate()
            .map(|(i, g)| (*g, i))
            .collect()
    }

    /// The texels of every tile id whose grounds all have a layer now.
    pub fn tile_texels(&self) -> TileTexels {
        let layer_of = self.layer_of();
        let entries = (0..=255u8)
            .map(|tile| {
                self.defined
                    .get(usize::from(tile))
                    .copied()
                    .unwrap_or(false)
                    .then(|| tile_texels_of(&self.mixes, &self.under_of_tile, &layer_of, tile))
                    .flatten()
            })
            .collect();
        TileTexels { entries }
    }

    /// How many textured grounds the whole tile table names (what every build registered before
    /// the first-use registration), for the measurement.
    #[cfg(test)]
    pub fn table_grounds(&self) -> usize {
        let mut all = std::collections::BTreeSet::new();
        for tile in 1..=255usize {
            if !self.defined.get(tile).copied().unwrap_or(false) {
                continue;
            }
            if let Some(under) = self.under_of_tile.get(tile).copied().flatten() {
                all.insert(under);
            }
            all.extend(self.mixes.get(tile).into_iter().flatten().map(|(g, _)| *g));
        }
        // The flat stand-ins of unnamed ids were never registered up front.
        all.retain(|g| !matches!(g, Ground::Flat(_)));
        all.len()
    }

    /// Where the `...D` tail starts (tests).
    #[cfg(test)]
    pub fn d_from_for_test(&self) -> usize {
        self.d_from
    }

    /// How many layers the built ground holds.
    pub fn layers(&self) -> usize {
        self.order.len()
    }

    /// The grounds `tile` needs that have no layer yet.
    fn missing_of(&self, tile: u8, layer_of: &BTreeMap<Ground, usize>) -> Vec<Ground> {
        let mut out: Vec<Ground> = self
            .mixes
            .get(usize::from(tile))
            .into_iter()
            .flatten()
            .map(|(g, _)| *g)
            .chain(self.under_of_tile.get(usize::from(tile)).copied().flatten())
            .filter(|g| !layer_of.contains_key(g))
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// Whether a tile id of the table has a ground without a layer.
    pub fn needs_layers(&self, tile: u8) -> bool {
        self.defined
            .get(usize::from(tile))
            .copied()
            .unwrap_or(false)
            && !self.missing_of(tile, &self.layer_of()).is_empty()
    }

    /// Register the grounds `tiles` need that have no layer: the growths to hand the renderer, in
    /// order (the base grounds go in before the `...D` tail, the `...D` grounds after it), with
    /// this book already following them. Empty when every ground has its layer.
    pub fn register_tiles(&mut self, art: &Art, tiles: &[u8]) -> Vec<LayerGrowth> {
        let layer_of = self.layer_of();
        let mut missing: Vec<Ground> = tiles
            .iter()
            .flat_map(|t| self.missing_of(*t, &layer_of))
            .collect();
        missing.sort();
        missing.dedup();
        let (tail, head): (Vec<Ground>, Vec<Ground>) = missing
            .into_iter()
            .partition(|g| matches!(g, Ground::LandscapeD(_)));
        let mut out = Vec::new();
        for (group, d_variant) in [(head, false), (tail, true)] {
            if group.is_empty() {
                continue;
            }
            // A base ground goes in before the ...D tail, a ...D ground after it.
            let insert_at = if d_variant {
                self.order.len()
            } else {
                self.d_from
            };
            let (mut base, mut detail) = (Vec::new(), Vec::new());
            for g in &group {
                let images = ground_images(*g, &self.rows, art);
                let (b, d, _) = ground_layer(*g, &images, self.layer_side);
                base.push(b);
                detail.push(d);
            }
            let k = group.len();
            for (i, g) in group.iter().enumerate() {
                self.order.insert(insert_at + i, *g);
            }
            if !d_variant {
                self.d_from += k;
            }
            out.push(LayerGrowth {
                insert_at,
                d_variant,
                base,
                detail,
            });
        }
        out
    }
}

/// A ground texture's picture, from the file the game draws it from (`Art::ground_file`,
/// MAP-01-22), decoded with its rows top first.
fn terrain_image(art: &Art, name: &str) -> Option<GroundImage> {
    let file = art.ground_file(name, art.has_hd_texture_setting())?;
    GroundImage::from_texture(&file.upright()?)
}

/// The drawn height of a cell (the renderer's `terrain::drawn_height`): the map's void (raw 0)
/// is the sea's floor, every other height is `raw * 0.01`.
pub fn drawn_height(raw: u16) -> f32 {
    if raw == 0 {
        -sf_render::terrain::VOID_DRAWN_DEPTH
    } else {
        f32::from(raw) * HEIGHT_UNIT
    }
}

/// The water surface of the map as it now stands, for a scene that already has a water node
/// built with `first_material` ([`SceneReport::water_first_material`]): the same mesh
/// [`add_editor_water`] makes, so a water edit replaces this one mesh on the renderer instead
/// of building the whole scene again (r70). `None` when no lake floods any more (the caller
/// then builds the scene, which drops the water node).
pub fn water_surface(
    doc: &MapDocument,
    side: u16,
    heights: &[u16],
    first_material: usize,
) -> Option<Mesh> {
    let flooded = flood_sources(doc, side, heights);
    if flooded.is_empty() {
        return None;
    }
    let mut mesh = lake_mesh(&flooded, side, heights);
    if mesh.indices.is_empty() {
        return None;
    }
    for sm in &mut mesh.submeshes {
        sm.material += first_material;
    }
    Some(mesh)
}

/// The mesh index of the scene's water node.
pub fn water_mesh_index(scene: &Scene) -> Option<usize> {
    scene
        .nodes
        .iter()
        .find(|n| n.kind == NodeKind::Terrain && n.label == WATER_LABEL)
        .map(|n| n.mesh)
}
/// The ground mesh of the scene, so a brush can move its vertices without a rebuild.
pub fn terrain_mesh_index(scene: &Scene) -> Option<usize> {
    // The ground is the terrain node that is not the water (the tile view has no
    // `terrain_surface`, and its water node comes before the ground's in the node list).
    scene
        .nodes
        .iter()
        .find(|n| n.kind == NodeKind::Terrain && n.label != WATER_LABEL)
        .map(|n| n.mesh)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::passability::TileTable;
    use std::path::PathBuf;

    fn greyfell() -> Option<PathBuf> {
        let root = std::env::var_os("SPELLFORCE_CORPUS")?;
        let path = PathBuf::from(root).join("map/campaign/000_Greyfell.map");
        path.is_file().then_some(path)
    }

    #[test]
    fn each_start_building_inside_the_map_gets_a_marker_on_its_ground() {
        let side = 8u16;
        let mut heights = vec![0u16; 64];
        heights[3 * 8 + 2] = 500; // cell (2, 3) stands 5 units high
        let mut b = StartBuilding::at(2, 3, 7);
        b.owner = 2;
        let outside = StartBuilding::at(9, 0, 7);
        let mut scene = Scene::empty();
        // No install: the placeholder column is the fallback the panel draws without art.
        let drawn = add_start_buildings(&mut scene, &heights, side, &[b, outside], Some(0), None);
        assert_eq!(drawn, 1, "the building outside the map is skipped");
        let mesh = &scene.meshes[0];
        // Five faces of four vertices; each face drawn in both windings (four triangles).
        assert_eq!(mesh.vertex_count(), 20);
        assert_eq!(mesh.triangle_count(), 20);
        let lowest = mesh
            .vertices
            .iter()
            .map(|v| v.position[1])
            .fold(f32::INFINITY, f32::min);
        let highest = mesh
            .vertices
            .iter()
            .map(|v| v.position[1])
            .fold(f32::NEG_INFINITY, f32::max);
        assert!((lowest - 5.0).abs() < 1e-4, "stands on its cell: {lowest}");
        assert!(
            (highest - (5.0 + START_MARKER_HEIGHT * 2.0)).abs() < 1e-4,
            "the selected marker is twice as tall: {highest}"
        );
        assert_eq!(scene.materials[0].base_color, [1.0, 1.0, 1.0, 1.0]);
        let mut empty = Scene::empty();
        assert_eq!(
            add_start_buildings(&mut empty, &heights, side, &[], None, None),
            0
        );
        assert!(empty.meshes.is_empty() && empty.nodes.is_empty());
        // Without an install the column stands in: the one building inside the map is drawn.
        let mut markers = Scene::empty();
        assert_eq!(
            add_start_buildings(&mut markers, &heights, side, &[b, outside], Some(0), None),
            1
        );
    }

    /// Greyfell's starting buildings draw their real models when the install's art is there
    /// (`add_start_buildings`): the model nodes, the footprint outlines and the column fallback.
    #[test]
    fn corpus_greyfells_start_buildings_draw_their_models() {
        let Some(path) = greyfell() else {
            eprintln!("skipped: SPELLFORCE_CORPUS absent");
            return;
        };
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            eprintln!("skipped: SPELLFORCE_INSTALL is not set");
            return;
        };
        let doc = MapDocument::load(&path).expect("Greyfell parses");
        let heights = doc.height_field().expect("heights");
        let side = doc.map_size().expect("Greyfell names its map size");
        let Some(list) = crate::terrain::startbuildings::StartBuildingList::from_document(&doc)
        else {
            eprintln!("skipped: Greyfell carries no chunk 0xB");
            return;
        };
        let mut scene = Scene::empty();
        let drawn = add_start_buildings(
            &mut scene,
            &heights,
            side,
            list.records(),
            Some(0),
            Some(std::path::Path::new(&install)),
        );
        let models = scene
            .nodes
            .iter()
            .filter(|node| node.label.starts_with("start building ") && node.label.contains(" at "))
            .count();
        let columns = scene
            .nodes
            .iter()
            .filter(|node| node.label == "start buildings")
            .count();
        let outlines = scene
            .nodes
            .iter()
            .filter(|node| node.label == "start building outlines")
            .count();
        println!(
            "Greyfell: {} record{}, {models} model{} drawn, {drawn} drawn in all, {columns} \
             column node{}, {outlines} outline node{}, {} mesh{}",
            list.len(),
            crate::ui::widgets::plural_suffix(list.len()),
            crate::ui::widgets::plural_suffix(models),
            crate::ui::widgets::plural_suffix(columns),
            crate::ui::widgets::plural_suffix(outlines),
            scene.meshes.len(),
            crate::ui::widgets::plural_es(scene.meshes.len())
        );
        for record in list.records().iter().take(8) {
            println!(
                "    starting building at ({}, {}) type {} coach {}, level {}",
                record.x, record.y, record.building_type, record.owner, record.level
            );
        }
        assert!(models > 0, "no starting building of Greyfell has a model");
        assert_eq!(
            drawn,
            list.len(),
            "every record is drawn one way or the other"
        );
        assert!(models + columns > 0);
        assert_eq!(
            outlines, 1,
            "the owner's marks are one node of the buildings' footprint outlines (chunk 2030)"
        );
        // Every band vertex is a point of some building's outline, and the outline is not a
        // circle: the band's vertices do not all sit at one distance from their anchor.
        let band = scene
            .nodes
            .iter()
            .find(|node| node.label == "start building outlines")
            .and_then(|node| scene.meshes.get(node.mesh))
            .expect("the outline mesh");
        assert!(!band.vertices.is_empty());
        assert!(
            band.vertices.len() >= 4 * 3,
            "an outline needs three edges at least"
        );
        // The models stand on their cells: a node's translation is its cell's world position plus
        // the footprint offset, which is at most a few cells away.
        for node in scene
            .nodes
            .iter()
            .filter(|node| node.label.starts_with("start building ") && node.label.contains(" at "))
        {
            let at = node.transform.0[3];
            assert!(at[0].is_finite() && at[1].is_finite() && at[2].is_finite());
        }
    }

    /// The scene's ground holds the whole tile table's grounds, so a stroke may paint a ground the
    /// map did not use (round 57, e-terrain4): what that costs in memory and build time, measured
    /// on Greyfell. The count the note names is compared with the ids the map actually uses.
    #[test]
    fn the_ground_holds_every_ground_of_the_maps_tile_table() {
        let Some(path) = greyfell() else {
            eprintln!("skipped: SPELLFORCE_CORPUS absent");
            return;
        };
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            eprintln!("skipped: SPELLFORCE_INSTALL is not set");
            return;
        };
        let Ok(db) = sf_data::Database::load(
            &std::path::Path::new(&install)
                .join("data")
                .join("GameData.cff"),
        ) else {
            eprintln!("skipped: no GameData.cff under the install");
            return;
        };
        let Ok(art) = Art::open(std::path::Path::new(&install), &db) else {
            eprintln!("skipped: the install's art does not open");
            return;
        };
        let doc = MapDocument::load(&path).expect("Greyfell parses");
        let heights = doc.height_field().expect("heights");
        let side = usize::from(doc.views.tile_layer.as_ref().expect("tiles").map_size);
        let used: std::collections::BTreeSet<u8> = doc
            .views
            .tile_layer
            .as_ref()
            .map(|l| l.tiles.iter().copied().filter(|t| *t != 0).collect())
            .unwrap_or_default();
        let started = std::time::Instant::now();
        let (scene, report) = build(&doc, &heights, Some(&art), &ObjectLibrary::load(&art));
        let elapsed = started.elapsed();
        let surface = scene.terrain_surface.as_ref().expect("a textured ground");
        let texels = report.tile_texels.as_ref().expect("the tile table");
        // Every tile id whose mix is a real ground picture is paintable without a rebuild...
        let table = TileTable::from_document(&doc).expect("Greyfell has a tile table");
        let mut textured = 0usize;
        for tile in 1..=254u8 {
            if !table.is_defined(tile) {
                continue;
            }
            // The tile's mix names a layer when the scene holds its ground (a defined id with no
            // texture is a flat stand-in, which no cell uses).
            let has_layer = texels.cell(tile).is_some();
            if has_layer {
                textured += 1;
            }
        }
        assert!(
            textured > 20,
            "the map's textured ids are in the table: {textured}"
        );
        // ...which is more grounds than the map uses: count the layers a cell actually names.
        let mut used_layers = std::collections::BTreeSet::new();
        for (i, layers) in surface.cell_layers.iter().enumerate() {
            let weights = surface.cell_weights.get(i).copied().unwrap_or([0; 4]);
            for (k, layer) in layers.iter().enumerate() {
                if weights.get(k).copied().unwrap_or(0) > 0 {
                    used_layers.insert(usize::from(*layer));
                }
            }
        }
        let layer_texels = usize::try_from(
            surface
                .layers
                .first()
                .map_or(0, |t| u64::from(t.width) * u64::from(t.height) * 4),
        )
        .unwrap_or(0);
        eprintln!(
            "Greyfell ground: {} ground{} built, {} of them drawn by a cell; {} textured tile \
             id{} of {} defined; {} layer texels; {} MiB of ground texels (two arrays); build \
             {:.0} ms",
            report.grounds,
            crate::ui::widgets::plural_suffix(report.grounds),
            used_layers.len(),
            textured,
            crate::ui::widgets::plural_suffix(textured),
            (1..=254u8).filter(|t| table.is_defined(*t)).count(),
            layer_texels,
            (surface.layers.len() * layer_texels * 2) >> 20,
            elapsed.as_secs_f64() * 1000.0
        );
        assert!(
            report.grounds >= used_layers.len(),
            "the table's grounds are at least the map's"
        );
        assert!(side > 0);
        let _ = used;
    }

    /// The ground registers only the grounds a map's cells use, and a ground of the tile table
    /// the map does not use is registered on first use (r60): measured on Greyfell with its
    /// tile layer set to one tile, which is what an editor-made map starts with.
    #[test]
    fn an_unused_ground_of_the_table_is_registered_on_first_use() {
        let Some(path) = greyfell() else {
            eprintln!("skipped: SPELLFORCE_CORPUS absent");
            return;
        };
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            eprintln!("skipped: SPELLFORCE_INSTALL is not set");
            return;
        };
        let Ok(db) = sf_data::Database::load(
            &std::path::Path::new(&install)
                .join("data")
                .join("GameData.cff"),
        ) else {
            eprintln!("skipped: no GameData.cff under the install");
            return;
        };
        let Ok(art) = Art::open(std::path::Path::new(&install), &db) else {
            eprintln!("skipped: the install's art does not open");
            return;
        };
        let mut doc = MapDocument::load(&path).expect("Greyfell parses");
        let heights = doc.height_field().expect("heights");
        let table = TileTable::from_document(&doc).expect("Greyfell has a tile table");
        // The most-used textured tile id of the real map becomes the whole map.
        let mut counts = [0usize; 256];
        for t in &doc.views.tile_layer.as_ref().expect("tiles").tiles {
            counts[usize::from(*t)] += 1;
        }
        let first = (1..=254u8)
            .filter(|t| table.is_defined(*t))
            .max_by_key(|t| counts[usize::from(*t)])
            .expect("a defined tile");
        if let Some(layer) = doc.views.tile_layer.as_mut() {
            layer.tiles.iter_mut().for_each(|t| *t = first);
        }
        let (scene, mut report) = build(&doc, &heights, Some(&art), &ObjectLibrary::load(&art));
        let surface = scene.terrain_surface.as_ref().expect("a textured ground");
        let mut book = report.ground_book.take().expect("the ground's book");
        let used = book.layers();
        let in_table = book.table_grounds();
        let side = surface.layers.first().map_or(0, |t| t.width as usize);
        let mib = |layers: usize| (layers * side * side * 4 * 2) >> 20;
        eprintln!(
            "one-tile Greyfell: {used} ground{} built (before r60: {in_table}); {} MiB vs {} MiB \
             of ground texels (two arrays, base level)",
            crate::ui::widgets::plural_suffix(used),
            mib(used),
            mib(in_table)
        );
        assert!(used < in_table, "the unused grounds are not built");
        let texels = report.tile_texels.as_ref().expect("the tile table");
        // A defined textured tile the layers cannot show yet.
        let other = (1..=254u8)
            .find(|t| table.is_defined(*t) && texels.cell(*t).is_none() && book.needs_layers(*t))
            .expect("a tile whose ground is not built");
        let d_before = surface.d_variant_from;
        let growths = book.register_tiles(&art, &[other]);
        assert!(!growths.is_empty(), "the tile's ground is registered");
        let added: usize = growths.iter().map(|g| g.base.len()).sum();
        assert_eq!(book.layers(), used + added);
        for g in &growths {
            assert_eq!(g.base.len(), g.detail.len());
            assert!(g
                .base
                .iter()
                .all(|t| t.width as usize == side && t.height as usize == side));
            if g.d_variant {
                assert_eq!(
                    g.insert_at,
                    used + added - g.base.len(),
                    "the tail grows at the end"
                );
            } else {
                assert_eq!(g.insert_at, d_before, "a base ground goes before the tail");
            }
        }
        let after = book.tile_texels();
        let (layers, _weights) = after.cell(other).expect("its texels exist now");
        assert!(layers.iter().all(|l| usize::from(*l) < book.layers()));
        // The tile the map is made of keeps naming its own ground, shifted past the gap only
        // when it was in the tail.
        assert!(after.cell(first).is_some());
        assert!(
            book.register_tiles(&art, &[other]).is_empty(),
            "registered once"
        );
    }

    /// The `...D` tail path of the first-use registration: an edge tile's under ground is a
    /// `...D` ground, which joins the array's tail (the start of the tail, `d_variant_from`, does
    /// not move), while a base ground goes in before the tail and moves it up.
    #[test]
    fn a_d_variant_ground_registers_at_the_end_and_a_base_ground_before_the_tail() {
        let Some(path) = greyfell() else {
            eprintln!("skipped: SPELLFORCE_CORPUS absent");
            return;
        };
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            eprintln!("skipped: SPELLFORCE_INSTALL is not set");
            return;
        };
        let Ok(db) = sf_data::Database::load(
            &std::path::Path::new(&install)
                .join("data")
                .join("GameData.cff"),
        ) else {
            eprintln!("skipped: no GameData.cff under the install");
            return;
        };
        let Ok(art) = Art::open(std::path::Path::new(&install), &db) else {
            eprintln!("skipped: the install's art does not open");
            return;
        };
        let mut doc = MapDocument::load(&path).expect("Greyfell parses");
        let heights = doc.height_field().expect("heights");
        let table = TileTable::from_document(&doc).expect("Greyfell has a tile table");
        let first = (1..=223u8)
            .find(|t| table.is_defined(*t))
            .expect("a defined base tile");
        if let Some(layer) = doc.views.tile_layer.as_mut() {
            layer.tiles.iter_mut().for_each(|t| *t = first);
        }
        let (scene, mut report) = build(&doc, &heights, Some(&art), &ObjectLibrary::load(&art));
        let mut book = report.ground_book.take().expect("the ground's book");
        let surface = scene.terrain_surface.as_ref().expect("a textured ground");
        assert_eq!(surface.d_variant_from, surface.layers.len(), "no tail yet");
        // Edge tiles first (their under ground is a `...D` ground), then the base grounds.
        let mut tail_growths = 0usize;
        let mut base_growths = 0usize;
        let mut d_from = surface.d_variant_from;
        for tile in (224..=254u8).chain(1..=223u8) {
            if !table.is_defined(tile) || !book.needs_layers(tile) {
                continue;
            }
            let len = book.layers();
            let growths = book.register_tiles(&art, &[tile]);
            let head: usize = growths
                .iter()
                .filter(|g| !g.d_variant)
                .map(|g| g.base.len())
                .sum();
            for growth in growths {
                if growth.d_variant {
                    tail_growths += 1;
                    assert_eq!(
                        growth.insert_at,
                        len + head,
                        "a ...D ground goes at the end"
                    );
                } else {
                    base_growths += 1;
                    assert_eq!(
                        growth.insert_at, d_from,
                        "a base ground goes before the tail"
                    );
                    d_from += growth.base.len();
                }
            }
            let texels = book.tile_texels();
            let (layers, weights) = texels.cell(tile).expect("the tile is registered");
            for (l, w) in layers.iter().zip(weights.iter()) {
                if *w > 0 {
                    assert!(usize::from(*l) < book.layers());
                }
            }
        }
        assert!(
            tail_growths > 0,
            "an edge tile's under ground is a ...D ground"
        );
        assert!(base_growths > 0, "a base tile adds a base ground");
        assert_eq!(
            book.d_from_for_test(),
            d_from,
            "the tail starts where the base grounds end"
        );
    }

    #[test]
    fn the_passability_overlay_tints_only_the_blocked_cells() {
        let Some(path) = greyfell() else {
            eprintln!("skipped: SPELLFORCE_CORPUS absent");
            return;
        };
        let doc = MapDocument::load(&path).expect("Greyfell parses");
        let heights = doc.height_field().expect("heights");
        let pass = PassabilityGrid::analyse(&doc, None).expect("Greyfell analyses");
        let (scene, report) =
            build_with_passability(&doc, &heights, None, &ObjectLibrary::default(), &pass);
        let node = scene
            .nodes
            .iter()
            .find(|n| n.label == "passability")
            .expect("the overlay node");
        let mesh = &scene.meshes[node.mesh];
        // The overlay skips the last row and column (a quad needs four corners): count the cells
        // it may tint, from the same grid.
        let side = usize::from(pass.side());
        let mut blocked = 0usize;
        for y in 0..side.saturating_sub(1) {
            for x in 0..side.saturating_sub(1) {
                if let (Ok(cx), Ok(cy)) = (u16::try_from(x), u16::try_from(y)) {
                    if pass.reason(cx, cy) != Reason::Open {
                        blocked += 1;
                    }
                }
            }
        }
        assert!(blocked > 0, "Greyfell has blocked cells");
        // One quad (four vertices, six indices) per tinted cell.
        assert_eq!(mesh.vertex_count(), blocked * 4);
        assert_eq!(mesh.triangle_count(), blocked * 2);
        assert!(
            report
                .notes
                .iter()
                .any(|n| n.contains("passability overlay")),
            "the report names the overlay: {:?}",
            report.notes
        );
        // Every overlay material blends and keeps no depth, so the ground shows through.
        for submesh in &mesh.submeshes {
            let material = &scene.materials[submesh.material];
            assert_eq!(material.blend, Blend::Alpha);
            assert!(!material.depth_write);
            assert!(material.unlit);
        }
    }

    #[test]
    fn the_ground_of_a_corpus_map_has_quads_and_a_tile_layer() {
        let Some(path) = greyfell() else {
            eprintln!("skipped: SPELLFORCE_CORPUS absent");
            return;
        };
        let doc = MapDocument::load(&path).expect("Greyfell parses");
        let heights = doc.height_field().expect("heights");
        let (scene, report) = build(&doc, &heights, None, &ObjectLibrary::default());
        assert!(report.side > 0);
        let ground = scene
            .nodes
            .iter()
            .find(|n| n.label == "terrain")
            .expect("the ground node");
        let mesh = &scene.meshes[ground.mesh];
        assert!(mesh.vertex_count() > 0);
        assert!(mesh.triangle_count() > 0);
        assert!(!scene.materials.is_empty(), "one material per tile id");
    }

    #[test]
    fn the_tiling_view_colours_every_tile_id() {
        let Some(path) = greyfell() else {
            eprintln!("skipped: SPELLFORCE_CORPUS absent");
            return;
        };
        let doc = MapDocument::load(&path).expect("Greyfell parses");
        let heights = doc.height_field().expect("heights");
        let (scene, report) = build_tiles(&doc, &heights);
        assert!(report.side > 0);
        assert!(!scene.materials.is_empty());
    }
}
