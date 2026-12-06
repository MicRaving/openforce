// SPDX-License-Identifier: GPL-3.0-or-later
//! The map stage (`SF2-RENDER-STAGE`): the one object an app drives. [`MapStage::load`] builds the
//! scene of a loaded world (ground layers and water, the placed things with their own meshes, one
//! live figure per figure entity); [`MapStage::tick`] follows the world after every sim step (figures
//! spawned during play join the scene, removed entities leave it, buildings change with their
//! construction and upgrades); [`MapStage::frame`] poses the figures.
//!
//! Nothing here fails a whole stage for one figure: a unit that gives no figure is drawn as a box
//! of its record's size and counted by its reason. The crate reads no file: the caller hands in a
//! reader over its mount.
//!
//! The map's trees are part of the stage too (`SF2-RENDER-TREE-STAGE`): every object and resource
//! whose row names a slot-13 `.spt` is drawn as an instance of its model's look
//! ([`crate::tree`]), grouped per model and 16x16-cell block, with the far card of the model
//! beyond [`TREE_NEAR`] and no tree beyond [`TREE_FAR`].

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use sf2_assets::crossfade::Crossfade;
use sf2_assets::treeatlas::Names;
use sf2_data::tables::UnitShare;
use sf2_data::LayerStack;
use sf2_game::heroes::Who;
use sf2_game::{Entity, EntityClass, EntityId, GameValues, World};
use sf2_map::Map;
use sf_render::error::{err, ErrorKind, R};
use sf_render::{Mat4, Material, Mesh, MeshUpdate, Node, NodeKind, Scene, Vec3};

use crate::anim::JobPolicy;
use crate::basis::{Sf2Basis, CELL_SIZE};
use crate::heights::CameraGround;
use crate::layers::build_layered_scene;
use crate::live::{still_drawn, FigureSpec, FigureStatus, LiveFigures};
use crate::material::ReadFile;
use crate::model::{FigureLibrary, FigureStage, Look};
use crate::objects::{add_objects, Added, ObjectLibrary, PlacedStats, Skip, Visual};
use crate::placed::{placements, transform, tree_model, Catalog, PlacedClass, Placement};
use crate::team::{Palette, TeamColours, TEAM_COLOURS_PATH};
use crate::tree::TreeLibrary;
use crate::units::{unit_figure, NoFigure};
use crate::MapArt;

/// The crossfade table of the install.
pub const CROSSFADE_PATH: &str = "base/data/crossfadeDurationTable.xml";

/// The walk type whose speeds choose between a walk and a run clip (`SF2-RENDER-ANIM`).
const WALK_TYPE: &str = "normal";

/// The half width of the box of a unit by its size class 1, 2, 3 (`SF2-DB-UNITLAYOUT`).
const HALF_EXTENT: [f32; 3] = [0.6, 1.2, 1.6];

/// The look of the box standing for a figure that could not be drawn (**ours**).
const FAILED_COLOUR: [f32; 4] = [0.80, 0.15, 0.70, 1.0];

/// How many failures are written out in words; the rest are only counted.
const MAX_PROBLEMS: usize = 64;

/// What an avatar or hero wears, `(equipment slot, item id)`; `None` takes the record's own
/// starting equipment.
pub type WornRule = dyn Fn(&World, &Entity) -> Option<Vec<(u16, u32)>>;

/// Cells along a side of the block the tree pass groups a model's instances by (ours).
pub const TREE_BLOCK_CELLS: u32 = 16;

/// How far from the eye a tree shows its full crown (`SF2-RENDER-TREE-STAGE`, ours).
pub const TREE_NEAR: f32 = 120.0;

/// How far from the eye a tree is still drawn as its far card (ours).
pub const TREE_FAR: f32 = 700.0;

/// The stand-in eye above and behind the party, `(height, back)` in world units, for a stage
/// nobody has told its camera to (ours).
const PARTY_EYE: (f32, f32) = (32.0, 32.0);

/// Which model of a tree the stage shows at a distance from the eye (`SF2-RENDER-TREE-STAGE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TreeLod {
    /// Its full crown, inside [`TREE_NEAR`].
    Near,
    /// Its far card, [`TREE_NEAR`] to [`TREE_FAR`].
    Far,
    /// Not drawn, beyond [`TREE_FAR`].
    Off,
}

impl TreeLod {
    /// The band of a distance from the eye.
    #[must_use]
    pub fn of(distance: f32) -> Self {
        if distance <= TREE_NEAR {
            Self::Near
        } else if distance <= TREE_FAR {
            Self::Far
        } else {
            Self::Off
        }
    }
}

/// Why a tree record has no tree on the stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum TreeSkip {
    /// The model resolves to no `.spt`.
    NoSpt,
    /// The `.spt` does not read or states no size.
    BadSpt,
    /// A position, rotation or scale that is not finite.
    NotFinite,
    /// A tree a script placed, on a stage that was not given the mount's file names.
    NoNames,
}

/// What the stage's trees came to (`SF2-RENDER-TREE-STAGE`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TreeStats {
    /// Object and resource records of the map whose row names a slot-13 tree.
    pub records: usize,
    /// Trees on the stage.
    pub placed: usize,
    /// Groups they are drawn in: one per model and 16x16-cell block.
    pub groups: usize,
    /// Distinct models built.
    pub models: usize,
    /// Trees of a model that has no picture at all (the flat stand-in).
    pub stand_ins: usize,
    /// Trees left out, by reason.
    pub skipped: BTreeMap<TreeSkip, usize>,
    /// Triangles of the near models of every tree, at record scale.
    pub near_triangles: u64,
    /// Triangles of the far cards of every tree.
    pub far_triangles: u64,
}

/// One tree model of the stage, registered once and shared by its instances.
#[derive(Debug, Clone)]
struct TreeModelAt {
    path: String,
    stand_in: bool,
    /// The scene mesh of the full crown.
    near: usize,
    /// The scene mesh of the far card.
    far: usize,
    near_triangles: u64,
    far_triangles: u64,
}

/// A model's trees in one 16x16-cell block: one node pair (full crown, far card) per tree.
#[derive(Debug, Clone)]
struct TreeGroup {
    /// Index into the stage's tree models.
    model: usize,
    /// The middle of the group's trees (render space), which the LOD measures to.
    centre: [f32; 3],
    /// The first of the group's scene nodes: each tree owns the next two (near, far).
    nodes: Range<usize>,
    /// The transform of every tree in the group.
    at: Vec<Mat4>,
    /// Trees a rule removed: both nodes stay hidden.
    hidden: Vec<bool>,
    /// The band the nodes show now; `None` before the first update.
    lod: Option<TreeLod>,
}

impl TreeGroup {
    /// How many trees the group holds.
    fn instances(&self) -> usize {
        self.at.len()
    }

    /// The scene node of tree `i`'s full crown.
    fn near(&self, i: usize) -> usize {
        self.nodes.start + 2 * i
    }

    /// The scene node of tree `i`'s far card.
    fn far(&self, i: usize) -> usize {
        self.nodes.start + 2 * i + 1
    }

    /// Show the band of `eye`: every tree of the group switches together, so a block never shows
    /// two kinds at once and the frame writes at most two transforms per tree.
    fn show(&mut self, eye: Vec3, scene: &mut Scene) {
        let lod = TreeLod::of((eye - Vec3::from_array(self.centre)).length());
        if self.lod == Some(lod) {
            return;
        }
        self.lod = Some(lod);
        let hidden = sf_render::hidden_transform();
        for (i, at) in self.at.iter().copied().enumerate() {
            let (near, far) = if self.hidden.get(i).copied().unwrap_or(true) {
                (hidden, hidden)
            } else {
                match lod {
                    TreeLod::Near => (at, hidden),
                    TreeLod::Far => (hidden, at),
                    TreeLod::Off => (hidden, hidden),
                }
            };
            show_at(scene, self.near(i), near);
            show_at(scene, self.far(i), far);
        }
    }
}

/// A tree on the stage and the thing it belongs to.
#[derive(Debug, Clone)]
struct TreeOnStage {
    /// Its two scene nodes (near, far).
    nodes: Range<usize>,
    /// The group and the slot in it.
    group: usize,
    slot: usize,
}

/// The stage's trees: the models built, the groups placed.
#[derive(Debug, Default)]
struct TreeStage {
    models: Vec<TreeModelAt>,
    by_path: BTreeMap<String, Result<usize, TreeSkip>>,
    groups: Vec<TreeGroup>,
    stats: TreeStats,
    library: TreeLibrary,
}

/// How a stage is loaded.
pub struct StageConfig {
    /// The day fraction of the scene's light (OpenForce's).
    pub day: f32,
    /// Which column of the player colour table figures are painted from.
    pub palette: Palette,
    /// What avatars and heroes wear; [`roster_worn`] unless a caller has its own.
    pub worn: Box<WornRule>,
    /// The mount's file names, which a tree model's `.spt`, `data.txt` and composite map are
    /// looked up by (`sf2_assets::treeatlas::Names`, `SF2-RENDER-TREE-STAGE`). A stage built
    /// without them draws no trees.
    pub tree_files: Option<Names>,
}

impl Default for StageConfig {
    fn default() -> Self {
        Self {
            day: crate::layers::DEFAULT_DAY,
            palette: Palette::Rpg,
            worn: Box::new(roster_worn),
            tree_files: None,
        }
    }
}

impl std::fmt::Debug for StageConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StageConfig")
            .field("day", &self.day)
            .field("palette", &self.palette)
            .finish_non_exhaustive()
    }
}

/// Why a figure of the world is drawn as a box.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FigureFailure {
    /// The unit tables give nothing to load.
    Unit(NoFigure),
    /// The body model or the animation set does not load.
    Model,
    /// The figure could not be put into the scene (a texture, a colour, a position).
    Scene,
}

/// What the stage holds now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StageCounts {
    /// Figures of the world on the stage, drawn or boxed.
    pub figures: usize,
    /// Of those, drawn as figures.
    pub figures_drawn: usize,
    /// Of those, drawn as boxes, by reason.
    pub figures_failed: BTreeMap<FigureFailure, usize>,
    /// Figures that were on the stage and have left the world.
    pub figures_gone: usize,
    /// Objects and buildings of the world drawn with their own models now.
    pub things_drawn: usize,
    /// Objects and buildings of the world shown with a stand-in box now.
    pub boxes_shown: usize,
    /// Objects and buildings taken off the stage (their entity left or changed).
    pub boxes_dropped: usize,
    /// Objects and buildings of the world without a node (`SF2-RENDER-PLACED`).
    pub unboxed: usize,
    /// Water bodies drawn (`SF2-RENDER-WATER`).
    pub water_regions: usize,
    /// Trees of the map on the stage, counted in `things_drawn` too.
    pub trees_drawn: usize,
}

/// What one [`MapStage::tick`] changed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TickReport {
    /// Figures that joined the stage.
    pub figures_added: usize,
    /// Figures that left it.
    pub figures_removed: usize,
    /// Objects and buildings put up (new ones, or ones that moved or changed their look).
    pub boxes_added: usize,
    /// Objects and buildings taken down.
    pub boxes_dropped: usize,
}

#[derive(Debug, Clone, Copy)]
enum Figured {
    Live,
    Boxed { node: usize, why: FigureFailure },
}

#[derive(Debug, Clone, Copy)]
struct FigureEntry {
    how: Figured,
    present: bool,
}

/// The nodes of an object or building and what they were made from.
#[derive(Debug, Clone)]
struct Thing {
    /// Empty for a thing that is not drawn.
    nodes: Range<usize>,
    boxed: bool,
    made_from: Placement,
    state: Visual,
    gone: bool,
    /// The tree's group and slot, for a thing whose row names a slot-13 plant.
    trees: Option<(usize, usize)>,
}

impl Thing {
    fn of(added: &Result<Added, Skip>, made_from: Placement, state: Visual) -> Self {
        let (nodes, boxed) = added
            .as_ref()
            .map_or((0..0, false), |a| (a.nodes.clone(), a.boxed));
        Self {
            nodes,
            boxed,
            made_from,
            state,
            gone: false,
            trees: None,
        }
    }

    /// The thing with the tree its row names: the two nodes and the group slot that hide them.
    fn with_tree(mut self, tree: &TreeOnStage) -> Self {
        self.nodes = tree.nodes.clone();
        self.boxed = false;
        self.trees = Some((tree.group, tree.slot));
        self
    }
}

/// A map on screen, following its world.
pub struct MapStage {
    scene: Scene,
    live: LiveFigures,
    library: FigureLibrary,
    looks: FigureStage,
    ground: CameraGround,
    worn: Box<WornRule>,
    colour_slots: usize,
    /// The look of each figure drawn.
    dressed: BTreeMap<u32, Arc<Look>>,
    figures: BTreeMap<u32, FigureEntry>,
    things: BTreeMap<u32, Thing>,
    objects: ObjectLibrary,
    failed_box: Option<usize>,
    placed: PlacedStats,
    water_regions: usize,
    boxes_dropped: usize,
    problems: Vec<String>,
    /// Meshes and textures the receiver of the scene already has.
    sent: (usize, usize),
    grown: bool,
    /// The map's trees (`SF2-RENDER-TREE-STAGE`).
    tree: TreeStage,
    /// The mount's file names the tree models are resolved by; `None` builds no trees.
    tree_names: Option<Names>,
    /// The eye the tree LOD measures from when a caller told the stage its camera.
    view: Option<Vec3>,
    /// The stand-in eye above and behind the party, for a stage nobody told its camera.
    party_eye: Vec3,
}

impl std::fmt::Debug for MapStage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MapStage")
            .field("nodes", &self.scene.nodes.len())
            .field("figures", &self.figures.len())
            .field("things", &self.things.len())
            .finish_non_exhaustive()
    }
}

/// The animation policy of an install: its crossfade table and the engine's walk speeds.
///
/// # Errors
///
/// A mount without the crossfade table, or base values without the normal walk type.
pub fn job_policy(read: &ReadFile<'_>) -> R<JobPolicy> {
    let table = read(CROSSFADE_PATH).ok_or_else(|| {
        err(
            ErrorKind::Io,
            format!("{CROSSFADE_PATH} is not in the mount"),
        )
    })?;
    let values = GameValues::shipped();
    let normal = values.walk_type(WALK_TYPE).ok_or_else(|| {
        err(
            ErrorKind::Schema,
            "the base values have no normal walk type",
        )
    })?;
    Ok(JobPolicy::new(
        Crossfade::parse(&table),
        normal.walk,
        normal.run,
    ))
}

fn placed_class(class: EntityClass) -> Option<PlacedClass> {
    match class {
        EntityClass::Object => Some(PlacedClass::Object),
        EntityClass::Building => Some(PlacedClass::Building),
        EntityClass::Figure | EntityClass::Portal => None,
    }
}

fn same_place(thing: &Placement, entity: &Entity) -> bool {
    let bits = |v: [f32; 3]| v.map(f32::to_bits);
    thing.kind == entity.kind
        && bits(thing.position) == bits(entity.position)
        && bits(thing.rotation) == bits(entity.rotation)
}

fn hide(scene: &mut Scene, node: usize) {
    if let Some(node) = scene.nodes.get_mut(node) {
        node.transform = Mat4::from_scale(0.0);
    }
}

/// Hide a node by its transform, or show it at `transform`.
fn show_at(scene: &mut Scene, node: usize, transform: Mat4) {
    if let Some(node) = scene.nodes.get_mut(node) {
        node.transform = transform;
    }
}

/// What the player's roster says an avatar or hero figure wears (`SF2-HEROES-A-EQUIP`): the worn
/// items of the owner's avatar or hero sheet of this unit. `None` for every other figure.
#[must_use]
pub fn roster_worn(world: &World, entity: &Entity) -> Option<Vec<(u16, u32)>> {
    let (owner, unit) = (entity.owner.as_deref()?, entity.unit?);
    let rpg = world.player_rpg(owner)?;
    let who = std::iter::once(Who::Avatar)
        .chain(rpg.heroes.keys().map(|at| Who::Hero(*at)))
        .find(|who| world.sheet(owner, *who).is_some_and(|s| s.unit == unit))?;
    let sheet = world.sheet(owner, who)?;
    Some(
        sheet
            .equipment
            .worn()
            .map(|(slot, item)| (u16::from(slot), item))
            .collect(),
    )
}

/// The entity of each map record, `None` for a resource: the world's objects and buildings are the
/// map's records in order.
fn pair<'w>(world: &'w World, records: &[Placement]) -> Vec<Option<&'w Entity>> {
    let of = |class| world.entities().iter().filter(move |e| e.class == class);
    let mut objects = of(EntityClass::Object);
    let mut buildings = of(EntityClass::Building);
    records
        .iter()
        .map(|r| match r.class {
            PlacedClass::Object => objects.next(),
            PlacedClass::Building => buildings.next(),
            PlacedClass::Resource => None,
        })
        .collect()
}

/// How an object or building looks now: a building's construction, upgrades and owner's colour.
fn visual_of(world: &World, entity: &Entity, slots: usize) -> Visual {
    if entity.class != EntityClass::Building {
        return Visual::default();
    }
    Visual {
        amount: None,
        under_construction: world.construction_progress(entity.id).is_some(),
        upgrades: world.upgrades_done(entity.id),
        colour: colour_slot(world, entity, slots),
    }
}

/// The water bodies in a scene: the submeshes of the node [`crate::build_scene`] puts them in.
fn water_regions(scene: &Scene) -> usize {
    scene
        .nodes
        .iter()
        .filter(|n| n.label == "water")
        .filter_map(|n| scene.meshes.get(n.mesh))
        .map(|mesh| mesh.submeshes.len())
        .sum()
}

/// The player colour slot of a figure (**ours**, a stand-in: the engine's rule is unread,
/// `SF2-RENDER-STAGE`): the number the clan table gives the owner's link, none for an unowned
/// figure or a number past the colour table.
fn colour_slot(world: &World, entity: &Entity, slots: usize) -> Option<u8> {
    let owner = entity.owner.as_deref()?;
    world
        .teams()
        .iter()
        .flat_map(|team| team.links.iter())
        .find(|link| link.player == owner)
        .map(|link| link.number)
        .filter(|n| usize::from(*n) < slots)
}

/// The size of the box of a unit that could not be drawn: half width and height.
fn box_size(stack: &LayerStack, entity: &Entity) -> (f32, f32) {
    let share = entity.unit.and_then(|u| {
        let record = stack.get(u.chunk()?, u.id)?.record;
        UnitShare::of(record)
    });
    let half = share
        .as_ref()
        .and_then(UnitShare::size_class)
        .and_then(|c| HALF_EXTENT.get(usize::from(c).checked_sub(1)?))
        .copied()
        .unwrap_or(HALF_EXTENT[0]);
    let height = share
        .as_ref()
        .and_then(UnitShare::body_dimension)
        .filter(|h| *h > 0)
        .map_or(2.0, f32::from);
    (half, height)
}

fn box_transform(position: [f32; 3], half: f32, height: f32) -> Mat4 {
    let foot = Sf2Basis::world_vec(position);
    Mat4([
        [2.0 * half, 0.0, 0.0, 0.0],
        [0.0, height, 0.0, 0.0],
        [0.0, 0.0, 2.0 * half, 0.0],
        [foot.x, foot.y + height * 0.5, foot.z, 1.0],
    ])
}

/// The tag scripts address the player's avatar by (`SF2-WORLD-AVATAR`).
const AVATAR_TAG: &str = "pl_HumanAvatar";

/// The 16x16-cell block a tree stands in (ours): the grouping the stage's trees are counted,
/// culled and switched in. `(x, z)` cell blocks, the low cell first.
#[must_use]
pub fn tree_block_of(position: [f32; 3]) -> (i32, i32) {
    let side = CELL_SIZE * TREE_BLOCK_CELLS as f32;
    let at = |v: f32| {
        let cell = (v / side).floor();
        if cell.is_finite() {
            cell as i32
        } else {
            0
        }
    };
    (at(position[0]), at(position[2]))
}

fn finite_place(thing: &Placement) -> bool {
    thing
        .position
        .iter()
        .chain(&thing.rotation)
        .chain([&thing.scale])
        .all(|v| v.is_finite())
}

/// The stand-in eye above and behind the party (ours): the avatar's own position plus
/// [`PARTY_EYE`], the middle of the map when the world has no avatar. A stage nobody told its
/// camera measures the tree LOD from here; [`MapStage::set_view`] replaces it.
fn party_eye(world: &World) -> Vec3 {
    let (height, back) = PARTY_EYE;
    world
        .living_tagged(AVATAR_TAG)
        .next()
        .map_or(Vec3::ZERO, |e| {
            Sf2Basis::world_vec([e.position[0], e.position[1] + height, e.position[2] - back])
        })
}

/// One tree record waiting to be placed: its index in the map's records, its transform and where
/// it stands.
type Wanted = (usize, Mat4, [f32; 3]);

impl TreeStage {
    /// The index of a model's look, built on first use (`SF2-RENDER-TREE-BUILD`) and registered in
    /// the scene with its full crown and its far card.
    fn model(
        &mut self,
        scene: &mut Scene,
        read: &ReadFile<'_>,
        names: &Names,
        path: &str,
    ) -> Result<usize, TreeSkip> {
        if let Some(found) = self.by_path.get(path) {
            return *found;
        }
        let found = match self.library.look(read, names, path) {
            Ok(Some(look)) => {
                let near = look.full.add_to(scene);
                let far = look.far.add_to(scene);
                // The scene's own totals: the placed things count themselves, the trees here.
                let (mut materials, mut submeshes, mut unique) = (0usize, 0usize, 0u64);
                for mesh in [near, far] {
                    if let Some(mesh) = scene.meshes.get(mesh) {
                        materials += mesh.submeshes.len();
                        submeshes += mesh.submeshes.len();
                        unique += mesh.vertices.len() as u64;
                    }
                }
                let stats = &mut scene.stats;
                stats.meshes += 2;
                stats.materials += materials;
                stats.materials_textured += materials;
                stats.submeshes += submeshes;
                stats.unique_vertices += unique;
                stats.textures += look.full.textures.len() + look.far.textures.len();
                self.models.push(TreeModelAt {
                    path: look.model.clone(),
                    stand_in: look.stand_in,
                    near,
                    far,
                    near_triangles: look.full.triangles() as u64,
                    far_triangles: look.far.triangles() as u64,
                });
                self.stats.models += 1;
                Ok(self.models.len() - 1)
            }
            Ok(None) => Err(TreeSkip::NoSpt),
            Err(_) => Err(TreeSkip::BadSpt),
        };
        self.by_path.insert(path.to_string(), found);
        found
    }

    /// One node pair (full crown, far card) per tree of `trees`, all of them on the model's two
    /// meshes, so the renderer draws the whole group as two instanced runs. Returns the group's
    /// index and its node range.
    fn add_group(
        &mut self,
        scene: &mut Scene,
        model: usize,
        trees: &[(Mat4, [f32; 3])],
    ) -> (usize, Range<usize>) {
        let (Some(near), Some(far)) = (
            self.models.get(model).map(|m| m.near),
            self.models.get(model).map(|m| m.far),
        ) else {
            return (self.groups.len(), 0..0);
        };
        let first = scene.nodes.len();
        let mut centre = Vec3::ZERO;
        for (at, position) in trees {
            scene.push_node(Node {
                mesh: near,
                transform: *at,
                kind: NodeKind::Object,
                label: "tree".to_string(),
                skinned: false,
            });
            scene.push_node(Node {
                mesh: far,
                transform: sf_render::hidden_transform(),
                kind: NodeKind::Object,
                label: "tree far".to_string(),
                skinned: false,
            });
            centre = centre + Sf2Basis::world_vec(*position);
        }
        let centre = if trees.is_empty() {
            [0.0; 3]
        } else {
            centre.scale(1.0 / trees.len() as f32).to_array()
        };
        let nodes = scene.nodes.len() - first;
        scene.stats.nodes += nodes;
        scene.stats.object_nodes += nodes;
        self.groups.push(TreeGroup {
            model,
            centre,
            nodes: first..scene.nodes.len(),
            at: trees.iter().map(|(at, _)| *at).collect(),
            hidden: vec![false; trees.len()],
            lod: None,
        });
        (self.groups.len() - 1, first..scene.nodes.len())
    }

    /// Every tree record of the map, grouped per model and block. Returns, parallel to `records`,
    /// the tree each record got.
    fn build(
        &mut self,
        scene: &mut Scene,
        read: &ReadFile<'_>,
        names: &Names,
        stack: &LayerStack,
        records: &[Placement],
    ) -> Vec<Option<TreeOnStage>> {
        let mut places: Vec<Option<TreeOnStage>> = vec![None; records.len()];
        // The records whose row names a slot-13 plant, grouped by model and block.
        let mut keyed: BTreeMap<(usize, i32, i32), Vec<Wanted>> = BTreeMap::new();
        for (index, record) in records.iter().enumerate() {
            let Some(path) = tree_model(stack, record) else {
                continue;
            };
            self.stats.records += 1;
            if !finite_place(record) {
                *self.stats.skipped.entry(TreeSkip::NotFinite).or_default() += 1;
                continue;
            }
            let model = match self.model(scene, read, names, &path) {
                Ok(model) => model,
                Err(why) => {
                    *self.stats.skipped.entry(why).or_default() += 1;
                    continue;
                }
            };
            let (bx, bz) = tree_block_of(record.position);
            keyed.entry((model, bx, bz)).or_default().push((
                index,
                transform(record),
                record.position,
            ));
        }
        // One group per model and block, in a fixed order so two runs place the same nodes.
        for ((model, _, _), trees) in keyed {
            let mut at = Vec::with_capacity(trees.len());
            let mut which = Vec::with_capacity(trees.len());
            for (index, transform, position) in trees {
                at.push((transform, position));
                which.push(index);
            }
            let (group, nodes) = self.add_group(scene, model, &at);
            let Some(model) = self.models.get(model) else {
                continue;
            };
            let count = which.len();
            self.stats.placed += count;
            self.stats.groups += 1;
            self.stats.stand_ins += usize::from(model.stand_in) * count;
            self.stats.near_triangles += model.near_triangles * count as u64;
            self.stats.far_triangles += model.far_triangles * count as u64;
            for (slot, index) in which.into_iter().enumerate() {
                let first = nodes.start + 2 * slot;
                if let Some(place) = places.get_mut(index) {
                    *place = Some(TreeOnStage {
                        nodes: first..first + 2,
                        group,
                        slot,
                    });
                }
            }
        }
        places
    }

    /// One tree a script placed, as a group of its own.
    fn place_one(
        &mut self,
        scene: &mut Scene,
        read: &ReadFile<'_>,
        names: &Names,
        path: &str,
        record: &Placement,
    ) -> Result<TreeOnStage, TreeSkip> {
        if !finite_place(record) {
            return Err(TreeSkip::NotFinite);
        }
        let model = self.model(scene, read, names, path)?;
        let (group, nodes) = self.add_group(scene, model, &[(transform(record), record.position)]);
        self.stats.records += 1;
        self.stats.placed += 1;
        self.stats.groups += 1;
        if let Some(model) = self.models.get(model) {
            self.stats.stand_ins += usize::from(model.stand_in);
            self.stats.near_triangles += model.near_triangles;
            self.stats.far_triangles += model.far_triangles;
        }
        let first = nodes.start;
        Ok(TreeOnStage {
            nodes: first..first + 2,
            group,
            slot: 0,
        })
    }

    /// Hide the tree of `group`/`slot`: its rule removed the thing that stood there.
    fn hide(&mut self, group: usize, slot: usize) {
        let Some(group) = self.groups.get_mut(group) else {
            return;
        };
        if let Some(hidden) = group.hidden.get_mut(slot) {
            *hidden = true;
        }
        group.lod = None;
    }
}

impl MapStage {
    /// Build the stage of a world: `art` and `map` are those the world was built from, `stack` the
    /// product's database and `read` the product's mount.
    ///
    /// # Errors
    ///
    /// A map or world that do not match, a world without water flags, ground textures, the colour
    /// table or the crossfade table that cannot be read. A figure that cannot be drawn is not an
    /// error.
    pub fn load(
        map: &Map,
        art: &MapArt,
        world: &World,
        stack: &LayerStack,
        read: &ReadFile<'_>,
        config: StageConfig,
    ) -> R<Self> {
        let mut source = |path: &str| read(path);
        let (mut scene, _) = build_layered_scene(art, world, &mut source, config.day)?;
        let water_regions = water_regions(&scene);
        let records = placements(map)?;

        let colours = read(TEAM_COLOURS_PATH).ok_or_else(|| {
            err(
                ErrorKind::Io,
                format!("{TEAM_COLOURS_PATH} is not in the mount"),
            )
        })?;
        let colours = TeamColours::parse(&colours)?;
        let colour_slots = colours.len();
        let mut objects = ObjectLibrary::new(colours.clone(), config.palette);
        let paired = pair(world, &records);
        let visuals: Vec<Visual> = paired
            .iter()
            .map(|e| e.map_or_else(Visual::default, |e| visual_of(world, e, colour_slots)))
            .collect();
        let catalog = Catalog::new(stack, |path: &str| read(path));
        let (placed, added) = add_objects(
            &mut scene,
            &records,
            &|i| visuals.get(i).cloned().unwrap_or_default(),
            &mut objects,
            &catalog,
        );
        // The map's trees (`SF2-RENDER-TREE-STAGE`), after the placed meshes so the two never
        // interleave in the node list.
        let mut tree = TreeStage::default();
        let trees = match config.tree_files.as_ref() {
            Some(names) => tree.build(&mut scene, read, names, stack, &records),
            None => vec![None; records.len()],
        };
        let things = paired
            .iter()
            .zip(&records)
            .zip(added.iter().zip(&visuals))
            .enumerate()
            .filter_map(|(i, ((entity, record), (added, visual)))| {
                let mut thing = Thing::of(added, *record, visual.clone());
                if let Some(tree) = trees.get(i).and_then(Option::as_ref) {
                    thing = thing.with_tree(tree);
                }
                Some((entity.as_ref()?.id.0, thing))
            })
            .collect();

        let mut stage = Self {
            scene,
            live: LiveFigures::new(job_policy(read)?),
            library: FigureLibrary::new(colours, config.palette),
            looks: FigureStage::default(),
            ground: CameraGround::new(&art.ground)?,
            worn: config.worn,
            colour_slots,
            dressed: BTreeMap::new(),
            figures: BTreeMap::new(),
            things,
            objects,
            failed_box: None,
            placed,
            water_regions,
            boxes_dropped: 0,
            problems: Vec::new(),
            sent: (0, 0),
            grown: false,
            tree,
            tree_names: config.tree_files,
            view: None,
            party_eye: party_eye(world),
        };
        stage.sync(world, stack, read);
        stage.sent = (stage.scene.meshes.len(), stage.scene.textures.len());
        stage.grown = false;
        Ok(stage)
    }

    /// Follow the world after one sim step: call once for every step.
    pub fn tick(&mut self, world: &World, stack: &LayerStack, read: &ReadFile<'_>) -> TickReport {
        self.live.tick(read, world);
        self.sync(world, stack, read)
    }

    /// Bring the stage up to the world's entities.
    fn sync(&mut self, world: &World, stack: &LayerStack, read: &ReadFile<'_>) -> TickReport {
        let mut report = TickReport::default();
        for entity in world.entities() {
            if entity.class == EntityClass::Figure {
                self.follow_figure(world, stack, read, entity, &mut report);
                continue;
            }
            let Some(class) = placed_class(entity.class) else {
                continue;
            };
            let state = visual_of(world, entity, self.colour_slots);
            let old = self.things.get(&entity.id.0);
            match old {
                Some(thing) if !entity.alive => {
                    if !thing.gone {
                        let nodes = thing.nodes.clone();
                        self.take_down(nodes, thing.trees, &mut report);
                        if let Some(thing) = self.things.get_mut(&entity.id.0) {
                            thing.nodes = 0..0;
                            thing.gone = true;
                        }
                    }
                }
                Some(thing)
                    if !thing.gone
                        && same_place(&thing.made_from, entity)
                        && thing.state == state => {}
                _ if !entity.alive => {}
                _ => {
                    let kept = old
                        .filter(|t| t.made_from.kind == entity.kind)
                        .map_or(1.0, |t| t.made_from.scale);
                    let nodes = old.map_or(0..0, |t| t.nodes.clone());
                    let trees = old.and_then(|t| t.trees);
                    self.take_down(nodes, trees, &mut report);
                    let made_from = Placement {
                        class,
                        kind: entity.kind,
                        rts: entity.rts,
                        position: entity.position,
                        rotation: entity.rotation,
                        scale: kept,
                        offset: None,
                    };
                    let added = self
                        .objects
                        .add(&mut self.scene, read, stack, &made_from, &state);
                    let (added, tree) = match added {
                        Err(Skip::Tree) => match self.add_tree(read, stack, &made_from) {
                            Ok((added, tree)) => (Ok(added), Some(tree)),
                            Err(why) => (Err(why), None),
                        },
                        other => (other, None),
                    };
                    if added.is_ok() {
                        report.boxes_added += 1;
                        self.grown = true;
                    }
                    let mut thing = Thing::of(&added, made_from, state);
                    if let Some(tree) = &tree {
                        thing = thing.with_tree(tree);
                    }
                    self.things.insert(entity.id.0, thing);
                }
            }
        }
        self.party_eye = party_eye(world);
        self.update_trees();
        report
    }

    /// Put a placed plant into the scene as one instance of its model's look, for a script that
    /// places or moves a tree object (`SF2-RENDER-TREE-STAGE`).
    fn add_tree(
        &mut self,
        read: &ReadFile<'_>,
        stack: &LayerStack,
        record: &Placement,
    ) -> Result<(Added, TreeOnStage), Skip> {
        let path = tree_model(stack, record).ok_or(Skip::Tree)?;
        let names = self.tree_names.as_ref().ok_or(Skip::Tree)?;
        let tree = self
            .tree
            .place_one(&mut self.scene, read, names, &path, record)
            .map_err(|_| Skip::Tree)?;
        Ok((
            Added {
                nodes: tree.nodes.clone(),
                boxed: false,
                left: BTreeMap::new(),
            },
            tree,
        ))
    }

    fn take_down(
        &mut self,
        nodes: Range<usize>,
        trees: Option<(usize, usize)>,
        report: &mut TickReport,
    ) {
        if nodes.is_empty() && trees.is_none() {
            return;
        }
        for node in nodes {
            hide(&mut self.scene, node);
        }
        if let Some((group, slot)) = trees {
            self.tree.hide(group, slot);
        }
        report.boxes_dropped += 1;
        self.boxes_dropped += 1;
        self.grown = true;
    }

    fn follow_figure(
        &mut self,
        world: &World,
        stack: &LayerStack,
        read: &ReadFile<'_>,
        entity: &Entity,
        report: &mut TickReport,
    ) {
        let here = still_drawn(world, entity);
        if let Some(entry) = self.figures.get_mut(&entity.id.0) {
            if entry.present && !here {
                report.figures_removed += 1;
            }
            entry.present = here;
            if let Figured::Boxed { node, .. } = entry.how {
                if here {
                    let (half, height) = box_size(stack, entity);
                    if let Some(node) = self.scene.nodes.get_mut(node) {
                        node.transform = box_transform(entity.position, half, height);
                    }
                } else {
                    hide(&mut self.scene, node);
                }
            }
            return;
        }
        if !here {
            return;
        }
        let how = match self.spawn(world, stack, read, entity) {
            Ok(()) => Figured::Live,
            Err((why, words)) => {
                if self.problems.len() < MAX_PROBLEMS {
                    self.problems.push(format!(
                        "figure {} ({:?}, {:?}): {words}",
                        entity.id.0, entity.unit, entity.tag
                    ));
                }
                let node = self.stand_in(stack, entity);
                Figured::Boxed { node, why }
            }
        };
        self.figures
            .insert(entity.id.0, FigureEntry { how, present: true });
        report.figures_added += 1;
        self.grown = true;
    }

    fn spawn(
        &mut self,
        world: &World,
        stack: &LayerStack,
        read: &ReadFile<'_>,
        entity: &Entity,
    ) -> Result<(), (FigureFailure, String)> {
        let unit = entity
            .unit
            .ok_or((FigureFailure::Unit(NoFigure::NoUnit), "no unit".to_string()))?;
        let worn = (self.worn)(world, entity);
        let figure = unit_figure(stack, unit, worn.as_deref())
            .map_err(|e| (FigureFailure::Unit(e), format!("{e:?}")))?;
        let look = self
            .library
            .look(read, &figure.parts, &figure.animation_figure)
            .map_err(|e| (FigureFailure::Model, e.to_string()))?;
        let spec = FigureSpec {
            look: Arc::clone(&look),
            colour: colour_slot(world, entity, self.colour_slots),
            weapon: figure.weapon,
            at_war: false,
            scale: 1.0,
        };
        self.live
            .add(
                read,
                &mut self.library,
                &mut self.scene,
                &mut self.looks,
                world,
                entity.id,
                spec,
            )
            .map_err(|e| (FigureFailure::Scene, e.to_string()))?;
        self.dressed.insert(entity.id.0, look);
        Ok(())
    }

    /// The box standing for a figure that could not be drawn.
    fn stand_in(&mut self, stack: &LayerStack, entity: &Entity) -> usize {
        let mesh = match self.failed_box {
            Some(mesh) => mesh,
            None => {
                let mesh = self.scene.add_model(
                    Mesh::unit_cube("figure box"),
                    vec![Material::flat(None, FAILED_COLOUR)],
                    Vec::new(),
                );
                self.failed_box = Some(mesh);
                mesh
            }
        };
        let (half, height) = box_size(stack, entity);
        self.scene.push_node(Node {
            mesh,
            transform: box_transform(entity.position, half, height),
            kind: NodeKind::Object,
            label: "figure box".to_string(),
            skinned: false,
        });
        self.scene.nodes.len() - 1
    }

    /// Pose every figure `alpha` (`0..=1`) of the way into the last tick: node transforms of
    /// [`MapStage::scene`] move and the pose updates are returned.
    pub fn frame(&mut self, alpha: f32) -> Vec<MeshUpdate> {
        self.live.frame(&mut self.scene, alpha)
    }

    /// Tell the stage where the camera is (`SF2-RENDER-TREE-STAGE`): the tree LOD measures its
    /// distances from this eye. A caller that does not call this gets a stand-in eye above and
    /// behind the party, because the app hands its camera to the renderer, not to the stage.
    pub fn set_view(&mut self, eye: [f32; 3]) {
        if eye.iter().all(|v| v.is_finite()) {
            self.view = Some(Vec3::from_array(eye));
            self.update_trees();
        }
    }

    /// The eye the tree LOD measures from.
    fn eye(&self) -> Vec3 {
        self.view.unwrap_or(self.party_eye)
    }

    /// Switch every group of trees to the band of the current eye.
    fn update_trees(&mut self) {
        let eye = self.eye();
        for group in &mut self.tree.groups {
            group.show(eye, &mut self.scene);
        }
    }

    /// The scene as it stands.
    #[must_use]
    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    /// The scene, for the caller's camera and light.
    pub fn scene_mut(&mut self) -> &mut Scene {
        &mut self.scene
    }

    /// The node transforms, for the renderer.
    #[must_use]
    pub fn transforms(&self) -> Vec<Mat4> {
        self.scene.nodes.iter().map(|n| n.transform).collect()
    }

    /// The whole scene, for a renderer that has nothing yet or refused a growth.
    pub fn hand_over(&mut self) -> Scene {
        self.sent = (self.scene.meshes.len(), self.scene.textures.len());
        self.grown = false;
        self.scene.clone()
    }

    /// What was added since the last hand-over ([`Scene::growth_since`]), if anything was.
    pub fn take_growth(&mut self) -> Option<Scene> {
        if !self.grown {
            return None;
        }
        let growth = self.scene.growth_since(self.sent.0, self.sent.1);
        self.sent = (self.scene.meshes.len(), self.scene.textures.len());
        self.grown = false;
        Some(growth)
    }

    /// The camera's height grid of this map.
    #[must_use]
    pub fn ground(&self) -> &CameraGround {
        &self.ground
    }

    /// What the stage holds now.
    #[must_use]
    pub fn counts(&self) -> StageCounts {
        let mut counts = StageCounts {
            boxes_dropped: self.boxes_dropped,
            water_regions: self.water_regions,
            ..StageCounts::default()
        };
        for entry in self.figures.values() {
            if !entry.present {
                counts.figures_gone += 1;
                continue;
            }
            counts.figures += 1;
            match entry.how {
                Figured::Live => counts.figures_drawn += 1,
                Figured::Boxed { why, .. } => {
                    *counts.figures_failed.entry(why).or_default() += 1;
                }
            }
        }
        for thing in self.things.values().filter(|t| !t.gone) {
            if thing.nodes.is_empty() {
                counts.unboxed += 1;
            } else if thing.boxed {
                counts.boxes_shown += 1;
            } else {
                counts.things_drawn += 1;
            }
        }
        counts.trees_drawn = self.tree.stats.placed;
        // A tree object is a thing of the world (already counted above); a tree resource is only
        // a map record, so its trees join `things_drawn` here.
        let treed_things = self
            .things
            .values()
            .filter(|t| !t.gone && t.trees.is_some())
            .count();
        counts.things_drawn += counts.trees_drawn.saturating_sub(treed_things);
        counts
    }

    /// What the map's trees came to (`SF2-RENDER-TREE-STAGE`).
    #[must_use]
    pub fn trees(&self) -> &TreeStats {
        &self.tree.stats
    }

    /// The tree models built and the pictures they share.
    #[must_use]
    pub fn tree_library(&self) -> &TreeLibrary {
        &self.tree.library
    }

    /// The stage's tree groups: the model path, how many trees, the band they show now, the middle
    /// of the group and their scene nodes (two per tree: the full crown, then the far card).
    pub fn tree_groups(
        &self,
    ) -> impl Iterator<Item = (&str, usize, TreeLod, [f32; 3], Range<usize>)> + '_ {
        self.tree.groups.iter().map(|group| {
            let model = self
                .tree
                .models
                .get(group.model)
                .map_or("", |model| model.path.as_str());
            (
                model,
                group.instances(),
                group.lod.unwrap_or(TreeLod::Near),
                group.centre,
                group.nodes.clone(),
            )
        })
    }

    /// What the map's placed records came to at load (resources included).
    #[must_use]
    pub fn placed(&self) -> &PlacedStats {
        &self.placed
    }

    /// Figures that could not be drawn, in words (the first 64).
    #[must_use]
    pub fn problems(&self) -> &[String] {
        &self.problems
    }

    /// Notes of the loaders and the live driver: parts and textures left out, clips missing.
    #[must_use]
    pub fn notes(&self) -> Vec<String> {
        let mut notes = self.library.notes().to_vec();
        notes.extend_from_slice(self.objects.notes());
        notes.extend_from_slice(self.live.notes());
        notes
    }

    /// Whether figure `id` is drawn as a figure.
    #[must_use]
    pub fn is_drawn(&self, id: EntityId) -> bool {
        self.figures
            .get(&id.0)
            .is_some_and(|e| e.present && matches!(e.how, Figured::Live))
    }

    /// The look a figure is drawn with, as it was dressed when it joined the stage.
    #[must_use]
    pub fn look(&self, id: EntityId) -> Option<&Look> {
        self.dressed.get(&id.0).map(Arc::as_ref)
    }

    /// The scene node of a figure, drawn or boxed.
    #[must_use]
    pub fn figure_node(&self, id: EntityId) -> Option<usize> {
        match self.figures.get(&id.0)?.how {
            Figured::Live => self.live.node(id),
            Figured::Boxed { node, .. } => Some(node),
        }
    }

    /// The first node of an object or building that is drawn.
    #[must_use]
    pub fn box_node(&self, id: EntityId) -> Option<usize> {
        self.thing_nodes(id).next()
    }

    /// Every node of an object or building: the main model's first. Empty for one that is not drawn.
    #[must_use]
    pub fn thing_nodes(&self, id: EntityId) -> Range<usize> {
        self.things.get(&id.0).map_or(0..0, |t| t.nodes.clone())
    }

    /// The numbers of the placed meshes: their textures' bytes and the missing ones.
    #[must_use]
    pub fn object_library(&self) -> &ObjectLibrary {
        &self.objects
    }

    /// What figure `id` showed at the last frame.
    #[must_use]
    pub fn figure_status(&self, id: EntityId) -> Option<&FigureStatus> {
        self.live.status(id)
    }
}
