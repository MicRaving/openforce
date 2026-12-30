// SPDX-License-Identifier: GPL-3.0-or-later
//! The live view of a [`World`]: a scene whose terrain is static and whose figures move.
//!
//! [`build_live_scene`] builds the terrain once (the real height field at the engine's scale,
//! shaded by tile id) and one placeholder node per live figure. A frame then only needs a camera
//! and the figures' transforms: [`figure_transform`] places a marker at an interpolated world
//! position, and [`render_live_offscreen`] draws one frame without a window (the capture path of
//! the live view, and what the tests assert on).
//!
//! # What is placeholder
//!
//! * Terrain texturing: the tile table (MAP-01-05) carries no texture name, and no source of the
//!   tile-to-texture mapping is established yet, so each tile id gets a flat colour derived from
//!   the id (water cells are blue). The grouping is real: one submesh per tile id.
//! * Figures: a box per figure, coloured by owner; the hero is highlighted. Real meshes and
//!   animations are a later round.
//!
//! Figures that come into the world after the build get a node through
//! [`LiveScene::push_figure`] (the renderer is then rebuilt for the scene).

/// Poses a second a clip's upload is quantised to (ANIM-FPS, anim19): above any display rate
/// the game runs at, so an animation changes on every rendered frame. It was 30 (a step every
/// 3-4 frames at 90-110 fps, the owner's "low frame rate"); it only stops a frame that shows the
/// same instant from being posed twice. A pinned scenario run keeps [PINNED_POSE_RATE], so its
/// goldens stay byte-identical.
pub const POSE_RATE: f32 = 240.0;

/// The pose rate of a pinned scenario run (the goldens' own 1/30 s steps).
pub const PINNED_POSE_RATE: f32 = 30.0;

static POSE_RATE_BITS: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(POSE_RATE.to_bits());

/// Choose the pose rate (a pinned scenario run asks for [PINNED_POSE_RATE]).
pub fn set_pose_rate(rate: f32) {
    POSE_RATE_BITS.store(rate.to_bits(), std::sync::atomic::Ordering::Relaxed);
}

/// The pose rate in force.
pub fn pose_rate() -> f32 {
    f32::from_bits(POSE_RATE_BITS.load(std::sync::atomic::Ordering::Relaxed))
}
use crate::art::{Art, HeroLook, Recipe};
use crate::camera::{Camera, CameraSpec};
use crate::error::{err, ErrorKind, R};
use crate::figure_anim::{heading_of_direction, ClipKind};
use crate::figure_model::FigureModel;
use crate::gpu::{Frame, GpuContext, GpuRenderer};
use crate::lighting::{Lightmap, SceneLight};
use crate::math::{Mat4, Vec3};
use crate::monument::{banner_look, banner_transform, BannerModel};
use crate::objects::{
    add_objects_with_sheets, map_placements, scatter_placements, AnimatedObject, ObjectLibrary,
    ObjectReport, Placement,
};
use crate::scene::{Material, Mesh, Node, NodeKind, Scene, SubMeshRange};
use crate::scene::{TextureData, Vertex};
use crate::std_camera::{to_render, HeightGrid, CELL_SIZE, HEIGHT_UNIT};
use crate::terrain::{terrain_mesh_from_height_field, TerrainScale};
use crate::terrain_blend::{
    encode_mix, resample_square, tile_mix, Ground, GroundImage, TerrainSurface,
};
use crate::water::add_water;
use sf_game::map::cell_flags;
use sf_game::rts::SpecialObject;
use sf_game::World;
use sf_view::{Cell, PlacedView, RenderWorld, TerrainView, NO_OWNER};

/// A building kind as the SpellForce 1 art tables key it (a `u8`).
fn kind8(kind: u32) -> u8 {
    u8::try_from(kind).unwrap_or(u8::MAX)
}

/// A building id as the live scene's per-building tables key it (a `u16`).
fn id16(id: u32) -> u16 {
    u16::try_from(id).unwrap_or(u16::MAX)
}
use std::collections::{BTreeMap, BTreeSet};

/// The key a water cell shades under (tile ids are `0..=255`).
const WATER_KEY: usize = 256;

/// A figure and the scene node that draws it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LiveFigure {
    /// The figure's slot in the world's figure table.
    pub index: u16,
    /// The node in [`LiveScene::scene`].
    pub node: usize,
    /// The scene mesh the node draws (this figure's own when it has a model).
    pub mesh: usize,
    /// The skinned model in [`LiveScene::models`], when the unit has one.
    pub model: Option<usize>,
    /// The drawn body's silhouette, for the selection ring's occluder
    /// ([`crate::scene::solid_of_mesh`] of `mesh`): measured once from the pose the scene holds.
    pub solid: Option<crate::scene::Solid>,
    /// The figure's drawn extent for its marks (FIG-STAT-T9, 0x008AC3D0): the body mesh's
    /// select size (`Recipe::select_size`) times the record scale the model draws at
    /// ([`record_scale`], else the unit's library scale). Read by the selection ring
    /// (`max(1, it) * 0.5`, 0x00887F30) and the work/fight offset (half of it, 0x007D9930).
    pub select: f32,
    /// The figure's own fixed shade, wear and size (ours, [`crate::figure_look`]).
    pub look: crate::figure_look::FigureLook,
}

impl LiveFigure {
    /// How much bigger than its unit the figure is drawn, 0 with the variety of figures off.
    pub fn grow(&self) -> f32 {
        if crate::figure_look::enabled() {
            self.look.grow
        } else {
            0.0
        }
    }
}

/// A replacement figure staged for the next scene hand-over (SLOT-BODY): its node and mesh are
/// hidden in the scene until the old owner (if kept drawn) is retired.
#[derive(Clone)]
struct PendingFigure {
    figure: LiveFigure,
    /// Where the figure stands once shown.
    transform: Mat4,
}

/// One banner of a claimed monument (RENDER-01-26): the node, its mesh, the shared banner model
/// and the monument it hangs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveBanner {
    pub node: usize,
    pub mesh: usize,
    /// Index into [`LiveScene::banner_models`].
    pub model: usize,
    /// The monument's object id (`world.rts.monuments` key).
    pub object: u16,
    pub kind: u16,
    /// The owner whose colour the banner is tinted with: a monument that changes hands
    /// re-tints (RTS-01-33).
    pub owner: u16,
}

/// The rally point flags (RTS-01-43): the `Rally` test effect's waving flag, drawn at the exit
/// cell of every selected monument. All flags share one mesh (the clip runs on absolute time, so
/// every flag has the same pose); a node is kept once made and hidden when no flag needs it.
#[derive(Default)]
pub struct RallyFlags {
    /// The flag's model: `None` until first asked for, `Some(None)` when its files do not load.
    model: Option<Option<BannerModel>>,
    /// The shared scene mesh, once a node has been made.
    mesh: Option<usize>,
    /// The flag nodes and the cell each stands at (`None` hidden).
    nodes: Vec<(usize, Option<Cell>)>,
    /// The fading flags of `RallyFade` (the rally click's own effect), and the cell each fades
    /// at (`None` hidden). The same shared mesh; the app gives each its per-node fade.
    fading: Vec<(usize, Option<Cell>)>,
    /// The pose frame last uploaded (1/30 s).
    frame: u32,
}

impl RallyFlags {
    /// The cells a flag stands at now.
    pub fn cells(&self) -> Vec<Cell> {
        self.nodes.iter().filter_map(|(_, c)| *c).collect()
    }

    /// The cells a fading flag stands at now.
    pub fn fading_cells(&self) -> Vec<Cell> {
        self.fading.iter().filter_map(|(_, c)| *c).collect()
    }

    /// The scene node of the fading flag at `cell`, when one stands there.
    pub fn fading_node(&self, cell: Cell) -> Option<usize> {
        self.fading
            .iter()
            .find(|(_, c)| *c == Some(cell))
            .map(|(n, _)| *n)
    }
}

/// How long the rally click's `RallyFade` plays: the rally behaviour (0x00A39A40) hands the client
/// effect list (0x00883C70) the time 2.0, which becomes the effect's window `now .. now + 2.0`.
pub const RALLY_FADE_SECONDS: f32 = 2.0;

/// How long the ground click's `Cursor` dust plays: the move tool (0x00A3F780) hands the cell
/// marker spawn (0x007A58F0) effect 2001 (`Cursor`, 0x7D1) with group 0x14 and the time 1.0,
/// which the effect spool (0x00883BD0) stamps as the window `now .. now + 1.0` with no source
/// figure (EFFECT-02-16).
pub const CURSOR_EFFECT_SECONDS: f32 = 1.0;

/// The opacity of the `RallyFade` flag `age` seconds after the click: the effect's
/// `Color{max=0, path=kDrwPathParabola, dim=kDrwDimTimeScaled}` takes the white down to 0 along
/// `p * p` of the window's share `p` (`object_effect_tests.lua`, "Rally point flag").
pub fn rally_fade_alpha(age: f32) -> f32 {
    let p = (age / RALLY_FADE_SECONDS).clamp(0.0, 1.0);
    1.0 - p * p
}

/// One effect the scene plays at a place of its own: a building's effect slot (RENDER-01-38) or
/// a client effect such as the rally click's `RallyFade` (RTS-01-43). The app's effects pass
/// looks `effect` up by its saved name and plays it at `frame`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneEffect {
    /// The effect's `EffectSave` name.
    pub effect: &'static str,
    /// Where it plays (game space, z up).
    pub frame: crate::effects::movie::Frame,
    /// The cell it belongs to (the fog's test).
    pub cell: Cell,
    /// The effect's power (`kDrwDimPower`; a building light's day/night choice).
    pub power: f32,
    /// A one-shot effect's age and window in seconds; `None` plays it steadily.
    pub window: Option<(f32, f32)>,
    /// A number unique to the effect among the scene's, for its random seed.
    pub key: u32,
}

/// The effect frame of a map cell (game space): its centre on the drawn ground, turned by
/// `angle` degrees.
pub fn cell_effect_frame(
    heights: &HeightGrid,
    cell: Cell,
    angle: u16,
) -> crate::effects::movie::Frame {
    let (x, y) = (f32::from(cell.x) * CELL_SIZE, f32::from(cell.y) * CELL_SIZE);
    let z = heights.surface_raw(f32::from(cell.x), f32::from(cell.y)) * HEIGHT_UNIT;
    crate::effects::movie::Frame::turned([x, y, z], f32::from(angle).to_radians())
}

/// The building flags (RENDER-01-37, [`crate::building_flag`]): every complete owned building
/// with flag bones flies a pole and the owner's flag at each, and the occupied pennant when
/// [`crate::building_flag::flies_occupied`] says so. The flags of one owner share one posed mesh
/// (the clip runs on absolute time), the pennants another, the poles a static one.
#[derive(Default)]
pub struct BuildingFlags {
    /// The three models: `None` until first asked for, `Some(None)` when they do not load.
    models: Option<Option<FlagModels>>,
    /// The tinted flag mesh of each owner.
    flag_mesh_of: BTreeMap<u16, usize>,
    occupied_mesh: Option<usize>,
    pole_mesh: Option<usize>,
    /// The flag points (mesh space, game axes) of each building kind, read once.
    points_of: BTreeMap<u8, Vec<[f32; 3]>>,
    /// The flags of each building index.
    placed: BTreeMap<u16, PlacedFlags>,
    /// The pose frame last uploaded (1/30 s).
    frame: u32,
}

struct FlagModels {
    flag: BannerModel,
    occupied: BannerModel,
    pole: (Mesh, Vec<Material>, Vec<TextureData>),
}

/// One building's flags: what it was placed for, and per flag point its pole, flag and pennant
/// nodes and the point's transform.
/// What a building's flags were placed for: its kind, cell, angle and owner.
type FlagKey = (u8, Cell, u16, u16);

struct PlacedFlags {
    key: FlagKey,
    nodes: Vec<[usize; 3]>,
    at: Vec<Mat4>,
    occupied: bool,
}

impl BuildingFlags {
    /// How many buildings fly a flag now, and how many of them the pennant (the scenario probe).
    pub fn counts(&self) -> (usize, usize) {
        let flying = self.placed.values().filter(|p| !p.nodes.is_empty());
        let (mut all, mut occupied) = (0, 0);
        for p in flying {
            all += 1;
            occupied += usize::from(p.occupied);
        }
        (all, occupied)
    }
}

/// One animated map object (RENDER-01-31): the scene node, its mesh and the model whose clip
/// poses it, from `since` (the sim second the object appeared; `None` until the first frame it
/// is drawn).
pub struct ObjectAnim {
    pub node: usize,
    pub mesh: usize,
    /// The body's model: shared with every placement of its kind (placestutter20), posed
    /// immutably into each body's mesh.
    pub model: std::sync::Arc<FigureModel>,
    /// Loop the clip forever (a building's crane/saw) instead of playing it once.
    pub looped: bool,
    /// The building kind and cell this body belongs to; it moves only while that building is
    /// working (`objects::building_anim_plays`, 0x0089D5D0).
    pub building: Option<(u8, Cell)>,
    pub since: Option<f32>,
    /// The pose frame last uploaded (1/30 s); `u32::MAX` until the first one.
    pub frame: u32,
}

/// How far the movie's clock may drift from the sim's work age before it is re-seeded (the age
/// advances in 0.1 s steps, the frames are finer).
const WORK_PHASE_TOLERANCE: f32 = 0.25;

/// The second a working body's movie counts from at render time `seconds`, for a work `age`
/// seconds old (`now - key 0x25 / 10`, 0x0089D330): the kept start while its clock still agrees
/// with the work's age, else a fresh one (the work started or restarted).
fn seeded_since(kept: Option<f32>, seconds: f32, age: f32) -> f32 {
    match kept {
        Some(s) if ((seconds - s) - age).abs() <= WORK_PHASE_TOLERANCE => s,
        _ => seconds - age,
    }
}

/// One map object with **state clips** (SCRIPT-02-13): a chest. Its static mesh is the closed pose
/// (the `_close` clip's end); when the chest is emptied the scene gives it a mesh of its own and
/// plays `<stem>_open` once, clamped at its end.
pub struct ObjectState {
    pub node: usize,
    /// The node's current mesh (the shared static one until the chest opens).
    pub mesh: usize,
    pub kind: u16,
    pub cell: Cell,
    /// The mesh stem the kind is drawn with (`objects::StateClips::mesh`).
    pub mesh_stem: String,
    /// The stem whose skeleton the clip poses (`objects::StateClips::rig`).
    pub rig: String,
    /// The open clip's name (`objects::StateClips::open`).
    pub open: String,
    play: Option<StatePlay>,
}

/// The one-shot play of a chest's open clip.
struct StatePlay {
    /// The sim second the play began; `None` until the first frame after the change.
    since: Option<f32>,
    /// The pose frame last uploaded (1/30 s).
    frame: u32,
    /// The clip reached its end; nothing more is posed.
    done: bool,
}

/// A scene built for per-frame updates.
pub struct LiveScene {
    pub scene: Scene,
    /// The height field, kept for the camera and for placing figures.
    pub heights: HeightGrid,
    /// The scene mesh of the terrain (index 0 at build; the ground a placed building flattens).
    pub terrain_mesh: usize,
    pub figures: Vec<LiveFigure>,
    /// Replacement figures staged since the last scene hand-over, by world slot (one per slot):
    /// their nodes and meshes are in the scene hidden, so a new owner's slot draws nothing and a
    /// redressed figure's old body stays drawn until [`LiveScene::settle_pending_figures`].
    pending_figures: BTreeMap<u16, PendingFigure>,
    /// The banners of claimed monuments (RENDER-01-26) and their shared models.
    pub banners: Vec<LiveBanner>,
    pub banner_models: Vec<BannerModel>,
    /// The banner model of each monument kind tried so far (`None` when its files do not load).
    banner_model_of: BTreeMap<u16, Option<usize>>,
    /// The banner pose frame last uploaded (1/30 s), so an unchanged wave is not re-uploaded.
    banner_frame: u32,
    /// The rally point flags of the selected monuments (RTS-01-43).
    pub rally: RallyFlags,
    /// The flags the buildings fly (RENDER-01-37).
    pub building_flags: BuildingFlags,
    /// The buildings' effect bones, read once per kind (RENDER-01-37, the lights' and the
    /// smoke's slots; the animals ride [`Self::building_animals`]).
    pub building_bones: BTreeMap<u8, crate::building_effects::Bones>,
    /// The farm animals the buildings' effect pass shows (RENDER-01-37 item 3).
    pub building_animals: crate::building_effects::BuildingAnimals,
    /// Where the working figures are drawn this tick (RTS-01-97, O5-25): the object workers
    /// placed at their target by the work clip's reach, the building workers on their work bones.
    pub work: crate::work_pose::WorkPoses,
    /// The debris actors of fallen buildings (DESTRUCT-01, render-only).
    pub collapse: crate::collapse::CollapseFx,
    /// The buildings assembled in parts (DESTRUCT-01-BUILDUP, render-only).
    pub buildup: crate::buildup::BuildUpFx,
    /// The cut birds over the map (BIRDS-01, restored content, render-only).
    pub birds: crate::birds::Birds,
    /// The ground of every cell that takes footprints (TRACES-01, ours).
    pub soils: crate::ground_marks::SoilMap,
    /// The map objects whose mesh ships its own clip (RENDER-01-31), posed per frame from the
    /// moment the object appeared.
    pub object_anims: Vec<ObjectAnim>,
    /// The cells of the buildings working now (the app sets it each tick from the sim's records);
    /// a looped building body moves only while its own cell is listed.
    /// Each entry carries the work's age in seconds (`(sim step - BuildingData::anim_start) / 10`,
    /// 0x0089D330's phase), which seeds the body's movie.
    pub working_cells: Vec<(Cell, f32)>,
    /// The map objects with state clips (SCRIPT-02-13): the chests.
    pub object_states: Vec<ObjectState>,
    /// How many lids are playing now: 0 skips the state pass entirely every frame (a shut game
    /// pays nothing for the chests).
    state_playing: usize,
    /// The open clip's model per object kind: loaded on the first chest of the kind that opens and
    /// shared by the rest (one clip, one set of textures).
    open_models: BTreeMap<u16, Option<FigureModel>>,
    /// The node transforms at build time, one per scene node (the terrain's is the identity).
    pub base_transforms: Vec<Mat4>,
    /// The skinned models figures were built from.
    pub models: Vec<FigureModel>,
    /// Each dressing loaded so far: the model and the scene mesh of its first instance (`None`
    /// when it has no model).
    /// (recipe, creature scale in percent) -> (model index, first mesh).
    model_of: BTreeMap<(Recipe, u16), Option<(usize, usize)>>,
    /// The models the build loaded on its pool before the figure loop, by dressing and creature
    /// scale (PERF-01-LOAD). `push_figure` takes its entry instead of loading the model itself;
    /// the map is empty once the build is over.
    preloaded: BTreeMap<(Recipe, u16), Option<FigureModel>>,
    /// The box mesh of each owner colour (`None` = the highlight colour).
    marker_of: BTreeMap<Option<u16>, usize>,
    /// Hidden nodes of retired figures, free for the next figure (a slot taken over by another
    /// unit reuses one rather than appending, so a long session does not grow the scene).
    spare_nodes: Vec<usize>,
    /// Model-instance meshes of retired figures by model index, free for the next figure of that
    /// model (a shared box mesh is never spared: it is shared by every figure of its colour).
    spare_meshes: BTreeMap<usize, Vec<usize>>,
    /// The black-sheet verdicts of the objects' textures (RENDER-01-07): queued by the object
    /// loop, made after the figures (a streaming build has the files then).
    sheets: crate::black_sheet::BlackSheets,
    /// Where a streamed build's textures are read from (PERF-01-RAM): the art's own source, the
    /// bytes the build would have read. `None` for a build that kept its textures' pixels.
    source: Option<Art>,
    /// The map's texture-slot table the ground was built from (chunk `0x4`), kept so a live
    /// Texture quality switch can build the ground again at the other tier
    /// ([`LiveScene::retier_textures`]). Empty for a scene built without art.
    ground_numbers: Vec<u8>,
}

/// The GPU bytes a texture of this shape takes with its mip chain (an estimate from the format:
/// 4 bits a texel for BC1 and BC4, 8 for the other blocks, 32 uncompressed, plus the chain's third).
fn shape_bytes(format: Option<sf_image::PixelFormat>, texture: &TextureData) -> u64 {
    use sf_image::PixelFormat as F;
    let texels = u64::from(texture.width) * u64::from(texture.height);
    let level0 = match format {
        Some(F::Bc1 | F::Bc4) => texels / 2,
        Some(F::Bc2 | F::Bc3 | F::Bc5 | F::Bc7) => texels,
        _ => texels * 4,
    };
    level0 + level0 / 3
}

/// What a Texture quality switch changed ([`RetierResult::report`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RetierReport {
    /// Streamed scene textures whose file is now another size, format or name.
    pub textures: usize,
    /// Their GPU bytes before and after (the part of the VRAM peak the swap adds is the new one).
    pub bytes_before: u64,
    pub bytes_after: u64,
    /// Whether the terrain's ground layers (colour, detail and normal bundles) were rebuilt.
    pub ground: bool,
    /// Wall time of the work, ms (on the worker: the game thread only applies the result).
    pub ms: f64,
}

/// One streamed scene texture that is another file at the new tier.
#[derive(Clone, Debug)]
pub struct TextureChange {
    /// The scene texture's index.
    pub index: usize,
    /// The name the scene held when the job was made: a change is applied only to a texture that
    /// still has it.
    old_name: String,
    /// The texture as the art resolves it now (name, size and format, no pixels).
    fresh: TextureData,
    /// Estimated GPU bytes before and after.
    pub bytes_before: u64,
    pub bytes_after: u64,
}

/// The work of a Texture quality switch, taken from the scene on the game thread
/// ([`LiveScene::retier_job`]) and run anywhere ([`RetierJob::run`]): it holds copies only, so the
/// game goes on simulating and drawing the old textures while it runs.
pub struct RetierJob {
    /// The scene's textures, a copy of each streamed one (`None`: it holds pixels and stays).
    textures: Vec<Option<TextureData>>,
    grid: sf_game::MapGrid,
    ground_numbers: Vec<u8>,
    ground: bool,
}

/// What [`RetierJob::run`] found; [`LiveScene::apply_retier`] puts it in the scene.
pub struct RetierResult {
    pub changes: Vec<TextureChange>,
    /// The ground built again at the new tier (`None`: the HD tier did not move).
    ground: Option<TerrainSurface>,
    /// Wall time of the job, ms.
    pub ms: f64,
}

impl RetierResult {
    /// Whether the ground layers were built again.
    pub fn has_ground(&self) -> bool {
        self.ground.is_some()
    }

    /// Take the ground out (it goes in with the first batch).
    pub fn take_ground(&mut self) -> Option<TerrainSurface> {
        self.ground.take()
    }
}

impl RetierJob {
    /// Resolve every streamed texture's name again and, when the HD tier moved, build the ground
    /// again, with `art` (the game's own: its HD setting is the one that was switched).
    pub fn run(self, art: &Art) -> RetierResult {
        let started = std::time::Instant::now();
        let mut changes = Vec::new();
        art.streamed_for(|| {
            for (index, texture) in self.textures.iter().enumerate() {
                let Some(texture) = texture else {
                    continue;
                };
                let Some(fresh) = art.texture(&texture.name) else {
                    continue;
                };
                if !fresh.pixels_released() {
                    continue;
                }
                // The name too: the file the art resolves the name to may be spelt another way
                // at this tier (`x.ktx2` in the HD folder, `x.dds` as shipped), and the renderer
                // reads the file by the name the scene holds.
                let same = (fresh.width, fresh.height) == (texture.width, texture.height)
                    && fresh.pixel_format() == texture.pixel_format()
                    && fresh.name == texture.name;
                if same {
                    continue;
                }
                changes.push(TextureChange {
                    index,
                    old_name: texture.name.clone(),
                    bytes_before: shape_bytes(texture.pixel_format(), texture),
                    bytes_after: shape_bytes(fresh.pixel_format(), &fresh),
                    fresh,
                });
            }
        });
        let ground = (self.ground && !self.ground_numbers.is_empty())
            .then(|| terrain_base(&self.grid).ok())
            .flatten()
            .map(|base| {
                surface_terrain(
                    &self.grid,
                    base,
                    &GroundArt {
                        art,
                        tile_numbers: &self.ground_numbers,
                    },
                )
                .1
            });
        RetierResult {
            changes,
            ground,
            ms: started.elapsed().as_secs_f64() * 1000.0,
        }
    }
}

impl LiveScene {
    /// The work a Texture quality switch asks of the scene (texswap36), copied out so a worker can
    /// do it: every **streamed** scene texture (its pixels are released; the renderer fills it
    /// from its file) is resolved again by the art - the HD copy while `hd_textures` is on, the
    /// converted or shipped one otherwise - and, when `ground` (the HD tier moved: the pictures
    /// are other files), the terrain's ground layers are built again at that tier.
    ///
    /// A texture that still holds pixels (a generated one, a face head, one not uploaded yet) and
    /// a name the art cannot resolve (a normal map when the HD tier went off) keep what they are.
    pub fn retier_job(&self, grid: &sf_game::MapGrid, ground: bool) -> RetierJob {
        RetierJob {
            textures: self
                .scene
                .textures
                .iter()
                .map(|t| t.pixels_released().then(|| t.clone()))
                .collect(),
            grid: grid.clone(),
            ground_numbers: self.ground_numbers.clone(),
            ground,
        }
    }

    /// Put `changes` into the scene: each texture takes its new name, size and format. The
    /// scene's texture list keeps its order and its materials their indices, so the renderer's
    /// rebuild shares every texture that did not change and streams the changed ones, while the
    /// old renderer keeps drawing. A change whose texture is not what the job saw (renamed since)
    /// is skipped. Returns the report of what was applied (`ground` and `ms` are the caller's).
    pub fn apply_retier(&mut self, changes: Vec<TextureChange>) -> RetierReport {
        let mut report = RetierReport::default();
        for change in changes {
            let Some(texture) = self.scene.textures.get_mut(change.index) else {
                continue;
            };
            if texture.name != change.old_name || !texture.pixels_released() {
                continue;
            }
            texture.name = change.fresh.name;
            texture.width = change.fresh.width;
            texture.height = change.fresh.height;
            texture.pixels = change.fresh.pixels;
            report.bytes_before = report.bytes_before.saturating_add(change.bytes_before);
            report.bytes_after = report.bytes_after.saturating_add(change.bytes_after);
            report.textures += 1;
        }
        report
    }

    /// Put a ground built at the new tier into the scene: the layers, their mix and the overlay's
    /// layer numbers go together; the light map, heights, contact ground and mesh index are the
    /// scene's own.
    pub fn apply_retier_ground(&mut self, fresh: TerrainSurface) -> bool {
        let Some(surface) = self.scene.terrain_surface.as_mut() else {
            return false;
        };
        surface.layers = fresh.layers;
        surface.detail_layers = fresh.detail_layers;
        surface.normal_layers = fresh.normal_layers;
        surface.detail_is_base = fresh.detail_is_base;
        surface.mirrored = fresh.mirrored;
        surface.d_variant_from = fresh.d_variant_from;
        surface.cell_layers = fresh.cell_layers;
        surface.cell_weights = fresh.cell_weights;
        surface.repeat_cells = fresh.repeat_cells;
        surface.base_repeats = fresh.base_repeats;
        surface.overlay = fresh.overlay;
        true
    }
}

impl LiveScene {
    /// The file bytes of a streamed texture (PERF-01-RAM): the source the build read it from.
    pub fn texture_source(&self, name: &str) -> Option<crate::texture_source::Fetched> {
        let art = self.source.as_ref()?;
        let answer = art.source_bytes(name).ok();
        if let Some(crate::texture_source::Fetched::Raw(bytes)) = &answer {
            let known =
                sf_image::probe_shape(bytes).is_ok() || sf_image::ktx2::Ktx2Image::is_ktx2(bytes);
            if known {
                return answer;
            }
        }
        // The build's own lookup answers a name the source does not (a terrain tile's `_l8`
        // name): the renderer takes the same picture the build would have, as a block image
        // written back as KTX2.
        let t = art.texture_with_pixels(name)?;
        let blocks = match &t.pixels {
            crate::scene::TexturePixels::Blocks(blocks) => blocks.clone(),
            crate::scene::TexturePixels::Rgba8(_) => return None,
        };
        sf_image::blocks_to_ktx2(&blocks, 3)
            .ok()
            .map(crate::texture_source::Fetched::Raw)
    }

    /// The file bytes the renderer uploads for a streamed texture (PERF-01-RAM): a block image
    /// is handed over as KTX2, so one reader serves both.
    pub fn texture_bytes(&self, name: &str) -> Option<Vec<u8>> {
        match self.texture_source(name)? {
            crate::texture_source::Fetched::Raw(bytes) => Some(bytes),
            crate::texture_source::Fetched::Blocks(blocks) => {
                sf_image::blocks_to_ktx2(&blocks, 3).ok()
            }
        }
    }
}

impl LiveScene {
    /// A scene with no art and no figures: the placeholder a hand-over keeps while another
    /// thread owns the real one (it is never drawn).
    pub fn empty() -> Self {
        Self {
            scene: Scene::empty(),
            heights: HeightGrid::new(1, Vec::new()),
            terrain_mesh: 0,
            figures: Vec::new(),
            pending_figures: BTreeMap::new(),
            banners: Vec::new(),
            banner_models: Vec::new(),
            banner_model_of: BTreeMap::new(),
            banner_frame: u32::MAX,
            rally: RallyFlags::default(),
            building_flags: BuildingFlags::default(),
            building_bones: BTreeMap::new(),
            building_animals: crate::building_effects::BuildingAnimals::default(),
            work: crate::work_pose::WorkPoses::default(),
            collapse: crate::collapse::CollapseFx::default(),
            buildup: crate::buildup::BuildUpFx::default(),
            birds: crate::birds::Birds::default(),
            soils: crate::ground_marks::SoilMap::default(),
            object_anims: Vec::new(),
            working_cells: Vec::new(),
            object_states: Vec::new(),
            state_playing: 0,
            open_models: BTreeMap::new(),
            base_transforms: Vec::new(),
            models: Vec::new(),
            model_of: BTreeMap::new(),
            marker_of: BTreeMap::new(),
            spare_nodes: Vec::new(),
            spare_meshes: BTreeMap::new(),
            preloaded: BTreeMap::new(),
            sheets: crate::black_sheet::BlackSheets::default(),
            source: None,
            ground_numbers: Vec::new(),
        }
    }

    /// Read ahead the models of `figures` (the figures a script may spawn later, built from the
    /// units its spawn actions name) that the scene neither holds nor has read ahead, keyed as
    /// [`LiveScene::push_figure`] keys them, so a spawn only attaches its model (perf-r68: a
    /// cutscene's spawns read and decoded their models on the game thread, ~300 ms). The models
    /// are loaded with `art`'s own texture mode: the caller turns the streaming load off first,
    /// so their textures hold their pixels, as a model loaded in game does. Returns how many
    /// models and how many texture bytes were read.
    pub fn preload_models(
        &mut self,
        art: &Art,
        look: HeroLook,
        world: &sf_game::World,
        figures: &[sf_game::Figure],
    ) -> (usize, u64) {
        let mut wanted: Vec<(Recipe, u16, f32)> = Vec::new();
        for figure in figures {
            let Some(recipe) = art.dress_colour(figure, look, world.body_colour(figure.owner))
            else {
                continue;
            };
            let scale =
                record_scale(figure.scale).unwrap_or_else(|| art.unit_scale(figure.unit_id));
            let key = (scale * 100.0).round() as u16;
            let entry = (recipe, key);
            if self.model_of.contains_key(&entry)
                || self.preloaded.contains_key(&entry)
                || wanted.iter().any(|(r, k, _)| *k == key && *r == entry.0)
            {
                continue;
            }
            wanted.push((entry.0, key, scale));
        }
        let loaded = preload_figure_models(Some(art), &wanted);
        let bytes = loaded
            .iter()
            .filter_map(|(_, m)| m.as_ref())
            .flat_map(|m| m.textures.iter())
            .map(|t| t.bytes() as u64)
            .sum();
        let count = loaded.len();
        self.preloaded.extend(loaded);
        (count, bytes)
    }

    /// Whether the model of `figure`'s dressing is already in the scene or read ahead, so
    /// [`LiveScene::push_figure`] would only attach it (no file is read, no texture decoded).
    pub fn model_is_ready(
        &self,
        art: &Art,
        look: HeroLook,
        world: &sf_game::World,
        figure: &sf_game::Figure,
    ) -> bool {
        let Some(recipe) = art.dress_colour(figure, look, world.body_colour(figure.owner)) else {
            return true;
        };
        let scale = record_scale(figure.scale).unwrap_or_else(|| art.unit_scale(figure.unit_id));
        let key = (recipe, (scale * 100.0).round() as u16);
        self.model_of.contains_key(&key) || self.preloaded.contains_key(&key)
    }

    /// Add a node for the figure in slot `index` (a skinned model when its dressing has one,
    /// else a box in its owner's colour, `highlight` drawing the hero's box) and return its
    /// position in [`LiveScene::figures`]. A figure that comes into the world after the build (a
    /// script spawn, a figure that took over a freed slot) is added this way; the renderer must
    /// then be rebuilt for the scene.
    pub fn push_figure(
        &mut self,
        index: u16,
        figure: &sf_game::Figure,
        highlight: Option<u16>,
        art: Option<(&Art, HeroLook)>,
        world: &sf_game::World,
    ) -> usize {
        let (entry, _) = self.allocate_figure(index, figure, highlight, art, world);
        self.figures.push(entry);
        self.figures.len() - 1
    }

    /// Stage the figure in slot `index` as a pending replacement (SLOT-BODY): its node and mesh
    /// are made and added to the scene hidden, and it joins [`LiveScene::figures`] only when
    /// [`LiveScene::settle_pending_figures`] runs at the scene hand-over. A figure already
    /// staged for the slot is released first. The old owner (if kept in [`LiveScene::figures`])
    /// is not touched, so its node and mesh are not free for this figure or anyone else.
    pub fn push_pending_figure(
        &mut self,
        index: u16,
        figure: &sf_game::Figure,
        highlight: Option<u16>,
        art: Option<(&Art, HeroLook)>,
        world: &sf_game::World,
    ) {
        if let Some(previous) = self.pending_figures.remove(&index) {
            self.release_pending(previous);
        }
        let (entry, transform) = self.allocate_figure(index, figure, highlight, art, world);
        let hidden = hidden_transform();
        if let Some(t) = self.base_transforms.get_mut(entry.node) {
            *t = hidden;
        }
        if let Some(node) = self.scene.nodes.get_mut(entry.node) {
            node.transform = hidden;
        }
        self.pending_figures.insert(
            index,
            PendingFigure {
                figure: entry,
                transform,
            },
        );
    }

    /// Whether slot `index` has a replacement staged for the next scene hand-over.
    pub fn has_pending_figure(&self, index: u16) -> bool {
        self.pending_figures.contains_key(&index)
    }

    /// Swap every staged replacement in at the scene hand-over and return the slots it changed.
    /// The old owner a slot still had (a redressed figure's old body) is retired: its node and
    /// mesh go hidden and free only now, after the figure that kept them drawn is gone. The
    /// staged figure's node and base transform take their place in the scene.
    pub fn settle_pending_figures(&mut self) -> Vec<u16> {
        let pending = std::mem::take(&mut self.pending_figures);
        let mut changed = Vec::with_capacity(pending.len());
        for (slot, staged) in pending {
            if let Some(at) = self.figures.iter().position(|f| f.index == slot) {
                self.retire_figure(at);
            }
            if let Some(t) = self.base_transforms.get_mut(staged.figure.node) {
                *t = staged.transform;
            }
            if let Some(node) = self.scene.nodes.get_mut(staged.figure.node) {
                node.transform = staged.transform;
            }
            self.figures.push(staged.figure);
            changed.push(slot);
        }
        changed
    }

    /// Hide and free a staged figure that is replaced before the hand-over.
    fn release_pending(&mut self, pending: PendingFigure) {
        let hidden = hidden_transform();
        if let Some(t) = self.base_transforms.get_mut(pending.figure.node) {
            *t = hidden;
        }
        if let Some(node) = self.scene.nodes.get_mut(pending.figure.node) {
            node.transform = hidden;
        }
        self.spare_nodes.push(pending.figure.node);
        if let Some(model) = pending.figure.model {
            self.spare_meshes
                .entry(model)
                .or_default()
                .push(pending.figure.mesh);
        }
    }

    /// Allocate the node, mesh and transform of a figure (the shared part of
    /// [`LiveScene::push_figure`] and [`LiveScene::push_pending_figure`]).
    fn allocate_figure(
        &mut self,
        index: u16,
        figure: &sf_game::Figure,
        highlight: Option<u16>,
        art: Option<(&Art, HeroLook)>,
        world: &sf_game::World,
    ) -> (LiveFigure, Mat4) {
        let (x, y, z) = interpolated_position(&self.heights, figure.cell, figure.cell, 1.0);
        let heading = heading_of_direction(figure.direction.index());
        let recipe =
            art.and_then(|(a, look)| a.dress_colour(figure, look, world.body_colour(figure.owner)));
        // (model index, scene mesh of the model's first instance). The record scale (a script may
        // change it) wins; else the unit's library scale.
        let scale = record_scale(figure.scale)
            .unwrap_or_else(|| art.map_or(1.0, |(a, _)| a.unit_scale(figure.unit_id)));
        // The marks' drawn extent (FIG-STAT-T9, 0x008AC3D0): the body mesh's select size x that
        // scale; a figure whose dressing could not be read keeps the library's `default`.
        let select = crate::objects::figure_select_extent(
            recipe
                .as_ref()
                .map_or(crate::objects::FIGURE_SHADOW_DEFAULT, |r| {
                    f32::from(r.select_size) / 100.0
                }),
            scale,
        );
        let look = recipe.as_ref().map_or_else(Default::default, |r| {
            crate::figure_look::look_for(index, figure, &r.meshes)
        });
        let scale_key = (scale * 100.0).round() as u16;
        let model = recipe.and_then(|recipe| {
            if let Some(found) = self.model_of.get(&(recipe.clone(), scale_key)) {
                return *found;
            }
            let loaded = match self.preloaded.remove(&(recipe.clone(), scale_key)) {
                Some(found) => found,
                None => {
                    let began = std::time::Instant::now();
                    let model = art
                        .and_then(|(a, _)| FigureModel::load(a, &recipe).ok())
                        .map(|m| m.with_scale(scale));
                    if std::env::var_os("OPENFORCE_PROFILE").is_some() {
                        eprintln!(
                            "profile: figure model {} loaded after the build in {:.1} ms (slot {index}, unit {}, npc {}, owner {}, task {}, good {}, scale {}, equipment {:?}, recipe {recipe:?})",
                            recipe.meshes.first().map_or("?", String::as_str),
                            began.elapsed().as_secs_f64() * 1000.0,
                            figure.unit_id,
                            figure.npc_id,
                            figure.owner,
                            figure.job.task,
                            figure.good,
                            figure.scale,
                            figure.equipment
                        );
                    }
                    model
                }
            };
            let entry = loaded.map(|mut m| {
                let mut mesh = m.mesh.clone();
                mesh.vertices = m.pose(None, 0.0, heading);
                // The scene owns the model's textures from here (the model never reads them
                // again): a copy kept in the model was 1.1 GiB of Greyfell's HD blocks.
                let mesh_index = self.scene.add_model(
                    mesh,
                    m.materials.clone(),
                    std::mem::take(&mut m.textures),
                );
                self.models.push(m);
                (self.models.len() - 1, mesh_index)
            });
            self.model_of.insert((recipe, scale_key), entry);
            entry
        });
        let (mesh, transform, model_index) = if let Some((model_index, first)) = model {
            let mut instance = self
                .scene
                .meshes
                .get(first)
                .map(|m| crate::scene::Mesh::clone(m))
                .unwrap_or_else(|| marker_mesh("figure"));
            if let Some(m) = self.models.get(model_index) {
                instance.vertices = m.pose(None, 0.0, heading);
            }
            // A spare mesh of this model (a retired figure's) is overwritten, not appended.
            let spare = self
                .spare_meshes
                .get_mut(&model_index)
                .and_then(Vec::pop)
                .filter(|&s| s < self.scene.meshes.len());
            let reused = spare.and_then(|s| self.scene.meshes.get_mut(s).map(|m| (s, m)));
            let mesh = if let Some((s, slot)) = reused {
                *slot = instance.into();
                s
            } else {
                self.scene.meshes.push(instance.into());
                self.scene.meshes.len() - 1
            };
            (mesh, ground_transform(x, y, z), Some(model_index))
        } else {
            let key = if Some(index) == highlight {
                None
            } else {
                Some(figure.owner)
            };
            let mesh = match self.marker_of.get(&key) {
                Some(m) => *m,
                None => {
                    let colour = key.map_or(HIGHLIGHT_COLOUR, owner_colour);
                    let m = self.scene.add_model(
                        marker_mesh("figure marker"),
                        vec![Material::marker(Some("figure".to_string()), colour)],
                        Vec::new(),
                    );
                    self.marker_of.insert(key, m);
                    m
                }
            };
            (mesh, figure_transform(x, y, z), None)
        };
        let solid = self
            .scene
            .meshes
            .get(mesh)
            .and_then(|m| crate::scene::solid_of_mesh(m));
        let node = Node {
            mesh,
            transform,
            kind: NodeKind::Figure,
            label: format!("figure {index}"),
            skinned: model_index.is_some(),
        };
        // A spare node (a retired figure's, hidden) is taken over before a new one is appended.
        let node_index = match self.spare_nodes.pop() {
            Some(n) if self.scene.nodes.get(n).is_some() => {
                if let Some(slot) = self.scene.nodes.get_mut(n) {
                    *slot = node;
                }
                if let Some(t) = self.base_transforms.get_mut(n) {
                    *t = transform;
                }
                n
            }
            _ => {
                self.scene.push_node(node);
                self.base_transforms.push(transform);
                self.scene.nodes.len() - 1
            }
        };
        let entry = LiveFigure {
            index,
            node: node_index,
            mesh,
            model: model_index,
            solid,
            select,
            look,
        };
        (entry, transform)
    }

    /// The scene nodes of the figures with a look of their own, `(node, word)` for
    /// [`GpuRenderer::set_node_looks`]; none with the variety of figures off.
    pub fn node_looks(&self) -> Vec<(usize, u16)> {
        if !crate::figure_look::enabled() {
            return Vec::new();
        }
        self.figures
            .iter()
            .filter(|f| f.look.bits != 0)
            .map(|f| (f.node, f.look.bits))
            .collect()
    }

    /// The re-posed meshes of the monument banners (RENDER-01-26): the claim effect's clip
    /// (`building_monument_flag_anim`, stretched over 3 s) at this frame, carried by the one wind
    /// (RENDER-04). Quantised to 30 poses a second like the figures; `None` in the frames between.
    pub fn banner_updates(&mut self, seconds: f32) -> Vec<MeshUpdate> {
        let frame = (seconds.max(0.0) * pose_rate()) as u32;
        if frame == self.banner_frame {
            return Vec::new();
        }
        self.banner_frame = frame;
        // The one wind at the banner's own place (`cloth::wind_push`'s two terms): the frame's
        // direction and speed, and the gust field the crowns, grass and water sway with.
        let (row, _) = crate::wind::frame_wind(crate::environment::wind());
        self.banners
            .iter()
            .filter_map(|b| {
                let model = self.banner_models.get(b.model)?;
                let at = self
                    .base_transforms
                    .get(b.node)
                    .map_or([0.0; 3], |t| [t.0[3][0], t.0[3][1], t.0[3][2]]);
                let gust = crate::wind::gust_field(at[0], at[2], seconds);
                let speed = row[3] * gust;
                // The banner node's transform carries the monument's turn: turn the wind into
                // the banner's own frame so the bend follows the cloth, not the world's axes.
                let local = match self.base_transforms.get(b.node) {
                    Some(t) => {
                        let inv = t.inverse_rigid();
                        let v = inv.transform_vector(crate::math::Vec3::new(row[0], 0.0, row[1]));
                        let len = (v.x * v.x + v.z * v.z).sqrt();
                        if len > 1e-4 {
                            [v.x / len, v.z / len]
                        } else {
                            [0.0, 1.0]
                        }
                    }
                    None => [row[0], row[1]],
                };
                Some(MeshUpdate::vertices(
                    b.mesh,
                    0,
                    model.pose_wind(seconds, local, speed),
                ))
            })
            .collect()
    }

    /// The re-posed meshes of the map objects whose mesh ships its own clip (RENDER-01-31): a
    /// gate, a stone wall, a crane, a flag plays its `.bob` once from the second it appeared
    /// (clamped at the clip's end, as the engine's map-object movies are). Quantised to 30 poses
    /// a second like the banners; nothing in the frames between, and nothing once the clip is at
    /// its end.
    pub fn object_anim_updates(&mut self, seconds: f32) -> Vec<MeshUpdate> {
        let mut out = Vec::new();
        for anim in &mut self.object_anims {
            let Some(duration) = anim.model.clip_duration(ClipKind::Idle) else {
                continue;
            };
            // A building's body plays only while that building is working (or for kind 0xAC);
            // otherwise it holds its first pose, and the next work starts the movie afresh.
            let working_age = anim.building.and_then(|(_, cell)| {
                self.working_cells
                    .iter()
                    .find(|(c, _)| *c == cell)
                    .map(|(_, age)| *age)
            });
            let plays = anim.building.is_none_or(|(kind, _)| {
                let flags = if working_age.is_some() {
                    sf_game::rts::construction::building_flags::WORKING
                } else {
                    0
                };
                crate::objects::building_anim_plays(flags, u16::from(kind))
            });
            if !plays {
                anim.since = None;
            }
            // The phase of a working body is the work's own: the draw sets the animation's time to
            // `now - key 0x25 / 10` (0x0089D330), 0x25 being the step the work started at
            // (`BuildingData::anim_start`), so the movie starts with the work and restarts with
            // the next one, not with the first frame the window saw it. A body that is not tied
            // to a work (kind 0xAC, a map object's clip) keeps the second it first played.
            if let Some(age) = working_age {
                anim.since = Some(seeded_since(anim.since, seconds, age));
            }
            let since = *anim.since.get_or_insert(seconds);
            // A building's crane/saw loops forever (`kDrwPlayLooped`); a map object's mesh clip
            // plays once and holds its last frame.
            let elapsed = if plays { seconds - since } else { 0.0 };
            let time = if anim.looped {
                elapsed.rem_euclid(duration)
            } else {
                elapsed.clamp(0.0, duration)
            };
            let frame = (if anim.looped { elapsed } else { time } * pose_rate()) as u32;
            if frame == anim.frame {
                continue;
            }
            anim.frame = frame;
            // The pose goes into the **scene's** mesh copy as well as into the upload, and it is
            // skinned on the CPU: an object's scene mesh carries no skin binding of its own (the
            // building body is uploaded as a posed mesh), so the GPU skinner has no source and
            // dropped every pose -- the crane, the saw and the smelting ramp stood still. The
            // scene copy also survives a renderer rebuild: a pose kept only in the GPU buffer
            // snapped an opened chest shut when the next tree fell (round 48). A figure's poses
            // still take the GPU path; there are a handful of objects, not hundreds.
            let posed = anim.model.pose(Some(ClipKind::Idle), time, 0.0);
            // A pose fits only the vertex list it was skinned for; written over another (a
            // refined mesh, a different element list) it scatters the triangles.
            let Some(mesh) = self
                .scene
                .meshes
                .get_mut(anim.mesh)
                .map(std::sync::Arc::make_mut)
            else {
                continue;
            };
            if mesh.vertices.len() != posed.len() {
                continue;
            }
            mesh.vertices.copy_from_slice(&posed);
            out.push(MeshUpdate::vertices(anim.mesh, 0, posed));
        }
        out
    }

    /// Add the animated objects a scene build or an object change produced (RENDER-01-31).
    pub fn add_object_anims(&mut self, anims: Vec<AnimatedObject>) {
        for a in anims {
            let Some(mesh) = self.scene.nodes.get(a.node).map(|n| n.mesh) else {
                continue;
            };
            self.object_anims.push(ObjectAnim {
                node: a.node,
                mesh,
                model: a.model,
                looped: a.looped,
                building: a.building,
                since: None,
                frame: u32::MAX,
            });
        }
    }

    /// Whether the lid of the state object at `cell` has opened (SCRIPT-02-13): the scenario's
    /// window proof reads it (a chest emptied by the player opens; one rolled empty stays shut).
    pub fn lid_open(&self, cell: Cell) -> bool {
        self.object_states
            .iter()
            .any(|s| s.cell == cell && s.play.is_some())
    }

    /// Add the map objects with state clips (SCRIPT-02-13) a scene build produced.
    pub fn add_object_states(&mut self, states: Vec<crate::objects::ObjectState>) {
        for s in states {
            let Some(mesh) = self.scene.nodes.get(s.node).map(|n| n.mesh) else {
                continue;
            };
            self.object_states.push(ObjectState {
                node: s.node,
                mesh,
                kind: s.kind,
                cell: s.cell,
                mesh_stem: s.mesh,
                rig: s.rig,
                open: s.open,
                play: None,
            });
        }
    }

    /// The object at `cell` was replaced by another kind (a `ChangeObject`): drop the state clips
    /// of the old one, so the new kind's own (a different chest's lid) are the ones that play.
    /// A dropped lid that was still playing stops playing here, so `state_playing` (which gates
    /// the whole state pass) counts the lids that really are.
    pub fn drop_object_state(&mut self, cell: Cell) {
        let mut dropped_playing = 0;
        self.object_states.retain(|s| {
            if s.cell != cell {
                return true;
            }
            if s.play.is_some() {
                dropped_playing += 1;
            }
            false
        });
        self.state_playing = self.state_playing.saturating_sub(dropped_playing);
    }

    /// A chest at `cell` was emptied: give it a mesh of its own and start playing its open clip
    /// once. `false` when the cell holds no state object or it already opened.
    pub fn open_object(&mut self, art: &Art, cell: Cell) -> bool {
        let Some(state) = self.object_states.iter_mut().find(|s| s.cell == cell) else {
            return false;
        };
        if state.play.is_some() {
            return false;
        }
        let kind = state.kind;
        let mesh_stem = state.mesh_stem.clone();
        let rig = state.rig.clone();
        let open = state.open.clone();
        let model = self.open_models.entry(kind).or_insert_with(|| {
            FigureModel::load_object_clip(art, &[mesh_stem], Some(&rig), Some(&open))
        });
        if model.is_none() {
            return false;
        }
        // The chest's own mesh instance: the clip poses it while the shared static mesh (the
        // closed pose) keeps every other chest of the kind. Its geometry is the **model's**: the
        // skin binds the shipped mesh's vertices by their skinned-vertex numbers (VCA_Skin::
        // SetMesh 0x00AD7EC0), so only that vertex list can take the pose. A copy of the scene's
        // mesh is another list as soon as the drawable was refined (`hd_models`): the pose then
        // landed on the HD chest's vertices and shattered it (round 48, the owner's "meshes
        // distort upon animation").
        let base = self.scene.nodes.get(state.node).map(|n| n.mesh);
        let Some(drawn) = base.and_then(|m| self.scene.meshes.get(m)) else {
            return false;
        };
        let Some(instance) = model.as_ref().and_then(|m| posable_instance(drawn, m)) else {
            return false;
        };
        self.scene.meshes.push(instance.into());
        let mesh = self.scene.meshes.len() - 1;
        if let Some(node) = self.scene.nodes.get_mut(state.node) {
            node.mesh = mesh;
        }
        state.mesh = mesh;
        state.play = Some(StatePlay {
            since: None,
            frame: 0,
            done: false,
        });
        self.state_playing += 1;
        true
    }
}

/// The mesh an animated object's pose can be written into: the model's own vertices (at the
/// clip's start, in renderer space) and triangles, drawn with the materials of the mesh the scene
/// draws for the object now, submesh for submesh. `None` when the two do not split into the same
/// submeshes (the drawn object has elements the model lacks): such an object is not posed.
///
/// The skin binds the shipped `.msb`'s vertex list (VCA_Skin::SetMesh 0x00AD7EC0: each vertex's
/// `+0x24` number names its skin entry), so a pose is a value per shipped vertex. A refined mesh
/// (`hd_models`) has its own list and no numbers; the pose must never be written into it.
pub fn posable_instance(drawn: &Mesh, model: &FigureModel) -> Option<Mesh> {
    if drawn.submeshes.len() != model.mesh.submeshes.len() {
        return None;
    }
    let submeshes = model
        .mesh
        .submeshes
        .iter()
        .zip(&drawn.submeshes)
        .map(|(own, scene)| SubMeshRange {
            material: scene.material,
            ..*own
        })
        .collect();
    Some(Mesh {
        name: model.mesh.name.clone(),
        vertices: model.pose(None, 0.0, 0.0),
        indices: model.mesh.indices.clone(),
        submeshes,
        skin: None,
    })
}

impl LiveScene {
    /// The re-posed meshes of the chests that are opening (SCRIPT-02-13): the `_open` clip played
    /// once from the second the chest was emptied, clamped at its end (a 2 s lid), quantised to
    /// 30 poses a second like the banners. Only the chests that are opening are touched, and a
    /// scene with no lid playing leaves at once.
    pub fn object_state_updates(&mut self, seconds: f32) -> Vec<MeshUpdate> {
        if self.state_playing == 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        for state in &mut self.object_states {
            let Some(play) = state.play.as_mut() else {
                continue;
            };
            if play.done {
                continue;
            }
            let Some(model) = self.open_models.get(&state.kind).and_then(Option::as_ref) else {
                continue;
            };
            let Some(duration) = model.clip_duration(ClipKind::Idle) else {
                continue;
            };
            let since = *play.since.get_or_insert(seconds);
            let time = (seconds - since).clamp(0.0, duration);
            let frame = (time * pose_rate()) as u32;
            if frame == play.frame && time < duration {
                continue;
            }
            play.frame = frame;
            if time >= duration {
                play.done = true;
                self.state_playing = self.state_playing.saturating_sub(1);
            }
            // The pose goes into the scene's mesh copy too, so a renderer rebuild keeps the open
            // lid (a pose kept only in the upload snapped the chest shut again, round 48).
            let posed = model.pose(Some(ClipKind::Idle), time, 0.0);
            // Only onto the vertex list the pose was made for (see `open_object`).
            let Some(mesh) = self
                .scene
                .meshes
                .get_mut(state.mesh)
                .map(std::sync::Arc::make_mut)
            else {
                continue;
            };
            if mesh.vertices.len() != posed.len() {
                continue;
            }
            mesh.vertices.copy_from_slice(&posed);
            out.push(MeshUpdate::vertices(state.mesh, 0, posed));
        }
        out
    }

    /// Stop drawing the figure at position `at` of [`LiveScene::figures`] (its slot is free or
    /// another figure took it): its node stays in the scene, hidden, and the entry goes.
    pub fn retire_figure(&mut self, at: usize) {
        if at >= self.figures.len() {
            return;
        }
        let fig = self.figures.remove(at);
        if let Some(t) = self.base_transforms.get_mut(fig.node) {
            *t = hidden_transform();
        }
        if let Some(node) = self.scene.nodes.get_mut(fig.node) {
            node.transform = hidden_transform();
        }
        // The node and, for a model figure, its own instance mesh wait for the next figure.
        self.spare_nodes.push(fig.node);
        if let Some(model) = fig.model {
            self.spare_meshes.entry(model).or_default().push(fig.mesh);
        }
    }

    /// The vertices of a model figure posed in `kind` at `seconds`, facing `yaw`.
    pub fn pose_update(
        &self,
        figure: &LiveFigure,
        kind: Option<ClipKind>,
        seconds: f32,
        yaw: f32,
    ) -> Option<MeshUpdate> {
        let model = self.models.get(figure.model?)?;
        Some(MeshUpdate::vertices(
            figure.mesh,
            0,
            model.pose(kind, seconds, yaw),
        ))
    }

    /// Follow the world's terrain after the ground moved under a building placed in play: the
    /// engine flattens a building's footprint to its mean height when it stamps it (0x006D6FB0,
    /// MAP-01-07), and the drawn ground has to follow or the building stands in a hole. The
    /// decals already laid over those cells - a neighbour's, a monument's, a tree's - are laid
    /// again (RENDER-01-73). Returns the vertices to re-upload (the span of terrain rows
    /// the cells touch first, then each re-laid decal mesh) and updates the height field the
    /// figures and camera read.
    pub fn patch_terrain<W: TerrainView + PlacedView + ?Sized>(
        &mut self,
        world: &W,
        cells: &[Cell],
    ) -> Vec<MeshUpdate> {
        let side = usize::from(world.size());
        if side == 0 {
            return Vec::new();
        }
        let (mut lo, mut hi) = ((u16::MAX, u16::MAX), (0u16, 0u16));
        for cell in cells {
            if cell.x >= world.size() || cell.y >= world.size() {
                continue;
            }
            let h = world.height(*cell);
            self.heights.set_raw(cell.x, cell.y, h);
            if let Some(surface) = self.scene.terrain_surface.as_mut() {
                let at = usize::from(cell.y) * side + usize::from(cell.x);
                if let Some(slot) = surface.heights.get_mut(at) {
                    *slot = h;
                }
            }
            lo = (lo.0.min(cell.x), lo.1.min(cell.y));
            hi = (hi.0.max(cell.x), hi.1.max(cell.y));
        }
        if lo.0 == u16::MAX {
            return Vec::new();
        }
        let mut out = Vec::new();
        let terrain = self.scene.meshes.get_mut(self.terrain_mesh);
        let Some(mesh) = terrain.map(std::sync::Arc::make_mut) else {
            return out;
        };
        for y in lo.1..=hi.1 {
            for x in lo.0..=hi.0 {
                let at = usize::from(y) * side + usize::from(x);
                let h = world.height(Cell::new(x, y));
                if let Some(vertex) = mesh.vertices.get_mut(at) {
                    vertex.position[1] = crate::terrain::drawn_height(h);
                }
            }
        }
        let first = usize::from(lo.1) * side + usize::from(lo.0);
        let last = (usize::from(hi.1) * side + usize::from(hi.0) + 1).min(mesh.vertices.len());
        if let Some(rows) = mesh.vertices.get(first..last) {
            out.push(MeshUpdate::vertices(
                self.terrain_mesh,
                first,
                rows.to_vec(),
            ));
        }
        // A moved height changes the ground triangles that touch it: one cell around the
        // patched ones.
        let area = [
            (f32::from(lo.0) - 1.0) * CELL_SIZE,
            (f32::from(lo.1) - 1.0) * CELL_SIZE,
            (f32::from(hi.0) + 1.0) * CELL_SIZE,
            (f32::from(hi.1) + 1.0) * CELL_SIZE,
        ];
        let height = |x: f32, z: f32| crate::objects::terrain_height_at(world, x, z);
        for (&index, decal) in &self.scene.draped {
            let Some(mesh) = self
                .scene
                .meshes
                .get_mut(index)
                .map(std::sync::Arc::make_mut)
            else {
                continue;
            };
            if let Some((first, vertices)) = crate::objects::redrape(mesh, decal, area, &height) {
                out.push(MeshUpdate::vertices(index, first, vertices));
            }
        }
        out
    }
}

/// The transform that hides a node.
pub fn hidden_transform() -> Mat4 {
    Mat4::from_scale(0.0)
}

/// The drawn size of a figure from its **record scale** (`Figure::scale`, the record word at save
/// +515; the engine's runtime `+0x205`): the engine's `0x007DA4B0` clamp to [50, 200] percent and
/// 0.01 step, or `None` when the record carries none (0 - a bare script spawn), so the caller
/// falls back to its unit's library scale ([`Art::unit_scale`], the same creature-row `Scaling`
/// the record word was set from). The body mesh draws at this scale alone (FIG-STAT-T4 rule 6).
pub fn record_scale(percent: u16) -> Option<f32> {
    (percent != 0).then(|| f32::from(percent.clamp(50, 200)) / 100.0)
}

/// The height field of a world as a [`HeightGrid`], with the map's per-cell terrain tile ids
/// (the eye probe's smoothing skips "no tile" cells, CAM-01-05).
pub fn height_grid<T: TerrainView + ?Sized>(world: &T) -> HeightGrid {
    let side = world.size();
    let cells = usize::from(side) * usize::from(side);
    let mut heights = Vec::with_capacity(cells);
    let mut tiles = Vec::with_capacity(cells);
    for y in 0..side {
        for x in 0..side {
            let cell = Cell::new(x, y);
            heights.push(world.height(cell));
            // The tile id is a byte in the height grid; a tile off that range reads as none.
            tiles.push(u8::try_from(world.tile(cell)).unwrap_or(0));
        }
    }
    HeightGrid::new(side, heights).with_tiles(tiles)
}

const FIGURE_HALF_HEIGHT: f32 = 1.0;

/// A skinned figure's node transform: its feet on the ground (the mesh is already in place).
pub fn ground_transform(x: f32, y: f32, ground: f32) -> Mat4 {
    Mat4::from_translation(to_render(Vec3::new(x, y, ground)))
}

/// A figure marker standing at a world position (x, y in game space, `ground` the terrain height
/// there): the box sits on the ground.
pub fn figure_transform(x: f32, y: f32, ground: f32) -> Mat4 {
    Mat4::from_translation(to_render(Vec3::new(x, y, ground + FIGURE_HALF_HEIGHT)))
}

/// The world position of a figure drawn at `at` (in cells, from [`crate::figure_motion`]): the
/// world x, y and the ground there, the engine's triangle surface plus the walkable lift of the
/// object surfaces, blended over the four cells around the point.
pub fn drawn_position(grid: &HeightGrid, at: [f32; 2]) -> (f32, f32, f32) {
    let max = f32::from(grid.size().saturating_sub(1));
    let gx = if at[0].is_finite() {
        at[0].clamp(0.0, max)
    } else {
        0.0
    };
    let gy = if at[1].is_finite() {
        at[1].clamp(0.0, max)
    } else {
        0.0
    };
    let (x0, y0) = (gx.floor(), gy.floor());
    let (fx, fy) = (gx - x0, gy - y0);
    let lift = |dx: f32, dy: f32| {
        let (x, y) = ((x0 + dx).min(max) as u16, (y0 + dy).min(max) as u16);
        f32::from(grid.lift_raw(x, y))
    };
    let top = lift(0.0, 0.0) * (1.0 - fx) + lift(1.0, 0.0) * fx;
    let bottom = lift(0.0, 1.0) * (1.0 - fx) + lift(1.0, 1.0) * fx;
    let raw = grid.surface_raw(gx, gy) + top * (1.0 - fy) + bottom * fy;
    (gx * CELL_SIZE, gy * CELL_SIZE, raw * HEIGHT_UNIT)
}

/// A figure's interpolated position: `from` and `to` are cells, `t` in `[0, 1]` the progress
/// between them. Returns the world x, y and the ground height there.
pub fn interpolated_position(grid: &HeightGrid, from: Cell, to: Cell, t: f32) -> (f32, f32, f32) {
    let t = if t.is_finite() {
        t.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let lerp = |a: u16, b: u16| (f32::from(a) + (f32::from(b) - f32::from(a)) * t) * CELL_SIZE;
    let (x, y) = (lerp(from.x, to.x), lerp(from.y, to.y));
    // The ground is the engine's triangle surface under the figure; an object's walkable surface
    // lifts it (the lift interpolates between the two cells).
    let cell = |a: u16, b: u16| f32::from(a) + (f32::from(b) - f32::from(a)) * t;
    let lift = |c: Cell| f32::from(grid.lift_raw(c.x, c.y));
    let raw = grid.surface_raw(cell(from.x, to.x), cell(from.y, to.y))
        + lift(from)
        + (lift(to) - lift(from)) * t;
    let z = raw * HEIGHT_UNIT;
    (x, y, z)
}

fn hsv(h: f32, s: f32, v: f32) -> [f32; 4] {
    let h6 = h.fract() * 6.0;
    let c = v * s;
    let x = c * (1.0 - (h6 % 2.0 - 1.0).abs());
    let (r, g, b) = match h6 as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    [r + m, g + m, b + m, 1.0]
}

/// The flat colour a tile id shades with (a placeholder for its texture).
pub fn tile_colour(key: usize) -> [f32; 4] {
    if key == WATER_KEY {
        return [0.05, 0.15, 0.35, 1.0];
    }
    hsv((key as f32 * 0.618_034).fract(), 0.55, 0.42)
}

pub fn owner_colour(owner: u16) -> [f32; 4] {
    const PALETTE: [[f32; 4]; 8] = [
        [0.75, 0.75, 0.75, 1.0],
        [0.2, 0.45, 0.9, 1.0],
        [0.85, 0.2, 0.2, 1.0],
        [0.2, 0.7, 0.3, 1.0],
        [0.85, 0.55, 0.15, 1.0],
        [0.6, 0.25, 0.75, 1.0],
        [0.15, 0.7, 0.7, 1.0],
        [0.5, 0.35, 0.2, 1.0],
    ];
    PALETTE
        .get(usize::from(owner) % PALETTE.len())
        .copied()
        .unwrap_or([0.75, 0.75, 0.75, 1.0])
}

const HIGHLIGHT_COLOUR: [f32; 4] = [1.0, 0.9, 0.1, 1.0];

/// A box 0.9 wide and 2.0 tall, centred on the origin (renderer space, y up).
fn marker_mesh(name: &str) -> Mesh {
    let mut mesh = Mesh::unit_cube(name);
    for v in &mut mesh.vertices {
        v.position[0] *= 0.9;
        v.position[1] *= 2.0 * FIGURE_HALF_HEIGHT;
        v.position[2] *= 0.9;
    }
    mesh
}

/// The texture bytes a scene build may hold before it drops the oldest textures' pixels
/// (`OPENFORCE_LOAD_TEXTURE_MIB`; `None` when unset or `0`: every texture is kept, as before).
pub fn texture_budget_from_env() -> Option<usize> {
    std::env::var("OPENFORCE_LOAD_TEXTURE_MIB")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|mib| *mib > 0)
        .map(|mib| mib.saturating_mul(1 << 20))
}

/// Cells of terrain one texture repeat covers (ours: the engine's value is not established).
pub const TEXTURE_CELLS: f32 = 3.0;
/// Cells one repeat of a ground's second stage (`...D` map) covers when the material blocks
/// cannot be read: the shipped blocks' own value (MAP-01-T2, "the ground's texture period").
pub const DETAIL_REPEAT_CELLS: f32 = 4.0;
/// Cells one repeat of a ground's base map covers when the blocks cannot be read (the shipped
/// base blocks' `TilingU`).
pub const BASE_REPEAT_CELLS: f32 = 16.0;

/// The ground's texture periods from its material block (MAP-01-T2, round 48): the engine reads
/// a block's `TilingU` (and its second stage's tiling) as the **cells one texture repeat
/// covers** - the terrain texturer stores `1 / (tiling * 1.4)` per slot (0x008A34F0) and the
/// overlay's vertex shaders multiply the vertex's world position (`cell * 1.4`, 0x008A6240) by
/// it, so the texture coordinate is `cell / tiling`. A base block (`TilingU` 16, its `...D`
/// stage 4) repeats its base map every 16 cells and its `...D` map every 4.
///
/// Returns `(repeat_cells, base_repeats)`: the `...D` period in cells, and how many base-map
/// repeats one `...D` repeat spans (`d / base`, 0.25 for the shipped blocks).
pub fn ground_periods(base_tiling: f32, d_tiling: f32) -> (f32, f32) {
    let usable = |t: f32| t.is_finite() && t > 0.0;
    let (base, d) = if usable(base_tiling) && usable(d_tiling) {
        (base_tiling, d_tiling)
    } else {
        (BASE_REPEAT_CELLS, DETAIL_REPEAT_CELLS)
    };
    (d, d / base)
}

/// The ground rows of `mesh/landscape_island_textures.msb` (MAP-01-T2): block `n` is ground `n`;
/// its texture is the base map and its second texture the `...D` map, each drawn from
/// `texture/<name>.dds` ([`Art::ground_file`]; 0x008A34F0 loads every slot's two names through the
/// texture manager, and the two overlay passes draw them).
struct GroundRows {
    rows: BTreeMap<u8, (String, Option<String>)>,
    /// Cells one `...D` repeat covers ([`ground_periods`]).
    repeat_cells: f32,
    /// Base-map repeats per `...D` repeat ([`ground_periods`]: 4 / 16).
    base_repeats: f32,
    /// Per block, its flat colour `[r, g, b]`: the `D3DCOLOR` at block byte 0xA2 (B, G, R; the
    /// engine keeps it at the row's +0xDC, copies it per slot through 0x008A34F0 / 0x008A3290
    /// and the edge pass 0x009414D0 mixes it in as the texture factor, MAP-01-T2).
    colours: BTreeMap<u8, [u8; 3]>,
    /// The tier every ground is read from (RENDER-01-T1, O5-33): the HD copies only when the HD
    /// folder holds one for every ground texture the install ships, else the shipped files for
    /// all of them. A replaced file is drawn in both tiers.
    hd: bool,
    /// The shipped ground textures the HD folder has no copy of (empty when HD is off).
    hd_missing: Vec<String>,
}

/// Whether every texel of a ground's picture is the same, or none is drawn at all (alpha 0).
fn looks_blank(texture: &crate::scene::TextureData) -> bool {
    texture.texels().is_ok_and(|texels| {
        let four = texels.as_chunks::<4>().0;
        let first = four.first();
        four.iter().all(|t| Some(t) == first) || four.iter().all(|t| t[3] == 0)
    })
}

/// Whether the terrain takes its grounds from the HD folder (RENDER-01-T1, O5-33): only when
/// every shipped ground texture (`shipped(path)`: its `.dds` or one of its levels) has an HD copy
/// of one of those files (`has_hd(file)`). One gap puts the whole terrain on the shipped tier; the
/// gaps are returned for the log. Names the install does not ship are ignored. A ground whose
/// shipped picture is one colour or wholly clear (`blank(name)`) looks the same in both tiers,
/// so it opens no gap: the shipped `landscape_island_transparency` is such a one, and a ready-made
/// set has no copy of it.
fn ground_tier<'n>(
    names: impl IntoIterator<Item = &'n str>,
    shipped: impl Fn(&str) -> bool,
    has_hd: impl Fn(&str) -> bool,
    blank: impl Fn(&str) -> bool,
) -> (bool, Vec<String>) {
    let mut missing: Vec<String> = Vec::new();
    let mut any = false;
    let mut seen = BTreeSet::new();
    for name in names {
        let lower = name.to_ascii_lowercase();
        if !seen.insert(lower.clone()) {
            continue;
        }
        let levels: Vec<String> = (1..=12)
            .map(|level| format!("{lower}_l{level}.tga"))
            .filter(|file| shipped(&format!("texture/terrain/{file}")))
            .chain(
                std::iter::once(format!("{lower}.dds"))
                    .filter(|file| shipped(&format!("texture/{file}"))),
            )
            .collect();
        if levels.is_empty() {
            continue;
        }
        any = true;
        if !levels.iter().any(|file| has_hd(file)) && !blank(&lower) {
            missing.push(lower);
        }
    }
    (any && missing.is_empty(), missing)
}

impl GroundRows {
    fn load(art: &Art) -> Self {
        let mut rows = BTreeMap::new();
        let mut colours = BTreeMap::new();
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
                if let Some([b, g, r]) = block
                    .material_raw
                    .get(BLOCK_COLOUR_AT..BLOCK_COLOUR_AT + 3)
                    .and_then(|c| <[u8; 3]>::try_from(c).ok())
                {
                    colours.insert(n, [r, g, b]);
                }
            }
        }
        // The `...D` period is the `...D` block's own `TilingU` (the edge slots draw that block
        // alone), which the shipped base blocks repeat as their second stage's tiling.
        let (repeat_cells, base_repeats) = rows
            .values()
            .find_map(|(base, second)| {
                let b = tiling.get(&base.to_ascii_lowercase())?;
                let d = tiling.get(&second.as_ref()?.to_ascii_lowercase())?;
                Some(ground_periods(*b, *d))
            })
            .unwrap_or_else(|| ground_periods(BASE_REPEAT_CELLS, DETAIL_REPEAT_CELLS));
        let (hd, hd_missing) = if art.has_hd_texture_setting() {
            ground_tier(
                rows.values()
                    .flat_map(|(base, second)| std::iter::once(base).chain(second.as_ref()))
                    .map(String::as_str),
                |path| art.exists(path),
                |file| art.has_hd_texture(file),
                |name| {
                    art.ground_file(name, false)
                        .is_some_and(|g| looks_blank(&g.data))
                },
            )
        } else {
            (false, Vec::new())
        };
        Self {
            rows,
            repeat_cells,
            base_repeats,
            colours,
            hd,
            hd_missing,
        }
    }

    /// The flat colour of ground `n`'s `...D` block (row `n + 0x77`), the edge pass's texture
    /// factor; white when the block has none.
    fn d_colour(&self, n: u8) -> [u8; 3] {
        n.checked_add(0x77)
            .and_then(|row| self.colours.get(&row))
            .copied()
            .unwrap_or([255; 3])
    }

    /// The name of ground `n` (its base texture's), lowercased by the climate's caller.
    fn name(&self, n: u8) -> Option<&str> {
        self.rows.get(&n).map(|(name, _)| name.as_str())
    }

    /// The stem a ground's generated normal map is written under (ours, `RENDER-01-83`): the picture's
    /// file stem with a trailing chart level (`_l8`) dropped and no path or extension - the HD ground
    /// copy is the chart level, while the map was named for the ground the renderer asks for
    /// (`sf_convert::normal::output_stem`, `RENDER-01-90`).
    fn normal_stem(name: &str) -> String {
        let stem = sf_assets::curated_textures::texture_stem(name);
        match stem.rsplit_once("_l") {
            Some((base, level))
                if !level.is_empty() && level.chars().all(|c| c.is_ascii_digit()) =>
            {
                base.to_string()
            }
            _ => stem,
        }
    }

    /// The picture of a ground texture by its material name.
    fn picture(&self, art: &Art, name: &str) -> Option<GroundPicture> {
        art.ground_file(name, self.hd).map(GroundPicture::of)
    }

    /// The log line of the tier choice: which tier, and the grounds without an HD copy.
    fn tier_note(&self) -> String {
        if self.hd {
            "ground tier: HD (every ground has an HD copy)".to_string()
        } else if self.hd_missing.is_empty() {
            "ground tier: shipped".to_string()
        } else {
            format!(
                "ground tier: shipped - HD textures are on but {} ground(s) have no HD copy, so no \
                 ground is drawn HD (O5-33; run tools/upscale): {}",
                self.hd_missing.len(),
                self.hd_missing.join(", ")
            )
        }
    }

    /// Ground `n`'s base map (without a row: the `texture/` file of that number) and second
    /// stage.
    fn images(&self, art: &Art, n: u8) -> [Option<GroundPicture>; 2] {
        let (base, second) = match self.rows.get(&n) {
            Some((base, second)) => (
                self.picture(art, base),
                second.as_deref().and_then(|s| self.picture(art, s)),
            ),
            None => (None, None),
        };
        let base = base.or_else(|| {
            let path = art.landscape_texture(u16::from(n))?;
            let stem = path.rsplit('/').next()?;
            self.picture(art, stem.strip_suffix(".dds").unwrap_or(stem))
        });
        [base, second]
    }

    /// Ground `n`'s `...D` map (the `D`-variant rows, block `n + 0x77`): the picture an edge
    /// cell draws (round 47, MAP-01-T2). Its second stage repeats itself, so the shader's
    /// single-scale `D` branch sees one texture at one repeat.
    fn d_image(&self, art: &Art, n: u8) -> Option<GroundPicture> {
        let (d, _) = self.rows.get(&n.checked_add(0x77)?)?;
        self.picture(art, d)
    }
}

/// One of a ground's two pictures, at its own size: a file's own blocks with their chain, or
/// decoded texels. The renderer's arrays take every size and block form ([`crate::ground_array`]).
#[derive(Clone)]
struct GroundPicture {
    data: TextureData,
    /// [`crate::art::GroundFile::mirrored`].
    mirrored: bool,
}

impl GroundPicture {
    /// The picture as the arrays take it: a file whose sides are not one power of two (no shipped
    /// or HRT ground) is resampled to the next one. The size itself is the file's own - the
    /// original loads a ground at its own size with its own mips and v1.66 bounds none
    /// (MAP-01-22) - and only the device bounds the array (`crate::ground_array::Stage::plan`,
    /// ASSETS-02-R28-hdload30-2): a layer larger than the device's largest texture is written at
    /// the level that fits, never resampled here.
    fn of(file: crate::art::GroundFile) -> GroundPicture {
        let crate::art::GroundFile { data, mirrored } = file;
        let side = (data.width.max(data.height) as usize)
            .next_power_of_two()
            .max(4);
        let at_own_size = data.width as usize == side && data.height as usize == side;
        let image = if at_own_size {
            None
        } else {
            data.texels().ok().and_then(|texels| {
                let (width, height) = (data.width as usize, data.height as usize);
                let rgba8 = texels.into_owned();
                (rgba8.len() == width * height * 4).then_some(GroundImage {
                    width,
                    height,
                    rgba8,
                })
            })
        };
        let Some(image) = image else {
            return GroundPicture { data, mirrored };
        };
        GroundPicture {
            data: TextureData {
                name: data.name,
                width: side as u32,
                height: side as u32,
                pixels: crate::scene::TexturePixels::rgba(resample_square(&image, side)),
                verdicts: None,
            },
            mirrored,
        }
    }

    /// The same picture without its texels: a later layer of the same file, which the renderer
    /// draws from the first one's array slice.
    fn alias(&self) -> TextureData {
        TextureData {
            name: self.data.name.clone(),
            width: self.data.width,
            height: self.data.height,
            pixels: crate::scene::TexturePixels::rgba(Vec::new()),
            verdicts: None,
        }
    }
}

/// What the last live terrain drew its grounds from, one line per layer.
static GROUND_FILES: std::sync::Mutex<Vec<GroundFileNote>> = std::sync::Mutex::new(Vec::new());

/// One layer of the live terrain: the ground and the files of its two stages (the probe
/// `render.ground.files`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroundFileNote {
    pub ground: String,
    /// `file side format` of the base map and of the second stage.
    pub base: String,
    pub detail: String,
}

/// The last live terrain's ground files ([`GroundFileNote`]).
pub fn ground_files() -> Vec<GroundFileNote> {
    GROUND_FILES.lock().map(|f| f.clone()).unwrap_or_default()
}

/// One class of the textures a scene build uploaded: how many, the largest side, the bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextureClassNote {
    pub class: &'static str,
    pub files: usize,
    pub max_side: u32,
    pub bytes: u64,
}

/// The textures the last scene build holds, per class, and the environment's own art (the probe
/// `render.textures`; lane hdload30). The ground's array is its separate note (`render.ground`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextureClasses {
    pub classes: Vec<TextureClassNote>,
    /// `name side` of the scene environment's art: the water normals, the cloud layers, the sky
    /// dome and star, the classic sky's atlas, the glare and the lake bump frames.
    pub environment: Vec<String>,
    /// How many of the scene's textures the HD folder serves (0 with HD textures off).
    pub from_hd: usize,
    /// How many of the scene's materials carry a normal map.
    pub normal_mapped: usize,
}

static TEXTURE_CLASSES: std::sync::Mutex<Option<TextureClasses>> = std::sync::Mutex::new(None);

/// The last scene build's textures per class and its environment's art ([`TextureClasses`]).
pub fn texture_classes() -> TextureClasses {
    TEXTURE_CLASSES
        .lock()
        .ok()
        .and_then(|c| c.clone())
        .unwrap_or_default()
}

/// The class of a texture stem, as the HD packs group them (the log line and the probe share it).
fn texture_class(stem: &str) -> &'static str {
    let s = stem.to_ascii_lowercase();
    for (prefix, class) in [
        ("landscape_island", "ground"),
        ("landscape_", "landscape"),
        ("building_", "building"),
        ("figure_", "figure"),
        ("equipment_", "equipment"),
        ("armor_", "equipment"),
        ("hero_", "equipment"),
        ("worlditem_", "worlditem"),
        ("nature_", "nature"),
        ("effect_", "effect"),
        ("sky_", "sky"),
        ("wm_", "water"),
    ] {
        if s.starts_with(prefix) {
            return class;
        }
    }
    "other"
}

/// Where a material block keeps its flat colour (a `D3DCOLOR`, B G R then 0; the bytes the
/// `.msb` reader calls uninitialised are this field in `landscape_island_textures.msb`).
const BLOCK_COLOUR_AT: usize = 0xA2;

/// The art a live scene can use.
pub struct LiveArt<'a> {
    pub art: &'a Art,
    /// Chunk `0x4`'s 63 bytes: texture slot (`0..=31`, then the `32..=62` variants) -> landscape
    /// texture number (MAP-01-T2).
    pub tile_numbers: Vec<u8>,
    /// The hero's head and sex from the creation screen (the avatar is unit 0).
    pub hero: HeroLook,
    /// What the map places at load: world objects, special objects and buildings (RENDER-01-01).
    pub placements: Vec<Placement>,
    /// The install's object and building libraries.
    pub library: ObjectLibrary,
    /// The map's water sources (chunk `0x28`, RENDER-01-04).
    pub water_sources: Vec<sf_map::RegionSeed>,
    /// The map's own weather roulette (RENDER-03-14, the shipped `0x2C` weights; empty when
    /// the map carries none).
    pub weather_slots: Vec<u8>,
}

impl<'a> LiveArt<'a> {
    /// The map objects the world holds now (the app's `render_placements`) in place of the
    /// map's own list, with the map's scattered ground foliage added: the scatter is not a
    /// world object, so a caller that replaces the placements would otherwise drop every bush,
    /// fern, flower and mushroom (RENDER-05-I6).
    #[must_use]
    pub fn with_world_placements(
        mut self,
        placements: Vec<Placement>,
        doc: &sf_map::MapDocument,
    ) -> Self {
        self.placements = placements;
        self.placements.extend(scatter_placements(doc));
        self
    }

    /// The same art with the hero drawn with the creation screen's head and sex.
    #[must_use]
    pub fn with_hero(mut self, hero: HeroLook) -> Self {
        self.hero = hero;
        self
    }

    pub fn from_map(art: &'a Art, doc: &sf_map::MapDocument) -> Self {
        let tile_numbers = doc
            .chunks_with(4)
            .into_iter()
            .next()
            .map(|c| c.payload.iter().take(63).copied().collect())
            .unwrap_or_default();
        // The map's own weather roulette (RENDER-03-14, the shipped `0x2C`): the weights the
        // engine's atmosphere rolls; the machine consumes them.
        let weather_slots = doc
            .views
            .byte_list
            .as_ref()
            .map(|list| list.values.clone())
            .unwrap_or_default();
        // The map's own objects and buildings, then its scattered ground foliage (the `0x1F`/`0x20`
        // scatter pair, RENDER-05-B3): the engine's generator ignores what the map placed.
        let mut placements = map_placements(doc);
        placements.extend(scatter_placements(doc));
        Self {
            art,
            tile_numbers,
            hero: HeroLook::default(),
            placements,
            library: ObjectLibrary::load(art),
            water_sources: doc.views.region_seeds.clone(),
            weather_slots,
        }
    }
}

/// A figure mesh's new vertices for this frame.
#[derive(Clone, Debug)]
pub struct MeshUpdate {
    pub mesh: usize,
    /// The vertex the slice starts at (`0` for a whole-mesh pose).
    pub first: usize,
    pub vertices: Vec<Vertex>,
    /// A pose the GPU skins instead ([`crate::skinning`]; `vertices` is then empty).
    pub skin: Option<crate::skinning::SkinPose>,
    /// faceF1-r41: a face command for the figure (`face_morph.rs`); the mesh's vertices are
    /// not touched.
    pub face: Option<crate::face_morph::FaceUpdate>,
}

impl MeshUpdate {
    /// New vertices from `first` on.
    pub fn vertices(mesh: usize, first: usize, vertices: Vec<Vertex>) -> MeshUpdate {
        MeshUpdate {
            mesh,
            first,
            vertices,
            skin: None,
            face: None,
        }
    }

    /// A face command: morph and paint the figure's face, or put the shipped one back.
    pub fn face(mesh: usize, face: crate::face_morph::FaceUpdate) -> MeshUpdate {
        MeshUpdate {
            mesh,
            first: 0,
            vertices: Vec::new(),
            skin: None,
            face: Some(face),
        }
    }

    /// A pose for the GPU to skin.
    pub fn skinned(mesh: usize, pose: crate::skinning::SkinPose) -> MeshUpdate {
        MeshUpdate {
            mesh,
            first: 0,
            vertices: Vec::new(),
            skin: Some(pose),
            face: None,
        }
    }

    /// The vertices this update writes (the CPU-skinned pose's, for a GPU pose).
    pub fn cpu_vertices(&self) -> std::borrow::Cow<'_, [Vertex]> {
        match &self.skin {
            Some(pose) => std::borrow::Cow::Owned(pose.cpu_vertices()),
            None => std::borrow::Cow::Borrowed(&self.vertices),
        }
    }
}

/// The texture slot of a tile-table entry (MAP-01-05): byte 0 when it is a base slot `1..=31`,
/// else the entry's base tile (byte 7) when that is one (an edge variant's slots `32..=62` are
/// the same ground as its base), else `None` (tiles without a texture).
pub fn tile_texture_slot(entry: &[u8; 14]) -> Option<u8> {
    let own = entry[0];
    if (1..=31).contains(&own) {
        return Some(own);
    }
    let base = entry[7];
    (1..=31).contains(&base).then_some(base)
}

/// Terrain without art: one flat-coloured submesh per tile id (water cells blue).
fn flat_terrain(world: &World, mut terrain: Mesh) -> (Mesh, Vec<Material>, Vec<TextureData>) {
    let side = world.grid.size();
    let quads = usize::from(side).saturating_sub(1);
    let mut buckets: BTreeMap<usize, Vec<u32>> = BTreeMap::new();
    for y in 0..quads {
        for x in 0..quads {
            let first = (y * quads + x) * 6;
            let Some(six) = terrain.indices.get(first..first + 6) else {
                continue;
            };
            let cell = Cell::new(x as u16, y as u16);
            let key = if world.grid.flags(cell) & cell_flags::WATER != 0 {
                WATER_KEY
            } else {
                usize::from(world.grid.cell(cell).map_or(0, |c| c.tile))
            };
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
        let name = if *key == WATER_KEY {
            "water".to_string()
        } else {
            format!("tile {key}")
        };
        materials.push(Material::flat(Some(name), tile_colour(*key)));
        indices.extend_from_slice(bucket);
    }
    terrain.indices = indices;
    terrain.submeshes = submeshes;
    (terrain, materials, Vec::new())
}

/// What the terrain's surface is built from: the art and the map's texture-slot table (chunk
/// `0x4`). A live Texture quality switch rebuilds the surface from these alone
/// ([`LiveScene::retier_textures`]), without the map document.
struct GroundArt<'a> {
    art: &'a Art,
    tile_numbers: &'a [u8],
}

/// The terrain's flat grid mesh of `world`'s height field (cell uvs), before any quad is left
/// out: what [`surface_terrain`] takes as its base.
fn terrain_base(grid: &sf_game::MapGrid) -> R<Mesh> {
    let side = grid.size();
    let raw: Vec<u16> = (0..usize::from(side) * usize::from(side))
        .map(|i| {
            let (x, y) = (i % usize::from(side), i / usize::from(side));
            grid.height(Cell::new(x as u16, y as u16))
        })
        .collect();
    let mut terrain = terrain_mesh_from_height_field(side, &raw, TerrainScale::ENGINE)?;
    for (i, v) in terrain.vertices.iter_mut().enumerate() {
        let (x, y) = (i % usize::from(side), i / usize::from(side));
        v.uv = [x as f32 / TEXTURE_CELLS, y as f32 / TEXTURE_CELLS];
    }
    Ok(terrain)
}

/// Terrain with the install's textures (MAP-01-T2): one mesh of every ground quad, and the
/// [`TerrainSurface`] the terrain pipeline blends per pixel: each ground at its full resolution,
/// each cell's mix, the four nearest cell centres smoothstepped.
fn surface_terrain(
    cells: &sf_game::MapGrid,
    base: Mesh,
    art: &GroundArt<'_>,
) -> (
    Mesh,
    TerrainSurface,
    crate::weather::Climate,
    crate::tile_climate::TileClimate,
    crate::ground_marks::SoilMap,
    String,
) {
    let side = usize::from(cells.size());
    let quads = side.saturating_sub(1);
    // The mix of every tile id, once.
    let mixes: Vec<Vec<(Ground, f32)>> = (0..=255u8)
        .map(|t| tile_mix(t, &cells.tile(t).bytes, art.tile_numbers))
        .collect();
    // The ground an **edge tile** (224+) replaces: the tile table's byte 7 names the base tile
    // whose ground the `...D` overlay is cut against (MAP-01-T2's fallback rule; the shader
    // shows it where the strip is clear). `None` for a non-edge tile.
    let under_of_tile: Vec<Option<Ground>> = (0..=255u8)
        .map(|t| {
            (t >= 224)
                .then(|| {
                    let base = cells.tile(t).bytes[7];
                    mixes
                        .get(usize::from(base))
                        .and_then(|m| m.first())
                        .map(|(g, _)| *g)
                })
                .flatten()
        })
        .collect();
    let tiles: Vec<u8> = (0..side * side)
        .map(|i| {
            let cell = Cell::new((i % side) as u16, (i / side) as u16);
            cells.cell(cell).map_or(0, |c| c.tile)
        })
        .collect();
    // Untextured cells (tile 0, outside the playable ground) borrow the nearest textured tile for
    // up to `FILL_PASSES` cells, so the ground at the border does not blend towards a flat colour.
    let filled = fill_empty_tiles(&tiles, side);
    // A lake's bed keeps its own ground: the water drawn over it refracts it (RENDER-01-15);
    // only a flooded cell without a textured tile takes the flat water colour.
    let mix_for = |grid: &[u8], x: usize, y: usize| -> Vec<(Ground, f32)> {
        let cell = Cell::new(x as u16, y as u16);
        let tile = grid.get(y * side + x).copied().unwrap_or(0);
        let mix = mixes.get(usize::from(tile)).cloned().unwrap_or_default();
        let textured = mix
            .iter()
            .any(|(g, _)| matches!(g, Ground::Landscape(_) | Ground::LandscapeD(_)));
        if cells.flags(cell) & cell_flags::WATER != 0 && !textured {
            return vec![(Ground::Water, 1.0)];
        }
        mix
    };
    // The grounds the map uses, in `Ground` order, and their two images at full resolution.
    let rows = GroundRows::load(art.art);
    let grounds_name = |g: &Ground| -> String {
        match g {
            Ground::Landscape(n) | Ground::LandscapeD(n) => match rows.name(*n) {
                Some(name) => name.to_ascii_lowercase(),
                None => format!("ground {n}"),
            },
            Ground::Flat(n) => format!("flat {n}"),
            other => format!("{other:?}"),
        }
    };
    // The palette share of each ground over the map's textured cells (RENDER-03-09's
    // classifier reads this): every textured cell's weights add into its grounds' shares.
    let mut shares: BTreeMap<String, f32> = BTreeMap::new();
    let mut snowy_share = 0.0_f32;
    let mut textured_cells = 0.0_f32;
    let mut grounds: BTreeMap<Ground, [Option<GroundPicture>; 2]> = BTreeMap::new();
    // The ground images are read and decoded ahead, in parallel (PERF-01-LOAD-61): the loop below
    // met each ground once and decoded it there, one after another (63 grounds, ~7 s). The images
    // are the same; only who decodes them and when changed.
    if std::env::var_os("OPENFORCE_NO_GROUND_AHEAD").is_none() {
        let mut wanted: BTreeSet<Ground> = BTreeSet::new();
        for i in 0..side * side {
            let mix = mix_for(&filled, i % side, i / side);
            let has_ground = mix.iter().any(|(g, _)| {
                matches!(
                    g,
                    Ground::Landscape(_) | Ground::LandscapeD(_) | Ground::Flat(_)
                )
            });
            if !has_ground || mix.is_empty() {
                continue;
            }
            if let Some(u) = filled
                .get(i)
                .copied()
                .and_then(|t| under_of_tile.get(usize::from(t)).copied().flatten())
            {
                if matches!(u, Ground::Landscape(_) | Ground::LandscapeD(_)) {
                    wanted.insert(u);
                }
            }
            for (g, _) in mix {
                if matches!(g, Ground::Landscape(_) | Ground::LandscapeD(_)) {
                    wanted.insert(g);
                }
            }
        }
        let wanted: Vec<Ground> = wanted.into_iter().collect();
        let threads = scene_build_threads().min(wanted.len()).max(1);
        let next = std::sync::atomic::AtomicUsize::new(0);
        let loaded: Vec<(Ground, [Option<GroundPicture>; 2])> = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..threads)
                .map(|_| {
                    let reader = art.art.clone();
                    let (rows, wanted, next) = (&rows, &wanted, &next);
                    scope.spawn(move || {
                        let mut out = Vec::new();
                        loop {
                            let at = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            let Some(&g) = wanted.get(at) else {
                                break;
                            };
                            let images = match g {
                                Ground::LandscapeD(n) => {
                                    let img = rows.d_image(&reader, n);
                                    [img.clone(), img]
                                }
                                Ground::Landscape(n) => rows.images(&reader, n),
                                _ => [None, None],
                            };
                            out.push((g, images));
                        }
                        out
                    })
                })
                .collect();
            workers
                .into_iter()
                .flat_map(|w| w.join().unwrap_or_default())
                .collect()
        });
        grounds.extend(loaded);
    }
    for i in 0..side * side {
        let x = i % side;
        let y = i / side;
        let mix = mix_for(&filled, x, y);
        let has_ground = mix.iter().any(|(g, _)| {
            matches!(
                g,
                Ground::Landscape(_) | Ground::LandscapeD(_) | Ground::Flat(_)
            )
        });
        if has_ground {
            textured_cells += 1.0;
        }
        for (g, w) in mix {
            if !has_ground {
                continue;
            }
            // The under ground of an edge tile registers even when only edge cells use it
            // (the shader shows it where the strip cuts the cell's `...D` picture).
            if let Some(u) = filled
                .get(i)
                .copied()
                .and_then(|t| under_of_tile.get(usize::from(t)).copied().flatten())
            {
                if matches!(u, Ground::Landscape(_) | Ground::LandscapeD(_)) {
                    grounds.entry(u).or_insert_with(|| match u {
                        Ground::LandscapeD(n) => {
                            let img = rows.d_image(art.art, n);
                            [img.clone(), img]
                        }
                        Ground::Landscape(n) => rows.images(art.art, n),
                        _ => [None, None],
                    });
                }
            }
            let name = grounds_name(&g);
            *shares.entry(name.clone()).or_insert(0.0) += w;
            if crate::weather::Climate::snowy_name(&name) {
                snowy_share += w;
            }
            match g {
                Ground::Landscape(_) | Ground::LandscapeD(_) => {
                    grounds.entry(g).or_insert_with(|| match g {
                        // A `D`-variant layer's picture is the `...D` map alone (round 47): it
                        // is both stages, so the shader's single-scale branch draws it.
                        Ground::LandscapeD(n) => {
                            let img = rows.d_image(art.art, n);
                            [img.clone(), img]
                        }
                        Ground::Landscape(n) => rows.images(art.art, n),
                        _ => [None, None],
                    });
                }
                _ => {
                    grounds.entry(g).or_insert([None, None]);
                }
            }
        }
    }
    let share_list: Vec<(String, f32)> = shares
        .iter()
        .map(|(name, sum)| (name.clone(), *sum / textured_cells.max(1.0)))
        .collect();
    let climate = crate::weather::Climate::from_grounds(
        &share_list
            .iter()
            .map(|(n, s)| (n.as_str(), *s))
            .collect::<Vec<_>>(),
        snowy_share / textured_cells.max(1.0),
    );
    let mut palette: Vec<String> = share_list
        .iter()
        .map(|(name, share)| format!("{name} {:.2}", share))
        .collect();
    palette.sort();
    let note = format!(
        "climate: {:?}, snow cover {:.4}, the grounds: {}",
        climate.class,
        snowy_share / textured_cells.max(1.0),
        palette.join(", ")
    );
    // The map's climate from its tile data (RENDER-09-06, ours): the share of the cells whose
    // ground is lava or snow, over the whole map and per region, never from a single cell.
    let cell_classes =
        crate::tile_climate::cell_classes_of(&tiles, side, &mixes, |g| grounds_name(&g));
    let tile_climate = crate::tile_climate::TileClimate::from_cells(&cell_classes, side);
    let soils = crate::ground_marks::SoilMap::build(&tiles, side, &mixes);
    let tile_note = tile_climate.note(&tile_climate.regions(&cell_classes, side));
    let mut layer_of: BTreeMap<Ground, usize> = BTreeMap::new();
    let mut layers: Vec<TextureData> = Vec::with_capacity(grounds.len());
    let mut detail_layers: Vec<TextureData> = Vec::with_capacity(grounds.len());
    // The generated normal maps of the second stages (`RENDER-01-83`, ours): one per layer,
    // parallel to `detail_layers` and keyed on the same `...D` picture; a ground whose map does
    // not exist (a painted or flat picture, or no HD tier) takes a neutral slice, so the shader's
    // ratio is exactly 1 there.
    let mut normal_layers: Vec<TextureData> = Vec::with_capacity(grounds.len());
    let mut normal_maps_found = 0usize;
    // Which normal slice each second-stage picture took: a file two layers draw is one slice.
    let mut normal_name_of: BTreeMap<String, String> = BTreeMap::new();
    // Which layers have no second stage of their own (their second layer repeats the base's
    // texels): the renderer binds one array to both (PERF-01-RAM).
    let mut shared: Vec<bool> = Vec::with_capacity(grounds.len());
    let mut d_variants = 0usize;
    // A file drawn by several layers (a ground's second stage and its edge variant are the same
    // `...D` map) is held once: the later layers are its aliases.
    let mut held: BTreeSet<String> = BTreeSet::new();
    let mut notes: Vec<GroundFileNote> = Vec::with_capacity(grounds.len());
    let mut mirrored: Vec<[bool; 2]> = Vec::with_capacity(grounds.len());
    for (g, [base, second]) in grounds {
        let d_variant = matches!(g, Ground::LandscapeD(_));
        if d_variant {
            d_variants += 1;
        }
        let base = base.unwrap_or_else(|| flat_picture(g));
        // A ground without a second stage mixes its base with itself.
        shared.push(second.is_none());
        let second = second.unwrap_or_else(|| base.clone());
        notes.push(GroundFileNote {
            ground: format!("{g:?}"),
            base: if d_variant {
                String::new()
            } else {
                picture_note(&base.data)
            },
            detail: picture_note(&second.data),
        });
        mirrored.push([base.mirrored, second.mirrored]);
        layer_of.insert(g, layers.len());
        // An edge variant draws its second stage alone, so its base layer needs no texels (the
        // first layer keeps them: an array has at least one).
        let base_layer = if d_variant && !layers.is_empty() {
            base.alias()
        } else {
            base.data
        };
        layers.push(base_layer);
        let second_name = second.data.name.clone();
        let first = held.insert(second_name.clone());
        detail_layers.push(if first { second.data } else { second.alias() });
        // The map is generated from the `...D` picture's luminance and sits beside it as
        // `<stem>_n.ktx2` (RENDER-01-90); the HD tier holds it, so the term needs the
        // HD setting on by construction (a shipped-only install has no generated map at all). A
        // file two layers draw (`first` false) is one slice here too, as in the colour arrays.
        let normal_layer = match normal_name_of.get(&second_name) {
            Some(name) => crate::scene::TextureData {
                name: name.clone(),
                width: 4,
                height: 4,
                pixels: crate::scene::TexturePixels::rgba(Vec::new()),
                verdicts: None,
            },
            None => {
                let loaded = if crate::devtweak::normal_maps_on() {
                    art.art
                        .normal_texture_blocks(&GroundRows::normal_stem(&second_name))
                } else {
                    None
                };
                let layer = match loaded {
                    Some(map) => {
                        normal_maps_found += 1;
                        map
                    }
                    None => crate::ground_array::neutral_normal(format!(
                        "{}_n_neutral",
                        GroundRows::normal_stem(&second_name)
                    )),
                };
                normal_name_of.insert(second_name.clone(), layer.name.clone());
                layer
            }
        };
        normal_layers.push(normal_layer);
    }
    if let Ok(mut files) = GROUND_FILES.lock() {
        *files = notes;
    }
    let mut cell_layers = Vec::with_capacity(side * side);
    let mut cell_weights = Vec::with_capacity(side * side);
    for i in 0..side * side {
        let mix: Vec<(usize, f32)> = mix_for(&filled, i % side, i / side)
            .into_iter()
            .filter_map(|(g, w)| Some((*layer_of.get(&g)?, w)))
            .collect();
        let (mut l, mut w) = encode_mix(&mix);
        // An edge cell carries its under ground in the free fourth channel (round 47 round 2):
        // the shader cuts the cell's `...D` picture by the strip and shows the under ground
        // where the strip is clear. The weights' fourth byte is the flag (255).
        if let Some(under) = filled
            .get(i)
            .copied()
            .and_then(|t| under_of_tile.get(usize::from(t)).copied().flatten())
            .and_then(|g| layer_of.get(&g))
        {
            l[3] = *under as u8;
            w[3] = 255;
        }
        cell_layers.push(l);
        cell_weights.push(w);
    }

    // One submesh of every quad that has ground (a tile-0 quad is left out); uv = cell position.
    let mut vertices = base.vertices;
    for (i, v) in vertices.iter_mut().enumerate() {
        v.uv = [(i % side) as f32, (i / side) as f32];
    }
    let mut indices = Vec::with_capacity(base.indices.len());
    for y in 0..quads {
        for x in 0..quads {
            if tiles.get(y * side + x).copied().unwrap_or(0) == 0 {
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
    // The engine's overlay fans (MAP-01-T2, `terrain_overlay`): per 2x2 block the slots its
    // nine vertex tiles name, each with its blend values and strip states. The tiles are the
    // filled ones, so the ground runs on past the map's textured edge as the cell blend does.
    let overlay = crate::terrain_overlay::TerrainOverlay::build(
        side,
        &filled,
        |t| cells.tile(t).bytes,
        |slot| {
            let g = crate::terrain_blend::slot_ground(art.tile_numbers, slot)?;
            let layer = u16::try_from(*layer_of.get(&g)?).ok()?;
            let (edge, colour) = match g {
                Ground::LandscapeD(n) => (true, rows.d_colour(n)),
                _ => (false, [255; 3]),
            };
            Some(crate::terrain_overlay::SlotLayer {
                layer,
                edge,
                colour,
            })
        },
    );
    let normal_note = if crate::devtweak::normal_maps_on() {
        format!(
            "; normal maps: {normal_maps_found} of {} grounds",
            normal_layers.len()
        )
    } else {
        String::new()
    };
    let surface = TerrainSurface {
        side,
        layers: layers.into(),
        detail_layers: detail_layers.into(),
        normal_layers: normal_layers.into(),
        detail_is_base: shared,
        mirrored,
        d_variant_from,
        cell_layers,
        cell_weights,
        repeat_cells: rows.repeat_cells,
        base_repeats: rows.base_repeats,
        mesh: 0,
        lightmap: None,
        heights: Vec::new(),
        contact: Vec::new(),
        overlay,
    };
    (
        mesh,
        surface,
        climate,
        tile_climate,
        soils,
        format!("{note}; {tile_note}{normal_note}; {}", rows.tier_note()),
    )
}
/// The side of a flat picture: the shipped grounds' own.
const FLAT_SIDE: u32 = 256;

/// The flat picture of a ground without a file (the tile colour of a water or unnamed ground).
fn flat_picture(ground: Ground) -> GroundPicture {
    let key = match ground {
        Ground::Landscape(n) | Ground::Flat(n) => usize::from(n),
        Ground::LandscapeD(n) => usize::from(n) + 0x100,
        Ground::Water => WATER_KEY,
    };
    let colour: [u8; 4] = tile_colour(key).map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
    let side = FLAT_SIDE;
    GroundPicture {
        data: TextureData {
            name: format!("flat {ground:?}"),
            width: side,
            height: side,
            pixels: crate::scene::TexturePixels::rgba(colour.repeat((side * side) as usize)),
            verdicts: None,
        },
        mirrored: false,
    }
}

/// A ground picture in the probe's words: its file, side and form.
fn picture_note(data: &TextureData) -> String {
    let form = match &data.pixels {
        crate::scene::TexturePixels::Blocks(b) => b.format.label(),
        crate::scene::TexturePixels::Rgba8(_) => "RGBA8",
    };
    format!("{} {} {form}", data.name, data.width)
}

/// Passes of [`fill_empty_tiles`].
const FILL_PASSES: usize = 6;

/// `tiles` (`side x side`) with every tile-0 cell within [`FILL_PASSES`] cells of a textured one
/// replaced by that neighbour's tile (4-neighbourhood, left, right, up, down order).
fn fill_empty_tiles(tiles: &[u8], side: usize) -> Vec<u8> {
    let mut cur = tiles.to_vec();
    for _ in 0..FILL_PASSES {
        let prev = cur.clone();
        for y in 0..side {
            for x in 0..side {
                if prev.get(y * side + x).copied().unwrap_or(1) != 0 {
                    continue;
                }
                let around = [
                    x.checked_sub(1).map(|x| (x, y)),
                    Some((x + 1, y)).filter(|p| p.0 < side),
                    y.checked_sub(1).map(|y| (x, y)),
                    Some((x, y + 1)).filter(|p| p.1 < side),
                ];
                let found = around
                    .into_iter()
                    .flatten()
                    .filter_map(|(nx, ny)| prev.get(ny * side + nx).copied())
                    .find(|t| *t != 0);
                if let (Some(t), Some(slot)) = (found, cur.get_mut(y * side + x)) {
                    *slot = t;
                }
            }
        }
    }
    cur
}

/// The banners a claimed monument draws (RENDER-01-26): the two placements the claim effect gives
/// it (`MonumentClaim` `banner1`/`banner2`), each a skin with the claim effect's wave. A monument
/// nobody owns shows none: the engine adds the claim effect when it is claimed.
impl LiveScene {
    /// Add one claimed monument's banners, unless its kind's model or mesh does not load. Returns
    /// how many banners were added.
    pub fn add_monument_banners(
        &mut self,
        world: &World,
        art: &Art,
        special: &SpecialObject,
    ) -> usize {
        // A faction's monument wears its engine race's banner (FACTION-01).
        let Some(look) = banner_look(world.engine_monument(special.kind)) else {
            return 0;
        };
        let Some(monument) = world.rts.monuments.get(&special.id) else {
            return 0;
        };
        if monument.owner == 0 || self.banners.iter().any(|b| b.object == special.id) {
            return 0;
        }
        let model = match self.banner_model_of.get(&special.kind) {
            Some(found) => *found,
            None => {
                let loaded = BannerModel::load(art, look.mesh).map(|m| {
                    self.banner_models.push(m);
                    self.banner_models.len() - 1
                });
                self.banner_model_of.insert(special.kind, loaded);
                loaded
            }
        };
        let Some(model_index) = model else {
            return 0;
        };
        let ground = f32::from(world.grid.height(special.cell)) * HEIGHT_UNIT;
        let tint = owner_colour(monument.owner);
        let mut added = 0;
        for (n, at) in [look.first, look.second].into_iter().enumerate() {
            let transform = banner_transform(special.cell, ground, special.angle, at, look.scale);
            let Some(banner) = self.banner_models.get(model_index) else {
                continue;
            };
            let materials: Vec<Material> = banner
                .materials
                .iter()
                .cloned()
                .map(|mut m| {
                    m.base_color[0] *= tint[0];
                    m.base_color[1] *= tint[1];
                    m.base_color[2] *= tint[2];
                    m
                })
                .collect();
            let label = format!(
                "monument {} banner {n} at {},{}",
                special.kind, special.cell.x, special.cell.y
            );
            let mesh =
                self.scene
                    .add_model(banner.instance(&label), materials, banner.textures.clone());
            self.scene.push_node(Node {
                mesh,
                transform,
                kind: NodeKind::Object,
                label,
                skinned: false,
            });
            self.base_transforms.push(transform);
            self.banners.push(LiveBanner {
                node: self.scene.nodes.len() - 1,
                mesh,
                model: model_index,
                object: special.id,
                kind: special.kind,
                owner: monument.owner,
            });
            added += 1;
        }
        added
    }

    /// Add the banners of every claimed monument that has none yet (a claim after the build),
    /// re-tint the ones whose monument changed hands (RTS-01-33: the banner follows the owner)
    /// and drop the ones of a monument nobody owns any more. Returns how many were added or
    /// changed; the caller rebuilds the renderer when it is not 0.
    pub fn sync_monument_banners(&mut self, world: &World, art: &Art) -> usize {
        // The monuments whose banners are stale: unclaimed, or held by another owner.
        let stale: Vec<u16> = self
            .banners
            .iter()
            .filter(|b| {
                world
                    .rts
                    .monuments
                    .get(&b.object)
                    .is_none_or(|m| m.owner == 0 || m.owner != b.owner)
            })
            .map(|b| b.object)
            .collect();
        let mut changed = 0;
        if !stale.is_empty() {
            let nodes: Vec<usize> = self
                .banners
                .iter()
                .filter(|b| stale.contains(&b.object))
                .map(|b| b.node)
                .collect();
            for node in nodes {
                if let Some(t) = self.base_transforms.get_mut(node) {
                    *t = hidden_transform();
                }
            }
            self.banners.retain(|b| !stale.contains(&b.object));
            changed += stale.len();
        }
        changed
            + world
                .rts
                .objects
                .specials
                .iter()
                .map(|s| self.add_monument_banners(world, art, s))
                .sum::<usize>()
    }

    /// Stand the rally flags at `cells` (RTS-01-43): the engine's selection pass (0x007A83D0 ->
    /// 0x007A81D0) draws the `Rally` test effect (`kGdEffectTest` 20, 2009) at the exit cell of
    /// every selected bindstone/monument, and the set is rebuilt when the selection changes.
    /// A cell list equal to the one shown is free. Returns `true` when a node was added (the
    /// caller rebuilds the renderer); moving or hiding a flag only changes its transform.
    pub fn show_rally_flags<T: TerrainView + ?Sized>(
        &mut self,
        world: &T,
        art: &Art,
        cells: &[Cell],
    ) -> bool {
        self.place_rally_nodes(world, art, cells, false)
    }

    /// Stand the fading flags of the rally click's `RallyFade` (RTS-01-43) at `cells`: the same
    /// flag as [`LiveScene::show_rally_flags`], on nodes of their own so the app can fade each
    /// ([`rally_fade_alpha`], through the renderer's per-node fade). The effect's ground wave is
    /// the effects pass's ([`SceneEffect`]). Returns `true` when a node was added.
    pub fn show_rally_fades<T: TerrainView + ?Sized>(
        &mut self,
        world: &T,
        art: &Art,
        cells: &[Cell],
    ) -> bool {
        self.place_rally_nodes(world, art, cells, true)
    }

    fn place_rally_nodes<T: TerrainView + ?Sized>(
        &mut self,
        world: &T,
        art: &Art,
        cells: &[Cell],
        fading: bool,
    ) -> bool {
        let mut wanted: Vec<Cell> = Vec::with_capacity(cells.len());
        for c in cells {
            if !wanted.contains(c) {
                wanted.push(*c);
            }
        }
        // The shown flags always fill the first nodes, so the cells in order say it all.
        let shown = if fading {
            self.rally.fading_cells()
        } else {
            self.rally.cells()
        };
        if shown == wanted {
            return false;
        }
        let model_loaded = self
            .rally
            .model
            .get_or_insert_with(|| BannerModel::load_rally_flag(art))
            .is_some();
        if !model_loaded && !wanted.is_empty() {
            return false;
        }
        let mut added = false;
        for (i, cell) in wanted.iter().enumerate() {
            let ground = f32::from(world.height(*cell)) * HEIGHT_UNIT;
            let transform = crate::objects::object_transform(*cell, ground, 0);
            let list = if fading {
                &mut self.rally.fading
            } else {
                &mut self.rally.nodes
            };
            if let Some((node, at)) = list.get_mut(i) {
                *at = Some(*cell);
                if let Some(t) = self.base_transforms.get_mut(*node) {
                    *t = transform;
                }
                continue;
            }
            let Some(Some(model)) = self.rally.model.as_ref() else {
                break;
            };
            let mesh = match self.rally.mesh {
                Some(m) => m,
                None => {
                    let m = self.scene.add_model(
                        model.instance("rally flag"),
                        model.materials.clone(),
                        model.textures.clone(),
                    );
                    self.rally.mesh = Some(m);
                    m
                }
            };
            self.scene.push_node(Node {
                mesh,
                transform,
                kind: NodeKind::Object,
                label: format!("rally flag {}{i}", if fading { "fade " } else { "" }),
                skinned: false,
            });
            self.base_transforms.push(transform);
            let node = (self.scene.nodes.len() - 1, Some(*cell));
            if fading {
                self.rally.fading.push(node);
            } else {
                self.rally.nodes.push(node);
            }
            // A new pose is due for the new mesh.
            self.rally.frame = u32::MAX;
            added = true;
        }
        let list = if fading {
            &mut self.rally.fading
        } else {
            &mut self.rally.nodes
        };
        for (node, at) in list.iter_mut().skip(wanted.len()) {
            *at = None;
            if let Some(t) = self.base_transforms.get_mut(*node) {
                *t = hidden_transform();
            }
        }
        added
    }

    /// Keep the building flags in step with the world (RENDER-01-37): a complete owned building
    /// gains its poles, flags and pennants, the pennant follows [`crate::building_flag::flies_occupied`],
    /// and a building gone, unfinished or changed hands loses them (hidden; a new owner's are
    /// added). Returns `true` when nodes were added (the caller rebuilds the renderer).
    pub fn sync_building_flags<W: RenderWorld + ?Sized>(
        &mut self,
        world: &W,
        art: &Art,
        library: &crate::objects::ObjectLibrary,
    ) -> bool {
        use crate::building_flag as bf;
        let loaded = self
            .building_flags
            .models
            .get_or_insert_with(|| {
                Some(FlagModels {
                    flag: BannerModel::load_clip(
                        art,
                        bf::FLAG_MESH,
                        bf::FLAG_MESH,
                        bf::FLAG_RANGE,
                    )?,
                    occupied: BannerModel::load_clip(
                        art,
                        bf::OCCUPIED_MESH,
                        bf::OCCUPIED_MESH,
                        bf::OCCUPIED_RANGE,
                    )?,
                    pole: bf::load_static(art, bf::POLE_MESH)?,
                })
            })
            .is_some();
        if !loaded {
            return false;
        }
        // The buildings that fly flags now, with what they were placed for.
        let wanted: BTreeMap<u16, (FlagKey, bool)> = world
            .buildings()
            .filter(|r| r.owner != NO_OWNER && r.is_complete() && r.health > 0)
            .map(|r| {
                (
                    id16(r.id),
                    (
                        (kind8(r.kind), r.cell, r.angle, r.owner),
                        // A faction's building flies its engine building's pennant (FACTION-01).
                        bf::flies_occupied(
                            u8::try_from(world.engine_building(kind8(r.kind))).unwrap_or(u8::MAX),
                            r.workers,
                        ),
                    ),
                )
            })
            .collect();
        // Drop the stale ones.
        let stale: Vec<u16> = self
            .building_flags
            .placed
            .iter()
            .filter(|(id, p)| wanted.get(id).is_none_or(|(key, _)| *key != p.key))
            .map(|(id, _)| *id)
            .collect();
        for id in stale {
            if let Some(p) = self.building_flags.placed.remove(&id) {
                for node in p.nodes.iter().flatten() {
                    if let Some(t) = self.base_transforms.get_mut(*node) {
                        *t = hidden_transform();
                    }
                }
            }
        }
        let mut added = false;
        for (id, (key, occupied)) in wanted {
            if let Some(p) = self.building_flags.placed.get_mut(&id) {
                if p.occupied != occupied {
                    p.occupied = occupied;
                    for (nodes, at) in p.nodes.iter().zip(&p.at) {
                        if let Some(t) = self.base_transforms.get_mut(nodes[2]) {
                            *t = if occupied { *at } else { hidden_transform() };
                        }
                    }
                }
                continue;
            }
            let (kind, cell, angle, owner) = key;
            let points = self
                .building_flags
                .points_of
                .entry(kind)
                .or_insert_with(|| {
                    library
                        .building(kind)
                        .map(|a| bf::flag_points(art, &a.meshes))
                        .unwrap_or_default()
                })
                .clone();
            let mut placed = PlacedFlags {
                key,
                nodes: Vec::new(),
                at: Vec::new(),
                occupied,
            };
            if !points.is_empty() {
                let base = crate::objects::building_transform(world, kind, cell, angle);
                for (n, p) in points.iter().enumerate() {
                    let at = Mat4::from_translation(
                        base.transform_point(to_render(Vec3::from_array(*p))),
                    );
                    let Some(meshes) = self.flag_meshes(owner) else {
                        break;
                    };
                    let label = format!("building {id} flag {n}");
                    let mut nodes = [0usize; 3];
                    for (slot, mesh) in meshes.into_iter().enumerate() {
                        let transform = if slot == 2 && !occupied {
                            hidden_transform()
                        } else {
                            at
                        };
                        self.scene.push_node(Node {
                            mesh,
                            transform,
                            kind: NodeKind::Object,
                            label: label.clone(),
                            skinned: false,
                        });
                        self.base_transforms.push(transform);
                        if let Some(s) = nodes.get_mut(slot) {
                            *s = self.scene.nodes.len() - 1;
                        }
                    }
                    placed.nodes.push(nodes);
                    placed.at.push(at);
                    added = true;
                }
            }
            self.building_flags.placed.insert(id, placed);
        }
        if added {
            self.building_flags.frame = u32::MAX;
        }
        added
    }

    /// Where the working figures are drawn (RTS-01-97, O5-25): recomputed from the world once a
    /// tick; [`crate::work_pose::WorkPoses::place`] hands each figure's place to its motion.
    pub fn sync_work_places(
        &mut self,
        world: &World,
        art: &Art,
        library: &crate::objects::ObjectLibrary,
    ) {
        let shown: Vec<crate::work_pose::Shown> = self
            .figures
            .iter()
            .map(|f| crate::work_pose::Shown {
                index: f.index,
                model: f.model,
                select: f.select,
            })
            .collect();
        self.work.sync(world, art, library, &shown, &self.models);
    }

    /// Keep the building effect slots in step with the world (RENDER-01-37 item 3): read a
    /// kind's effect bones once, and place or retire the farm animals' nodes (the lights and
    /// the smoke ride the effects pass, [`crate::building_effects::scene_effects`]). Returns
    /// `true` when nodes were added (the caller rebuilds the renderer).
    pub fn sync_building_effects<W: RenderWorld + ?Sized>(
        &mut self,
        world: &W,
        art: &Art,
        library: &crate::objects::ObjectLibrary,
    ) -> bool {
        use crate::building_effects as be;
        // The kinds on show now, with their effect bones read once.
        let kinds: Vec<u8> = world
            .buildings()
            .filter(be::snap_plays_slots)
            .map(|r| kind8(r.kind))
            .collect();
        for kind in &kinds {
            if !self.building_bones.contains_key(kind) {
                let stems = library
                    .building(*kind)
                    .map(|a| a.meshes.clone())
                    .unwrap_or_default();
                self.building_bones.insert(*kind, be::bones(art, &stems));
            }
        }
        // The models: three animal skins with their idle clips (`None` when they do not load).
        let loaded = self
            .building_animals
            .models
            .get_or_insert_with(|| {
                let load = |kind: be::AnimalKind| be::AnimalModel::load(art, kind);
                Some([
                    load(be::AnimalKind::Cow),
                    load(be::AnimalKind::Pig),
                    load(be::AnimalKind::Boar),
                ])
            })
            .is_some();
        if !loaded {
            return false;
        }
        // The buildings that show animals now: standing, with animal bones. The animals play
        // unconditionally on the drawn building (the pass's tail); our standing records only.
        let wanted: BTreeMap<u16, be::AnimalKey> = world
            .buildings()
            .filter(|r| {
                be::snap_plays_slots(r)
                    && self
                        .building_bones
                        .get(&kind8(r.kind))
                        .is_some_and(|b| !b.animal.is_empty())
            })
            .map(|r| {
                (
                    id16(r.id),
                    (kind8(r.kind), r.cell, r.angle, world.engine_race(r.race)),
                )
            })
            .collect();
        let stale: Vec<u16> = self
            .building_animals
            .placed
            .iter()
            .filter(|(id, p)| wanted.get(id).is_none_or(|key| *key != p.key))
            .map(|(id, _)| *id)
            .collect();
        for id in stale {
            if let Some(p) = self.building_animals.placed.remove(&id) {
                // Free the nodes: hidden now, shown again for the next herd of the same pick.
                for (node, _) in &p.bones {
                    if let Some(t) = self.base_transforms.get_mut(*node) {
                        *t = hidden_transform();
                    }
                    if let Some(mesh) = self.scene.nodes.get(*node).map(|n| n.mesh) {
                        self.building_animals
                            .free
                            .entry(mesh)
                            .or_default()
                            .push(*node);
                    }
                }
            }
        }
        let mut added = false;
        let mut placed_any = false;
        for (id, key) in wanted {
            if self.building_animals.placed.contains_key(&id) {
                continue;
            }
            let (kind, cell, angle, race) = key;
            let animal = be::animal_kind(race);
            let Some(model) = self
                .building_animals
                .models
                .as_ref()
                .and_then(|m| m.as_ref())
                .and_then(|m| m.get(animal.slot()).and_then(|a| a.as_ref()))
            else {
                continue;
            };
            let Some(bones) = self.building_bones.get(&kind).map(|b| &b.animal) else {
                continue;
            };
            let base = crate::objects::building_transform(world, kind, cell, angle);
            let mut placed = be::PlacedAnimals {
                key,
                bones: Vec::new(),
            };
            for (n, bone) in bones.iter().enumerate() {
                // The effect's stack: the animal turns about its own origin, then stands at
                // its offset in the bone's frame (`Translation` then `Rotation`).
                // The animal effect is `kDrwCsObject`: the bone moves it by position only and the
                // building's own turn rules (0x008AA610, EFFECT-01-08): the bone frame's own axes
                // (the `.bor` bones are turned 90 degrees) lay the cow on its back.
                let bone_r = be::swap_yz(&Mat4::from_translation(Vec3::new(
                    bone.0[3][0],
                    bone.0[3][1],
                    bone.0[3][2],
                )));
                // The effect's `Choose` shows ONE of the ten animals at this bone.
                let pick = be::herd_pick((id as u32) * 64 + n as u32);
                let (offset, turn) = animal.placement(pick);
                let at = base
                    * bone_r
                    * be::swap_yz(&Mat4::from_translation(Vec3::from_array(offset)))
                    * be::swap_yz(&be::turn_y(turn));
                let label = format!("building {id} animal {n} {pick}");
                let mesh = match self.building_animals.mesh_of.get(&(animal, pick)) {
                    Some(m) => *m,
                    None => {
                        let m = self.scene.add_model(
                            model.instance(&label),
                            model.materials(),
                            model.textures.clone(),
                        );
                        self.building_animals.mesh_of.insert((animal, pick), m);
                        m
                    }
                };
                let reused = self
                    .building_animals
                    .free
                    .get_mut(&mesh)
                    .and_then(|nodes| nodes.pop());
                let node = match reused {
                    Some(node) => {
                        if let Some(t) = self.base_transforms.get_mut(node) {
                            *t = at;
                        }
                        if let Some(scene_node) = self.scene.nodes.get_mut(node) {
                            scene_node.transform = at;
                            scene_node.label = label;
                        }
                        // The renderer sees the transform change through the base transforms.
                        node
                    }
                    None => {
                        self.scene.push_node(Node {
                            mesh,
                            transform: at,
                            kind: NodeKind::Object,
                            label,
                            skinned: false,
                        });
                        self.base_transforms.push(at);
                        added = true;
                        self.scene.nodes.len() - 1
                    }
                };
                placed.bones.push((node, pick));
                placed_any = true;
            }
            self.building_animals.placed.insert(id, placed);
        }
        if placed_any {
            self.building_animals.frame = u32::MAX;
        }
        added
    }

    /// The farm animals' posed meshes (RENDER-01-37 item 3): each animal idles on absolute
    /// time from its `i * range / 10` phase, quantised to 30 poses a second like the banners.
    /// The animals of one phase share a mesh, so ten poses serve every farm on the map.
    pub fn building_animal_updates(&mut self, seconds: f32) -> Vec<MeshUpdate> {
        let frame = (seconds * pose_rate()) as u32;
        if frame == self.building_animals.frame {
            return Vec::new();
        }
        self.building_animals.frame = frame;
        let Some(Some(models)) = self.building_animals.models.as_ref() else {
            return Vec::new();
        };
        // One pose per (kind, phase), then every node of the phase takes it.
        let mut posed: BTreeMap<
            (crate::building_effects::AnimalKind, usize),
            Vec<crate::scene::Vertex>,
        > = Default::default();
        let mut ranges: BTreeMap<crate::building_effects::AnimalKind, f32> = Default::default();
        for placed in self.building_animals.placed.values() {
            let kind = crate::building_effects::animal_kind(placed.key.3);
            ranges.entry(kind).or_insert_with(|| kind.files().2);
        }
        for (kind, range) in &ranges {
            let Some(model) = models.get(kind.slot()).and_then(|a| a.as_ref()) else {
                continue;
            };
            // Only the picks in use are posed (the Lua's animal `p + 1` starts `(p + 1) *
            // range / 10` into its clip).
            for placed in self.building_animals.placed.values() {
                if crate::building_effects::animal_kind(placed.key.3) != *kind {
                    continue;
                }
                for (_, pick) in &placed.bones {
                    posed.entry((*kind, *pick)).or_insert_with(|| {
                        let time = seconds + (*pick + 1) as f32 * range / 10.0;
                        model.pose(time)
                    });
                }
            }
        }
        let mut out = Vec::new();
        let mut done: std::collections::BTreeSet<usize> = Default::default();
        for placed in self.building_animals.placed.values() {
            let kind = crate::building_effects::animal_kind(placed.key.3);
            for (node, pick) in &placed.bones {
                let Some(verts) = posed.get(&(kind, *pick)) else {
                    continue;
                };
                let Some(mesh) = self.scene.nodes.get(*node).map(|n| n.mesh) else {
                    continue;
                };
                // A mesh serves every node of its pick: upload it once.
                if !done.insert(mesh) {
                    continue;
                }
                if let Some(scene_mesh) = self
                    .scene
                    .meshes
                    .get_mut(mesh)
                    .map(std::sync::Arc::make_mut)
                {
                    if scene_mesh.vertices.len() == verts.len() {
                        scene_mesh.vertices.copy_from_slice(verts);
                    }
                }
                out.push(MeshUpdate::vertices(mesh, 0, verts.clone()));
            }
        }
        out
    }

    /// The pole, `owner`'s flag and the pennant meshes, each added to the scene on first use.
    fn flag_meshes(&mut self, owner: u16) -> Option<[usize; 3]> {
        let Some(Some(models)) = self.building_flags.models.as_ref() else {
            return None;
        };
        let pole = match self.building_flags.pole_mesh {
            Some(m) => m,
            None => {
                let (mesh, materials, textures) = models.pole.clone();
                let m = self.scene.add_model(mesh, materials, textures);
                self.building_flags.pole_mesh = Some(m);
                m
            }
        };
        let flag = match self.building_flags.flag_mesh_of.get(&owner) {
            Some(m) => *m,
            None => {
                let tint = owner_colour(owner);
                let materials: Vec<Material> = models
                    .flag
                    .materials
                    .iter()
                    .cloned()
                    .map(|mut m| {
                        m.base_color[0] *= tint[0];
                        m.base_color[1] *= tint[1];
                        m.base_color[2] *= tint[2];
                        m
                    })
                    .collect();
                let m = self.scene.add_model(
                    models.flag.instance(&format!("building flag of {owner}")),
                    materials,
                    models.flag.textures.clone(),
                );
                self.building_flags.flag_mesh_of.insert(owner, m);
                m
            }
        };
        let occupied = match self.building_flags.occupied_mesh {
            Some(m) => m,
            None => {
                let m = self.scene.add_model(
                    models.occupied.instance("building pennant"),
                    models.occupied.materials.clone(),
                    models.occupied.textures.clone(),
                );
                self.building_flags.occupied_mesh = Some(m);
                m
            }
        };
        Some([pole, flag, occupied])
    }

    /// The building flags' re-posed meshes (RENDER-01-37): the flag clip (10 s) for every owner's
    /// flag mesh and the pennant clip (11 s), both on absolute time, 30 poses a second.
    pub fn building_flag_updates(&mut self, seconds: f32) -> Vec<MeshUpdate> {
        let Some(Some(models)) = self.building_flags.models.as_ref() else {
            return Vec::new();
        };
        if self.building_flags.flag_mesh_of.is_empty() {
            return Vec::new();
        }
        let frame = (seconds.max(0.0) * pose_rate()) as u32;
        if frame == self.building_flags.frame {
            return Vec::new();
        }
        self.building_flags.frame = frame;
        let flag = models.flag.pose(seconds);
        let mut out: Vec<MeshUpdate> = self
            .building_flags
            .flag_mesh_of
            .values()
            .map(|m| MeshUpdate::vertices(*m, 0, flag.clone()))
            .collect();
        if let Some(m) = self.building_flags.occupied_mesh {
            out.push(MeshUpdate::vertices(m, 0, models.occupied.pose(seconds)));
        }
        out
    }

    /// The rally flag's re-posed mesh (RTS-01-43): the `effect_flag_rallypoint` clip on absolute
    /// time, 10 s a loop, 30 poses a second; nothing while no flag stands.
    pub fn rally_flag_updates(&mut self, seconds: f32) -> Vec<MeshUpdate> {
        let (Some(mesh), Some(Some(model))) = (self.rally.mesh, self.rally.model.as_ref()) else {
            return Vec::new();
        };
        let shown = |list: &[(usize, Option<Cell>)]| list.iter().any(|(_, c)| c.is_some());
        if !shown(&self.rally.nodes) && !shown(&self.rally.fading) {
            return Vec::new();
        }
        let frame = (seconds.max(0.0) * pose_rate()) as u32;
        if frame == self.rally.frame {
            return Vec::new();
        }
        self.rally.frame = frame;
        vec![MeshUpdate::vertices(mesh, 0, model.pose(seconds))]
    }
}

/// Build the live scene for `world`. `highlight` is the figure drawn in the highlight colour
/// (the hero) when it has no model. Flat terrain colours and box figures, no art.
pub fn build_live_scene(world: &World, highlight: Option<u16>) -> R<LiveScene> {
    build_live_scene_with(world, highlight, None)
}

/// How many threads a scene build may use for its independent model loads
/// (`OPENFORCE_SCENE_THREADS`; 1 is the serial build, the A/B switch).
pub(crate) fn scene_build_threads() -> usize {
    std::env::var("OPENFORCE_SCENE_THREADS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get().min(6)))
        .clamp(1, 16)
}

/// Load the figure models `wanted` on the build's pool: one entry per recipe, in the list's
/// order, so the figure loop that follows appends its meshes and textures exactly as it did
/// when it loaded each model inline (PERF-01-LOAD).
fn preload_figure_models(
    art: Option<&Art>,
    wanted: &[(Recipe, u16, f32)],
) -> Vec<((Recipe, u16), Option<FigureModel>)> {
    let Some(art) = art else {
        return Vec::new();
    };
    let load = |recipe: &Recipe, scale: f32| {
        FigureModel::load(art, recipe)
            .ok()
            .map(|m| m.with_scale(scale))
    };
    let threads = scene_build_threads().min(wanted.len());
    if threads < 2 {
        return wanted
            .iter()
            .map(|(recipe, key, scale)| ((recipe.clone(), *key), load(recipe, *scale)))
            .collect();
    }
    // Each thread takes the next model from a shared counter (perf-r68: contiguous chunks left
    // one thread with the face-head models, which cluster in the list), and the results are
    // reassembled in the list's order: which thread loads which model never decides what the
    // scene holds (every model is its own files and its own texture list).
    let next = std::sync::atomic::AtomicUsize::new(0);
    let parts: Vec<Vec<(usize, Option<FigureModel>)>> = std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(threads);
        for _ in 0..threads {
            let art = art.clone();
            let next = &next;
            handles.push(scope.spawn(move || {
                let mut out = Vec::new();
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some((recipe, _, scale)) = wanted.get(i) else {
                        break;
                    };
                    let model = FigureModel::load(&art, recipe)
                        .ok()
                        .map(|m| m.with_scale(*scale));
                    out.push((i, model));
                }
                out
            }));
        }
        handles.into_iter().filter_map(|h| h.join().ok()).collect()
    });
    let mut slots: Vec<Option<Option<FigureModel>>> = wanted.iter().map(|_| None).collect();
    for (i, model) in parts.into_iter().flatten() {
        if let Some(slot) = slots.get_mut(i) {
            *slot = Some(model);
        }
    }
    wanted
        .iter()
        .zip(slots)
        .map(|((recipe, key, _), slot)| ((recipe.clone(), *key), slot.flatten()))
        .collect()
}

/// [`build_live_scene`] with the install's art: textured terrain and skinned figure models.
pub fn build_live_scene_with(
    world: &World,
    highlight: Option<u16>,
    art: Option<&LiveArt<'_>>,
) -> R<LiveScene> {
    let side = world.grid.size();
    if side == 0 {
        return Err(err(ErrorKind::Schema, "the world has no map to draw"));
    }
    let mut heights = height_grid(world);
    let raw: Vec<u16> = (0..usize::from(side) * usize::from(side))
        .map(|i| {
            let (x, y) = (i % usize::from(side), i / usize::from(side));
            world.grid.height(Cell::new(x as u16, y as u16))
        })
        .collect();
    let terrain = terrain_base(&world.grid)?;

    let mut stages = crate::perf::StageClock::start();
    let mut scene = Scene::empty();
    let mut soils = crate::ground_marks::SoilMap::default();
    let (terrain, materials, textures) = match art {
        Some(a) => {
            let terrain_clock = std::time::Instant::now();
            let (mesh, mut surface, climate, tile_climate, ground_soils, note) = surface_terrain(
                &world.grid,
                terrain,
                &GroundArt {
                    art: a.art,
                    tile_numbers: &a.tile_numbers,
                },
            );
            let surface_ms = terrain_clock.elapsed().as_secs_f64() * 1000.0;
            // The light of the world's hour (RENDER-01-05); the light map is computed once, at
            // the build.
            let day = f32::from(sf_game::daytime::day_fraction(world.tick, None)) / 65_536.0;
            let (light, params) = SceneLight::at_day_fraction(day);
            let light_clock = std::time::Instant::now();
            surface.lightmap = Some(Lightmap::compute(&raw, usize::from(side), &params));
            if std::env::var_os("OPENFORCE_PROFILE").is_some() {
                eprintln!(
                    "profile: terrain stage: surface_terrain {surface_ms:.0} ms, lightmap {:.0} ms",
                    light_clock.elapsed().as_secs_f64() * 1000.0
                );
            }
            surface.heights.clone_from(&raw);
            surface.mesh = scene.meshes.len();
            scene.light = Some(light);
            scene.terrain_surface = Some(surface);
            // The map's own weather: what its ground palette allows, and the machine's seed
            // (RENDER-03-09/10, ours).
            scene.climate = climate;
            scene.tile_climate = tile_climate;
            soils = ground_soils;
            scene.notes.push(note);
            scene.map_seed = (u64::from(world.platform).rotate_left(32)
                ^ u64::from(world.grid.size()).wrapping_mul(0x9E37_79B9_7F4A_7C15))
                as u32;
            let white = Material::flat(Some("terrain".to_string()), [1.0; 4]);
            (mesh, vec![white], Vec::new())
        }
        None => flat_terrain(world, terrain),
    };
    let terrain_mesh = scene.add_model(terrain, materials, textures);
    // A streaming build's ground layers are CPU-decoded (they never stream, PERF-01-RAM) and
    // nothing reads their texels after the build: the ground array the renderer makes carries
    // them. The non-streaming build keeps them as before.
    if art.is_some_and(|a| a.art.streaming()) && scene.terrain_surface.is_some() {
        scene.release_texture_pixels_upto(scene.textures.len());
    }
    scene.push_node(Node {
        mesh: terrain_mesh,
        transform: Mat4::IDENTITY,
        kind: NodeKind::Terrain,
        label: "terrain".to_string(),
        skinned: false,
    });
    let mut base_transforms = vec![Mat4::IDENTITY];
    stages.lap("terrain");

    // Water, then the map's objects and buildings (RENDER-01-01, -04).
    let mut objects = ObjectReport::default();
    let mut water_cells = 0;
    // The black-sheet verdicts of the objects' textures, made after the figure loop (below).
    let mut sheets = crate::black_sheet::BlackSheets::default();
    if let Some(a) = art {
        water_cells = add_water(
            world,
            &a.water_sources,
            Some(a.art),
            &mut scene,
            &mut base_transforms,
        );
        stages.lap("water");
        objects = add_objects_with_sheets(
            world,
            a.art,
            &a.library,
            &a.placements,
            &mut scene,
            &mut base_transforms,
            &mut sheets,
        );
    }
    stages.lap("objects");
    let (banners, banner_models) = (Vec::new(), Vec::new());
    // The figures' dressing, once per distinct recipe, in the order the figures ask for it; the
    // textures those models draw are read ahead of the loop that builds them (PERF-01, perf-r44),
    // beside the walk-surface pass that reads the objects (the read is on other threads).
    let mut dressed: Vec<Recipe> = Vec::new();
    if let Some(a) = art {
        for (_, figure) in world.figures().filter(|(_, f)| !f.is_free()) {
            if let Some(recipe) =
                a.art
                    .dress_colour(figure, a.hero, world.body_colour(figure.owner))
            {
                if !dressed.contains(&recipe) {
                    dressed.push(recipe);
                }
            }
        }
    }
    if let Some(a) = art {
        let mut names: Vec<String> = Vec::new();
        for recipe in &dressed {
            names.extend(FigureModel::texture_names(a.art, recipe));
        }
        a.art.prefetch_verdicts(names.clone());
        a.art.prefetch_textures(names);
    }
    // The distinct models the figure loop below asks for, loaded on the build's pool before it
    // (PERF-01-LOAD): each figure model is its own files, read and parsed independently, and a
    // map's hundred dressings were 4-6 s of the load. The models are the same bytes in the same
    // order; `push_figure` takes its entry from the map instead of loading it, so the scene's
    // meshes and textures are appended in exactly the order they were before.
    let mut wanted: Vec<(Recipe, u16, f32)> = Vec::new();
    if let Some(a) = art {
        for (_, figure) in world.figures().filter(|(_, f)| !f.is_free()) {
            let Some(recipe) = a
                .art
                .dress_colour(figure, a.hero, world.body_colour(figure.owner))
            else {
                continue;
            };
            let scale =
                record_scale(figure.scale).unwrap_or_else(|| a.art.unit_scale(figure.unit_id));
            let key = (scale * 100.0).round() as u16;
            if !wanted.iter().any(|(r, k, _)| *k == key && *r == recipe) {
                wanted.push((recipe, key, scale));
            }
        }
    }
    let preloaded = preload_figure_models(art.map(|a| a.art), &wanted);

    // Figures stand on the walkable surfaces of objects (the monument's platform).
    if art.is_some() {
        let lifted = crate::walk::apply_walk_surfaces(&scene, &base_transforms, &mut heights);
        scene.notes.push(format!(
            "walkable object surfaces: {lifted} cells stand above the terrain"
        ));
    }

    // Figures: a skinned model when the unit has one, else a box per owner colour.
    let mut live = LiveScene {
        scene,
        heights,
        terrain_mesh,
        figures: Vec::new(),
        pending_figures: BTreeMap::new(),
        banners,
        banner_models,
        banner_model_of: BTreeMap::new(),
        banner_frame: u32::MAX,
        rally: RallyFlags::default(),
        building_flags: BuildingFlags::default(),
        building_bones: BTreeMap::new(),
        building_animals: crate::building_effects::BuildingAnimals::default(),
        work: crate::work_pose::WorkPoses::default(),
        collapse: crate::collapse::CollapseFx::default(),
        buildup: crate::buildup::BuildUpFx::default(),
        birds: crate::birds::Birds::default(),
        soils,
        object_anims: Vec::new(),
        working_cells: Vec::new(),
        object_states: Vec::new(),
        state_playing: 0,
        open_models: BTreeMap::new(),
        base_transforms,
        models: Vec::new(),
        model_of: BTreeMap::new(),
        marker_of: BTreeMap::new(),
        spare_nodes: Vec::new(),
        spare_meshes: BTreeMap::new(),
        preloaded: preloaded.into_iter().collect(),
        sheets,
        source: art.map(|a| a.art.clone()),
        ground_numbers: art.map(|a| a.tile_numbers.clone()).unwrap_or_default(),
    };
    for (index, figure) in world.figures().filter(|(_, f)| !f.is_free()) {
        live.push_figure(
            index,
            figure,
            highlight,
            art.map(|a| (a.art, a.hero)),
            world,
        );
    }
    stages.lap("figures");
    // The verdicts the object loop queued read texels (`black_sheet`): they are made here, while
    // a streaming build still has its objects' textures' files to read, before the build's own
    // bound on its texture bytes applies (PERF-01-RAM).
    if let Some(a) = art {
        live.sheets.settle(&mut live.scene, a.art);
    }
    stages.lap("sheets");
    // The build's own bound on its texture bytes (PERF-01-RAM; `OPENFORCE_LOAD_TEXTURE_MIB`,
    // 0 keeps every texture): past it, the oldest textures drop their pixels and the renderer
    // reads them from their files at the upload. A streaming build holds none to begin with.
    if let Some(budget) = texture_budget_from_env() {
        let released = live.scene.release_texture_pixels_over(budget);
        if released > 0 {
            live.scene.notes.push(format!(
                "texture budget: {released} texture(s) dropped their pixels ({} MiB held)",
                budget / (1 << 20)
            ));
        }
    }
    // The banners of the monuments already claimed at load (RENDER-01-26).
    if let Some(a) = art {
        live.sync_monument_banners(world, a.art);
    }
    stages.lap("banners");
    // The map objects whose mesh ships its own clip (RENDER-01-31): they are posed per frame
    // from the first one they are drawn.
    let animated_objects = objects.animated.len();
    live.add_object_anims(objects.animated);
    if animated_objects > 0 {
        live.scene
            .notes
            .push(format!("animated map objects: {animated_objects}"));
    }
    // The install's state objects (SCRIPT-02-13): the chests, posed when they open.
    let state_objects = objects.states.len();
    live.add_object_states(objects.states);
    if state_objects > 0 {
        live.scene
            .notes
            .push(format!("state objects: {state_objects}"));
    }
    stages.lap("banners and object clips");
    let LiveScene {
        mut scene,
        heights,
        terrain_mesh,
        figures,
        pending_figures: _,
        banners,
        banner_models,
        banner_model_of,
        banner_frame,
        rally,
        building_flags,
        object_anims,
        working_cells,
        object_states,
        state_playing,
        open_models,
        base_transforms,
        models,
        model_of,
        marker_of,
        spare_nodes: _,
        spare_meshes: _,
        preloaded: _,
        sheets: _,
        building_bones: _,
        building_animals: _,
        work: _,
        collapse: _,
        buildup: _,
        birds: _,
        soils,
        source,
        ground_numbers,
    } = live;
    scene.notes.push(stages.note("scene build stages"));

    scene.stats.entities = figures.len();
    scene.stats.nodes = scene.nodes.len();
    scene.stats.terrain_nodes = 1 + usize::from(art.is_some());
    scene.stats.object_nodes = objects.objects_drawn + objects.buildings_drawn;
    scene.stats.figure_nodes = figures.len();
    if art.is_some() {
        scene.notes.push(format!(
            "objects: {} placed, {} objects and {} buildings drawn from {} drawables, {} without \
             art; water: {water_cells} cells",
            objects.placed,
            objects.objects_drawn,
            objects.buildings_drawn,
            objects.drawables,
            objects.without_art
        ));
    }
    scene.stats.skinned_figures = figures.iter().filter(|f| f.model.is_some()).count();
    scene.stats.unskinned_figures = figures.len() - scene.stats.skinned_figures;
    scene.stats.meshes = scene.meshes.len();
    scene.stats.materials = scene.materials.len();
    scene.stats.materials_textured = scene
        .materials
        .iter()
        .filter(|m| m.texture.is_some())
        .count();
    scene.stats.textures = scene.textures.len();
    // The classes' sizes as uploaded (lane hdload30): one line per build, the largest side of the
    // textures the scene holds per class, so a log says at a glance whether the HD art reached
    // the GPU. The ground array's own shape is its separate line (`gpu::ground_array`).
    if art.is_some() {
        let mut per_class: std::collections::BTreeMap<&str, (usize, u32, u64)> =
            std::collections::BTreeMap::new();
        for t in &scene.textures {
            let entry = per_class.entry(texture_class(&t.name)).or_default();
            entry.0 += 1;
            entry.1 = entry.1.max(t.width.max(t.height));
            entry.2 = entry.2.saturating_add(t.bytes() as u64);
        }
        let classes: Vec<TextureClassNote> = per_class
            .iter()
            .map(|(class, (files, side, bytes))| TextureClassNote {
                class,
                files: *files,
                max_side: *side,
                bytes: *bytes,
            })
            .collect();
        // The sky, cloud and water art lives in the scene's environment, not in `textures`.
        let environment: Vec<String> = scene
            .environment
            .as_ref()
            .map(|e| {
                let mut parts: Vec<String> = Vec::new();
                for (name, art) in [
                    ("water_normals", e.water_normals[0].as_ref()),
                    ("water_normals2", e.water_normals[1].as_ref()),
                    ("clouds", e.clouds.as_ref()),
                    ("sky_layer", e.sky_layer.as_ref()),
                    ("star", e.star.as_ref()),
                    ("classic_sky", e.classic_sky.as_ref()),
                    ("glare", e.glare.as_ref()),
                    ("lake_frames", e.lake_frames.as_ref()),
                ] {
                    if let Some(t) = art {
                        parts.push(format!("{name} {}px", t.width.max(t.height)));
                    }
                }
                parts
            })
            .unwrap_or_default();
        eprintln!(
            "textures by class: {}",
            classes
                .iter()
                .map(|c| format!(
                    "{} {} file(s) max {}px {:.1} MiB",
                    c.class,
                    c.files,
                    c.max_side,
                    c.bytes as f64 / 1048576.0
                ))
                .collect::<Vec<_>>()
                .join(", ")
        );
        if !environment.is_empty() {
            eprintln!("environment: {}", environment.join(", "));
        }
        // Where those textures come from and what carries relief: a player's log answers "is the
        // HD folder read" and "are the normal maps bound" without a debug switch.
        let from_hd = art.map_or(0, |a| {
            let hd = |t: &&crate::scene::TextureData| a.art.has_hd_texture(&t.name);
            scene.textures.iter().filter(hd).count()
        });
        let normal_mapped = scene
            .materials
            .iter()
            .filter(|m| m.normal_map.is_some())
            .count();
        eprintln!(
            "textures from textures_hd: {from_hd} of {}; normal maps on {normal_mapped} of {} \
             material(s) (surface relief {})",
            scene.textures.len(),
            scene.materials.len(),
            crate::devtweak::normal_maps().name(),
        );
        if let Ok(mut held) = TEXTURE_CLASSES.lock() {
            *held = Some(TextureClasses {
                classes,
                environment,
                from_hd,
                normal_mapped,
            });
        }
    }
    // The loading log's texture phase (docs/spec/RENDER-01-22.md): what the scene's textures
    // cost as loaded — the shipped blocks the GPU takes natively against the decoded RGBA8.
    if let Some(a) = art {
        // The build is over: whatever the read-ahead still holds was not asked for.
        a.art.end_read_ahead();
        let stats = a.art.take_texture_stats();
        if stats.textures() > 0 {
            let mib = |bytes: u64| bytes as f64 / (1024.0 * 1024.0);
            eprintln!(
                "textures: {} file(s), {} native ({:.1} MiB block) + {} decoded ({:.1} MiB RGBA8), \
                 decode {:.3} s",
                stats.textures(),
                stats.native,
                mib(stats.block_bytes),
                stats.decoded,
                mib(stats.decoded_bytes),
                stats.decode_nanos as f64 / 1e9
            );
        }
    }
    scene.stats.terrain_cells = u64::from(side) * u64::from(side);
    for node in &scene.nodes {
        if let Some(mesh) = scene.meshes.get(node.mesh) {
            scene.stats.drawn_vertices += mesh.vertex_count() as u64;
            scene.stats.drawn_triangles += mesh.triangle_count() as u64;
        }
    }
    let middle = f32::from(side) * CELL_SIZE * 0.5;
    scene.camera = CameraSpec::named(
        "live",
        Camera::look_at(
            Vec3::new(middle, 80.0, middle - 60.0),
            Vec3::new(middle, 0.0, middle),
            Vec3::Y,
        ),
    );
    Ok(LiveScene {
        scene,
        heights,
        terrain_mesh,
        figures,
        pending_figures: BTreeMap::new(),
        banners,
        banner_models,
        banner_model_of,
        banner_frame,
        rally,
        building_flags,
        object_anims,
        working_cells,
        object_states,
        state_playing,
        open_models,
        base_transforms,
        models,
        model_of,
        marker_of,
        spare_nodes: Vec::new(),
        spare_meshes: BTreeMap::new(),
        preloaded: BTreeMap::new(),
        sheets: crate::black_sheet::BlackSheets::default(),
        building_bones: BTreeMap::new(),
        building_animals: crate::building_effects::BuildingAnimals::default(),
        work: crate::work_pose::WorkPoses::default(),
        collapse: crate::collapse::CollapseFx::default(),
        buildup: crate::buildup::BuildUpFx::default(),
        birds: crate::birds::Birds::default(),
        soils,
        source,
        ground_numbers,
    })
}

/// Draw one frame of a live scene without a window. `transforms` has one entry per scene node
/// (a short slice leaves the rest at their build-time place). `Ok(None)` when this machine has
/// no GPU adapter.
pub fn render_live_offscreen(
    live: &LiveScene,
    camera: Camera,
    transforms: &[Mat4],
    updates: &[MeshUpdate],
    width: u32,
    height: u32,
) -> R<Option<Frame>> {
    render_live_offscreen_with(live, camera, transforms, updates, None, width, height)
}

/// The device the offscreen frames are drawn with, made once per process: a run that captures
/// many frames (`openforce run --smoke --effects`) would otherwise make a device per frame, and
/// a process runs out of them after some dozens.
fn offscreen_context() -> R<Option<&'static GpuContext>> {
    static CONTEXT: std::sync::OnceLock<Option<GpuContext>> = std::sync::OnceLock::new();
    if let Some(made) = CONTEXT.get() {
        return Ok(made.as_ref());
    }
    let made = GpuContext::create()?;
    Ok(CONTEXT.get_or_init(|| made).as_ref())
}

/// The visual effects of an offscreen frame: the art, the frame's batch and the faded nodes.
pub type OffscreenEffects<'a> = (
    &'a crate::effects::EffectArt,
    crate::effects::EffectBatch,
    &'a [(usize, f32)],
);

/// [`render_live_offscreen`] with the frame's visual effects (EFFECT-01-11).
pub fn render_live_offscreen_with(
    live: &LiveScene,
    camera: Camera,
    transforms: &[Mat4],
    updates: &[MeshUpdate],
    effects: Option<OffscreenEffects<'_>>,
    width: u32,
    height: u32,
) -> R<Option<Frame>> {
    render_live_offscreen_lit(
        live, camera, transforms, updates, effects, None, width, height,
    )
}

/// [`render_live_offscreen_with`] under an explicit light (a tool's sun and shadow map; `None`
/// keeps the neutral light).
#[allow(clippy::too_many_arguments)]
pub fn render_live_offscreen_lit(
    live: &LiveScene,
    camera: Camera,
    transforms: &[Mat4],
    updates: &[MeshUpdate],
    effects: Option<OffscreenEffects<'_>>,
    light: Option<crate::lighting::SceneLight>,
    width: u32,
    height: u32,
) -> R<Option<Frame>> {
    let _gpu = crate::capture::gpu_lock();
    let Some(context) = offscreen_context()? else {
        return Ok(None);
    };
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut renderer = GpuRenderer::new(context, &live.scene, format)?;
    // A streamed scene (PERF-01-RAM) holds no texture pixels: they are read and uploaded here,
    // as the window does at a scene change.
    if live.scene.textures.iter().any(|t| t.pixels_released()) {
        let uploader = |name: &str| live.texture_bytes(name);
        renderer.upload_released(&context.device, &context.queue, &live.scene, &uploader);
    }
    renderer.set_node_transforms(&live.base_transforms);
    renderer.set_node_transforms(transforms);
    renderer.set_node_looks(&live.node_looks());
    if let Some(light) = light {
        renderer.set_light(light);
    }
    if let Some((art, batch, fades)) = effects {
        renderer.attach_effects(context, art)?;
        renderer.set_effect_batch(batch);
        renderer.set_node_fades(fades);
    }
    for update in updates {
        renderer.apply_mesh_update(&context.queue, update);
    }
    renderer.set_camera(camera);
    // A pinned animation clock (`OPENFORCE_CAPTURE_CLOCK`, seconds): the water, the wind and the
    // cloud drift come from it, not from the wall time since the renderer was built, so two
    // captures of the same scene (streaming on and off) show the same moment.
    if let Some(clock) = std::env::var("OPENFORCE_CAPTURE_CLOCK")
        .ok()
        .and_then(|v| v.trim().parse::<f32>().ok())
    {
        renderer.set_clock(Some(clock));
        // The weather machine's clock too (the wind, the cloud drift, the wet maps): the same
        // moment as the water's.
        renderer.set_weather_clock((clock / 0.1).max(0.0) as u64);
    }
    let frame = renderer.render_offscreen(
        &context.device,
        &context.queue,
        &live.scene,
        width,
        height,
        format,
    )?;
    // The device outlives the frame: release the renderer's resources now.
    drop(renderer);
    let _ = context.device.poll(wgpu::PollType::Wait {
        submission_index: None,
        timeout: None,
    });
    Ok(Some(frame))
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use sf_game::{Figure, JobTable, MapGrid};

    /// `RENDER-01-83`: a ground's generated normal map is named for the ground, not its chart
    /// level - the HD ground copy is `<stem>_l8.ktx2` while the map is `<stem>_n.ktx2`
    /// (`sf_convert::normal::output_stem`), and its name is lowercased (a `...D` row reads `D`).
    #[test]
    fn a_ground_normal_map_is_named_for_the_ground_not_its_chart_level() {
        assert_eq!(
            GroundRows::normal_stem("textures_hd/landscape_island_002_grassd_l8.ktx2"),
            "landscape_island_002_grassd"
        );
        assert_eq!(
            GroundRows::normal_stem("landscape_island_002_grassD.dds"),
            "landscape_island_002_grassd"
        );
        assert_eq!(
            GroundRows::normal_stem("landscape_island_002_grassd"),
            "landscape_island_002_grassd"
        );
        // Only a trailing `_l` and digits are a chart level; any other `_l` stays.
        assert_eq!(
            GroundRows::normal_stem("landscape_island_00l_grass_l12"),
            "landscape_island_00l_grass"
        );
        assert_eq!(
            GroundRows::normal_stem("landscape_island_lake_water_bm"),
            "landscape_island_lake_water_bm"
        );
    }

    /// O5-33 (RENDER-01-T1): the owner's HD folder had the dry-mud base upscaled and its `...D`
    /// strip map not, and the ground drew as HD patches over blurred strips. One missing ground
    /// puts every ground on the shipped tier; a complete set draws HD; names without shipped
    /// levels (not the terrain's) do not count.
    #[test]
    fn the_terrain_takes_every_ground_from_one_tier() {
        let shipped = |path: &str| {
            [
                "texture/terrain/landscape_island_074_drymud_l8.tga",
                "texture/terrain/landscape_island_074_drymudd_l8.tga",
                "texture/terrain/landscape_island_002_grass_l8.tga",
            ]
            .contains(&path)
        };
        let names = [
            "landscape_island_074_drymud",
            "landscape_island_074_drymudD",
            "landscape_island_002_grass",
            "landscape_island_002_grass",
            "not_a_ground",
        ];
        // The owner's folder: the D strip has no HD copy.
        let gap = |file: &str| file != "landscape_island_074_drymudd_l8.tga";
        let (hd, missing) = ground_tier(names, shipped, gap, |_| false);
        assert!(
            !hd,
            "one ground without an HD copy keeps every ground shipped"
        );
        assert_eq!(missing, vec!["landscape_island_074_drymudd".to_string()]);
        // The same gap on a ground that looks the same in both tiers is none.
        let blank = |name: &str| names[1].eq_ignore_ascii_case(name);
        assert!(ground_tier(names, shipped, gap, blank).0);
        // Complete: HD.
        let (hd, missing) = ground_tier(names, shipped, |_| true, |_| false);
        assert!(hd);
        assert!(missing.is_empty());
        // HD off or an empty folder: shipped, every ground listed.
        let (hd, missing) = ground_tier(names, shipped, |_| false, |_| false);
        assert!(!hd);
        assert_eq!(missing.len(), 3);
        // No terrain grounds at all: never HD.
        assert_eq!(
            ground_tier(["x"], shipped, |_| true, |_| false),
            (false, Vec::new())
        );
    }

    fn world() -> World {
        let mut w = World::new(MapGrid::flat(8), JobTable::from_millis(&[]));
        w.insert(
            3,
            Figure {
                cell: Cell::new(2, 3),
                destination: Cell::new(2, 3),
                owner: 1,
                ..Figure::default()
            },
        );
        w
    }

    #[test]
    fn the_record_scale_clamps_like_the_engine_and_falls_back_when_unset() {
        // 0x007DA4B0: clamp to [50, 200] percent, / 100; 0 = the record carries none.
        assert_eq!(record_scale(0), None);
        let close = |got: Option<f32>, want: f32| {
            assert!((got.unwrap() - want).abs() < 1e-5, "{got:?} != {want}");
        };
        close(record_scale(100), 1.0);
        close(record_scale(130), 1.3);
        close(record_scale(40), 0.5);
        close(record_scale(250), 2.0);
    }

    #[test]
    fn a_working_body_starts_its_movie_at_the_works_own_phase() {
        // 0x0089D330: time = now - key 0x25 / 10. A work already 2.5 s old when the window first
        // sees it plays from 2.5 s, not from the first frame (base: `since` = the render second).
        let first = seeded_since(None, 100.0, 2.5);
        assert!((100.0 - first - 2.5).abs() < 1e-5);
        // Frames that agree with the work's age keep the start.
        assert_eq!(seeded_since(Some(first), 100.1, 2.6), first);
        // A new cycle (age back at 0) restarts the movie.
        assert!((seeded_since(Some(first), 104.0, 0.0) - 104.0).abs() < 1e-5);
    }

    #[test]
    fn dropping_a_playing_lid_stops_counting_it() {
        // A `ChangeObject` over a chest whose lid is still opening must not leave the counter
        // (`state_playing`, which gates the whole state pass) stuck above zero (round 48).
        let mut live = build_live_scene(&world(), Some(3)).unwrap();
        let cell = Cell::new(5, 5);
        live.object_states.push(ObjectState {
            node: 0,
            mesh: 0,
            kind: 867,
            cell,
            mesh_stem: "nature_prop_treasurechest".into(),
            rig: "nature_prop_treasurechest".into(),
            open: "nature_prop_treasurechest_open".into(),
            play: Some(StatePlay {
                since: Some(1.0),
                frame: 0,
                done: false,
            }),
        });
        live.state_playing = 1;
        live.drop_object_state(cell);
        assert!(live.object_states.is_empty());
        assert_eq!(live.state_playing, 0, "the dropped lid stops counting");
        // A cell that held no state object changes nothing.
        live.drop_object_state(cell);
        assert_eq!(live.state_playing, 0);
    }

    #[test]
    fn a_ground_texture_repeats_every_tiling_cells_and_stays_on_the_cell_grid() {
        // MAP-01-T2 (round 48): uv = cell / TilingU (0x008A34F0's 1 / (tiling * 1.4) times the
        // vertex's cell * 1.4). The shader's `...D` uv is `cell / repeat` and its base uv that
        // times `base_repeats`.
        let (repeat, base_repeats) = ground_periods(16.0, 4.0);
        assert_eq!((repeat, base_repeats), (4.0, 0.25));
        let d_uv = |cell: f32| cell / repeat;
        let base_uv = |cell: f32| cell / repeat * base_repeats;
        // A texel feature at a cell corner comes back on a cell corner: the `...D` map's
        // origin every 4 cells, the base map's every 16, both at cell 0 (no half-cell shift).
        for corner in [0.0_f32, 4.0, 8.0, 12.0, 16.0, 32.0] {
            assert_eq!(d_uv(corner).fract(), 0.0, "...D origin at cell {corner}");
        }
        for corner in [0.0_f32, 16.0, 32.0, 48.0] {
            assert_eq!(base_uv(corner).fract(), 0.0, "base origin at cell {corner}");
        }
        // The base map does not come back within one `...D` repeat (the old 16/4 reading
        // stamped it once per cell).
        assert_eq!(base_uv(1.0), 1.0 / 16.0);
        assert!(base_uv(4.0) < 1.0);
        // Unreadable blocks fall back to the shipped values.
        assert_eq!(ground_periods(0.0, f32::NAN), (4.0, 0.25));
    }

    #[test]
    fn the_live_scene_has_a_terrain_node_and_one_node_per_figure() {
        let live = build_live_scene(&world(), Some(3)).unwrap();
        assert_eq!(live.scene.nodes.len(), 2);
        assert_eq!(live.figures.len(), 1);
        assert_eq!((live.figures[0].index, live.figures[0].node), (3, 1));
        assert!(live.figures[0].model.is_none());
        assert_eq!(live.base_transforms.len(), 2);
        assert!(live.scene.stats.has_geometry());
    }

    #[test]
    fn a_taken_over_figure_slot_reuses_its_hidden_node_and_mesh() {
        // RENDER-01-29 (the long-session leak): a slot taken over by another unit used to append
        // a node and a mesh, and the retired pair stayed in the scene for good.
        let world = world();
        let mut live = build_live_scene(&world, Some(3)).unwrap();
        let newcomer = Figure {
            cell: Cell::new(4, 4),
            destination: Cell::new(4, 4),
            owner: 1,
            ..Figure::default()
        };
        // The first takeover makes the owner-colour box mesh once (the build coloured the slot as
        // the highlight); that shared mesh is not a per-takeover cost, so the count starts after it.
        live.retire_figure(0);
        live.push_figure(3, &newcomer, None, None, &world);
        let meshes_before = live.scene.meshes.len();
        for _ in 0..20 {
            live.retire_figure(0);
            let at = live.push_figure(3, &newcomer, None, None, &world);
            assert_eq!(live.figures[at].index, 3);
            assert_eq!(live.figures[at].node, 1, "the hidden node is taken over");
        }
        assert_eq!(live.scene.nodes.len(), 2, "no node is appended");
        assert_eq!(live.base_transforms.len(), 2);
        assert_eq!(
            live.scene.meshes.len(),
            meshes_before,
            "no mesh is appended"
        );
        assert_eq!(live.figures.len(), 1);
    }

    #[test]
    fn terrain_submeshes_partition_the_quads() {
        let live = build_live_scene(&world(), None).unwrap();
        let mesh = &live.scene.meshes[0];
        let total: usize = mesh.submeshes.iter().map(|s| s.index_count).sum();
        assert_eq!(total, 7 * 7 * 6);
        assert_eq!(mesh.indices.len(), total);
    }

    #[test]
    fn interpolation_runs_between_cells_and_heights() {
        let grid = HeightGrid::new(2, vec![0, 100, 0, 100]);
        let (x, y, z) = interpolated_position(&grid, Cell::new(0, 0), Cell::new(1, 0), 0.5);
        assert!((x - 0.7).abs() < 1e-5 && y == 0.0);
        assert!((z - 0.5).abs() < 1e-5);
        let (x, _, _) = interpolated_position(&grid, Cell::new(0, 0), Cell::new(1, 0), 7.0);
        assert!((x - 1.4).abs() < 1e-5, "t clamps");
    }

    #[test]
    fn the_triangle_surface_splits_even_and_odd_cells_along_opposite_diagonals() {
        // One raised corner. Cell (0,0) is even: diagonal (0,0)-(1,1); cell (1,0) is odd:
        // diagonal (1,0)-(0,1).
        let grid = HeightGrid::new(3, vec![0, 0, 0, 0, 100, 0, 0, 0, 0]);
        // Vertices read back exactly.
        assert_eq!(grid.surface_raw(1.0, 1.0), 100.0);
        assert_eq!(grid.surface_raw(0.0, 0.0), 0.0);
        // Mid-diagonal of the even cell (0,0): halfway between its (0,0) and (1,1) corners.
        assert!((grid.surface_raw(0.5, 0.5) - 50.0).abs() < 1e-4);
        // Mid-diagonal of the odd cell (1,0): halfway between (2,0) and (1,1).
        assert!((grid.surface_raw(1.5, 0.5) - 50.0).abs() < 1e-4);
        // Off the diagonal the two cells differ: (0.75, 0.25) of cell (0,0) is in the triangle
        // (0,0), (1,0), (1,1).
        assert!((grid.surface_raw(0.75, 0.25) - 25.0).abs() < 1e-4);
    }

    #[test]
    fn a_walkable_lift_raises_a_figure_and_interpolates_with_the_walk() {
        let mut grid = HeightGrid::new(2, vec![0; 4]);
        grid.set_lift(1, 0, 50);
        let (_, _, z) = interpolated_position(&grid, Cell::new(1, 0), Cell::new(1, 0), 1.0);
        assert!((z - 0.5).abs() < 1e-5);
        let (_, _, z) = interpolated_position(&grid, Cell::new(0, 0), Cell::new(1, 0), 0.5);
        assert!((z - 0.25).abs() < 1e-5);
    }

    #[test]
    fn a_figure_marker_sits_on_the_ground_in_renderer_space() {
        let m = figure_transform(2.8, 4.2, 3.0);
        let p = m.transform_point(Vec3::ZERO);
        assert!((p.x - 2.8).abs() < 1e-5);
        assert!((p.z - 4.2).abs() < 1e-5, "game y is renderer z");
        assert!(
            (p.y - 4.0).abs() < 1e-5,
            "centre is half a height above the ground"
        );
    }

    /// A figure without a model draws the marker box. That box keeps its own colour (the owner
    /// colour, or the hero's yellow highlight) whatever the scene's light does: it is an overlay
    /// marker, not a lit surface. A lit box lost the highlight's yellow to the light and read as
    /// terrain (markers-r48, the `a_greyfell_frame_shows_terrain_and_the_hero` failure).
    #[test]
    fn a_figure_marker_is_drawn_unlit() {
        for highlight in [Some(3u16), None] {
            let live = build_live_scene(&world(), highlight).unwrap();
            let figure = live.figures.first().expect("the marked figure");
            let mesh = live.scene.meshes.get(figure.mesh).expect("the marker mesh");
            assert!(!mesh.submeshes.is_empty());
            assert!(
                mesh.submeshes.iter().all(|s| live
                    .scene
                    .materials
                    .get(s.material)
                    .is_some_and(|m| m.unlit)),
                "the marker box is an unlit overlay marker (highlight {highlight:?})"
            );
        }
    }

    #[test]
    fn tile_slots_follow_the_table_entry() {
        let mut base = [0u8; 14];
        base[0] = 11;
        base[7] = 11;
        assert_eq!(tile_texture_slot(&base), Some(11));
        // An edge variant (slot 42, base tile 11) is the same ground as its base.
        let mut edge = [0u8; 14];
        edge[0] = 42;
        edge[7] = 11;
        assert_eq!(tile_texture_slot(&edge), Some(11));
        // A mixed tile keeps its first texture; a tile with none has no slot.
        let mut mix = [0u8; 14];
        mix[0] = 28;
        mix[7] = 32;
        assert_eq!(tile_texture_slot(&mix), Some(28));
        assert_eq!(tile_texture_slot(&[0u8; 14]), None);
    }
}
