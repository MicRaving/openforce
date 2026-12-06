// SPDX-License-Identifier: GPL-3.0-or-later
//! The placed things of a map: their records, the orientation rule of a record and what a
//! database model path comes to (`docs/spec/SF2-RENDER.md`, `SF2-RENDER-PLACED`,
//! `SF2-RENDER-ROTATION`). Drawing them is [`crate::objects`].
//!
//! A record's three rotation floats are Euler angles in radians, yaw in the middle one
//! ([`orientation`]); an object's second float is its uniform scale.
//!
//! The crate reads no file: a [`Catalog`] takes the database stack and a reader closure.

use std::collections::HashMap;

use sf2_assets::draw::ModelData;
use sf2_assets::drs::Drs;
use sf2_assets::srrd::Srrd;
use sf2_data::tables::{BuildingShare, ObjectRecord, ResourceRecord};
use sf2_data::LayerStack;
use sf2_map::{Buildings, Map, ObjectResources, Objects, Positioned};
use sf_render::error::{err, ErrorKind, R};
use sf_render::Mat4;

use crate::basis::Sf2Basis;
use crate::material::ReadFile;

/// Chunk ids of the placed things (`SF2-MAP-INVENTORY`).
const ID_OBJECTS: u16 = 1001;
const ID_RESOURCES: u16 = 1003;
const ID_BUILDINGS: u16 = 1006;

/// Database chunks: objects, resources and the two building tables (`SF2-DB`).
const DB_OBJECT: u16 = 9014;
const DB_RESOURCE: u16 = 9015;
const DB_BUILDING_NPC: u16 = 9007;
const DB_BUILDING_RTS: u16 = 9008;

/// A placed thing's table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PlacedClass {
    /// Chunk `1001`.
    Object,
    /// Chunk `1003`.
    Resource,
    /// Chunk `1006`.
    Building,
}

impl PlacedClass {
    /// Every class, in the order of [`PlacedStats::classes`].
    pub const ALL: [Self; 3] = [Self::Object, Self::Resource, Self::Building];
}

/// One placed thing as its map record states it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    /// Which chunk it came from.
    pub class: PlacedClass,
    /// The object id, resource id or building id.
    pub kind: u32,
    /// A building's RTS byte (selects table `9008` over `9007`); false otherwise.
    pub rts: bool,
    /// World position (the record's own `y`).
    pub position: [f32; 3],
    /// The record's three rotation floats ([`orientation`]).
    pub rotation: [f32; 3],
    /// Uniform scale: an object's or resource's second float, 1 for a building.
    pub scale: f32,
    /// The height the record keeps above the ground (objects and resources).
    pub offset: Option<f32>,
}

impl Placement {
    fn at(class: PlacedClass, kind: u32, positioned: &Positioned) -> Self {
        Self {
            class,
            kind,
            rts: false,
            position: positioned.position(),
            rotation: positioned.rotation(),
            scale: 1.0,
            offset: None,
        }
    }
}

/// The objects, resources and buildings of a map, in chunk order and record order.
///
/// # Errors
///
/// A chunk of the three that does not parse. A chunk the map does not have is empty.
pub fn placements(map: &Map) -> R<Vec<Placement>> {
    let bad =
        |id: u16, why: &dyn std::fmt::Display| err(ErrorKind::Parse, format!("chunk {id}: {why}"));
    let mut out = Vec::new();
    if let Some(chunk) = map.chunk(ID_OBJECTS) {
        let objects = Objects::parse(chunk.raw()).map_err(|e| bad(ID_OBJECTS, &e))?;
        out.extend(objects.objects().iter().map(|o| {
            let [offset, scale] = o.values();
            Placement {
                offset: Some(offset),
                scale,
                ..Placement::at(PlacedClass::Object, o.kind(), o.positioned())
            }
        }));
    }
    if let Some(chunk) = map.chunk(ID_RESOURCES) {
        let resources = ObjectResources::parse(chunk.raw()).map_err(|e| bad(ID_RESOURCES, &e))?;
        out.extend(resources.resources().iter().map(|r| {
            let [offset, scale] = r.values();
            Placement {
                offset: Some(offset),
                scale,
                ..Placement::at(PlacedClass::Resource, r.kind(), r.positioned())
            }
        }));
    }
    if let Some(chunk) = map.chunk(ID_BUILDINGS) {
        let buildings = Buildings::parse(chunk.raw()).map_err(|e| bad(ID_BUILDINGS, &e))?;
        out.extend(buildings.buildings().iter().map(|b| Placement {
            rts: b.rts(),
            ..Placement::at(PlacedClass::Building, u32::from(b.id()), b.positioned())
        }));
    }
    Ok(out)
}

/// The rotation of a record's three floats `[x, y, z]` (radians): the images of the local `x`,
/// `y` and `z` axes. A local point goes through the `z` turn, then the `x` turn, then the yaw `y`.
/// `src: 0x004464C0 [decomp]` builds the matrix for the order the current map version stores;
/// `src: 0x00869200 [decomp]` applies it to points as rows (`SF2-RENDER-ROTATION`).
#[must_use]
pub fn orientation(rotation: [f32; 3]) -> [[f32; 3]; 3] {
    let [x, y, z] = rotation;
    let (sx, cx) = x.sin_cos();
    let (sy, cy) = y.sin_cos();
    let (sz, cz) = z.sin_cos();
    [
        [cz * cy - sx * sy * sz, -cx * sz, cz * sy + sx * cy * sz],
        [sz * cy + cz * sx * sy, cz * cx, sz * sy - cz * sx * cy],
        [-cx * sy, sx, cx * cy],
    ]
}

/// The skinner's `(sin, cos)` turn of a placed figure: its heading is the middle rotation float
/// (`SF2-RENDER-ROTATION`). At that turn the figure's forward is `(sin y, 0, -cos y)`, the image of
/// its model's `-z` under [`orientation`].
#[must_use]
pub fn figure_turn(rotation: [f32; 3]) -> (f32, f32) {
    rotation[1].sin_cos()
}

/// A placement's model-to-renderer transform: scale, [`orientation`], then the position.
#[must_use]
pub fn transform(placement: &Placement) -> Mat4 {
    let column = |v: [f32; 3], w: f32| {
        let [x, y, z] = Sf2Basis::world(v);
        [x, y, z, w]
    };
    let [a, b, c] =
        orientation(placement.rotation).map(|axis| column(axis.map(|v| v * placement.scale), 0.0));
    Mat4([a, b, c, column(placement.position, 1.0)])
}

/// An axis-aligned box in model space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Aabb {
    /// Minimum corner.
    pub min: [f32; 3],
    /// Maximum corner.
    pub max: [f32; 3],
}

/// What a model path of the database comes to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Resolution {
    /// A `.drs` mesh, with the bounds of its positions.
    Model(Aabb),
    /// A `.spt` SpeedTree parameter file: no mesh to read (trees are not reproduced).
    Tree,
    /// An effect description (`.xml`).
    Effect,
    /// An authoring path on a developer's drive (`C:/project/...`), not in the install.
    Authoring,
    /// No `.drs` and no `.spt` of that name.
    Missing,
    /// A `.drs` that does not parse or holds no mesh.
    NoMesh,
}

/// Why a path is not looked up as a model file; `None` for one that is.
#[must_use]
pub fn classify_path(path: &str) -> Option<Resolution> {
    if path.contains(':') {
        Some(Resolution::Authoring)
    } else if path.to_ascii_lowercase().ends_with(".xml") {
        Some(Resolution::Effect)
    } else {
        None
    }
}

/// The database and the install, read through a closure; resolutions are cached by path.
pub struct Catalog<'a> {
    stack: &'a LayerStack,
    read: Box<ReadFile<'a>>,
    seen: HashMap<String, Resolution>,
}

impl std::fmt::Debug for Catalog<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Catalog")
            .field("resolved", &self.seen.len())
            .finish_non_exhaustive()
    }
}

impl<'a> Catalog<'a> {
    /// A catalog over a layer stack. `read` returns a file of the install by its path (the mount
    /// matches case and either slash), `None` when there is none.
    pub fn new(stack: &'a LayerStack, read: impl Fn(&str) -> Option<Vec<u8>> + 'a) -> Self {
        Self {
            stack,
            read: Box::new(read),
            seen: HashMap::new(),
        }
    }

    /// The database stack.
    #[must_use]
    pub fn stack(&self) -> &'a LayerStack {
        self.stack
    }

    /// The reader over the install.
    #[must_use]
    pub fn reader(&self) -> &ReadFile<'a> {
        self.read.as_ref()
    }

    /// What one database model path comes to. A path carries no extension.
    pub fn resolve(&mut self, path: &str) -> Resolution {
        if let Some(found) = self.seen.get(path) {
            return *found;
        }
        let found = classify_path(path).unwrap_or_else(|| self.look_up(path));
        self.seen.insert(path.to_owned(), found);
        found
    }

    fn look_up(&self, path: &str) -> Resolution {
        if let Some(bytes) = (self.read)(&format!("{path}.drs")) {
            return model_bounds(path, &bytes).map_or(Resolution::NoMesh, Resolution::Model);
        }
        if (self.read)(&format!("{path}.spt")).is_some() {
            Resolution::Tree
        } else {
            Resolution::Missing
        }
    }

    /// The `(slot, path)` model list of a placed thing's database row; `None` without one.
    #[must_use]
    pub fn model_list(
        &self,
        class: PlacedClass,
        kind: u32,
        rts: bool,
    ) -> Option<Vec<(u8, String)>> {
        let chunk = match class {
            PlacedClass::Object => DB_OBJECT,
            PlacedClass::Resource => DB_RESOURCE,
            PlacedClass::Building if rts => DB_BUILDING_RTS,
            PlacedClass::Building => DB_BUILDING_NPC,
        };
        let record = self.stack.get(chunk, kind)?.record;
        Some(match class {
            PlacedClass::Object => ObjectRecord::of(record)?
                .parts()
                .into_iter()
                .map(|p| (p.slot, p.path))
                .collect(),
            PlacedClass::Resource => ResourceRecord::of(record)?
                .parts()
                .into_iter()
                .map(|p| (p.slot, p.path))
                .collect(),
            PlacedClass::Building => BuildingShare::of(record)?
                .models()
                .into_iter()
                .map(|p| (p.slot, p.path))
                .collect(),
        })
    }
}

/// The tree model path of a placed record: the entry of its row's slot 13, without extension
/// (`src: 0x00769970 [decomp]`, `SF2-RENDER-PLACED`). `None` for a record that is not a tree.
///
/// This is the same predicate [`crate::objects::choose`] reads for [`crate::objects::Skip::Tree`]:
/// a non-empty slot-13 path. An object or resource row that carries one is a plant, and the tree
/// pass ([`crate::stage`]) draws it from the model's own look.
#[must_use]
pub fn tree_model(stack: &LayerStack, thing: &Placement) -> Option<String> {
    let record = match thing.class {
        PlacedClass::Object => stack.get(DB_OBJECT, thing.kind)?.record,
        PlacedClass::Resource => stack.get(DB_RESOURCE, thing.kind)?.record,
        PlacedClass::Building => return None,
    };
    let parts = match thing.class {
        PlacedClass::Object => ObjectRecord::of(record)?.parts(),
        PlacedClass::Resource => ResourceRecord::of(record)?.parts(),
        PlacedClass::Building => return None,
    };
    parts
        .into_iter()
        .find(|p| p.slot == crate::objects::SLOT_TREE && !p.path.is_empty())
        .map(|p| p.path)
}

/// The bounds of a rigid model file, `None` when it holds no mesh.
fn model_bounds(path: &str, bytes: &[u8]) -> Option<Aabb> {
    let model = if Drs::is_drs(bytes) {
        ModelData::from_rigid(path, &Drs::parse(bytes).ok()?)?
    } else {
        ModelData::from_rigid_srrd(path, &Srrd::parse(bytes).ok()?)?
    };
    if model.positions.is_empty() {
        return None;
    }
    let (min, max) = model.bounds;
    Some(Aabb { min, max })
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;
    use sf_render::Vec3;

    fn close(a: [f32; 3], b: [f32; 3]) {
        for (x, y) in a.into_iter().zip(b) {
            assert!((x - y).abs() < 1e-5, "{a:?} vs {b:?}");
        }
    }

    fn apply(m: [[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
        [0, 1, 2].map(|k| v[0] * m[0][k] + v[1] * m[1][k] + v[2] * m[2][k])
    }

    /// The elementary turns the composed matrix factors into.
    fn turn(v: [f32; 3], a: f32, about: usize) -> [f32; 3] {
        let (s, c) = a.sin_cos();
        let [x, y, z] = v;
        match about {
            0 => [x, c * y + s * z, -s * y + c * z],
            1 => [c * x - s * z, y, s * x + c * z],
            _ => [c * x + s * y, -s * x + c * y, z],
        }
    }

    #[test]
    fn the_orientation_is_the_z_then_x_then_yaw_turns() {
        for r in [
            [0.0f32, 0.0, 0.0],
            [0.0, 1.2, 0.0],
            [0.3, -2.5, 0.0],
            [0.7, 0.4, -1.1],
            [-0.8, 6.2, 5.9],
        ] {
            for p in [[1.0f32, 0.0, 0.0], [0.0, 1.0, 0.0], [0.3, -1.0, 2.0]] {
                let want = turn(turn(turn(p, r[2], 2), r[0], 0), r[1], 1);
                close(apply(orientation(r), p), want);
            }
        }
    }

    #[test]
    fn a_quarter_yaw_turns_local_x_to_world_plus_z() {
        let m = orientation([0.0, std::f32::consts::FRAC_PI_2, 0.0]);
        close(apply(m, [1.0, 0.0, 0.0]), [0.0, 0.0, 1.0]);
        close(apply(m, [0.0, 1.0, 0.0]), [0.0, 1.0, 0.0]);
        close(apply(m, [0.0, 0.0, 1.0]), [-1.0, 0.0, 0.0]);
    }

    #[test]
    fn a_figures_turn_is_its_yaw_and_agrees_with_the_basis_heading() {
        for y in [0.0f32, 0.9, 2.5, -1.3, 6.2] {
            let rotation = [0.0, y, 0.0];
            let forward = apply(orientation(rotation), Sf2Basis::FIGURE_FORWARD);
            let (a, b) = figure_turn(rotation);
            let (c, d) = Sf2Basis::turn_for_heading(forward[0], forward[2]);
            close([a, b, 0.0], [c, d, 0.0]);
        }
    }

    #[test]
    fn a_transform_scales_turns_and_places() {
        let placement = Placement {
            class: PlacedClass::Object,
            kind: 1,
            rts: false,
            position: [10.0, 2.0, 30.0],
            rotation: [0.0, std::f32::consts::FRAC_PI_2, 0.0],
            scale: 2.0,
            offset: Some(0.0),
        };
        let at = transform(&placement).transform_point(Vec3::new(1.0, 0.5, 0.0));
        close(at.to_array(), [10.0, 3.0, 32.0]);
    }

    #[test]
    fn the_shipped_path_anomalies_are_told_apart() {
        assert_eq!(
            classify_path("C:/project/spellforce2/main/art/object/x"),
            Some(Resolution::Authoring)
        );
        assert_eq!(classify_path("test.xml"), Some(Resolution::Effect));
        assert_eq!(
            classify_path("AddOn1/gfx/effects/Light.XML"),
            Some(Resolution::Effect)
        );
        assert_eq!(classify_path("AddOn1/gfx/objects/x"), None);
        assert_eq!(classify_path("addon2\\gfx\\objects\\x"), None);
    }
}
