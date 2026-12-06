// SPDX-License-Identifier: GPL-3.0-or-later
//! OpenForce's own trees on SpellForce 2's art (`docs/spec/SF2-RENDER.md`, `SF2-RENDER-TREE-*`).
//!
//! SF2's trees are SpeedTreeRT descriptions with no mesh in the install, and the owner does not
//! want SpeedTree's look: nothing here ports it. A tree is built by **OpenForce's own generator**
//! from what the install does ship:
//!
//! * the `.spt` header: the tree's height (`2001`), the second dimension (`2003`) and the seed
//!   (`2005`) (`SF2-ASSETS-SPT`);
//! * the bark picture, wrapped round a tapered trunk and branch tubes;
//! * the folder's composite map and its `data.txt` cells (`SF2-ASSETS-TREEART`) on leaf and frond
//!   cards, cut out by their alpha and drawn from both sides;
//! * the billboard cell, where a sheet lists one, for the far model.
//!
//! **Every number of the generator is OpenForce's.** The shape of each class is one row of
//! [`Shape`]; the randomness is a small generator seeded by the model's own seed, so a model is
//! built the same way every time. A model is built once, at scale 1: a record's uniform scale is
//! applied by its node ([`crate::placed::transform`]), so the world height of a placed tree is
//! [`TreeLook::height`] times the record's scale.
//!
//! The mesh has `y` up with the trunk's foot at the origin. A model without any picture gets a
//! flat stand-in, and [`TreeCounts`] says how many.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use sf2_assets::spt::Spt;
use sf2_assets::treeatlas::{Atlas, AtlasModel, Cell, Names, TreeFiles};
use sf_render::environment::SwingKind;
use sf_render::error::{err, ErrorKind, R};
use sf_render::{Material, Mesh, Scene, SubMeshRange, TextureData, Vertex};

use crate::material::{
    tree_bark_material, tree_bark_texture, tree_flat_material, tree_foliage_material,
    tree_foliage_texture, ReadFile,
};

/// World units per unit of a `.spt`'s height (ours: the engine's own scaling of a tree is not
/// read). It puts the common oaks and firs (`.spt` 65 to 120) at 6.5 to 12 world units, beside
/// the 4 to 8 units of the shipped buildings.
pub const WORLD_PER_SPT_UNIT: f32 = 0.1;

/// The triangle budget of one full tree (ours: a large map places about 3,500 trees).
pub const FULL_TRIANGLE_BUDGET: usize = 1500;

/// The golden angle, which spreads successive branches round a trunk without lining them up.
const GOLDEN: f32 = 2.399_963_1;

const TAU: f32 = std::f32::consts::TAU;

/// The shape family of a tree model (ours), read from the folders and names of the install.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TreeClass {
    /// Broad crowns on a branching trunk.
    Broadleaf,
    /// Whorls of branches narrowing to a tip.
    Conifer,
    /// Stems from the ground under a low round crown.
    Bush,
    /// Fluted columns and pads.
    Cactus,
    /// A bare trunk under a crown of arching fronds.
    Palm,
    /// Ferns, flowers and blades: fronds from the ground.
    Herb,
    /// Roots, tusks and anything else: a thick, sparse tree.
    Other,
}

impl TreeClass {
    /// Every class.
    pub const ALL: [Self; 7] = [
        Self::Broadleaf,
        Self::Conifer,
        Self::Bush,
        Self::Cactus,
        Self::Palm,
        Self::Herb,
        Self::Other,
    ];

    /// The class of a database tree model path (ours: by folder and name).
    #[must_use]
    pub fn of_model(path: &str) -> Self {
        let path = path.to_ascii_lowercase().replace('\\', "/");
        let has = |word: &str| path.contains(word);
        if has("cactus") {
            Self::Cactus
        } else if has("palm") {
            Self::Palm
        } else if has("/plants/grass/") {
            Self::Herb
        } else if has("bush") || has("/objects/trees/liveoakmoss/") {
            Self::Bush
        } else if has("/conifers/") {
            Self::Conifer
        } else if has("/broadleaves/") || has("oak") {
            Self::Broadleaf
        } else {
            Self::Other
        }
    }

    /// The class's shape numbers.
    #[must_use]
    pub const fn shape(self) -> Shape {
        match self {
            Self::Broadleaf => Shape::new([4.0, 15.0], 0.030, 0.72, 0.36, 7),
            Self::Conifer => Shape::new([4.0, 14.0], 0.024, 0.97, 0.25, 28),
            Self::Bush => Shape::new([0.8, 8.0], 0.022, 0.30, 0.46, 6),
            Self::Cactus => Shape::new([1.0, 5.0], 0.075, 0.96, 0.22, 3),
            Self::Palm => Shape::new([5.0, 13.0], 0.022, 0.90, 0.36, 11),
            Self::Herb => Shape::new([0.5, 2.5], 0.012, 0.15, 0.60, 9),
            Self::Other => Shape::new([1.0, 14.0], 0.045, 0.75, 0.34, 7),
        }
    }

    /// The wind species (`sf-render`'s own motion).
    #[must_use]
    pub fn swing(self, path: &str) -> SwingKind {
        if SwingKind::of_name(path) == SwingKind::Leafless {
            return SwingKind::Leafless;
        }
        match self {
            Self::Broadleaf | Self::Palm => SwingKind::Broadleaf,
            Self::Conifer => SwingKind::Conifer,
            Self::Bush | Self::Herb => SwingKind::Small,
            Self::Cactus | Self::Other => SwingKind::Leafless,
        }
    }

    /// The name used in reports.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Broadleaf => "broadleaf",
            Self::Conifer => "conifer",
            Self::Bush => "bush",
            Self::Cactus => "cactus",
            Self::Palm => "palm",
            Self::Herb => "herb",
            Self::Other => "other",
        }
    }
}

/// One row of the shape table (all ours).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shape {
    /// The lowest and highest world height at record scale 1.
    pub height: [f32; 2],
    /// Trunk radius at the foot, as a share of the height.
    pub trunk_radius: f32,
    /// Where the trunk ends, as a share of the height.
    pub trunk_top: f32,
    /// Crown radius, as a share of the height.
    pub crown_radius: f32,
    /// Primary branches (cactus: arms at most; palm and herb: fronds).
    pub branches: u32,
}

impl Shape {
    const fn new(
        height: [f32; 2],
        trunk_radius: f32,
        trunk_top: f32,
        crown_radius: f32,
        branches: u32,
    ) -> Self {
        Self {
            height,
            trunk_radius,
            trunk_top,
            crown_radius,
            branches,
        }
    }

    /// The world height at scale 1 of a model whose `.spt` says `spt_height`.
    #[must_use]
    pub fn world_height(&self, spt_height: f32) -> f32 {
        let [low, high] = self.height;
        let world = spt_height * WORLD_PER_SPT_UNIT;
        if world.is_finite() {
            world.clamp(low, high)
        } else {
            low
        }
    }
}

/// The crown's width factor from the `.spt`'s two dimensions. The second one (`2003`) is a fifth
/// of the height on 449 of the 509 files, which is taken as the ordinary tree; a larger or smaller
/// share widens or narrows the crown (ours).
#[must_use]
pub fn spread_of(spt_height: f32, spt_second: f32) -> f32 {
    let ratio = spt_second * 5.0 / spt_height;
    if ratio.is_finite() && ratio > 0.0 {
        ratio.sqrt().clamp(0.75, 1.35)
    } else {
        1.0
    }
}

/// The foliage pictures of a tree: one texture and the cells on it.
#[derive(Debug, Clone)]
pub struct Foliage {
    /// The cut-out picture ([`tree_foliage_texture`]).
    pub texture: TextureData,
    /// Leaf cluster cells.
    pub leaves: Vec<Cell>,
    /// Frond and twig cells.
    pub fronds: Vec<Cell>,
    /// The far-model cell.
    pub billboards: Vec<Cell>,
    /// The picture the far-model cell lies on, where it is not [`Foliage::texture`].
    pub billboard_texture: Option<TextureData>,
}

/// Everything one tree is built from.
#[derive(Debug, Clone)]
pub struct TreeInput<'a> {
    /// The database model path (names the class).
    pub model: &'a str,
    /// The `.spt`'s `2001`.
    pub spt_height: f32,
    /// The `.spt`'s `2003`.
    pub spt_second: f32,
    /// The `.spt`'s `2005`.
    pub seed: u32,
    /// The bark picture.
    pub bark: Option<TextureData>,
    /// The leaf and frond art.
    pub foliage: Option<Foliage>,
}

/// A renderer model: what [`Scene::add_model`] takes.
#[derive(Debug, Clone)]
pub struct TreeModel {
    /// Vertices, `y` up, the foot at the origin.
    pub mesh: Mesh,
    /// One per sub-mesh.
    pub materials: Vec<Material>,
    /// The materials' textures.
    pub textures: Vec<TextureData>,
}

impl TreeModel {
    /// Put a copy of the model into a scene; returns the mesh index.
    pub fn add_to(&self, scene: &mut Scene) -> usize {
        scene.add_model(
            self.mesh.clone(),
            self.materials.clone(),
            self.textures.clone(),
        )
    }

    /// Its triangles.
    #[must_use]
    pub fn triangles(&self) -> usize {
        self.mesh.triangle_count()
    }
}

/// A built tree.
#[derive(Debug, Clone)]
pub struct TreeLook {
    /// The model path it was built for.
    pub model: String,
    /// Its shape family.
    pub class: TreeClass,
    /// World height at record scale 1.
    pub height: f32,
    /// No picture at all: both models are the flat stand-in.
    pub stand_in: bool,
    /// The near model.
    pub full: TreeModel,
    /// The far model: two crossed cards of the billboard cell, else of a leaf cell.
    pub far: TreeModel,
    /// Whether the far cards show a shipped billboard cell.
    pub far_is_billboard: bool,
}

/// A splitmix64 stream (ours): the same seed gives the same tree on every machine.
#[derive(Debug, Clone)]
struct Dice(u64);

impl Dice {
    fn new(seed: u32) -> Self {
        Self(u64::from(seed) ^ 0x5F32_7452_4545_5321)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// `0 .. 1`.
    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }

    fn range(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * self.unit()
    }

    fn pick(&mut self, count: usize) -> usize {
        (self.next() % (count.max(1) as u64)) as usize
    }

    /// A direction anywhere on the sphere.
    fn direction(&mut self) -> Vec3 {
        let y = self.range(-1.0, 1.0);
        let a = self.range(0.0, TAU);
        let r = (1.0 - y * y).max(0.0).sqrt();
        Vec3::new(r * a.cos(), y, r * a.sin())
    }
}

/// The generator's own vector (model space, `y` up).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Vec3 {
    x: f32,
    y: f32,
    z: f32,
}

impl Vec3 {
    const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }

    fn cross(self, o: Self) -> Self {
        Self::new(
            self.y * o.z - self.z * o.y,
            self.z * o.x - self.x * o.z,
            self.x * o.y - self.y * o.x,
        )
    }

    fn length(self) -> f32 {
        (self.x * self.x + self.y * self.y + self.z * self.z).sqrt()
    }

    fn to_array(self) -> [f32; 3] {
        [self.x, self.y, self.z]
    }
}

impl std::ops::Add for Vec3 {
    type Output = Self;
    fn add(self, o: Self) -> Self {
        Self::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}

impl std::ops::Sub for Vec3 {
    type Output = Self;
    fn sub(self, o: Self) -> Self {
        Self::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}

impl std::ops::Mul<f32> for Vec3 {
    type Output = Self;
    fn mul(self, s: f32) -> Self {
        Self::new(self.x * s, self.y * s, self.z * s)
    }
}

fn unit(v: Vec3, or: Vec3) -> Vec3 {
    let length = v.length();
    if length > 1e-6 && length.is_finite() {
        v * (1.0 / length)
    } else {
        or
    }
}

const ORIGIN: Vec3 = Vec3::new(0.0, 0.0, 0.0);
const UP: Vec3 = Vec3::new(0.0, 1.0, 0.0);

/// A horizontal direction at an angle.
fn round(angle: f32) -> Vec3 {
    Vec3::new(angle.cos(), 0.0, angle.sin())
}

/// Two unit vectors across `axis`.
fn across(axis: Vec3) -> (Vec3, Vec3) {
    let helper = if axis.y.abs() < 0.95 {
        UP
    } else {
        Vec3::new(1.0, 0.0, 0.0)
    };
    let a = unit(helper.cross(axis), Vec3::new(1.0, 0.0, 0.0));
    (a, unit(axis.cross(a), Vec3::new(0.0, 0.0, 1.0)))
}

/// A cell's rectangle in the picture: `[left, top, right, bottom]` in texture coordinates. The
/// sheet counts `v` from the picture's bottom edge (`SF2-RENDER-TREE-ART`), so it is flipped.
#[must_use]
pub fn cell_rect(cell: &Cell) -> Option<[f32; 4]> {
    let [a, b, c, d, e, f, g, h] = *cell;
    let low = |v: [f32; 4]| v.into_iter().fold(f32::MAX, f32::min);
    let high = |v: [f32; 4]| v.into_iter().fold(f32::MIN, f32::max);
    let us = [a, c, e, g];
    let vs = [b, d, f, h];
    let rect = [low(us), 1.0 - high(vs), high(us), 1.0 - low(vs)];
    let [left, top, right, bottom] = rect;
    (right - left > 1e-3 && bottom - top > 1e-3).then_some(rect)
}

/// The whole picture.
const WHOLE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

/// Geometry being collected: one index list per sub-mesh over shared vertices.
#[derive(Debug, Default)]
struct Build {
    vertices: Vec<Vertex>,
    wood: Vec<u32>,
    leaves: Vec<u32>,
}

impl Build {
    fn vertex(&mut self, position: Vec3, normal: Vec3, uv: [f32; 2]) -> u32 {
        let index = u32::try_from(self.vertices.len()).unwrap_or(u32::MAX);
        self.vertices.push(Vertex {
            position: position.to_array(),
            normal: unit(normal, UP).to_array(),
            uv,
        });
        index
    }

    /// A tapered tube along `path` (position, radius), `sides` round, the bark repeating along it.
    /// `flute` pinches every second side in, for the cactus ribs.
    fn tube(&mut self, path: &[(Vec3, f32)], sides: u32, flute: f32) {
        let Some(&(first, base)) = path.first() else {
            return;
        };
        // One bark repeat is the picture's own shape (1 : 4) wrapped once round the foot.
        let repeat = (TAU * base * 4.0).max(0.05);
        let mut travelled = 0.0;
        let mut before = first;
        let mut previous: Option<u32> = None;
        for (i, &(at, radius)) in path.iter().enumerate() {
            travelled += (at - before).length();
            before = at;
            let from = path.get(i.wrapping_sub(1)).map_or(at, |p| p.0);
            let to = path.get(i + 1).map_or(at, |p| p.0);
            let (a, b) = across(unit(to - from, UP));
            let start = u32::try_from(self.vertices.len()).unwrap_or(u32::MAX);
            for s in 0..=sides {
                let angle = TAU * s as f32 / sides as f32;
                let out = a * angle.cos() + b * angle.sin();
                let rib = if s % 2 == 1 { 1.0 - flute } else { 1.0 };
                self.vertex(
                    at + out * (radius * rib),
                    out,
                    [s as f32 / sides as f32, travelled / repeat],
                );
            }
            if let Some(low) = previous {
                for s in 0..sides {
                    let (p, q) = (low + s, start + s);
                    self.wood.extend_from_slice(&[p, q, p + 1, p + 1, q, q + 1]);
                }
            }
            previous = Some(start);
        }
    }

    /// A flat card: `centre`, half-width along `side`, half-height along `rise`, showing `rect`.
    /// Both faces are lit by `normal`.
    fn card(&mut self, centre: Vec3, side: Vec3, rise: Vec3, rect: [f32; 4], normal: Vec3) {
        let [left, top, right, bottom] = rect;
        let corners = [
            (centre - side - rise, [left, bottom]),
            (centre + side - rise, [right, bottom]),
            (centre + side + rise, [right, top]),
            (centre - side + rise, [left, top]),
        ];
        let mut at = [0u32; 4];
        for (slot, (p, uv)) in at.iter_mut().zip(corners) {
            *slot = self.vertex(p, normal, uv);
        }
        let [a, b, c, d] = at;
        self.leaves.extend_from_slice(&[a, b, c, a, c, d]);
    }

    /// A strip that leaves `foot` along `out`, rises and droops, showing `rect` with its picture's
    /// bottom edge at the foot.
    fn frond(
        &mut self,
        foot: Vec3,
        out: Vec3,
        length: f32,
        half_width: f32,
        (lift, droop): (f32, f32),
        rect: [f32; 4],
    ) {
        const SEGMENTS: u32 = 5;
        let [left, top, right, bottom] = rect;
        let side = unit(UP.cross(out), Vec3::new(1.0, 0.0, 0.0));
        let mut previous: Option<(u32, u32)> = None;
        for i in 0..=SEGMENTS {
            let t = i as f32 / SEGMENTS as f32;
            let at = foot + out * (length * t) + UP * (length * (lift * t - droop * t * t));
            let slope = unit(out + UP * (lift - 2.0 * droop * t), out);
            let normal = unit(slope.cross(side), UP);
            let normal = if normal.y < 0.0 {
                normal * -1.0
            } else {
                normal
            };
            let v = bottom + (top - bottom) * t;
            let a = self.vertex(at - side * half_width, normal, [left, v]);
            let b = self.vertex(at + side * half_width, normal, [right, v]);
            if let Some((c, d)) = previous {
                self.leaves.extend_from_slice(&[c, d, b, c, b, a]);
            }
            previous = Some((a, b));
        }
    }

    /// The finished model: wood first, foliage second; an empty sub-mesh is left out.
    fn finish(self, name: &str, wood: Surface, leaves: Surface) -> TreeModel {
        let mut indices = Vec::with_capacity(self.wood.len() + self.leaves.len());
        let mut submeshes = Vec::new();
        let mut materials = Vec::new();
        let mut textures = Vec::new();
        for (list, surface) in [(self.wood, wood), (self.leaves, leaves)] {
            if list.is_empty() {
                continue;
            }
            let (mut material, texture) = surface;
            material.texture = texture.map(|t| {
                textures.push(t);
                textures.len() - 1
            });
            submeshes.push(SubMeshRange {
                first_index: indices.len(),
                index_count: list.len(),
                material: materials.len(),
            });
            materials.push(material);
            indices.extend(list);
        }
        TreeModel {
            mesh: Mesh {
                name: name.to_string(),
                vertices: self.vertices,
                indices,
                submeshes,
                skin: None,
            },
            materials,
            textures,
        }
    }
}

/// A material and its picture.
type Surface = (Material, Option<TextureData>);

/// The wood and foliage surfaces of an input.
fn surfaces(input: &TreeInput<'_>, swing: SwingKind) -> (Surface, Surface) {
    let wood = match &input.bark {
        Some(texture) => (
            tree_bark_material(Some(texture.name.clone()), swing),
            Some(texture.clone()),
        ),
        None => {
            let colour = if TreeClass::of_model(input.model) == TreeClass::Cactus {
                [0.16, 0.28, 0.1, 1.0]
            } else {
                [0.25, 0.18, 0.12, 1.0]
            };
            (tree_flat_material(colour, swing), None)
        }
    };
    let leaves = match &input.foliage {
        Some(foliage) => (
            tree_foliage_material(Some(foliage.texture.name.clone()), swing),
            Some(foliage.texture.clone()),
        ),
        None => (tree_flat_material([0.12, 0.22, 0.08, 1.0], swing), None),
    };
    (wood, leaves)
}

/// The cells a tree's foliage draws from, as picture rectangles.
#[derive(Debug, Default)]
struct Cells {
    leaves: Vec<[f32; 4]>,
    fronds: Vec<[f32; 4]>,
    billboards: Vec<[f32; 4]>,
    /// Picture height over width.
    aspect: f32,
}

impl Cells {
    fn of(foliage: Option<&Foliage>) -> Self {
        let Some(foliage) = foliage else {
            return Self::default();
        };
        let rects = |cells: &[Cell]| cells.iter().filter_map(cell_rect).collect::<Vec<_>>();
        let mut cells = Self {
            leaves: rects(&foliage.leaves),
            fronds: rects(&foliage.fronds),
            billboards: rects(&foliage.billboards),
            aspect: foliage.texture.height.max(1) as f32 / foliage.texture.width.max(1) as f32,
        };
        // A picture without leaf or frond cells of its own is one cell.
        if cells.leaves.is_empty()
            && cells.fronds.is_empty()
            && (cells.billboards.is_empty() || foliage.billboard_texture.is_some())
        {
            cells.leaves.push(WHOLE);
        }
        cells
    }

    /// The width of a rectangle over its height, in pixels.
    fn shape(&self, rect: [f32; 4]) -> f32 {
        let [left, top, right, bottom] = rect;
        ((right - left) / ((bottom - top) * self.aspect)).clamp(0.1, 4.0)
    }

    /// A cluster cell: a leaf cell, else a frond cell.
    fn cluster(&self, dice: &mut Dice) -> Option<[f32; 4]> {
        let list = if self.leaves.is_empty() {
            &self.fronds
        } else {
            &self.leaves
        };
        list.get(dice.pick(list.len())).copied()
    }

    /// A frond cell: a frond cell, else a leaf cell.
    fn blade(&self, dice: &mut Dice) -> Option<[f32; 4]> {
        let list = if self.fronds.is_empty() {
            &self.leaves
        } else {
            &self.fronds
        };
        list.get(dice.pick(list.len())).copied()
    }
}

/// One tree being grown.
struct Grow {
    build: Build,
    dice: Dice,
    cells: Cells,
    shape: Shape,
    height: f32,
    crown: f32,
}

impl Grow {
    /// A leaf cluster card of about `size` across at `at`, facing mostly up and away from
    /// `centre`, so the crown is covered from the camera above and from the side.
    fn cluster(&mut self, at: Vec3, centre: Vec3, size: f32) {
        let Some(rect) = self.cells.cluster(&mut self.dice) else {
            return;
        };
        let out = unit(at - centre, UP);
        let facing = unit(out * 0.7 + UP * 0.45 + self.dice.direction() * 0.7, UP);
        let (a, b) = across(facing);
        let roll = self.dice.range(-0.5, 0.5);
        // Keep the picture roughly upright: its rise follows `b`, which lies toward the sky.
        let rise = unit(b * roll.cos() + a * roll.sin(), UP);
        let rise = if rise.y < 0.0 { rise * -1.0 } else { rise };
        let side = unit(rise.cross(facing), a);
        let wide = self.cells.shape(rect).sqrt();
        let size = size * self.dice.range(0.8, 1.2);
        self.build.card(
            at,
            side * (0.5 * size * wide),
            rise * (0.5 * size / wide),
            rect,
            unit(out + UP * 0.6, UP),
        );
    }

    /// A twig card from `foot` along `along` (a bare branch picture), where the sheet has fronds.
    fn twig(&mut self, foot: Vec3, along: Vec3, length: f32) {
        if self.cells.fronds.is_empty() {
            return;
        }
        let Some(rect) = self.cells.blade(&mut self.dice) else {
            return;
        };
        let along = unit(along + UP * 0.6, UP);
        let (a, _) = across(along);
        let half = 0.5 * length;
        self.build.card(
            foot + along * half,
            a * (half * self.cells.shape(rect)),
            along * half,
            rect,
            unit(a.cross(along) + UP, UP),
        );
    }

    /// A branch from `foot` toward `end`, bowed upward: returns its path.
    fn limb(&mut self, foot: Vec3, end: Vec3, radius: f32, sides: u32, segments: u32) -> Vec<Vec3> {
        let span = end - foot;
        let bow = UP * (span.length() * self.dice.range(0.04, 0.14));
        let sideways = self.dice.direction() * (span.length() * 0.06);
        let mut path = Vec::new();
        let mut points = Vec::new();
        for i in 0..=segments {
            let t = i as f32 / segments as f32;
            let at = foot + span * t + (bow + sideways) * (4.0 * t * (1.0 - t));
            path.push((at, radius * (1.0 - 0.8 * t)));
            points.push(at);
        }
        self.build.tube(&path, sides, 0.0);
        points
    }

    /// The trunk from the ground to `top` (a share of the height), leaning a little.
    fn trunk(&mut self, top: f32, radius: f32, sides: u32, segments: u32, lean: f32) -> Vec<Vec3> {
        let drift = round(self.dice.range(0.0, TAU)) * (self.height * lean);
        let mut path = Vec::new();
        let mut points = Vec::new();
        for i in 0..=segments {
            let t = i as f32 / segments as f32;
            let wobble = Vec3::new(self.dice.range(-1.0, 1.0), 0.0, self.dice.range(-1.0, 1.0))
                * (radius * 0.2 * if i == 0 { 0.0 } else { 1.0 });
            let at = UP * (self.height * top * t) + drift * (t * t) + wobble;
            // A flared foot, then a steady taper.
            let flare = if i == 0 { 1.35 } else { 1.0 };
            path.push((at, radius * flare * (1.0 - 0.75 * t)));
            points.push(at);
        }
        self.build.tube(&path, sides, 0.0);
        points
    }

    /// The point of a polyline at share `t`.
    fn along(points: &[Vec3], t: f32) -> Vec3 {
        let last = points.len().saturating_sub(1);
        let x = t.clamp(0.0, 1.0) * last as f32;
        let i = (x as usize).min(last.saturating_sub(1));
        let a = points.get(i).copied().unwrap_or(ORIGIN);
        let b = points.get(i + 1).copied().unwrap_or(a);
        a + (b - a) * (x - i as f32)
    }

    /// Broad crowns (and the thick, sparse "other" trees, with `fill` fewer cards).
    fn broad(&mut self, fill: u32) {
        let h = self.height;
        let radius = h * self.shape.trunk_radius;
        let trunk = self.trunk(self.shape.trunk_top, radius, 8, 7, 0.04);
        let centre = UP * (h * 0.66);
        let (rx, ry) = (self.crown, h * 0.32);
        let start = self.dice.range(0.0, TAU);
        let count = self.shape.branches;
        let card = self.crown * 0.78;
        for i in 0..count {
            let share = (i as f32 + 0.5) / count as f32;
            let foot = Self::along(&trunk, 0.45 + 0.55 * share);
            let angle = start + GOLDEN * i as f32 + self.dice.range(-0.3, 0.3);
            let reach = rx * self.dice.range(0.65, 0.95) * (1.0 - 0.35 * share);
            let rise = h * self.dice.range(0.07, 0.2) * (0.6 + share);
            let end = foot + round(angle) * reach + UP * rise;
            let limb = self.limb(foot, end, radius * (0.55 - 0.25 * share), 5, 3);
            for k in 0..2 {
                let from = Self::along(&limb, self.dice.range(0.35, 0.7));
                let turn = angle + if k == 0 { 0.9 } else { -0.9 } + self.dice.range(-0.3, 0.3);
                let tip = from
                    + round(turn) * (reach * self.dice.range(0.35, 0.55))
                    + UP * (h * self.dice.range(0.02, 0.13));
                let twig = self.limb(from, tip, radius * 0.18, 4, 2);
                let tip = Self::along(&twig, 1.0);
                for _ in 0..2 {
                    let jitter = self.dice.direction() * (card * 0.3);
                    self.cluster(tip + jitter, centre, card);
                }
            }
            let tip = Self::along(&limb, 1.0);
            for _ in 0..3 {
                let jitter = self.dice.direction() * (card * 0.35);
                self.cluster(tip + jitter, centre, card);
            }
            self.twig(Self::along(&limb, 0.8), end - foot, card * 0.9);
        }
        // Fill the crown's shell, so no branch end stands alone.
        for _ in 0..fill {
            let d = self.dice.direction();
            let r = self.dice.range(0.55, 0.95);
            let at = centre + Vec3::new(d.x * rx * r, d.y * ry * r, d.z * rx * r);
            self.cluster(at, centre, card);
        }
        // The leader.
        let top = UP * (h - card * 0.35);
        for _ in 0..4 {
            let jitter = self.dice.direction() * (card * 0.35);
            let at = top + jitter - UP * (card * 0.2);
            self.cluster(at, centre, card * 0.8);
        }
    }

    /// Whorls of four branches, narrowing and lifting toward the tip.
    fn conifer(&mut self) {
        let h = self.height;
        let radius = h * self.shape.trunk_radius;
        let trunk = self.trunk(self.shape.trunk_top, radius, 8, 8, 0.01);
        let whorls = self.shape.branches / 4;
        let start = self.dice.range(0.0, TAU);
        for w in 0..whorls {
            let t = w as f32 / whorls.max(1) as f32;
            let level = 0.17 + 0.72 * t;
            let foot = Self::along(&trunk, level / self.shape.trunk_top);
            let reach = self.crown * (1.0 - 0.82 * t);
            for k in 0..4u32 {
                let angle = start
                    + GOLDEN * w as f32
                    + TAU * 0.25 * k as f32
                    + self.dice.range(-0.25, 0.25);
                let out = round(angle);
                let length = reach * self.dice.range(0.82, 1.08);
                let lift = -0.28 + 0.65 * t + self.dice.range(-0.08, 0.08);
                let end = foot + out * length + UP * (length * lift);
                self.limb(foot, end, radius * 0.3 * (1.0 - 0.5 * t), 4, 2);
                let along = unit(end - foot, out);
                let side = unit(UP.cross(out), Vec3::new(1.0, 0.0, 0.0));
                for (share, width, tilt) in [(0.62, 0.52, 0.28), (0.9, 0.34, -0.35)] {
                    let Some(rect) = self.cells.cluster(&mut self.dice) else {
                        continue;
                    };
                    let tilt = tilt + self.dice.range(-0.15, 0.15);
                    let flank = unit(side + UP * tilt, side);
                    let centre = foot + (end - foot) * share - UP * (length * 0.04);
                    self.build.card(
                        centre,
                        flank * (length * width),
                        along * (length * width * 0.95),
                        rect,
                        unit(out * 0.5 + UP, UP),
                    );
                }
                // A hanging card under the branch gives the whorl a side view.
                if let Some(rect) = self.cells.cluster(&mut self.dice) {
                    let centre = foot + (end - foot) * 0.65 - UP * (length * 0.12);
                    self.build.card(
                        centre,
                        along * (length * 0.45),
                        UP * (length * 0.24),
                        rect,
                        unit(side + UP * 0.5, UP),
                    );
                }
            }
        }
        // The spire: three crossed cards up to the full height.
        let low = h * 0.84;
        let half = (h - low) * 0.5;
        for k in 0..3 {
            let Some(rect) = self.cells.cluster(&mut self.dice) else {
                break;
            };
            let angle = start + TAU / 6.0 * k as f32;
            self.build.card(
                UP * (low + half),
                round(angle) * (half * 0.75),
                UP * half,
                rect,
                unit(round(angle + TAU * 0.25) + UP, UP),
            );
        }
    }

    /// Stems from the foot under a low round crown that reaches the ground.
    fn bush(&mut self) {
        let h = self.height;
        let radius = h * self.shape.trunk_radius;
        self.trunk(self.shape.trunk_top, radius * 1.4, 6, 2, 0.0);
        let centre = UP * (h * 0.52);
        let (rx, ry) = (self.crown, h * 0.42);
        let card = (h * 0.4).min(self.crown * 1.05);
        let start = self.dice.range(0.0, TAU);
        for i in 0..self.shape.branches {
            let angle = start + GOLDEN * i as f32;
            let end = round(angle) * (rx * self.dice.range(0.35, 0.8))
                + UP * (h * self.dice.range(0.45, 0.8));
            let stem = self.limb(UP * (h * 0.03), end, radius, 4, 3);
            let tip = Self::along(&stem, 1.0);
            self.twig(Self::along(&stem, 0.6), end, card);
            for _ in 0..3 {
                let jitter = self.dice.direction() * (card * 0.35);
                self.cluster(tip + jitter, centre, card);
            }
        }
        for i in 0..46u32 {
            // Spread over the shell: golden angle round, even steps in height.
            let y = -0.9 + 1.8 * (i as f32 + 0.5) / 46.0;
            let ring = (1.0 - y * y).max(0.0).sqrt();
            let a = start + GOLDEN * i as f32;
            let r = self.dice.range(0.65, 0.9);
            let at =
                centre + Vec3::new(a.cos() * ring * rx * r, y * ry * r, a.sin() * ring * rx * r);
            let at = Vec3::new(at.x, at.y.max(card * 0.28), at.z);
            self.cluster(at, centre, card);
        }
    }

    /// A fluted column with arms that turn upward, or a stack of pads for the pear cacti.
    fn cactus(&mut self, pads: bool) {
        let h = self.height;
        let radius = h * self.shape.trunk_radius;
        if pads {
            self.pads();
            return;
        }
        self.column(ORIGIN, UP * (h * self.shape.trunk_top), radius);
        let arms = 1 + self.dice.pick(self.shape.branches as usize) as u32;
        let start = self.dice.range(0.0, TAU);
        for i in 0..arms {
            let out = round(start + TAU * i as f32 / arms as f32 + self.dice.range(-0.4, 0.4));
            let level = h * self.dice.range(0.32, 0.55);
            let foot = UP * level;
            let elbow = foot + out * (self.crown * 0.85) + UP * (h * 0.04);
            let tip = elbow + UP * (h * self.dice.range(0.18, 0.34)) + out * (radius * 0.2);
            let r = radius * 0.62;
            let bend = foot + out * (self.crown * 0.65);
            self.build
                .tube(&[(foot, r), (bend, r), (elbow, r)], 10, 0.14);
            self.column(elbow, tip, r);
        }
    }

    /// A ribbed column from `foot` to `top` with a rounded cap.
    fn column(&mut self, foot: Vec3, top: Vec3, radius: f32) {
        let span = top - foot;
        let axis = unit(span, UP);
        let mut path = Vec::new();
        for i in 0..=6u32 {
            let t = i as f32 / 6.0;
            let swell = 1.0 + 0.06 * (t * 9.0).sin();
            path.push((foot + span * t, radius * swell * (1.0 - 0.12 * t)));
        }
        let r = radius * 0.88;
        path.push((top + axis * (r * 0.5), r * 0.75));
        path.push((top + axis * (r * 0.8), r * 0.4));
        path.push((top + axis * (r * 0.9), 0.0));
        self.build.tube(&path, 12, 0.14);
    }

    /// Flat oval pads growing on one another.
    fn pads(&mut self) {
        let h = self.height;
        let size = h * 0.18;
        let mut stems = vec![UP * (size * 0.1)];
        for i in 0..9u32 {
            // New pads grow from the first few only, which keeps the stack inside the height.
            let from = stems
                .get(self.dice.pick(stems.len().min(3)))
                .copied()
                .unwrap_or(ORIGIN);
            let lean = if i == 0 {
                UP
            } else {
                unit(
                    UP + round(self.dice.range(0.0, TAU)) * self.dice.range(0.3, 1.1),
                    UP,
                )
            };
            let half = size * self.dice.range(0.75, 1.05);
            let mut path = Vec::new();
            for k in 0..=5u32 {
                let t = k as f32 / 5.0;
                let r = half * 0.62 * (std::f32::consts::PI * (0.04 + 0.92 * t)).sin();
                path.push((from + lean * (2.0 * half * t), r));
            }
            self.build.tube(&path, 8, 0.2);
            stems.push(from + lean * (1.7 * half));
        }
    }

    /// A leaning bare trunk under a crown of arching fronds.
    fn palm(&mut self) {
        let h = self.height;
        let radius = h * self.shape.trunk_radius;
        let lean = self.dice.range(0.04, 0.14);
        let drift = round(self.dice.range(0.0, TAU)) * (h * lean);
        let mut path = Vec::new();
        for i in 0..=14u32 {
            let t = i as f32 / 14.0;
            let ring = if i % 2 == 0 { 1.08 } else { 0.94 };
            let flare = if i == 0 { 1.5 } else { 1.0 };
            path.push((
                UP * (h * 0.78 * t) + drift * (t * t),
                radius * flare * ring * (1.0 - 0.4 * t),
            ));
        }
        self.build.tube(&path, 8, 0.0);
        let head = UP * (h * 0.78) + drift;
        let start = self.dice.range(0.0, TAU);
        let count = self.shape.branches + 4;
        for i in 0..count {
            let Some(rect) = self.cells.blade(&mut self.dice) else {
                break;
            };
            let young = i as f32 / count as f32;
            let out = round(start + GOLDEN * i as f32);
            let length = h * self.shape.crown_radius * self.dice.range(0.85, 1.1);
            let half = (length * self.cells.shape(rect) * 0.5).clamp(length * 0.12, length * 0.3);
            let lift = 0.15 + 1.2 * young + self.dice.range(-0.1, 0.1);
            let droop = 0.75 - 0.35 * young;
            self.build
                .frond(head, out, length, half, (lift, droop), rect);
        }
    }

    /// Fronds from the ground.
    fn herb(&mut self) {
        let h = self.height;
        let start = self.dice.range(0.0, TAU);
        let count = self.shape.branches + 3;
        for i in 0..count {
            let Some(rect) = self.cells.blade(&mut self.dice) else {
                break;
            };
            let young = i as f32 / count as f32;
            let out = round(start + GOLDEN * i as f32);
            let length = h * self.dice.range(0.85, 1.1);
            let half = (length * self.cells.shape(rect) * 0.5).clamp(length * 0.12, length * 0.35);
            let lift = 0.9 + 1.1 * young;
            let bend = (lift, 0.55 + 0.3 * young);
            let foot = out * (h * 0.05);
            self.build.frond(foot, out, length * 0.75, half, bend, rect);
        }
        if self.cells.fronds.is_empty() {
            // Cluster art without blades: a few cards in the middle.
            let card = h * 0.6;
            for _ in 0..8 {
                let at = UP * (h * 0.35) + self.dice.direction() * (h * 0.25);
                self.cluster(at, ORIGIN, card);
            }
        }
    }
}

/// The flat stand-in of a model without any picture: a stub trunk under a faceted crown.
fn stand_in(input: &TreeInput<'_>, class: TreeClass, height: f32) -> TreeModel {
    let swing = class.swing(input.model);
    let (wood, leaves) = surfaces(input, swing);
    let shape = class.shape();
    let mut build = Build::default();
    build.tube(
        &[
            (ORIGIN, height * shape.trunk_radius),
            (UP * (height * 0.4), height * shape.trunk_radius * 0.6),
        ],
        5,
        0.0,
    );
    let r = height * shape.crown_radius * 0.7;
    let middle = height * 0.62;
    let top = build.vertex(UP * height, UP, [0.0; 2]);
    let bottom = build.vertex(UP * (height * 0.28), UP * -1.0, [0.0; 2]);
    let ring: Vec<u32> = (0..6)
        .map(|i| {
            let out = round(TAU * i as f32 / 6.0);
            build.vertex(UP * middle + out * r, out, [0.0; 2])
        })
        .collect();
    for (i, &a) in ring.iter().enumerate() {
        let b = ring.get((i + 1) % ring.len()).copied().unwrap_or(a);
        build.leaves.extend_from_slice(&[a, top, b, b, bottom, a]);
    }
    build.finish(input.model, wood, leaves)
}

/// The far model: two crossed upright cards.
fn far(input: &TreeInput<'_>, class: TreeClass, grow_crown: f32, height: f32) -> (TreeModel, bool) {
    let swing = class.swing(input.model);
    let mut cells = Cells::of(input.foliage.as_ref());
    let billboard = cells.billboards.first().copied();
    let (wood, mut leaves) = surfaces(input, swing);
    if let Some(foliage) = &input.foliage {
        if let (Some(_), Some(sheet)) = (billboard, &foliage.billboard_texture) {
            cells.aspect = sheet.height.max(1) as f32 / sheet.width.max(1) as f32;
            leaves = (
                tree_foliage_material(Some(sheet.name.clone()), swing),
                Some(sheet.clone()),
            );
        }
    }
    let mut build = Build::default();
    let mut dice = Dice::new(input.seed);
    let (rect, low, half_width) = match billboard {
        Some(rect) => (Some(rect), 0.0, height * cells.shape(rect) * 0.5),
        None => {
            let rect = match class {
                TreeClass::Palm | TreeClass::Herb => cells.blade(&mut dice),
                _ => cells.cluster(&mut dice),
            };
            let low = match class {
                TreeClass::Broadleaf | TreeClass::Other => 0.3,
                TreeClass::Conifer => 0.15,
                TreeClass::Palm => 0.55,
                TreeClass::Bush | TreeClass::Herb | TreeClass::Cactus => 0.0,
            };
            (rect, height * low, grow_crown * 1.15)
        }
    };
    match rect {
        Some(rect) => {
            let half = (height - low) * 0.5;
            for angle in [0.0, TAU * 0.25] {
                build.card(
                    UP * (low + half),
                    round(angle) * half_width,
                    UP * half,
                    rect,
                    unit(round(angle + TAU * 0.25) * 0.4 + UP, UP),
                );
            }
            // A cluster card says nothing of the trunk: keep a thin one under it.
            if billboard.is_none() && low > 0.0 {
                build.tube(
                    &[
                        (ORIGIN, height * class.shape().trunk_radius),
                        (UP * (low + half), height * class.shape().trunk_radius * 0.5),
                    ],
                    3,
                    0.0,
                );
            }
        }
        None => {
            // Wood only (a cactus without a billboard): a plain column.
            build.tube(
                &[
                    (ORIGIN, height * class.shape().trunk_radius),
                    (UP * height, height * class.shape().trunk_radius * 0.6),
                ],
                4,
                0.0,
            );
        }
    }
    (build.finish(input.model, wood, leaves), billboard.is_some())
}

/// Build a tree from its input.
#[must_use]
pub fn build_tree(input: &TreeInput<'_>) -> TreeLook {
    let class = TreeClass::of_model(input.model);
    let shape = class.shape();
    let height = shape.world_height(input.spt_height);
    let crown = height * shape.crown_radius * spread_of(input.spt_height, input.spt_second);
    if input.bark.is_none() && input.foliage.is_none() {
        let model = stand_in(input, class, height);
        return TreeLook {
            model: input.model.to_string(),
            class,
            height,
            stand_in: true,
            far: model.clone(),
            full: model,
            far_is_billboard: false,
        };
    }
    let swing = class.swing(input.model);
    let mut grow = Grow {
        build: Build::default(),
        dice: Dice::new(input.seed),
        cells: Cells::of(input.foliage.as_ref()),
        shape,
        height,
        crown,
    };
    let leafless = swing == SwingKind::Leafless;
    match class {
        TreeClass::Broadleaf => grow.broad(if leafless { 6 } else { 44 }),
        TreeClass::Other => grow.broad(8),
        TreeClass::Conifer => grow.conifer(),
        TreeClass::Bush => grow.bush(),
        TreeClass::Cactus => grow.cactus(input.model.to_ascii_lowercase().contains("pear")),
        TreeClass::Palm => grow.palm(),
        TreeClass::Herb => grow.herb(),
    }
    // A tree without foliage art keeps its wood only: no flat leaves.
    if input.foliage.is_none() {
        grow.build.leaves.clear();
    }
    let (wood, leaves) = surfaces(input, swing);
    let full = grow.build.finish(input.model, wood, leaves);
    let (far, far_is_billboard) = far(input, class, crown, height);
    TreeLook {
        model: input.model.to_string(),
        class,
        height,
        stand_in: false,
        full,
        far,
        far_is_billboard,
    }
}

/// What a [`TreeLibrary`] has built.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TreeCounts {
    /// Looks built from at least one picture.
    pub built: usize,
    /// Looks that are the flat stand-in.
    pub stand_ins: usize,
    /// Looks with a bark picture.
    pub with_bark: usize,
    /// Looks with foliage art.
    pub with_foliage: usize,
    /// Pictures that were there but did not decode.
    pub bad_pictures: usize,
    /// Looks per class.
    pub classes: BTreeMap<TreeClass, usize>,
}

/// Builds and keeps the look of every tree model asked for; models share their pictures.
#[derive(Debug, Default)]
pub struct TreeLibrary {
    looks: HashMap<String, Option<Arc<TreeLook>>>,
    bark: HashMap<String, Option<TextureData>>,
    foliage: HashMap<String, Option<TextureData>>,
    sheets: HashMap<String, Option<Arc<Atlas>>>,
    counts: TreeCounts,
}

impl TreeLibrary {
    /// What was built so far.
    #[must_use]
    pub fn counts(&self) -> &TreeCounts {
        &self.counts
    }

    /// The look of a database tree model path (no extension). `Ok(None)` for a path without a
    /// `.spt`.
    ///
    /// # Errors
    ///
    /// A `.spt` that does not read or states no size.
    pub fn look(
        &mut self,
        read: &ReadFile<'_>,
        names: &Names,
        model: &str,
    ) -> R<Option<Arc<TreeLook>>> {
        if let Some(found) = self.looks.get(model) {
            return Ok(found.clone());
        }
        let mut files = TreeFiles::resolve(model, names);
        let Some(path) = files.spt.clone() else {
            self.looks.insert(model.to_string(), None);
            return Ok(None);
        };
        let bytes =
            read(&path).ok_or_else(|| err(ErrorKind::Parse, format!("{path} does not read")))?;
        let spt = Spt::read(&bytes).map_err(|e| err(ErrorKind::Parse, format!("{path}: {e}")))?;
        let [spt_height, spt_second] = spt
            .size()
            .ok_or_else(|| err(ErrorKind::Parse, format!("{path} states no size")))?;
        files.attach(&spt, names);
        let bark = files
            .bark
            .as_deref()
            .and_then(|p| self.picture(read, p, true));
        let block = self.block(read, &files);
        let composite = files
            .composite
            .clone()
            .or_else(|| composite_picture(&files, names));
        let mut foliage = composite
            .as_deref()
            .and_then(|p| self.picture(read, p, false))
            .map(|texture| {
                let block = block.clone().unwrap_or_default();
                Foliage {
                    texture,
                    leaves: block.leaves,
                    fronds: block.fronds,
                    billboards: block.billboards,
                    billboard_texture: None,
                }
            });
        // A separate leaf picture is drawn whole: where there is no composite map, or its sheet
        // lists no leaf or frond cell. A billboard cell stays on the composite map.
        let cellless = foliage
            .as_ref()
            .is_none_or(|f| f.leaves.is_empty() && f.fronds.is_empty());
        if cellless {
            if let Some(texture) = files
                .leaf
                .as_deref()
                .and_then(|p| self.picture(read, p, false))
            {
                let (billboards, billboard_texture) = match foliage.take() {
                    Some(f) if !f.billboards.is_empty() => (f.billboards, Some(f.texture)),
                    _ => (Vec::new(), None),
                };
                foliage = Some(Foliage {
                    texture,
                    leaves: Vec::new(),
                    fronds: Vec::new(),
                    billboards,
                    billboard_texture,
                });
            }
        }
        let look = Arc::new(build_tree(&TreeInput {
            model: &files.model,
            spt_height,
            spt_second,
            seed: spt.seed().unwrap_or(0),
            bark: bark.clone(),
            foliage: foliage.clone(),
        }));
        if look.stand_in {
            self.counts.stand_ins += 1;
        } else {
            self.counts.built += 1;
        }
        self.counts.with_bark += usize::from(bark.is_some());
        self.counts.with_foliage += usize::from(foliage.is_some());
        *self.counts.classes.entry(look.class).or_default() += 1;
        self.looks
            .insert(model.to_string(), Some(Arc::clone(&look)));
        Ok(Some(look))
    }

    /// A decoded picture, once per path.
    fn picture(&mut self, read: &ReadFile<'_>, path: &str, bark: bool) -> Option<TextureData> {
        let cache = if bark {
            &mut self.bark
        } else {
            &mut self.foliage
        };
        if let Some(found) = cache.get(path) {
            return found.clone();
        }
        let made = read(path).map(|bytes| {
            if bark {
                tree_bark_texture(path, &bytes)
            } else {
                tree_foliage_texture(path, &bytes)
            }
        });
        let made = match made {
            Some(Ok(texture)) => Some(texture),
            Some(Err(_)) => {
                self.counts.bad_pictures += 1;
                None
            }
            None => None,
        };
        cache.insert(path.to_string(), made.clone());
        made
    }

    /// The model's block of its folder's sheet; a model the sheet does not list borrows the first
    /// block with cells, which names cells of the same folder's composite map (ours).
    fn block(&mut self, read: &ReadFile<'_>, files: &TreeFiles) -> Option<AtlasModel> {
        let path = files.data_txt.as_deref()?;
        let sheet = match self.sheets.get(path) {
            Some(found) => found.clone(),
            None => {
                let sheet = read(path)
                    .and_then(|bytes| Atlas::parse(&String::from_utf8_lossy(&bytes)).ok())
                    .map(Arc::new);
                self.sheets.insert(path.to_string(), sheet.clone());
                sheet
            }
        }?;
        let name = files.model.rsplit('/').next().unwrap_or(&files.model);
        sheet
            .model(name)
            .filter(|block| block.cells() > 0)
            .or_else(|| sheet.models.iter().find(|block| block.cells() > 0))
            .cloned()
    }
}

/// A composite map that is not a `.dds` (the palms', the mosses', the cacti's `.tga` sheets): the
/// one whose name is the model's, else the folder's first (ours).
fn composite_picture(files: &TreeFiles, names: &Names) -> Option<String> {
    let letters = |text: &str| -> String {
        text.chars()
            .filter(char::is_ascii_alphanumeric)
            .collect::<String>()
    };
    let model = letters(files.model.rsplit('/').next().unwrap_or(""));
    let sheets: Vec<&str> = names
        .in_folder(&files.folder)
        .into_iter()
        .filter(|path| {
            path.ends_with("compositemap.tga")
                || path.ends_with("composite.tga")
                || path.ends_with("composite.dds")
        })
        .collect();
    sheets
        .iter()
        .find(|path| {
            let stem = path
                .rsplit('/')
                .next()
                .and_then(|file| file.rsplit_once("composite"))
                .map(|(stem, _)| letters(stem))
                .unwrap_or_default();
            !stem.is_empty() && model.ends_with(&stem)
        })
        .or_else(|| sheets.first())
        .map(|path| (*path).to_string())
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
    use sf_render::TexturePixels;

    fn picture(name: &str) -> TextureData {
        TextureData {
            name: name.to_string(),
            width: 2,
            height: 2,
            pixels: TexturePixels::rgba(vec![255; 16]),
            verdicts: None,
        }
    }

    fn input(model: &str, seed: u32) -> TreeInput<'_> {
        TreeInput {
            model,
            spt_height: 90.0,
            spt_second: 18.0,
            seed,
            bark: Some(picture("bark")),
            foliage: Some(Foliage {
                texture: picture("leaves"),
                leaves: vec![[0.5, 0.5, 0.0, 0.5, 0.0, 0.0, 0.5, 0.0]],
                fronds: vec![[0.7, 0.5, 0.5, 0.5, 0.5, 0.0, 0.7, 0.0]],
                billboards: Vec::new(),
                billboard_texture: None,
            }),
        }
    }

    const MODELS: [&str; 8] = [
        "base/gfx/plants/broadleaves/oak/oak_01",
        "base/gfx/plants/conifers/fir/fir_01",
        "base/gfx/plants/bush/box/box_01",
        "base/gfx/plants/grass/saguracactus/saguarocactus_rt_01",
        "base/gfx/plants/grass/pricklypearcactus/pricklypearcactus_rt_01",
        "addon1/gfx/objects/trees/palmes/date palm/datepalm01",
        "base/gfx/plants/grass/cinnamonfern/cinnamonfern_rt_01",
        "addon1/gfx/objects/trees/root/rootmoss01",
    ];

    #[test]
    fn every_shape_is_finite_inside_its_budget_and_stands_on_the_ground() {
        for model in MODELS {
            let look = build_tree(&input(model, 7));
            let t = look.full.triangles();
            assert!(t > 40 && t < FULL_TRIANGLE_BUDGET, "{model}: {t} triangles");
            assert!(look.far.triangles() <= 24, "{model}: far");
            for m in [&look.full, &look.far] {
                let count = m.mesh.vertices.len() as u32;
                assert!(m.mesh.indices.iter().all(|i| *i < count), "{model}");
                assert!(m.mesh.vertices.iter().all(|v| v
                    .position
                    .iter()
                    .chain(&v.normal)
                    .chain(&v.uv)
                    .all(|x| x.is_finite())));
            }
            let (low, high) = look.full.mesh.bounds().unwrap();
            assert!(low.y > -0.35 * look.height, "{model}: {low:?}");
            assert!(
                high.y < 1.35 * look.height,
                "{model}: {high:?} {}",
                look.height
            );
        }
    }

    #[test]
    fn a_seed_names_one_tree() {
        for model in MODELS {
            let a = build_tree(&input(model, 7)).full.mesh;
            assert_eq!(a, build_tree(&input(model, 7)).full.mesh, "{model}");
            assert_ne!(a, build_tree(&input(model, 8)).full.mesh, "{model}");
        }
    }

    #[test]
    fn a_tree_sways_and_never_shines() {
        let look = build_tree(&input(MODELS[0], 1));
        assert_eq!(look.full.materials.len(), 2);
        for material in look.full.materials.iter().chain(&look.far.materials) {
            assert_eq!(material.shading.reflectivity(), 0.0);
            assert_eq!(material.sway, 1.0);
            assert_eq!(material.swing, SwingKind::Broadleaf);
            assert!(!material.cull_back);
        }
        let dead = build_tree(&input("base/gfx/plants/bush/box_wither/box_wither_01", 1));
        assert_eq!(dead.full.materials[0].swing, SwingKind::Leafless);
    }

    #[test]
    fn a_model_without_pictures_is_a_flat_stand_in() {
        let mut bare = input(MODELS[0], 1);
        bare.bark = None;
        bare.foliage = None;
        let look = build_tree(&bare);
        assert!(look.stand_in && look.full.textures.is_empty());
        assert!(look.full.triangles() < 40);
    }

    #[test]
    fn a_sheet_cell_counts_v_from_the_bottom() {
        let rect = cell_rect(&[0.669_922, 0.5, 0.5, 0.5, 0.5, 0.0, 0.669_922, 0.0]).unwrap();
        assert_eq!(rect, [0.5, 0.5, 0.669_922, 1.0]);
        assert!(cell_rect(&[0.5; 8]).is_none());
    }

    #[test]
    fn the_height_is_the_headers_clamped_per_class() {
        let broad = TreeClass::Broadleaf.shape();
        assert_eq!(broad.world_height(90.0), 9.0);
        assert_eq!(broad.world_height(900.0), 15.0);
        assert_eq!(broad.world_height(0.01), 4.0);
        assert_eq!(spread_of(90.0, 18.0), 1.0);
        assert!(spread_of(10.0, 4.0) > 1.0);
    }
}
