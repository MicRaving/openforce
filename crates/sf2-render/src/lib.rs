// SPDX-License-Identifier: GPL-3.0-or-later
//! sf2-render - SpellForce 2 scenes for the OpenForce renderer (`docs/spec/SF2-RENDER.md`).
//!
//! The renderer is OpenForce's; this crate is the SF2 **producer**: it reads an SF2 map and world
//! and hands `sf-render` a [`Scene`]. It is headless: nothing here opens a window or a device.
//!
//! [`basis::Sf2Basis`] is the one SF2 -> OpenForce axis conversion. [`MapArt`] holds what only the
//! renderer needs from a map (the sim world does not keep it); [`build_scene`] puts it together
//! with the world's ground, textured with the map's own colour map. [`stage::MapStage`] is what an
//! app drives: the material layers, water, the placed things' meshes and live figures on top of it. Grass and impostors
//! are later stages.

pub mod anim;
pub mod basis;
pub mod colour;
pub mod fx;
pub mod ground;
pub mod heights;
pub mod layers;
pub mod live;
pub mod material;
pub mod model;
pub mod objects;
pub mod placed;
pub mod stage;
pub mod team;
pub mod tree;
pub mod units;
pub mod water;

use sf2_game::World;
use sf2_map::{Impostor, Impostors, Map, MapTexture, Texture, Water, Waters, WorldRecord};
use sf_render::error::{err, ErrorKind, R};
use sf_render::{Camera, CameraSpec, Mat4, Node, NodeKind, Scene, Vec3};

pub use basis::{Sf2Basis, CELL_SIZE};
pub use ground::GroundGrid;

/// Chunk ids this crate reads (`SF2-MAP-INVENTORY`).
const ID_WORLD: u16 = 1000;
const ID_WATER: u16 = 1008;
const ID_IMPOSTORS: u16 = 1024;
const ID_TEXTURE: u16 = 9010;

/// One grass layer: its texture and its density grid (a quarter of the world per axis,
/// `SF2-MAP-WORLD`). Not drawn yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrassArt {
    /// The layer's texture path, as the record stores it.
    pub name: String,
    /// Cells along `x`.
    pub width: u32,
    /// Cells along `z`.
    pub depth: u32,
    /// `width * depth` density bytes.
    pub density: Vec<u8>,
}

/// The renderer's input from a map: what is drawn and the sim world does not keep.
#[derive(Debug, Clone)]
pub struct MapArt {
    /// The height grid, padded to a square.
    pub ground: GroundGrid,
    /// The map's colour texture, one texel per cell (`SF2-MAP-TEXTURE`).
    pub colour: Texture,
    /// The material slot of each cell, `width * depth`, row-major (`SF2-MAP-MATERIAL`).
    pub materials: Vec<u8>,
    /// The 32 terrain texture paths of the map's palette.
    pub palette: Vec<String>,
    /// The water regions.
    pub waters: Vec<Water>,
    /// The backdrop models.
    pub impostors: Vec<Impostor>,
    /// The three grass layers.
    pub grass: Vec<GrassArt>,
}

impl MapArt {
    /// Read the render inputs of a parsed map.
    ///
    /// # Errors
    ///
    /// A missing or unreadable world or colour chunk, an unreadable water or impostor run, or a
    /// colour map whose size is not the world's.
    pub fn from_map(map: &Map) -> R<Self> {
        let chunk = |id: u16| {
            map.chunk(id)
                .ok_or_else(|| err(ErrorKind::Parse, format!("the map has no chunk {id}")))
        };
        let bad = |id: u16, why: &dyn std::fmt::Display| {
            err(ErrorKind::Parse, format!("chunk {id}: {why}"))
        };
        let record = WorldRecord::parse(chunk(ID_WORLD)?.raw()).map_err(|e| bad(ID_WORLD, &e))?;
        let terrain = record.height_grid().map_err(|e| bad(ID_WORLD, &e))?;
        let ground = GroundGrid::from_terrain(&terrain)?;

        let picture = chunk(ID_TEXTURE)?;
        let picture = MapTexture::parse_tagged(picture.raw(), picture.tag())
            .map_err(|e| bad(ID_TEXTURE, &e))?;
        let colour = picture.texture().clone();
        if (colour.width(), colour.height()) != (ground.width(), ground.depth()) {
            return Err(err(
                ErrorKind::Schema,
                format!(
                    "colour map {}x{} does not match the {}x{} world",
                    colour.width(),
                    colour.height(),
                    ground.width(),
                    ground.depth()
                ),
            ));
        }

        let material_map = record
            .materials()
            .ok_or_else(|| err(ErrorKind::Parse, "the world has no material map"))?;
        let mut materials = Vec::new();
        for y in 0..u32::from(ground.depth()) {
            for x in 0..u32::from(ground.width()) {
                materials.push(material_map.index_at(x, y).ok_or_else(|| {
                    err(
                        ErrorKind::Parse,
                        "the material map is smaller than the world",
                    )
                })?);
            }
        }
        let palette = record
            .terrain()
            .iter()
            .map(|slot| slot.path().to_owned())
            .collect();

        let waters = match map.chunk(ID_WATER) {
            Some(c) => Waters::parse(c.raw())
                .map_err(|e| bad(ID_WATER, &e))?
                .waters()
                .to_vec(),
            None => Vec::new(),
        };
        let impostors = match map.chunk(ID_IMPOSTORS) {
            Some(c) => Impostors::parse(c.raw())
                .map_err(|e| bad(ID_IMPOSTORS, &e))?
                .impostors()
                .to_vec(),
            None => Vec::new(),
        };
        let grass = record
            .grass()
            .layers()
            .iter()
            .map(|layer| GrassArt {
                name: layer.name().to_owned(),
                width: layer.width(),
                depth: layer.height(),
                density: layer.grid().to_vec(),
            })
            .collect();

        Ok(Self {
            ground,
            colour,
            materials,
            palette,
            waters,
            impostors,
            grass,
        })
    }
}

/// The fixed overview camera: it looks at the middle of the map from the low-`z` side at 45
/// degrees, one map length away.
#[must_use]
pub fn overview_camera(ground: &GroundGrid) -> Camera {
    let length = f32::from(ground.width().max(ground.depth()) - 1) * CELL_SIZE;
    let (low, high) = ground.range();
    let centre = Sf2Basis::world_vec([
        f32::from(ground.width() - 1) * CELL_SIZE * 0.5,
        (low + high) * 0.5,
        f32::from(ground.depth() - 1) * CELL_SIZE * 0.5,
    ]);
    let leg = length * std::f32::consts::FRAC_1_SQRT_2;
    let eye = centre + Vec3::new(0.0, leg, -leg);
    Camera::look_at(eye, centre, Vec3::Y).with_clip(1.0, length * 4.0)
}

/// Build the scene of a loaded world: the ground, textured with the map's colour map.
///
/// The world supplies the ground (its grid must be the map's) and its entities, which are counted
/// but not drawn yet.
///
/// # Errors
///
/// A world that is not of the map `art` was read from, or a grid the renderer refuses.
pub fn build_scene(art: &MapArt, world: &World) -> R<Scene> {
    check_same_ground(art, world)?;
    let ground = &art.ground;
    let mut mesh = ground.mesh()?;
    mesh.name = "sf2 ground".to_string();
    colour::apply_uvs(&mut mesh, ground.side(), ground.width(), ground.depth());
    let triangles = mesh.indices.len() as u64 / 3;
    let vertices = mesh.vertices.len() as u64;
    let submeshes = mesh.submeshes.len();

    let mut scene = Scene::empty();
    let index = scene.add_model(
        mesh,
        vec![colour::colour_material()],
        vec![colour::colour_texture(&art.colour)?],
    );
    scene.push_node(Node {
        mesh: index,
        transform: Mat4::IDENTITY,
        kind: NodeKind::Terrain,
        label: "ground".to_string(),
        skinned: false,
    });
    scene.camera = CameraSpec::named("overview", overview_camera(ground));

    let stats = &mut scene.stats;
    stats.entities = world.entities().len();
    stats.entities_without_mesh = world.entities().len();
    stats.nodes = 1;
    stats.terrain_nodes = 1;
    stats.meshes = 1;
    stats.submeshes = submeshes;
    stats.materials = 1;
    stats.materials_textured = 1;
    stats.textures = 1;
    stats.unique_vertices = vertices;
    stats.drawn_vertices = vertices;
    stats.drawn_triangles = triangles;
    stats.terrain_cells = u64::from(ground.width()) * u64::from(ground.depth());
    let water = water::add(&art.waters, world, &mut scene)?;
    scene.notes.push(format!(
        "SF2 ground with the map's colour map; water: {} regions, {} of {} cells at their \
         records' levels ({} stored water cells no record floods, {} clipped), {} records; not drawn yet: {} \
         entities, {} impostors, grass, material layers",
        water.regions,
        water.cells - water.clipped,
        water.cells,
        water.orphan,
        water.clipped,
        art.waters.len(),
        world.entities().len(),
        art.impostors.len()
    ));
    Ok(scene)
}

/// The world and the art were read from the same map.
fn check_same_ground(art: &MapArt, world: &World) -> R<()> {
    let mismatch = || {
        err(
            ErrorKind::Schema,
            "the world's ground differs from the map art's: not the same map",
        )
    };
    let ground = &art.ground;
    if (world.width(), world.height()) != (u32::from(ground.width()), u32::from(ground.depth())) {
        return Err(mismatch());
    }
    let terrain = world.terrain().ok_or_else(mismatch)?;
    for y in 0..ground.depth() {
        for x in 0..ground.width() {
            let sim = terrain.sample(u32::from(x), u32::from(y));
            if sim.map(f32::to_bits) != ground.sample(x, y).map(f32::to_bits) {
                return Err(mismatch());
            }
        }
    }
    Ok(())
}
