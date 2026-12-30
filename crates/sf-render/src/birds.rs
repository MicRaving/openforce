// SPDX-License-Identifier: GPL-3.0-or-later
//! Birds over the map (BIRDS-01, restored content): the cut bird of SpellForce 1.66 flies again.
//!
//! **What the original ships** (`docs/spec/BIRDS-01.md`): a skinned bird - `mesh/figure_animal_bird.msb`
//! (+ `_normal`), its rig `animation/figure_animal_bird.bor` with the skin binding
//! `skinning/b20/figure_animal_bird.bsi`, one clip `animation/figure_animal_bird_fly.bob` and the
//! texture `texture/figure_animal_bird.dds` - and a GameData unit for it (unit 347 "Bird", creature
//! 527, race 127 `kGtRaceBird` "Animal Bird"). **What it does not ship**: a figure library row
//! (`object_figure_init.lua` registers no `figure_animal_bird`), a map that places unit 347 (none of
//! the 324 corpus maps), a script that spawns it, and any engine code that flies a figure or keeps
//! an ambient flock (no string, RTTI, assert or race test for it in the v1.66 executable). The
//! bird's chest item 402 `ItemChestFakeBirdNormal` was even repointed to the cow's mesh in
//! `sql_item`. So the bird is **assets only**: how the original would have driven it is not in the
//! data, and every flight rule below is **ours** (BIRDS-01-5..9).
//!
//! **What this layer is** (ours): a render-side ambient layer, no sim effect and no gameplay. Flocks
//! are laid out once per map from a seed of the map's own name ([`layout`]), each bird's place is a
//! pure function of `(flock, bird, the run's animation clock)` ([`bird_at`]), so a pinned capture
//! shows one moment and `--twice` reproduces it. The wings beat with the shipped fly clip, posed on
//! the CPU into [`PHASES`] shared meshes (a bird takes the phase of its index), as the farm animals
//! are. The nodes are [`NodeKind::Debris`] nodes: drawn like objects, moving shadow casters, no
//! walking surface, rain shelter or camera obstacle.
//!
//! The switch is the Graphics page's `Graphic.Birds` row (`sf_ui::options_birds`), **off by default**:
//! the engine never had them on.

use crate::anim::Animation;
use crate::art::{Art, Recipe};
use crate::figure_anim::{ClipKind, Grip};
use crate::figure_model::{FigureModel, MESH_FORWARD_YAW};
use crate::live::{hidden_transform, pose_rate, LiveScene, MeshUpdate};
use crate::math::{Mat4, Vec3};
use crate::scene::{Material, Mesh, Node, NodeKind, TextureData, Vertex};
use crate::std_camera::{to_render, CELL_SIZE};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// The bird's mesh stem (`mesh/` and `skinning/b20/`) and rig (`animation/<stem>.bor`).
pub const MESH: &str = "figure_animal_bird";
/// The bird's one clip: the wings' beat.
pub const CLIP: &str = "figure_animal_bird_fly";
/// The GameData unit the bird was (chunk 2024 unit 347 "Bird", creature 527, race 127).
pub const UNIT: u16 = 347;

/// How many wing phases are posed (the shared meshes): a bird takes phase `index % PHASES`.
pub const PHASES: usize = 6;
/// The spacing of the flock grid, world metres: one flock per `SPACING x SPACING` square (ours).
pub const SPACING: f32 = 64.0;
/// The most flocks a map gets (ours; a 1024-cell map would otherwise ask for 500).
pub const MAX_FLOCKS: usize = 64;
/// The birds of one flock, smallest and largest (ours).
pub const FLOCK_MIN: usize = 3;
pub const FLOCK_MAX: usize = 6;
/// The flight's clearance over the ground under the flock, metres, low and high (ours): above
/// the crowns of the shipped trees and under the standard camera.
pub const CLEARANCE: (f32, f32) = (11.0, 17.0);
/// The radius of a flock's circle, metres (ours).
pub const RADIUS: (f32, f32) = (9.0, 18.0);
/// The birds' air speed, metres per second (ours).
pub const SPEED: (f32, f32) = (5.0, 8.0);
/// The radius and the period, seconds, of the slow drift of a flock's centre (ours).
pub const DRIFT: (f32, f32) = (12.0, 90.0);
/// The most a bird leans into its turn, radians (ours).
pub const MAX_BANK: f32 = 0.55;

/// The switch's default (BIRDS-01-10): off, because the engine never flew them.
pub const DEFAULT_ON: bool = false;

static ENABLED: AtomicBool = AtomicBool::new(DEFAULT_ON);
static LAST_FLOCKS: AtomicU32 = AtomicU32::new(0);
static LAST_BIRDS: AtomicU32 = AtomicU32::new(0);
static LAST_SHOWN: AtomicU32 = AtomicU32::new(0);

/// Switch the birds on or off (`Graphic.Birds`, default off). Applied at once: a scene built with
/// them on hides its birds when they are switched off, and a scene without them gains them on the
/// next sync when they are switched on.
pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// Whether the birds fly.
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// What the last drawn frame placed: the map's flocks, its birds and how many of them were shown
/// (0 with the switch off). The scenario probe's `render.birds`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BirdStats {
    pub flocks: u32,
    pub birds: u32,
    pub shown: u32,
}

/// The last frame's [`BirdStats`].
pub fn last_stats() -> BirdStats {
    BirdStats {
        flocks: LAST_FLOCKS.load(Ordering::Relaxed),
        birds: LAST_BIRDS.load(Ordering::Relaxed),
        shown: LAST_SHOWN.load(Ordering::Relaxed),
    }
}

/// The seed of a map's flocks: FNV-1a of its file stem, lower case (the same map always gets the
/// same flocks).
pub fn map_seed(stem: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in stem.bytes().map(|b| b.to_ascii_lowercase()) {
        h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// A small deterministic stream (splitmix64): the layout's own, never the sim's RNG.
struct Stream(u64);

impl Stream {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A value in `[0, 1)`.
    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }

    fn range(&mut self, (lo, hi): (f32, f32)) -> f32 {
        lo + (hi - lo) * self.unit()
    }
}

/// One bird's place in its flock.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Member {
    /// Its angle behind the flock's lead, radians.
    pub lag: f32,
    /// Its offset from the flock's radius, metres.
    pub radius: f32,
    /// Its offset from the flock's height, metres.
    pub height: f32,
    /// The phase of its slow rise and fall, radians.
    pub bob: f32,
}

/// One flock: a circle of birds whose centre drifts slowly.
#[derive(Clone, Debug, PartialEq)]
pub struct Flock {
    /// The circle's resting centre, game-space world metres.
    pub centre: [f32; 2],
    /// The circle's radius, metres.
    pub radius: f32,
    /// The clearance over the ground, metres.
    pub clearance: f32,
    /// The air speed, metres per second.
    pub speed: f32,
    /// `1.0` counter-clockwise, `-1.0` clockwise (seen from above).
    pub turn: f32,
    /// The lead's angle at clock 0, radians.
    pub start: f32,
    /// The centre's drift: radius (metres), period (seconds), phase (radians).
    pub drift: (f32, f32, f32),
    pub members: Vec<Member>,
}

/// The flocks of a map `cells` cells on a side (ours, BIRDS-01-6): one per [`SPACING`] square of
/// a jittered grid over the map's inner part (a margin of half a square), at most [`MAX_FLOCKS`]
/// (the squares are thinned evenly beyond that), each of [`FLOCK_MIN`]..=[`FLOCK_MAX`] birds. A
/// pure function of `(seed, cells)`.
pub fn layout(seed: u64, cells: u16) -> Vec<Flock> {
    let side = f32::from(cells) * CELL_SIZE;
    let squares = ((side / SPACING).floor() as usize).max(1);
    let total = squares * squares;
    let keep_every = total.div_ceil(MAX_FLOCKS).max(1);
    let mut rng = Stream(seed);
    let mut out = Vec::new();
    for n in 0..total {
        // Every square draws its numbers, kept or not, so thinning moves no other flock.
        let jitter = [rng.unit(), rng.unit()];
        let mut own = Stream(rng.next());
        if n % keep_every != 0 || out.len() >= MAX_FLOCKS {
            continue;
        }
        let (col, row) = ((n % squares) as f32, (n / squares) as f32);
        let square = side / squares as f32;
        let centre = [
            (col + 0.2 + 0.6 * jitter[0]) * square,
            (row + 0.2 + 0.6 * jitter[1]) * square,
        ];
        let radius = own.range(RADIUS);
        let count = FLOCK_MIN + (own.next() % (FLOCK_MAX - FLOCK_MIN + 1) as u64) as usize;
        let members = (0..count)
            .map(|i| Member {
                lag: i as f32 * 0.22 + own.range((0.0, 0.12)),
                radius: own.range((-2.0, 2.0)),
                height: own.range((-1.5, 1.5)),
                bob: own.range((0.0, std::f32::consts::TAU)),
            })
            .collect();
        out.push(Flock {
            centre,
            radius,
            clearance: own.range(CLEARANCE),
            speed: own.range(SPEED),
            turn: if own.next() & 1 == 0 { 1.0 } else { -1.0 },
            start: own.range((0.0, std::f32::consts::TAU)),
            drift: (
                own.range((DRIFT.0 * 0.5, DRIFT.0)),
                own.range((DRIFT.1 * 0.7, DRIFT.1 * 1.3)),
                own.range((0.0, std::f32::consts::TAU)),
            ),
            members,
        });
    }
    out
}

/// A bird's flight at one moment: where it is (game space, world metres, z up), the unit
/// direction it flies (game x, y) and how far it leans into the turn (radians, positive leans to
/// its left).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flight {
    pub at: [f32; 3],
    pub forward: [f32; 2],
    pub bank: f32,
}

/// Where the flock's centre is at `seconds`.
fn centre_at(flock: &Flock, seconds: f32) -> [f32; 2] {
    let (r, period, phase) = flock.drift;
    let a = phase + std::f32::consts::TAU * seconds / period.max(1.0);
    [flock.centre[0] + r * a.cos(), flock.centre[1] + r * a.sin()]
}

/// The bird's ground-plane place on its circle at `seconds` (no height).
fn ground_place(flock: &Flock, member: &Member, seconds: f32) -> [f32; 2] {
    let c = centre_at(flock, seconds);
    let r = (flock.radius + member.radius).max(2.0);
    let angle = flock.start + flock.turn * (flock.speed / flock.radius.max(1.0)) * seconds
        - flock.turn * member.lag;
    [c[0] + r * angle.cos(), c[1] + r * angle.sin()]
}

/// The bird `member` of `flock` at `seconds` of the run's animation clock (ours, BIRDS-01-7): on
/// its flock's circle, behind the lead by its lag; at the flock's clearance over the higher of
/// the ground under it and under the flock's centre, plus its own offset and a slow rise and fall
/// of 0.8 m; flying along the circle's tangent and leaning into the turn by the air speed's
/// centripetal angle, at most [`MAX_BANK`]. Continuous in `seconds`; `ground(x, y)` is the terrain
/// height at a game-space world point.
pub fn bird_at(
    flock: &Flock,
    member: &Member,
    seconds: f32,
    ground: &dyn Fn(f32, f32) -> f32,
) -> Flight {
    let seconds = if seconds.is_finite() { seconds } else { 0.0 };
    let p = ground_place(flock, member, seconds);
    let ahead = ground_place(flock, member, seconds + 0.05);
    let (dx, dy) = (ahead[0] - p[0], ahead[1] - p[1]);
    let len = dx.hypot(dy);
    let forward = if len > 1e-6 {
        [dx / len, dy / len]
    } else {
        [1.0, 0.0]
    };
    let c = centre_at(flock, seconds);
    let floor = ground(p[0], p[1]).max(ground(c[0], c[1]));
    let z = floor + flock.clearance + member.height + 0.8 * (0.7 * seconds + member.bob).sin();
    let r = (flock.radius + member.radius).max(2.0);
    let bank = (flock.speed * flock.speed / (9.81 * r))
        .atan()
        .min(MAX_BANK)
        * flock.turn;
    Flight {
        at: [p[0], p[1], z],
        forward,
        bank,
    }
}

/// The side of a sky-floor block, cells (ours, BIRDS-2).
pub const SKY_BLOCK: u16 = 4;
/// How far over the top of a building, a tree or any other placed object a bird keeps, metres
/// (ours, BIRDS-2): a flock's clearance is over the ground; over a tall object it rises to this
/// margin over its top.
pub const TOP_MARGIN: f32 = 3.0;

/// What a flock flies over (ours, BIRDS-2; the engine has no bird flight - its birds were cut and
/// no height rule for them is in the exe, BIRDS-01): per [`SKY_BLOCK`]-cell block, the highest
/// ground and the highest top of a placed object, each grown by one block to every side so a
/// flock rises before it reaches a cliff or a building, and read between block centres
/// (bilinear), so the climb is smooth.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SkyFloor {
    blocks: usize,
    ground: Vec<f32>,
    tops: Vec<f32>,
    /// The scene's node count it was built for (a placed or removed object rebuilds it).
    pub(crate) built_for: usize,
}

impl SkyFloor {
    /// Build the floor of a `size`-cell map from the terrain `ground(x, y)` (game space, metres)
    /// and the placed objects' top points (game-space x, y and top z, metres).
    pub fn build(size: u16, ground: &dyn Fn(f32, f32) -> f32, tops: &[[f32; 3]]) -> SkyFloor {
        let blocks = usize::from(size.div_ceil(SKY_BLOCK)).max(1);
        let block_m = f32::from(SKY_BLOCK) * CELL_SIZE;
        let mut g = vec![f32::NEG_INFINITY; blocks * blocks];
        for by in 0..blocks {
            for bx in 0..blocks {
                let mut high = f32::NEG_INFINITY;
                for sy in 0..=SKY_BLOCK {
                    for sx in 0..=SKY_BLOCK {
                        let x = (bx as f32 * f32::from(SKY_BLOCK) + f32::from(sx)) * CELL_SIZE;
                        let y = (by as f32 * f32::from(SKY_BLOCK) + f32::from(sy)) * CELL_SIZE;
                        high = high.max(ground(x, y));
                    }
                }
                if let Some(slot) = g.get_mut(by * blocks + bx) {
                    *slot = high;
                }
            }
        }
        let mut t = vec![f32::NEG_INFINITY; blocks * blocks];
        for p in tops {
            if !p.iter().all(|v| v.is_finite()) || p[0] < 0.0 || p[1] < 0.0 {
                continue;
            }
            let (bx, by) = ((p[0] / block_m) as usize, (p[1] / block_m) as usize);
            if bx < blocks && by < blocks {
                if let Some(slot) = t.get_mut(by * blocks + bx) {
                    *slot = slot.max(p[2]);
                }
            }
        }
        SkyFloor {
            blocks,
            ground: grow(&g, blocks),
            tops: grow(&t, blocks),
            built_for: 0,
        }
    }

    /// The grown ground at a game-space point, metres.
    pub fn ground(&self, x: f32, y: f32) -> f32 {
        self.sample(&self.ground, x, y)
    }

    /// The grown object top at a game-space point, metres (`-inf` where none stands near).
    pub fn top(&self, x: f32, y: f32) -> f32 {
        self.sample(&self.tops, x, y)
    }

    fn sample(&self, grid: &[f32], x: f32, y: f32) -> f32 {
        if self.blocks == 0 {
            return f32::NEG_INFINITY;
        }
        let block_m = f32::from(SKY_BLOCK) * CELL_SIZE;
        let last = (self.blocks - 1) as f32;
        let gx = (x / block_m - 0.5).clamp(0.0, last);
        let gy = (y / block_m - 0.5).clamp(0.0, last);
        let (x0, y0) = (gx.floor(), gy.floor());
        let (fx, fy) = (gx - x0, gy - y0);
        let at = |dx: f32, dy: f32| {
            let (ix, iy) = (
                ((x0 + dx).min(last)) as usize,
                ((y0 + dy).min(last)) as usize,
            );
            grid.get(iy * self.blocks + ix)
                .copied()
                .unwrap_or(f32::NEG_INFINITY)
        };
        let corners = [at(0.0, 0.0), at(1.0, 0.0), at(0.0, 1.0), at(1.0, 1.0)];
        // A corner with nothing on it (no object near) reads as the lowest real corner, so an
        // object's rise fades out over one block instead of standing as a wall of -inf.
        let low = corners
            .iter()
            .copied()
            .filter(|v| v.is_finite())
            .fold(f32::INFINITY, f32::min);
        if !low.is_finite() {
            return f32::NEG_INFINITY;
        }
        let c = corners.map(|v| if v.is_finite() { v } else { low });
        let top = c[0] * (1.0 - fx) + c[1] * fx;
        let bottom = c[2] * (1.0 - fx) + c[3] * fx;
        top * (1.0 - fy) + bottom * fy
    }
}

/// Each block's value raised to the highest of its eight neighbours'.
fn grow(grid: &[f32], blocks: usize) -> Vec<f32> {
    let mut out = grid.to_vec();
    for by in 0..blocks {
        for bx in 0..blocks {
            let mut high = f32::NEG_INFINITY;
            for ny in by.saturating_sub(1)..=(by + 1).min(blocks - 1) {
                for nx in bx.saturating_sub(1)..=(bx + 1).min(blocks - 1) {
                    high = high.max(grid.get(ny * blocks + nx).copied().unwrap_or(high));
                }
            }
            if let Some(slot) = out.get_mut(by * blocks + bx) {
                *slot = high;
            }
        }
    }
    out
}

/// The bird `member` of `flock` at `seconds` over `sky` (ours, BIRDS-2): [`bird_at`] over the
/// grown ground, raised where needed to [`TOP_MARGIN`] over the grown object tops (plus its own
/// offset and the slow rise and fall, so a flock keeps its shape over a roof).
pub fn bird_over(flock: &Flock, member: &Member, seconds: f32, sky: &SkyFloor) -> Flight {
    let ground = |x: f32, y: f32| sky.ground(x, y);
    let mut flight = bird_at(flock, member, seconds, &ground);
    let s = if seconds.is_finite() { seconds } else { 0.0 };
    let wave = member.height.max(0.0) + 0.8 * (0.7 * s + member.bob).sin();
    let top = sky.top(flight.at[0], flight.at[1]);
    if top.is_finite() {
        flight.at[2] = flight.at[2].max(top + TOP_MARGIN + 0.8 + wave);
    }
    flight
}
/// The node transform of a bird in flight: the posed mesh (which faces the figures' authored
/// forward, game -y = render -z, [`MESH_FORWARD_YAW`]) turned to fly along `forward`, leaned by
/// `bank` about that direction, at `at`. A rotation (no scale: the model carries its size).
pub fn flight_transform(flight: &Flight) -> Mat4 {
    let f = Vec3::new(flight.forward[0], 0.0, flight.forward[1])
        .normalize_or(Vec3::new(0.0, 0.0, -1.0));
    let world_up = Vec3::Y;
    // The level side axis, then the up leaned about the forward axis.
    let side = world_up.cross(f).normalize_or(Vec3::new(1.0, 0.0, 0.0));
    let (s, c) = flight.bank.sin_cos();
    let up = Vec3::new(
        world_up.x * c + side.x * s,
        world_up.y * c + side.y * s,
        world_up.z * c + side.z * s,
    );
    // The mesh's -z goes to `f`, so its +z to `-f`; its +x completes a rotation (x = y cross z).
    let back = f.scale(-1.0);
    let x = up.cross(back);
    let t = to_render(Vec3::from_array(flight.at));
    Mat4([
        [x.x, x.y, x.z, 0.0],
        [up.x, up.y, up.z, 0.0],
        [back.x, back.y, back.z, 0.0],
        [t.x, t.y, t.z, 1.0],
    ])
}

/// The bird's model: the skin built as the figure renderer builds a figure's (the `.bsi`
/// binding) and posed by the fly clip, drawn at the unit's own size.
pub(crate) struct BirdModel {
    model: FigureModel,
    textures: Vec<TextureData>,
}

impl BirdModel {
    /// Load the bird (`None` when a file is missing).
    pub(crate) fn load(art: &Art) -> Option<BirdModel> {
        let recipe = Recipe {
            meshes: vec![MESH.to_string()],
            animset: MESH.to_string(),
            attachments: Vec::new(),
            carry: Vec::new(),
            grip: Grip::default(),
            body_scale: 100,
            select_size: 120,
            additional_skins: false,
        };
        let clip: Animation = art.movie(&format!("animation/{CLIP}.bob"))?;
        // Its one clip and nothing else: the figure lookup's work/attack/walk/... names are not
        // shipped for the bird and would each log a miss (BIRDS-01-4).
        let mut model = FigureModel::load_with_clip(art, &recipe, ClipKind::Idle, clip)
            .ok()?
            .with_scale(art.unit_scale(UNIT));
        model.clip_duration(ClipKind::Idle)?;
        let textures = std::mem::take(&mut model.textures);
        Some(BirdModel { model, textures })
    }

    /// The fly clip's length, seconds.
    pub(crate) fn duration(&self) -> f32 {
        self.model.clip_duration(ClipKind::Idle).unwrap_or(0.0)
    }

    /// The bird posed `seconds` into the looped fly clip, facing the authored forward.
    pub(crate) fn pose(&self, seconds: f32) -> Vec<Vertex> {
        self.model
            .pose_looped(Some(ClipKind::Idle), seconds, MESH_FORWARD_YAW)
    }

    /// A scene mesh of the bird posed at `seconds`, named `name`.
    pub(crate) fn instance(&self, name: &str, seconds: f32) -> Mesh {
        let mut mesh = self.model.mesh.clone();
        mesh.name = name.to_string();
        mesh.skin = None;
        mesh.vertices = self.pose(seconds);
        mesh
    }

    pub(crate) fn materials(&self) -> Vec<Material> {
        self.model.materials.clone()
    }

    /// The bind mesh's height, metres (the corpus test's size check).
    pub(crate) fn size(&self) -> f32 {
        self.model.size()
    }
}

/// The birds of a live scene: the model, the map's flocks, one node per bird and the shared wing
/// meshes.
#[derive(Default)]
pub struct Birds {
    /// `None` until first asked for, `Some(None)` when the bird does not load.
    model: Option<Option<BirdModel>>,
    flocks: Vec<Flock>,
    /// Per bird, in flock order: its scene node and the flock and member it is.
    nodes: Vec<(usize, usize, usize)>,
    /// The scene mesh of each wing phase.
    meshes: Vec<usize>,
    /// The seed the nodes were laid out for (`None` before the first build).
    seed: Option<u64>,
    /// The pose frame last uploaded (1/30 s).
    frame: u32,
    /// What the flocks fly over (BIRDS-2).
    sky: SkyFloor,
}

impl Birds {
    /// The map's flocks (empty before the first build).
    pub fn flocks(&self) -> &[Flock] {
        &self.flocks
    }

    /// How many bird nodes the scene holds.
    pub fn count(&self) -> usize {
        self.nodes.len()
    }
}

/// The wing phase's offset into the clip, as a share of it.
fn phase_share(phase: usize) -> f32 {
    phase as f32 / PHASES as f32
}

impl LiveScene {
    /// Lay the birds out on the scene the first time they are on (BIRDS-01-8): the model, the
    /// map's flocks from `seed` ([`map_seed`] of the map's stem), [`PHASES`] wing meshes and one
    /// hidden node per bird. `true` when nodes were added (the caller rebuilds the renderer).
    /// Off, nothing is read or added; nodes once added stay and are hidden by
    /// [`LiveScene::bird_transforms`].
    pub fn sync_birds(&mut self, art: &Art, seed: u64) -> bool {
        if !enabled() {
            return false;
        }
        if self.birds.seed.is_some() {
            // A placed or removed object changes what the flocks fly over.
            if !self.birds.nodes.is_empty() && self.birds.sky.built_for != self.scene.nodes.len() {
                self.birds.sky = self.sky_floor();
            }
            return false;
        }
        let birds = &mut self.birds;
        let loaded = birds.model.get_or_insert_with(|| BirdModel::load(art));
        let Some(model) = loaded.as_ref() else {
            birds.seed = Some(seed);
            return false;
        };
        birds.seed = Some(seed);
        birds.flocks = layout(seed, self.heights.size());
        let duration = model.duration();
        for phase in 0..PHASES {
            let mesh = self.scene.add_model(
                model.instance(
                    &format!("bird wings {phase}"),
                    phase_share(phase) * duration,
                ),
                model.materials(),
                model.textures.clone(),
            );
            birds.meshes.push(mesh);
        }
        let mut index = 0usize;
        for (f, flock) in birds.flocks.iter().enumerate() {
            for m in 0..flock.members.len() {
                let Some(mesh) = birds.meshes.get(index % PHASES).copied() else {
                    continue;
                };
                self.scene.push_node(Node {
                    mesh,
                    transform: hidden_transform(),
                    kind: NodeKind::Debris,
                    label: format!("bird {f}.{m}"),
                    skinned: false,
                });
                self.base_transforms.push(hidden_transform());
                birds.nodes.push((self.scene.nodes.len() - 1, f, m));
                index += 1;
            }
        }
        birds.frame = u32::MAX;
        let added = !birds.nodes.is_empty();
        if added {
            self.birds.sky = self.sky_floor();
        }
        added
    }

    /// The sky floor of the scene as it stands (BIRDS-2): the terrain and the top corners of every
    /// placed object's bounds.
    fn sky_floor(&self) -> SkyFloor {
        let heights = &self.heights;
        let ground = |x: f32, y: f32| heights.world_height(x, y);
        let mut bounds: std::collections::BTreeMap<usize, Option<(Vec3, Vec3)>> =
            std::collections::BTreeMap::new();
        let mut tops: Vec<[f32; 3]> = Vec::new();
        for (i, node) in self.scene.nodes.iter().enumerate() {
            if node.kind != NodeKind::Object {
                continue;
            }
            let Some((lo, hi)) = *bounds
                .entry(node.mesh)
                .or_insert_with(|| self.scene.mesh(node.mesh).and_then(Mesh::bounds))
            else {
                continue;
            };
            let transform = self
                .base_transforms
                .get(i)
                .copied()
                .unwrap_or(node.transform);
            let corners: Vec<Vec3> = [lo.x, hi.x]
                .into_iter()
                .flat_map(|x| {
                    [lo.z, hi.z]
                        .into_iter()
                        .flat_map(move |z| [lo.y, hi.y].map(|y| Vec3::new(x, y, z)))
                })
                .map(|p| transform.transform_point(p))
                .collect();
            let top = corners
                .iter()
                .map(|p| p.y)
                .fold(f32::NEG_INFINITY, f32::max);
            // Render space is (x, up, game y).
            tops.extend(corners.iter().map(|p| [p.x, p.z, top]));
        }
        let mut sky = SkyFloor::build(self.heights.size(), &ground, &tops);
        sky.built_for = self.scene.nodes.len();
        sky
    }
    /// The bird leading the flock nearest `eye` (game space) at `seconds`, within `reach`: where a
    /// flock's call comes from (SOUND-01-51). A flock over a place that is not `known` is not looked
    /// at. `None` with the switch off or no flock near.
    pub fn nearest_flock(
        &self,
        seconds: f32,
        eye: [f32; 3],
        reach: f32,
        known: impl Fn([f32; 3]) -> bool,
    ) -> Option<[f32; 3]> {
        if !enabled() || self.birds.nodes.is_empty() {
            return None;
        }
        let leaders = self.birds.flocks.iter().filter_map(|flock| {
            let at = bird_over(flock, flock.members.first()?, seconds, &self.birds.sky).at;
            let far = Vec3::from_array(at) - Vec3::from_array(eye);
            Some((far.dot(far), at))
        });
        leaders
            .filter(|(d, at)| *d <= reach * reach && known(*at))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, at)| at)
    }

    /// Write this frame's bird transforms into `transforms` (the frame's copy of the base
    /// transforms) at `seconds` of the animation clock: each bird where [`bird_at`] puts it, or
    /// hidden with the switch off. Records [`last_stats`].
    pub fn bird_transforms(&self, seconds: f32, transforms: &mut [Mat4]) {
        let on = enabled();
        let sky = &self.birds.sky;
        let mut shown = 0u32;
        for (node, f, m) in &self.birds.nodes {
            let Some(slot) = transforms.get_mut(*node) else {
                continue;
            };
            let flight = self
                .birds
                .flocks
                .get(*f)
                .and_then(|flock| flock.members.get(*m).map(|member| (flock, member)))
                .filter(|_| on)
                .map(|(flock, member)| bird_over(flock, member, seconds, sky));
            *slot = match flight {
                Some(flight) => {
                    shown += 1;
                    flight_transform(&flight)
                }
                None => hidden_transform(),
            };
        }
        LAST_FLOCKS.store(self.birds.flocks.len() as u32, Ordering::Relaxed);
        LAST_BIRDS.store(self.birds.nodes.len() as u32, Ordering::Relaxed);
        LAST_SHOWN.store(shown, Ordering::Relaxed);
    }

    /// The wing meshes' poses at `seconds` (BIRDS-01-9): phase `k` is `k / PHASES` of the clip
    /// ahead, quantised to the figures' pose rate; nothing while the switch is off or the frame
    /// did not change.
    pub fn bird_updates(&mut self, seconds: f32) -> Vec<MeshUpdate> {
        if !enabled() || self.birds.nodes.is_empty() {
            return Vec::new();
        }
        let frame = (seconds.max(0.0) * pose_rate()) as u32;
        if frame == self.birds.frame {
            return Vec::new();
        }
        self.birds.frame = frame;
        let Some(Some(model)) = self.birds.model.as_ref() else {
            return Vec::new();
        };
        let duration = model.duration();
        let time = frame as f32 / pose_rate();
        let mut out = Vec::new();
        for (phase, mesh) in self.birds.meshes.iter().enumerate() {
            let verts = model.pose(time + phase_share(phase) * duration);
            if let Some(scene_mesh) = self
                .scene
                .meshes
                .get_mut(*mesh)
                .map(std::sync::Arc::make_mut)
            {
                if scene_mesh.vertices.len() == verts.len() {
                    scene_mesh.vertices.copy_from_slice(&verts);
                }
            }
            out.push(MeshUpdate::vertices(*mesh, 0, verts));
        }
        out
    }

    /// The bird model's bind size, `None` when it does not load (the corpus test).
    pub fn bird_model_size(&mut self, art: &Art) -> Option<(f32, f32)> {
        let loaded = self.birds.model.get_or_insert_with(|| BirdModel::load(art));
        loaded.as_ref().map(|m| (m.size(), m.duration()))
    }

    /// The wing meshes' vertices at `seconds` (the corpus test: the wings move).
    pub fn bird_pose(&mut self, art: &Art, seconds: f32) -> Option<Vec<Vertex>> {
        let loaded = self.birds.model.get_or_insert_with(|| BirdModel::load(art));
        loaded.as_ref().map(|m| m.pose(seconds))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn flat(_: f32, _: f32) -> f32 {
        2.0
    }

    #[test]
    fn the_layout_is_a_function_of_the_seed_and_the_map() {
        let a = layout(map_seed("000_Greyfell"), 512);
        let b = layout(map_seed("000_greyfell"), 512);
        assert_eq!(a, b, "the same map (any case) gets the same flocks");
        assert_ne!(
            a,
            layout(map_seed("P1_Liannon"), 512),
            "another map, other flocks"
        );
        assert!(!a.is_empty() && a.len() <= MAX_FLOCKS);
    }

    /// BIRDS-2 (ours): a flock rises before a cliff (the grown ground) and keeps
    /// [`TOP_MARGIN`] over a tall building's top, smoothly; over open flat ground the sky floor
    /// changes nothing.
    #[test]
    fn a_flock_climbs_before_a_cliff_and_clears_a_roof() {
        // A cliff: 0 m west of x = 100, 30 m east of it.
        let cliff = |x: f32, _y: f32| if x < 100.0 { 0.0 } else { 30.0 };
        let sky = SkyFloor::build(256, &cliff, &[]);
        // One block (5.6 m) and a half short of the edge the floor already stands high.
        assert!(sky.ground(92.0, 50.0) > 20.0, "{}", sky.ground(92.0, 50.0));
        assert!(
            sky.ground(60.0, 50.0) < 1e-3,
            "far from it, the plain's own"
        );
        // Continuous across the climb.
        let mut last = sky.ground(70.0, 50.0);
        let mut x = 70.0;
        while x < 100.0 {
            x += 0.1;
            let now = sky.ground(x, 50.0);
            assert!((now - last).abs() < 1.0, "a jump at {x}: {last} -> {now}");
            last = now;
        }
        // A 25 m tower at (200, 200) on flat ground: a bird circling over it keeps the margin.
        let flat = |_: f32, _: f32| 0.0;
        let tower = SkyFloor::build(256, &flat, &[[200.0, 200.0, 25.0]]);
        let mut flock = layout(3, 256).remove(0);
        flock.centre = [200.0, 200.0];
        flock.drift = (0.0, 1.0, 0.0);
        for member in &flock.members {
            for t in 0..40 {
                let f = bird_over(&flock, member, t as f32 * 0.5, &tower);
                let top = tower.top(f.at[0], f.at[1]);
                if top.is_finite() {
                    assert!(f.at[2] >= top + TOP_MARGIN - 1e-3, "{:?} over {top}", f.at);
                }
            }
        }
        // Open flat ground: the same flight as before.
        let open = SkyFloor::build(256, &flat, &[]);
        let member = &flock.members[0];
        let plain = bird_at(&flock, member, 3.0, &flat);
        assert_eq!(bird_over(&flock, member, 3.0, &open), plain);
    }
    #[test]
    fn a_map_gets_one_flock_per_square_up_to_the_cap() {
        // 256 cells = 358.4 m: 5 squares a side, 25 flocks.
        assert_eq!(layout(1, 256).len(), 25);
        // 1024 cells = 1433.6 m: 22 squares a side = 484, thinned to the cap.
        let big = layout(1, 1024);
        assert!(
            big.len() <= MAX_FLOCKS && big.len() >= MAX_FLOCKS / 2,
            "{}",
            big.len()
        );
        // A tiny map still gets one.
        assert_eq!(layout(1, 16).len(), 1);
    }

    #[test]
    fn every_flock_lies_on_the_map_with_its_rules_in_range() {
        let cells = 384u16;
        let side = f32::from(cells) * CELL_SIZE;
        for flock in layout(7, cells) {
            assert!(
                (0.0..side).contains(&flock.centre[0]) && (0.0..side).contains(&flock.centre[1])
            );
            assert!((FLOCK_MIN..=FLOCK_MAX).contains(&flock.members.len()));
            assert!((RADIUS.0..=RADIUS.1).contains(&flock.radius));
            assert!((CLEARANCE.0..=CLEARANCE.1).contains(&flock.clearance));
            assert!((SPEED.0..=SPEED.1).contains(&flock.speed));
            assert!(flock.turn == 1.0 || flock.turn == -1.0);
        }
    }

    #[test]
    fn a_bird_flies_above_the_ground_at_its_speed_and_continuously() {
        let flocks = layout(42, 256);
        let ground = |x: f32, y: f32| 3.0 + 0.05 * x + 0.02 * y;
        for flock in &flocks {
            for member in &flock.members {
                let mut last: Option<Flight> = None;
                for step in 0..400 {
                    let t = step as f32 * 0.05;
                    let f = bird_at(flock, member, t, &ground);
                    let floor = ground(f.at[0], f.at[1]);
                    assert!(
                        f.at[2] - floor >= CLEARANCE.0 - 1.5 - 0.8 - 1e-3,
                        "clearance"
                    );
                    assert!((f.forward[0].hypot(f.forward[1]) - 1.0).abs() < 1e-3);
                    assert!(f.bank.abs() <= MAX_BANK + 1e-6);
                    if let Some(p) = last {
                        let d = (f.at[0] - p.at[0]).hypot(f.at[1] - p.at[1]);
                        // The air speed plus the drift's, never a jump.
                        assert!(d < 0.05 * (SPEED.1 * 1.3 + 2.0), "a jump of {d} m");
                    }
                    last = Some(f);
                }
            }
        }
    }

    #[test]
    fn a_bird_flies_along_its_circle() {
        let flock = &layout(3, 256)[0];
        let member = &flock.members[0];
        let a = bird_at(flock, member, 10.0, &flat);
        let b = bird_at(flock, member, 10.1, &flat);
        let moved = [b.at[0] - a.at[0], b.at[1] - a.at[1]];
        let len = moved[0].hypot(moved[1]);
        let dot = (moved[0] * a.forward[0] + moved[1] * a.forward[1]) / len;
        assert!(dot > 0.95, "it flies where it faces: {dot}");
        // It leans into the turn: the bank's sign is the turn's.
        assert_eq!(a.bank.signum(), flock.turn);
    }

    #[test]
    fn the_flight_transform_turns_the_mesh_forward_onto_the_flight() {
        for forward in [[1.0, 0.0], [0.0, 1.0], [-0.6, 0.8], [0.0, -1.0]] {
            let t = flight_transform(&Flight {
                at: [10.0, 20.0, 5.0],
                forward,
                bank: 0.0,
            });
            // The mesh's authored forward is render -z (game -y, MESH_FORWARD_YAW).
            let f = t.transform_vector(Vec3::new(0.0, 0.0, -1.0));
            assert!(
                (f.x - forward[0]).abs() < 1e-5
                    && f.y.abs() < 1e-5
                    && (f.z - forward[1]).abs() < 1e-5,
                "{f:?}"
            );
            let up = t.transform_vector(Vec3::Y);
            assert!((up.y - 1.0).abs() < 1e-5, "level flight keeps up");
            // A rotation: the determinant is +1.
            let m = t.0;
            let det = m[0][0] * (m[1][1] * m[2][2] - m[2][1] * m[1][2])
                - m[1][0] * (m[0][1] * m[2][2] - m[2][1] * m[0][2])
                + m[2][0] * (m[0][1] * m[1][2] - m[1][1] * m[0][2]);
            assert!((det - 1.0).abs() < 1e-4, "det {det}");
            let p = t.transform_point(Vec3::ZERO);
            assert_eq!([p.x, p.y, p.z], [10.0, 5.0, 20.0], "placed in render space");
        }
        let banked = flight_transform(&Flight {
            at: [0.0; 3],
            forward: [1.0, 0.0],
            bank: 0.4,
        });
        let up = banked.transform_vector(Vec3::Y);
        assert!((up.y - 0.4f32.cos()).abs() < 1e-5, "leans by its bank");
    }

    #[test]
    fn the_switch_is_off_by_default_and_toggles() {
        // The engine never flew them: off unless asked for (BIRDS-01-10).
        const { assert!(!DEFAULT_ON) };
        set_enabled(true);
        assert!(enabled());
        set_enabled(false);
        assert!(!enabled());
    }

    #[test]
    fn the_seed_is_fnv_of_the_lower_case_stem() {
        assert_eq!(map_seed(""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(map_seed("AB"), map_seed("ab"));
    }
}
