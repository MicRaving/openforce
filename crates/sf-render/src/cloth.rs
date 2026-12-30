// SPDX-License-Identifier: GPL-3.0-or-later
//! Cloth for figures (ours, figure-r41; `docs/spec/RENDER-10-CLOTH.md`).
//!
//! Capes and the skirts of robes move with the body today: their vertices are skinned to the
//! body's bones (and, for a cape, to the rig's free `Bone01..` chain) like everything else, so a
//! robe's hem goes through the legs and nothing trails behind a running figure. With
//! `cloth_physics` on, those vertices become **particles** of a position-based simulation that
//! runs after the skinning pass, on the GPU, over the vertex buffer the skinning just wrote:
//!
//! * **Particles** are the cloth's vertices welded by bind position, each with a *pin*: how hard
//!   it is pulled to the skinned pose (`1` at the shoulder or waist, falling to `0` at the hem).
//! * Where a refined figure has too many of them, the corners of the **shipped file's polygons**
//!   ([`FileTable`]) are the particles and the vertices between them follow by their place in the
//!   file's triangle (RENDER-10-L).
//! * **Links** are the mesh's edges plus a second ring (bending) with their bind-pose lengths.
//! * **Capsules** around the body's bones (spine, thighs, calves, arms) keep the cloth out of
//!   the body; their ends are the posed bones, so they move with the pose.
//! * **Forces**: gravity, the weather's wind with the gust field at the figure's position, and
//!   the figure's own motion (the cloth is simulated in the figure's frame, so the node's move
//!   each frame is subtracted from the particles: they lag behind and swing).
//!
//! It is render only: the sim never reads it. One compute workgroup simulates one figure
//! (at most [`MAX_PARTICLES`] particles), all figures in one pass. The state (positions now and
//! before) lives in a buffer per figure mesh.
//!
//! The pass writes only positions; normals stay the skinned ones.

// Indices here are built from the same mesh (a render crate may relax the lint, `docs/PLAN.md` B.4).
#![allow(clippy::indexing_slicing, clippy::chunks_exact_to_as_chunks)]

use crate::math::Vec3;
use crate::scene::{Skeleton, SkinVertex, Vertex};
use sf_assets::gltf::FILE_STEPS;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

mod body;
pub use body::{BodyCapsule, PosedBody, BANDS, FIRM_PIN, SECTORS, SKIN_OFFSET};

static ENABLED: AtomicBool = AtomicBool::new(false);

/// The step length in seconds when fixed (tools and tests; `0` = the wall clock, the game's).
static FIXED_STEP: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Step the cloth by a fixed `seconds` a frame instead of the wall clock (`None`): the
/// measurement in `tests/cloth_collision.rs` replays a cycle frame by frame.
pub fn set_fixed_step(seconds: Option<f32>) {
    FIXED_STEP.store(
        seconds.filter(|s| *s > 0.0).map_or(0, f32::to_bits),
        Ordering::Relaxed,
    );
}

/// A scenario's own clock for the cloth, seconds as `f64` bits (`u64::MAX`: none, the wall clock
/// of the game's frames). The solver then steps by the clock's advance - 1/60 s a step - and not
/// by the frames the window happened to draw, so two runs of one scenario hold the same cloth
/// (nondet28: the step count a capture's cloth had seen followed the machine's frame times).
static SCENARIO_CLOCK: AtomicU64 = AtomicU64::new(u64::MAX);

/// Give the cloth the scenario's clock (`Some(seconds)`, called every frame), or the wall clock
/// back (`None`).
pub fn set_scenario_clock(seconds: Option<f64>) {
    SCENARIO_CLOCK.store(seconds.map_or(u64::MAX, f64::to_bits), Ordering::Relaxed);
}

/// The game speed (CORE-01-15) as `f32` bits: the wall-clock step is this many times long.
static PACE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3F80_0000);

/// Run the cloth's wall-clock step `rate` times as fast (1: the plain game).
pub fn set_pace(rate: f32) {
    let rate = if rate.is_finite() && rate > 0.0 {
        rate
    } else {
        1.0
    };
    PACE.store(rate.to_bits(), Ordering::Relaxed);
}

fn pace() -> f32 {
    f32::from_bits(PACE.load(Ordering::Relaxed))
}

fn scenario_clock() -> Option<f64> {
    match SCENARIO_CLOCK.load(Ordering::Relaxed) {
        u64::MAX => None,
        bits => Some(f64::from_bits(bits)),
    }
}

/// The solver's step length under a scenario clock.
const SCENARIO_STEP: f64 = 1.0 / 60.0;

fn fixed_step() -> Option<f32> {
    match FIXED_STEP.load(Ordering::Relaxed) {
        0 => None,
        bits => Some(f32::from_bits(bits)),
    }
}

/// A scenario's own simplification share over the tuning key (`u32::MAX`: none).
static SIMPLIFY: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(u32::MAX);

/// Override `render.cloth_simplify_screen_share` (`Some(0.0)`: every seen figure runs full
/// cloth), or give it back (`None`): the scenarios' `cloth full` and `cloth on`.
pub fn set_simplify_share(share: Option<f32>) {
    SIMPLIFY.store(share.map_or(u32::MAX, f32::to_bits), Ordering::Relaxed);
}

fn simplify_share() -> f32 {
    match SIMPLIFY.load(Ordering::Relaxed) {
        u32::MAX => sf_config::f32(sf_config::render::CLOTH_SIMPLIFY_SCREEN_SHARE),
        bits => f32::from_bits(bits),
    }
}

/// The last step's cloth figures: running their cloth, resting for being small, unseen.
static FIGURES: [std::sync::atomic::AtomicU32; 3] =
    [const { std::sync::atomic::AtomicU32::new(0) }; 3];

/// The last step's cloth figures as `[running, resting small, unseen]` (the probes').
pub fn figure_counts() -> [u32; 3] {
    [0, 1, 2].map(|i| FIGURES.get(i).map_or(0, |a| a.load(Ordering::Relaxed)))
}

/// How often seen figures changed side since [`reset_switch_counts`] (the step `measure`,
/// PERF-01-R27-measure208-3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SwitchCounts {
    /// Figures of the last step whose size lies inside the switch's margin.
    pub in_margin: u32,
    /// Changes to running cloth.
    pub up: u32,
    /// Changes to the stiff body.
    pub down: u32,
    /// Of both, those that undid the same figure's change of less than [`BACK_SECONDS`] before: a
    /// flicker.
    pub back: u32,
}

/// A change undone within this time counts as a flicker.
pub const BACK_SECONDS: f64 = 2.0;

/// In the order of [`SwitchCounts`].
static SWITCHES: [std::sync::atomic::AtomicU32; 4] =
    [const { std::sync::atomic::AtomicU32::new(0) }; 4];

/// The counts since the last reset.
pub fn switch_counts() -> SwitchCounts {
    let [in_margin, up, down, back] = SWITCHES.each_ref().map(|n| n.load(Ordering::Relaxed));
    SwitchCounts {
        in_margin,
        up,
        down,
        back,
    }
}

/// Count from 0 again.
pub fn reset_switch_counts() {
    for n in &SWITCHES {
        n.store(0, Ordering::Relaxed);
    }
}

/// Whether `share` lies where a figure keeps the side it has ([`lod_weight`]).
fn in_margin(share: f32, threshold: f32) -> bool {
    threshold > 0.0 && share >= threshold * 0.9 && share <= threshold * 1.1
}

/// Turn the cloth on or off (the `cloth_physics` setting).
pub fn set_enabled(on: bool) {
    if ENABLED.swap(on, Ordering::Relaxed) != on {
        GENERATION.fetch_add(1, Ordering::Relaxed);
    }
}

static GENERATION: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// How often the setting changed: a figure posed under an older generation is posed again (an
/// idle figure's unchanged pose would otherwise never start, or stop, its cloth).
pub fn generation() -> u32 {
    GENERATION.load(Ordering::Relaxed)
}

/// Whether the cloth runs.
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// The most particles one figure's cloth may have (one workgroup of 128 threads, four each).
pub const MAX_PARTICLES: usize = 512;
/// The most links per particle (structural first, then the bending ring).
pub const MAX_LINKS: usize = 14;
/// The most capsules around one body: the limbs and the gear. The shader's workgroup arrays, its
/// posed-body slots and `pose_body`'s workgroup are this size
/// (`the_shader_sizes_follow_max_capsules`).
pub const MAX_CAPSULES: usize = 16;
/// Whether the cloth meets the figure's weapon and shield and the figures near it (RENDER-10-J).
static EXTRAS: AtomicBool = AtomicBool::new(true);

/// Switch the cloth's collision with weapons, shields and other figures (default on). Off, the
/// cloth meets only its wearer's body (RENDER-10-I): the measurement's reference.
pub fn set_extra_collision(on: bool) {
    EXTRAS.store(on, Ordering::Relaxed);
}

/// Whether the extra collision is on.
pub fn extra_collision() -> bool {
    EXTRAS.load(Ordering::Relaxed)
}

/// The most other figures one cloth meets (the nearest ones within [`NEIGHBOUR_REACH`]).
pub const MAX_NEIGHBOURS: usize = 3;
/// How far, renderer metres, between two figures' places another figure's body is looked at by a
/// cloth: a cape's length and a body's width.
pub const NEIGHBOUR_REACH: f32 = 2.5;
/// The most cloth figures simulated in a frame.
pub const MAX_FIGURES: usize = 64;
/// Job header stride in the uniform buffer.
const JOB_STRIDE: u64 = 256;

/// The simulation's constants, fitted on the captures of the live scenario (`docs/spec/RENDER-10`).
mod tune {
    /// Gravity, m/s^2.
    pub const GRAVITY: f32 = 9.8;
    /// How much of a step's velocity survives (air drag, and the cloth's own damping).
    pub const DAMPING: f32 = 0.985;
    /// Constraint over-relaxation of the Jacobi sweep.
    pub const RELAX: f32 = 1.5;
    /// Wind speed (the weather's, m/s) to cloth acceleration, m/s^2 per m/s of gusted wind.
    pub const WIND_PUSH: f32 = 0.25;
    /// How fast, radians a second, the cloth may lag behind the figure's turn; the rest of the
    /// turn carries it round (r68: the engine turns a figure about at up to 8 pi rad/s,
    /// `figure_motion::turn_toward`, and the body swung through the cape left hanging).
    pub const TURN_LAG: f32 = 3.0;
    /// The fastest a particle moves, m/s (a step's move is limited to it).
    pub const TOP_SPEED: f32 = 10.0;
    /// Fraction of the pin gradient below which a particle is free: the hem (cape).
    pub const CAPE_FREE_AFTER: f32 = 0.55;
    /// The same for a robe's skirt.
    pub const SKIRT_FREE_AFTER: f32 = 0.5;
}

/// The radius, metres, around a foot bone to its toe tip inside which a vertex is the foot's (r46).
const FOOT_RADIUS: f32 = 0.11;
/// A cape vertex inside a limb capsule shrunk to this fraction is the limb's (r44 figanim).
const LIMB_INSIDE: f32 = 1.0;
/// The most of a part, in percent, that may be cape (r44 figanim).
const MAX_CAPE_PERCENT: usize = 33;
/// A vertex whose skin weight on the foot and toe bones reaches this share is the shoe's, never
/// the skirt's (r67, RENDER-10-H): a robe's hem is weighted to the legs, never to a foot.
const FOOT_WEIGHT: f32 = 0.5;
/// A connected group of skirt vertices that touches the skinned body and whose triangles cover
/// less than this bind area, square metres, is a patch of body that the robe's slit shows - the
/// leg, a knee, the hip - and stays skinned (RENDER-10-H rule 2, r68). Measured over items 3264,
/// 573 and 578 on the shipped and the HD mesh: the patches 0.005..0.074, the skirt panels
/// 0.16..1.30, the same on both meshes (r67's edge share fell from 0.52 to 0.30 on the HD calf).
const MAX_PATCH_AREA: f32 = 0.1;

/// A refined figure whose head is more than this times as far before the hip as above it goes bent
/// or on all fours: its free chains are wings, tails and jaws (RENDER-10-L). Measured over every
/// figure with such chains: the reptile man 2.06, the scorpion, dogs and dragons more; the giant
/// ape 1.83, the skerg 1.04, all others 0.5 and less.
const MAX_LEAN: f32 = 1.95;
/// A free bone that alone carries more than this share of a refined figure's file corners, in
/// percent, holds a solid piece - a pack, a sack, a wing - and the figure has no cape
/// (RENDER-10-L). Measured likewise: the throwers 18.1, the orc siege unit 17.7, Belial 12.5, the
/// dark elf siege unit 9.9; the orc drummer 7.5, the dark elf shoulders 6.5 and less.
const MAX_LUMP_PERCENT: usize = 9;

/// One particle: the vertex whose skinned position is its target and the neighbour range.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Particle {
    pub vertex: u32,
    pub first: u32,
    pub count: u32,
    /// `0..=1`: how hard the particle is pulled to the skinned pose.
    pub pin: f32,
}

/// One link: the other particle and the bind-pose distance (metres, before the model's scale).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Link {
    pub other: u32,
    pub rest: f32,
}

/// A model's cloth, made once from its bind mesh.
#[derive(Debug)]
pub struct ClothSource {
    id: u64,
    /// The part whose rig the capsule bones index (its palette block is the capsules').
    pub body_part: usize,
    pub particles: Vec<Particle>,
    pub links: Vec<Link>,
    /// Every vertex the cloth moves: the vertex, the particles at the corners of its triangle
    /// (ten bits each, [`NO_PARTICLE`] for a corner the cloth does not have) and how far it is
    /// towards each corner (a byte each, of [`FILE_STEPS`]). See [`follower`].
    pub verts: Vec<[u32; 3]>,
    /// The wearer's body measured from the skinned mesh (RENDER-10-I): the cloth collides with it.
    pub capsules: Vec<BodyCapsule>,
    /// How many of [ClothSource::capsules] are the body's (the rest are the figure's weapon and
    /// shield, RENDER-10-J).
    pub body_capsules: usize,
}

/// A corner of a follower's triangle that is no cloth: it stays on its skinned place.
const NO_PARTICLE: u32 = 1023;

/// One entry of [`ClothSource::verts`]. A place is written in one way, whichever of the file's
/// triangles its vertex was cut from and at whichever of its corners it stands: only the corners it
/// has steps towards, a particle once, in the particles' order. So the copies of a point (a uv
/// seam, a fold, two submeshes) move as one, and one that stands on a corner is that particle.
fn follower(vertex: u32, corners: [Option<u32>; 3], steps: [u8; 3]) -> [u32; 3] {
    let mut towards: BTreeMap<u32, u32> = BTreeMap::new();
    for (p, s) in corners.into_iter().zip(steps).filter(|(_, s)| *s > 0) {
        let p = p.unwrap_or(NO_PARTICLE).min(NO_PARTICLE);
        *towards.entry(p).or_default() += u32::from(s);
    }
    let mut out = [
        vertex,
        NO_PARTICLE | NO_PARTICLE << 10 | NO_PARTICLE << 20,
        0,
    ];
    for (k, (p, s)) in (0u32..).zip(towards) {
        out[1] ^= (NO_PARTICLE ^ p) << (10 * k);
        out[2] |= s << (8 * k);
    }
    out
}

/// Where the vertices of a refined part lie on the shipped file's polygons
/// (`sf_assets::gltf::FilePolygons`, its submeshes joined).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileTable {
    /// The file's triangles, as the part's vertices standing at their corners.
    pub triangles: Vec<[u32; 3]>,
    /// Per vertex the steps towards its triangle's second and third corner, and the triangle.
    pub at: Vec<([u8; 2], u32)>,
}

/// How far the cloth went into the body in one frame ([`ClothSource::penetration`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Penetration {
    /// The free particles looked at (pin below [`FIRM_PIN`]).
    pub checked: usize,
    /// Of them, inside the body's surface.
    pub inside: usize,
    /// Of them, deeper than [`SKIN_OFFSET`].
    pub deep: usize,
    /// The deepest, metres of the model (negative: all outside).
    pub worst: f32,
}

/// One part of a model, as the builder reads it.
pub struct PartInput<'a> {
    pub stem: &'a str,
    /// The part's vertices in the whole model's vertex array.
    pub range: Range<usize>,
    /// A refined part's places on the shipped file's polygons, indexed like `skin`.
    pub file: Option<&'a FileTable>,
    /// The part's skin, indexed from the start of `range`.
    pub skin: Option<&'a [SkinVertex]>,
    pub skeleton: &'a Skeleton,
}

impl PartInput<'_> {
    /// The table, when it describes this part's vertices.
    fn table(&self) -> Option<&FileTable> {
        self.file.filter(|f| f.at.len() == self.range.len())
    }

    /// The vertices the cloth is made of: all of them, or in a `coarse` cloth the corners of the
    /// file's polygons.
    fn corners(&self, coarse: bool) -> Vec<usize> {
        match self.table().filter(|_| coarse) {
            Some(file) => {
                let all: BTreeSet<u32> = file.triangles.iter().flatten().copied().collect();
                all.into_iter()
                    .map(|v| self.range.start + v as usize)
                    .collect()
            }
            None => self.range.clone().collect(),
        }
    }
}

/// The triangles of a coarse cloth: a refined part's are the file's.
fn polygons(indices: &[u32], parts: &[PartInput<'_>]) -> Vec<u32> {
    let refined: Vec<(&PartInput<'_>, &FileTable)> =
        parts.iter().filter_map(|p| Some((p, p.table()?))).collect();
    let drawn = indices.as_chunks::<3>().0.iter().filter(|t| {
        !refined
            .iter()
            .any(|(part, _)| part.range.contains(&(t[0] as usize)))
    });
    let mut out: Vec<u32> = drawn.flatten().copied().collect();
    for (part, file) in &refined {
        let start = part.range.start as u32;
        out.extend(file.triangles.iter().flatten().map(|v| v + start));
    }
    out
}

fn lower(name: &str) -> String {
    name.to_ascii_lowercase().replace('_', " ")
}

/// The bone whose name ends with `suffix` (lower case, underscores as spaces).
fn bone_ending(skeleton: &Skeleton, suffix: &str) -> Option<usize> {
    skeleton
        .bones
        .iter()
        .position(|b| lower(&b.name).ends_with(suffix))
}

/// Free cloth bones of the hero rig: `Bone01`..`Bone10`.
fn is_cloth_bone(name: &str) -> bool {
    let n = lower(name);
    n.rsplit(' ')
        .next()
        .is_some_and(|w| w.starts_with("bone") && w[4..].chars().all(|c| c.is_ascii_digit()))
}

/// The biped rig's foot bone (`... L Foot`) and the prefix of its toe bones (`... L Toe0`,
/// `... L Toe0Nub`), the last word of the bone's name, as [`CAPSULE_BONES`] names the limbs.
const FOOT_BONE: &str = "foot";
const TOE_BONES: &str = "toe";

/// The foot and toe bones of a rig.
fn is_foot_bone(name: &str) -> bool {
    let n = lower(name);
    n.rsplit(' ')
        .next()
        .is_some_and(|w| w == FOOT_BONE || w.starts_with(TOE_BONES))
}

/// A cape vertex with at least this share of its skin weight on the body's bones (not the free
/// `BoneNN` chain) is sewn to the body (r68 cloth-r68).
const SEWN_WEIGHT: f32 = 0.1;

/// The share of vertex `v`'s skin weight on bones that are not the free cloth chain.
fn body_weight(parts: &[PartInput<'_>], v: usize) -> f32 {
    parts
        .iter()
        .find(|part| part.range.contains(&v))
        .and_then(|part| {
            let s = part.skin?.get(v - part.range.start)?;
            let total: f32 = s.weight.iter().sum();
            let free: f32 = s
                .bone
                .iter()
                .zip(s.weight)
                .filter(|(b, _)| {
                    part.skeleton
                        .bones
                        .get(**b as usize)
                        .is_some_and(|b| is_cloth_bone(&b.name))
                })
                .map(|(_, w)| w)
                .sum();
            (total > 0.0).then(|| 1.0 - free / total)
        })
        .unwrap_or(0.0)
}

/// Whether a part is a robe (its skirt becomes cloth).
fn is_robe(stem: &str) -> bool {
    stem.contains("_robe_")
}

/// Whether one free bone alone carries more than [`MAX_LUMP_PERCENT`] of the corners of the file's
/// polygons among the part's `capes`. The refined vertices do not count, in neither cloth: a uv
/// seam gives them copies the file has not, and the share is measured on the file.
fn has_lump(part: &PartInput<'_>, capes: &[u32]) -> bool {
    let corners: BTreeSet<usize> = part.corners(true).into_iter().collect();
    let mut carried: BTreeMap<u32, usize> = BTreeMap::new();
    for &v in capes.iter().filter(|v| corners.contains(&(**v as usize))) {
        let skin = part.skin.and_then(|s| s.get(v as usize - part.range.start));
        let bones = skin.into_iter().flat_map(|s| s.bone.iter().zip(s.weight));
        let strongest = bones
            .filter(|(b, _)| {
                let bone = part.skeleton.bones.get(**b as usize);
                bone.is_some_and(|b| is_cloth_bone(&b.name))
            })
            .max_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((b, _)) = strongest {
            *carried.entry(*b).or_default() += 1;
        }
    }
    let most = carried.values().copied().max().unwrap_or(0);
    most * 100 > corners.len() * MAX_LUMP_PERCENT
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn len(a: [f32; 3]) -> f32 {
    dot(a, a).sqrt()
}

/// The distance from `p` to the segment `a..b`.
fn segment_distance(p: [f32; 3], a: [f32; 3], b: [f32; 3]) -> f32 {
    let ab = sub(b, a);
    let l2 = dot(ab, ab).max(1e-12);
    let t = (dot(sub(p, a), ab) / l2).clamp(0.0, 1.0);
    let c = [a[0] + ab[0] * t, a[1] + ab[1] * t, a[2] + ab[2] * t];
    len(sub(p, c))
}

/// The capsules of a hero-rig body: `(from bone, to bone, radius as a fraction of the length)`.
/// The fractions are the naked hero's: thigh, calf and arm radii over their bone lengths.
const CAPSULE_BONES: &[(&str, &str, f32)] = &[
    ("l thigh", "l calf", 0.21),
    ("r thigh", "r calf", 0.21),
    ("l calf", "l foot", 0.15),
    ("r calf", "r foot", 0.15),
    ("l upperarm", "l forearm", 0.17),
    ("r upperarm", "r forearm", 0.17),
    ("l forearm", "l hand", 0.14),
    ("r forearm", "r hand", 0.14),
    ("pelvis", "spine1", 0.30),
    ("spine1", "neck", 0.35),
];

/// The skirt vertices that lie in patches of body (RENDER-10-H): `cloth` maps each cloth vertex
/// to whether it is skirt. The vertices are welded by bind position; the welded skirt points form
/// groups along the mesh's edges, and a group that touches the skinned body (points with no cloth
/// vertex) and whose triangles cover less than [`MAX_PATCH_AREA`] of bind surface is returned
/// whole. A skirt is a sheet hanging from the waist; the leg a slit shows, a knee or the hip is a
/// small patch ringed by skinned body. The area does not depend on how finely the mesh is cut, so
/// the shipped mesh and its refined HD twin give the same answer (r68; an edge count did not).
fn body_islands(
    vertices: &[Vertex],
    indices: &[u32],
    cloth: &BTreeMap<u32, bool>,
) -> BTreeSet<u32> {
    let key = |v: u32| {
        vertices
            .get(v as usize)
            .map(|x| x.position.map(|c| (c * 10_000.0).round() as i64))
    };
    let position = |k: &[i64; 3]| k.map(|c| c as f32 / 10_000.0);
    // Per welded point: whether it holds skirt, holds any cloth, and its vertices.
    let mut points: BTreeMap<[i64; 3], (bool, bool, Vec<u32>)> = BTreeMap::new();
    for (&v, &skirt) in cloth {
        if let Some(k) = key(v) {
            let e = points.entry(k).or_insert((false, false, Vec::new()));
            e.0 |= skirt;
            e.1 = true;
            e.2.push(v);
        }
    }
    let is_skirt = |k: &[i64; 3]| points.get(k).is_some_and(|p| p.0);
    let is_body = |k: &[i64; 3]| !points.get(k).is_some_and(|p| p.1);
    // The welded neighbours of each skirt point, and the bind area of the triangles around it.
    let mut near: BTreeMap<[i64; 3], BTreeSet<[i64; 3]>> = BTreeMap::new();
    let mut fan: BTreeMap<[i64; 3], Vec<usize>> = BTreeMap::new();
    let mut areas: Vec<f32> = Vec::new();
    for tri in indices.chunks_exact(3) {
        let ks: Vec<[i64; 3]> = tri.iter().filter_map(|&v| key(v)).collect();
        let [ka, kb, kc] = ks[..] else {
            continue;
        };
        let (a, b, c) = (position(&ka), position(&kb), position(&kc));
        let (u, w) = (sub(b, a), sub(c, a));
        let cross = [
            u[1] * w[2] - u[2] * w[1],
            u[2] * w[0] - u[0] * w[2],
            u[0] * w[1] - u[1] * w[0],
        ];
        let tri_index = areas.len();
        areas.push(0.5 * len(cross));
        for (from, to) in [(ka, kb), (kb, kc), (kc, ka)] {
            if from == to {
                continue;
            }
            for (x, y) in [(from, to), (to, from)] {
                if is_skirt(&x) {
                    near.entry(x).or_default().insert(y);
                }
            }
        }
        for k in [ka, kb, kc] {
            if is_skirt(&k) {
                fan.entry(k).or_default().push(tri_index);
            }
        }
    }
    let mut seen: BTreeSet<[i64; 3]> = BTreeSet::new();
    let mut out = BTreeSet::new();
    for (start, _) in points.iter().filter(|(_, p)| p.0) {
        if !seen.insert(*start) {
            continue;
        }
        let mut group = vec![*start];
        let mut stack = vec![*start];
        let mut touches_body = false;
        while let Some(k) = stack.pop() {
            for n in near.get(&k).into_iter().flatten() {
                if is_skirt(n) {
                    if seen.insert(*n) {
                        group.push(*n);
                        stack.push(*n);
                    }
                } else if is_body(n) {
                    touches_body = true;
                }
            }
        }
        // Each triangle with a corner in the group counts once.
        let tris: BTreeSet<usize> = group
            .iter()
            .filter_map(|k| fan.get(k))
            .flatten()
            .copied()
            .collect();
        let area: f32 = tris.iter().filter_map(|&t| areas.get(t)).sum();
        if std::env::var_os("OPENFORCE_CLOTH_DEBUG").is_some() {
            let z = group.iter().map(|k| position(k)[2]);
            let (lo, hi) = z.fold((f32::MAX, f32::MIN), |(lo, hi), z| (lo.min(z), hi.max(z)));
            eprintln!(
                "cloth skirt group: {} points, touches body {touches_body}, area {area:.4} m2, z {lo:.2}..{hi:.2}",
                group.len()
            );
        }
        if touches_body && area < MAX_PATCH_AREA {
            for k in &group {
                if let Some(p) = points.get(k) {
                    out.extend(p.2.iter().copied().filter(|v| cloth.get(v) == Some(&true)));
                }
            }
        }
    }
    out
}

/// The bone a rigid item hangs on, when `part` is one: every vertex wholly skinned to the same
/// bone of the body's rig, and that bone a weapon or shield hook (`... R Hand weapon`,
/// `... L Hand weapon`, `... L Forearm shield`; `art::Mount::bone_suffix`).
fn item_bone(part: &PartInput<'_>) -> Option<usize> {
    let skin = part.skin?;
    let first = skin.first()?;
    let bone = first.bone[0] as usize;
    if !skin
        .iter()
        .all(|s| s.bone[0] as usize == bone && s.weight[0] > 0.99)
    {
        return None;
    }
    let name = lower(&part.skeleton.bones.get(bone)?.name);
    (name.ends_with(" weapon") || name.ends_with(" shield")).then_some(bone)
}

/// The capsules a model's figure presents to cloth: the body measured from the skinned mesh
/// (RENDER-10-I), then one for each rigid weapon or shield on a hand bone (RENDER-10-J). The
/// count of the body's capsules comes second. `is_cloth` tells the cloth's vertices, which are
/// not body; `cloth_points` the cloth's particles at bind.
fn body_of(
    vertices: &[Vertex],
    parts: &[PartInput<'_>],
    body: &Skeleton,
    body_part: usize,
    is_cloth: &dyn Fn(u32) -> bool,
    cloth_points: &[[f32; 3]],
) -> (Vec<BodyCapsule>, usize) {
    let fit_parts: Vec<body::FitPart<'_>> = parts
        .iter()
        .enumerate()
        // A rigid item is not the body: its vertices must not swell a limb's capsule.
        .filter(|(i, p)| *i == body_part || item_bone(p).is_none())
        .map(|(_, p)| body::FitPart {
            range: p.range.clone(),
            skin: p.skin,
            skeleton: p.skeleton,
        })
        .collect();
    let mut capsules = body::fit(
        body,
        vertices,
        &fit_parts,
        is_cloth,
        cloth_points,
        MAX_CAPSULES,
    );
    let body_capsules = capsules.len();
    for (i, part) in parts.iter().enumerate() {
        if i == body_part || capsules.len() >= MAX_CAPSULES {
            continue;
        }
        let Some(bone) = item_bone(part) else {
            continue;
        };
        if let Some(c) = body::fit_item(bone, vertices, part.range.clone(), cloth_points) {
            capsules.push(c);
        }
    }
    (capsules, body_capsules)
}

/// A model with a two-legged rig and no cloth: its body and items for the cloth of the figures
/// near it to meet (RENDER-10-J), no particles. `None` without a body capsule.
fn body_only(
    vertices: &[Vertex],
    parts: &[PartInput<'_>],
    body: &Skeleton,
    body_part: usize,
) -> Option<ClothSource> {
    // Only a humanoid rig: a creature's thighs and calves are legs of another build.
    for need in [
        "l upperarm",
        "r upperarm",
        "l forearm",
        "r forearm",
        "neck",
        "pelvis",
    ] {
        bone_ending(body, need)?;
    }
    let (capsules, body_capsules) = body_of(vertices, parts, body, body_part, &|_| false, &[]);
    if body_capsules == 0 {
        return None;
    }
    static NEXT: AtomicU64 = AtomicU64::new(1 << 40);
    Some(ClothSource {
        id: NEXT.fetch_add(1, Ordering::Relaxed),
        body_part,
        particles: Vec::new(),
        links: Vec::new(),
        verts: Vec::new(),
        capsules,
        body_capsules,
    })
}
/// The cloth of a model: the capes (vertices skinned mostly to the free cloth bones) and the
/// skirts of the robes (a robe part's vertices below the waist). `None` when the model has none,
/// or more than [`MAX_PARTICLES`] particles' worth.
///
/// Every drawn vertex of it is a particle. Where that is too many for one figure, the corners of
/// the file's polygons are and the refined vertices between them follow (RENDER-10-L).
pub fn build(vertices: &[Vertex], indices: &[u32], parts: &[PartInput<'_>]) -> Option<ClothSource> {
    let mut too_many = false;
    let fine = made_of(vertices, indices, parts, false, &mut too_many);
    if !too_many || parts.iter().all(|p| p.table().is_none()) {
        return fine;
    }
    made_of(vertices, &polygons(indices, parts), parts, true, &mut false)
}

/// The cloth of the triangles `polygons`, in a `coarse` cloth the file's. `too_many` is set when
/// they are more than one cloth may have.
fn made_of(
    vertices: &[Vertex],
    polygons: &[u32],
    parts: &[PartInput<'_>],
    coarse: bool,
    too_many: &mut bool,
) -> Option<ClothSource> {
    let body_part = parts.iter().position(|p| p.skeleton.bone_count() > 0)?;
    let body = parts.get(body_part)?.skeleton;
    let world = body.world_reference();
    let at = |bone: usize| -> Option<[f32; 3]> {
        Some(world.get(bone)?.transform_point(Vec3::ZERO).to_array())
    };
    let waist = at(bone_ending(body, "pelvis")?)?[2];
    // Only a two-legged rig has cloth (r44 figanim): the free `BoneNN` chains of the creature rigs
    // (spiders, beetles, trolls) are body, belly, legs and tails, not capes, and simulating them
    // took the legs off the figure.
    for need in ["l thigh", "r thigh", "l calf", "r calf", "spine1"] {
        bone_ending(body, need)?;
    }
    let stooped = bone_ending(body, "head").and_then(at).is_some_and(|head| {
        let hip = bone_ending(body, "pelvis").and_then(at).unwrap_or(head);
        let ahead = (head[0] - hip[0]).hypot(head[1] - hip[1]);
        ahead > MAX_LEAN * (head[2] - hip[2]).max(0.0)
    });
    // The limbs' bind-pose capsules: a vertex inside one is the limb's, never a cape's.
    let limbs: Vec<([f32; 3], [f32; 3], f32)> = CAPSULE_BONES
        .iter()
        .filter(|(from, _, _)| {
            ["thigh", "calf", "upperarm", "forearm"]
                .iter()
                .any(|limb| from.ends_with(limb))
        })
        .filter_map(|(from, to, ratio)| {
            let a = at(bone_ending(body, from)?)?;
            let b = at(bone_ending(body, to)?)?;
            Some((a, b, ratio * len(sub(b, a)) * LIMB_INSIDE))
        })
        .collect();
    // The feet are part of the body too: a robe mesh carries the boots under its hem (r46: the
    // owner saw them vanish with the cloth on, the boots had become skirt particles).
    let feet: Vec<([f32; 3], [f32; 3], f32)> = ["l", "r"]
        .iter()
        .filter_map(|side| {
            let a = at(bone_ending(body, &format!("{side} foot"))?)?;
            let b = at(bone_ending(body, &format!("{side} toe0nub"))?)?;
            Some((a, b, FOOT_RADIUS))
        })
        .collect();
    let in_limb = |p: [f32; 3]| {
        limbs
            .iter()
            .chain(feet.iter())
            .any(|(a, b, r)| segment_distance(p, *a, *b) < *r)
    };
    // The cloth's vertices and which kind each is.
    #[derive(Clone, Copy, PartialEq)]
    enum Kind {
        Cape,
        Skirt,
    }
    let mut kind: BTreeMap<u32, Kind> = BTreeMap::new();
    let mut capes: Vec<u32> = Vec::new();
    for part in parts {
        let cloth_bones: Vec<bool> = part
            .skeleton
            .bones
            .iter()
            .map(|b| is_cloth_bone(&b.name))
            .collect();
        let foot_bones: Vec<bool> = part
            .skeleton
            .bones
            .iter()
            .map(|b| is_foot_bone(&b.name))
            .collect();
        let corners = part.corners(coarse);
        for &v in &corners {
            let k = v - part.range.start;
            let Some(vertex) = vertices.get(v) else {
                continue;
            };
            let cape = part.skin.and_then(|s| s.get(k)).is_some_and(|s| {
                let total: f32 = s.weight.iter().sum();
                let cloth: f32 = s
                    .bone
                    .iter()
                    .zip(s.weight)
                    .filter(|(b, _)| cloth_bones.get(**b as usize).copied().unwrap_or(false))
                    .map(|(_, w)| w)
                    .sum();
                total > 0.0 && cloth / total > 0.5
            });
            let shoe = part.skin.and_then(|s| s.get(k)).is_some_and(|s| {
                let total: f32 = s.weight.iter().sum();
                let foot: f32 = s
                    .bone
                    .iter()
                    .zip(s.weight)
                    .filter(|(b, _)| foot_bones.get(**b as usize).copied().unwrap_or(false))
                    .map(|(_, w)| w)
                    .sum();
                total > 0.0 && foot / total >= FOOT_WEIGHT
            });
            if cape && !in_limb(vertex.position) {
                capes.push(v as u32);
            } else if is_robe(part.stem)
                && vertex.position[2] < waist - 0.03
                && !in_limb(vertex.position)
                && !shoe
            {
                kind.insert(v as u32, Kind::Skirt);
            }
        }
        // A cape is a small part of a mesh: a part whose free bones carry a third of it is
        // body (a troll's belly and legs), not cloth.
        let whole = part.table().is_some() && (stooped || has_lump(part, &capes));
        if !whole && capes.len() * 100 <= corners.len() * MAX_CAPE_PERCENT {
            kind.extend(capes.drain(..).map(|v| (v, Kind::Cape)));
        }
        capes.clear();
    }
    if std::env::var_os("OPENFORCE_CLOTH_DEBUG").is_some() {
        for part in parts {
            let names: Vec<&str> = part
                .skeleton
                .bones
                .iter()
                .filter(|b| is_cloth_bone(&b.name))
                .map(|b| b.name.as_str())
                .collect();
            let n = part
                .range
                .clone()
                .filter(|v| kind.contains_key(&(*v as u32)))
                .count();
            eprintln!(
                "cloth part {} bones {} cloth-named {:?} cloth verts {}/{}",
                part.stem,
                part.skeleton.bones.len(),
                names,
                n,
                part.range.len()
            );
        }
    }
    let skirt_before = kind.values().filter(|k| **k == Kind::Skirt).count();
    let islands: BTreeSet<u32> = body_islands(
        vertices,
        polygons,
        &kind.iter().map(|(&v, &k)| (v, k == Kind::Skirt)).collect(),
    );
    kind.retain(|v, _| !islands.contains(v));
    if std::env::var_os("OPENFORCE_CLOTH_DEBUG").is_some() {
        eprintln!(
            "cloth skirt vertices {skirt_before}, {} left as body islands",
            islands.len()
        );
    }
    if kind.is_empty() {
        return body_only(vertices, parts, body, body_part);
    }
    // Particles: the vertices welded by bind position.
    let quant = |p: [f32; 3]| p.map(|c| (c * 10_000.0).round() as i64);
    let mut particle_of_key: BTreeMap<[i64; 3], u32> = BTreeMap::new();
    let mut particle_pos: Vec<[f32; 3]> = Vec::new();
    let mut particle_vertex: Vec<u32> = Vec::new();
    let mut particle_kind: Vec<Kind> = Vec::new();
    let mut pid: BTreeMap<u32, u32> = BTreeMap::new();
    for (&v, &k) in &kind {
        let p = vertices.get(v as usize)?.position;
        let id = *particle_of_key.entry(quant(p)).or_insert_with(|| {
            particle_pos.push(p);
            particle_vertex.push(v);
            particle_kind.push(k);
            (particle_pos.len() - 1) as u32
        });
        pid.insert(v, id);
    }
    if particle_pos.len() > MAX_PARTICLES {
        *too_many = true;
        return None;
    }
    // Edges between particles from the triangles whose three vertices are cloth.
    let mut near: Vec<BTreeSet<u32>> = vec![BTreeSet::new(); particle_pos.len()];
    for tri in polygons.chunks_exact(3) {
        let ids: Vec<Option<u32>> = tri.iter().map(|v| pid.get(v).copied()).collect();
        for (a, b) in [(0, 1), (1, 2), (2, 0)] {
            if let (Some(Some(pa)), Some(Some(pb))) = (ids.get(a), ids.get(b)) {
                if pa != pb {
                    near[*pa as usize].insert(*pb);
                    near[*pb as usize].insert(*pa);
                }
            }
        }
    }
    // The pin of each particle: from the anchor line (the top of a cape, the waist for a skirt)
    // down to where it is free.
    let z_of = |i: usize| particle_pos[i][2];
    let range_of = |want: Kind| -> Option<(f32, f32)> {
        let zs: Vec<f32> = (0..particle_pos.len())
            .filter(|i| particle_kind[*i] == want)
            .map(z_of)
            .collect();
        let hi = zs.iter().copied().fold(f32::MIN, f32::max);
        let lo = zs.iter().copied().fold(f32::MAX, f32::min);
        (!zs.is_empty() && hi - lo > 1e-4).then_some((hi, lo))
    };
    let cape_range = range_of(Kind::Cape);
    let skirt_range = range_of(Kind::Skirt);
    // A cape's rows skinned partly to the body (the shoulders, the collar) are sewn on: they
    // follow the skinned shoulders exactly (r68; Rohen's shoulder row carries 0.21..0.33 of its
    // weight on the clavicles and the chest and had pins of only 0.80..0.89).
    let sewn: Vec<bool> = (0..particle_pos.len())
        .map(|i| {
            particle_kind[i] == Kind::Cape
                && body_weight(parts, particle_vertex[i] as usize) >= SEWN_WEIGHT
        })
        .collect();
    let pins: Vec<f32> = (0..particle_pos.len())
        .map(|i| {
            if sewn[i] {
                return 1.0;
            }
            let (top, bottom, free_after) = match particle_kind[i] {
                Kind::Cape => {
                    let (hi, lo) = cape_range.unwrap_or((1.0, 0.0));
                    (hi, lo, tune::CAPE_FREE_AFTER)
                }
                Kind::Skirt => {
                    let (_, lo) = skirt_range.unwrap_or((waist, 0.0));
                    (waist, lo, tune::SKIRT_FREE_AFTER)
                }
            };
            let t = ((top - z_of(i)) / (top - bottom).max(1e-4)).clamp(0.0, 1.0);
            (1.0 - t / free_after).clamp(0.0, 1.0).powf(1.5)
        })
        .collect();
    // Links: the direct neighbours, then the second ring, each with its bind length.
    let mut links: Vec<Link> = Vec::new();
    let mut particles: Vec<Particle> = Vec::new();
    for i in 0..particle_pos.len() {
        let first = links.len() as u32;
        let direct: Vec<u32> = near[i].iter().copied().collect();
        for &j in direct.iter().take(MAX_LINKS) {
            links.push(Link {
                other: j,
                rest: len(sub(particle_pos[i], particle_pos[j as usize])),
            });
        }
        let mut ring: Vec<(f32, u32)> = Vec::new();
        let mut seen: BTreeSet<u32> = direct.iter().copied().collect();
        seen.insert(i as u32);
        for &j in &direct {
            for &k in &near[j as usize] {
                if seen.insert(k) {
                    ring.push((len(sub(particle_pos[i], particle_pos[k as usize])), k));
                }
            }
        }
        ring.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        for (rest, k) in ring
            .into_iter()
            .take(MAX_LINKS.saturating_sub(direct.len().min(MAX_LINKS)).min(6))
        {
            links.push(Link { other: k, rest });
        }
        particles.push(Particle {
            vertex: particle_vertex[i],
            first,
            count: links.len() as u32 - first,
            pin: pins[i],
        });
    }
    // What the cloth moves: its own vertices, and in a refined part every vertex of a file triangle
    // that has a cloth corner.
    let mut verts: Vec<[u32; 3]> = Vec::new();
    for part in parts {
        let start = part.range.start as u32;
        if let Some(file) = part.table().filter(|_| coarse) {
            for (v, &([b, c], t)) in (start..).zip(&file.at) {
                let Some(corners) = file.triangles.get(t as usize) else {
                    continue;
                };
                let steps = [FILE_STEPS.saturating_sub(b + c), b, c];
                let corners = corners.map(|v| pid.get(&(v + start)).copied());
                if corners.iter().zip(steps).any(|(p, s)| p.is_some() && s > 0) {
                    verts.push(follower(v, corners, steps));
                }
            }
        } else {
            let own = part.range.clone().map(|v| v as u32);
            verts.extend(own.filter_map(|v| {
                let id = pid.get(&v).copied()?;
                Some(follower(v, [Some(id), None, None], [FILE_STEPS, 0, 0]))
            }));
        }
    }
    let moved: BTreeSet<u32> = verts.iter().map(|v| v[0]).collect();
    let (measured, body_capsules) = body_of(
        vertices,
        parts,
        body,
        body_part,
        &|v| moved.contains(&v),
        &particle_pos,
    );
    if std::env::var_os("OPENFORCE_CLOTH_DEBUG").is_some() {
        for c in &measured {
            eprintln!(
                "cloth body capsule bones {:?} radii {:?}",
                &c.bones[..2],
                c.radii.map(|r| (r * 1000.0).round() / 1000.0)
            );
        }
    }
    static NEXT: AtomicU64 = AtomicU64::new(1);
    Some(ClothSource {
        id: NEXT.fetch_add(1, Ordering::Relaxed),
        body_part,
        particles,
        links,
        verts,
        capsules: measured,
        body_capsules,
    })
}

impl ClothSource {
    /// The body posed as `pose` poses the figure.
    pub fn posed_body(&self, pose: &crate::skinning::SkinPose) -> PosedBody {
        let start = pose
            .parts
            .get(self.body_part)
            .map_or(0, |p| p.palette as usize);
        let palette = pose.palette.get(start..).unwrap_or(&[]);
        PosedBody::new(&self.capsules, palette, pose.turn, pose.scale)
    }

    /// How far the free cloth of `posed` (the figure's vertices as drawn, figure space) went
    /// into the body posed by `pose`.
    pub fn penetration(&self, pose: &crate::skinning::SkinPose, posed: &[Vertex]) -> Penetration {
        let body = self.posed_body(pose);
        let mut out = Penetration {
            worst: f32::MIN,
            ..Penetration::default()
        };
        for p in self.particles.iter().filter(|p| p.pin < FIRM_PIN) {
            let Some(v) = posed.get(p.vertex as usize) else {
                continue;
            };
            let depth = body.depth(v.position);
            out.checked += 1;
            out.inside += usize::from(depth > 0.0);
            out.deep += usize::from(depth > SKIN_OFFSET);
            out.worst = out.worst.max(depth);
        }
        out
    }

    /// Particles, links, vertices and capsules (for the tools).
    pub fn counts(&self) -> (usize, usize, usize, usize) {
        (
            self.particles.len(),
            self.links.len(),
            self.verts.len(),
            self.capsules.len(),
        )
    }
}

/// `OPENFORCE_CLOTH_BENCH`: how many cloth steps to run per frame for the cost benchmark.
fn bench_repeat() -> Option<u32> {
    static N: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    *N.get_or_init(|| {
        std::env::var("OPENFORCE_CLOTH_BENCH")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .filter(|n| *n > 1)
    })
}

/// The wind's push on cloth at the figure's drawn position (renderer space, ground plane) at
/// `seconds`: metres per second squared. The frame's own resolved wind ([`set_frame_wind`]: the
/// director's `EnvFrame.wind`, the direction and speed the crowns lean with), the gust field the
/// leaves and the water read - sampled upwind by the distance the air was carried, exactly as
/// `wind_shift` reads it (RENDER-04 section 9) - and the override a scenario set (RENDER-04).
pub fn wind_push(position: [f32; 3], seconds: f32) -> [f32; 3] {
    let (row, gustiness, carried) = match frame_wind() {
        Some(w) => (w.row, w.gustiness, w.carried),
        None => {
            let (row, gustiness) = crate::wind::frame_wind(crate::environment::wind());
            (row, gustiness, [0.0, 0.0])
        }
    };
    let field =
        crate::wind::gust_field(position[0] - carried[0], position[2] - carried[1], seconds);
    // The gustiness mixes the field around the base (`1 + (field - 1) * gustiness`), the same
    // mix the plants take (`wind_gust_at` + `frame.wind_gust.x`).
    let gust = 1.0 + (field - 1.0) * gustiness.clamp(0.0, 1.0);
    let push = row[3] * gust * tune::WIND_PUSH;
    [row[0] * push, 0.0, row[1] * push]
}

/// The frame's resolved wind as the cloth takes it (RENDER-04 section 1: the director's wind,
/// which carries the map's schedule - the drift and the short gusts - on top of the weather's
/// kind), so a cape moves with the gusts the trees show.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameWind {
    /// The frame's `wind` row: direction (x, z), the sway strength, the speed.
    pub row: [f32; 4],
    /// The frame's gustiness (`wind_gust.x`), 0..=1.
    pub gustiness: f32,
    /// The distance the wind has carried the air (the deck's drift x its size, world units): the
    /// field is read upwind by it, so a crest reaches the cape when it reaches the tree.
    pub carried: [f32; 2],
}

static FRAME_WIND: std::sync::Mutex<Option<FrameWind>> = std::sync::Mutex::new(None);

/// Hand the cloth the frame's resolved wind (called once a frame where the frame uniform is
/// built). A non-finite row is refused and the previous frame's stands.
pub fn set_frame_wind(row: [f32; 4], gustiness: f32, carried: [f32; 2]) {
    if !row.iter().all(|v| v.is_finite())
        || !gustiness.is_finite()
        || !carried.iter().all(|v| v.is_finite())
    {
        return;
    }
    *FRAME_WIND
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(FrameWind {
        row,
        gustiness: gustiness.clamp(0.0, 1.0),
        carried,
    });
}

/// The frame's resolved wind as the last frame handed it.
pub fn frame_wind() -> Option<FrameWind> {
    *FRAME_WIND
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The part of a frame's turn `turn` (radians) the cloth is carried round with: all of it beyond
/// what the cloth may lag in `dt` seconds ([`tune::TURN_LAG`]).
fn carried_turn(turn: f32, dt: f32) -> f32 {
    let turn =
        (turn + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
    let lag = tune::TURN_LAG * dt;
    turn.signum() * (turn.abs() - lag).max(0.0)
}

/// The job header the shader's `Job` reads.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct JobHeader {
    /// particles, vertices, capsules, palette base.
    counts: [u32; 4],
    /// sin, cos, scale, dt.
    turn: [f32; 4],
    /// The figure's move since the last step (renderer space) and the reset flag.
    drive: [f32; 4],
    /// The wind's push and the clock.
    wind: [f32; 4],
    /// damping, gravity, relaxation, substeps.
    shape: [f32; 4],
    /// sin and cos of the turn the cloth is carried round with this step, the top speed (m/s).
    carry: [f32; 4],
    /// The figure's place (renderer space).
    origin: [f32; 4],
    /// Its slot among the frame's posed bodies, and how many neighbours it meets.
    ids: [u32; 4],
    /// The neighbours' slots and their capsule counts.
    near: [u32; 4],
    near_n: [u32; 4],
}

const CLOTH_WGSL: &str = r#"
struct Particle { vertex: u32, first: u32, count: u32, pin: f32 };
struct Link { other: u32, rest: f32 };
struct Capsule {
    a: vec4<f32>,
    b: vec4<f32>,
    frame: vec4<f32>,
    bones: vec4<u32>,
    radii: array<vec4<f32>, 6>,
};
struct Job {
    counts: vec4<u32>,
    turn: vec4<f32>,
    drive: vec4<f32>,
    wind: vec4<f32>,
    shape: vec4<f32>,
    carry: vec4<f32>,
    origin: vec4<f32>,
    ids: vec4<u32>,
    near: vec4<u32>,
    near_n: vec4<u32>,
};
@group(0) @binding(0) var<storage, read> particles: array<Particle>;
@group(0) @binding(1) var<storage, read> links: array<Link>;
@group(0) @binding(2) var<storage, read> capsules: array<Capsule>;
// Three numbers a vertex: itself, its triangle's particles, its steps towards them (`follower`).
@group(0) @binding(3) var<storage, read> verts: array<u32>;
@group(0) @binding(4) var<storage, read_write> sim_state: array<vec4<f32>>;
@group(0) @binding(5) var<storage, read_write> dst: array<f32>;
@group(1) @binding(0) var<uniform> job: Job;
@group(1) @binding(1) var<storage, read> palette: array<mat4x4<f32>>;
// The frame's bodies posed in renderer space, 16 capsules a slot, two vec4s each: end a with the
// mean radius in w, end b (RENDER-10-J).
@group(1) @binding(2) var<storage, read_write> posed: array<vec4<f32>>;

// How far a wholly free particle may hang from its skinned place, metres (ours, r65).
const TETHER: f32 = 0.35;
// How far outside the body a free particle is held, metres of the model (body.rs SKIN_OFFSET).
const SKIN: f32 = 0.012;
// How far past the body's surface plus skin a free particle keeps its skinned clearance, metres
// of the model (r70 cloth2, `collide` and `touch`; RENDER-10-K).
const KEEP: f32 = 0.08;
// A corner that is no particle, and the steps of a vertex standing at its first corner (`follower`).
const NO_PARTICLE: u32 = 1023u;
const ALL_STEPS: u32 = 12u;
// A particle pinned this hard is the skinned pose's (body.rs FIRM_PIN).
const FIRM: f32 = 0.95;
// The cross-section of a body capsule: sectors round, bands along (body.rs).
const SECTORS: f32 = 8.0;
const TAU: f32 = 6.2831853;

var<workgroup> pos: array<vec3<f32>, 512>;
var<workgroup> cap_a: array<vec3<f32>, 16>;
var<workgroup> cap_ab: array<vec3<f32>, 16>;
var<workgroup> cap_u: array<vec3<f32>, 16>;
var<workgroup> cap_v: array<vec3<f32>, 16>;
var<workgroup> cap_r: array<array<f32, 24>, 16>;
// The largest radius of each capsule: a particle farther out than it is not looked at closer.
var<workgroup> cap_max: array<f32, 16>;

fn turned(p: vec3<f32>) -> vec3<f32> {
    let s = job.turn.x;
    let c = job.turn.y;
    return vec3<f32>(p.x * c - p.y * s, p.z, p.x * s + p.y * c);
}

fn orient(p: vec3<f32>) -> vec3<f32> {
    return turned(p) * job.turn.z;
}

fn unit(v: vec3<f32>, fallback: vec3<f32>) -> vec3<f32> {
    let l = length(v);
    if (l > 1e-9) {
        return v / l;
    }
    return fallback;
}

fn target_of(i: u32) -> vec3<f32> {
    let v = particles[i].vertex * 8u;
    return vec3<f32>(dst[v], dst[v + 1u], dst[v + 2u]);
}

// The radius of capsule `c` at `t` along it and towards `d` (bilinear over the cells, body.rs).
fn radius_at(c: u32, t: f32, d: vec3<f32>) -> f32 {
    let angle = atan2(dot(d, cap_v[c]), dot(d, cap_u[c]));
    var fs = angle / TAU * SECTORS;
    fs = fs - floor(fs / SECTORS) * SECTORS;
    let s0 = u32(floor(fs)) % 8u;
    let s1 = (s0 + 1u) % 8u;
    let ws = fs - floor(fs);
    let fb = clamp(t * 3.0 - 0.5, 0.0, 2.0);
    let b0 = min(u32(floor(fb)), 2u);
    let b1 = min(b0 + 1u, 2u);
    let wb = fb - f32(b0);
    let r0 = mix(cap_r[c][b0 * 8u + s0], cap_r[c][b0 * 8u + s1], ws);
    let r1 = mix(cap_r[c][b1 * 8u + s0], cap_r[c][b1 * 8u + s1], ws);
    return mix(r0, r1, wb);
}

// `p` out of every body capsule to its surface plus the skin (RENDER-10-I). A particle that went
// past the middle of a limb to the side away from its skinned place `tg` tunnelled through it:
// it goes back out on the skinned place's side, not through to the far one.
// The clearance (r70 cloth2): near the body a free particle also keeps the distance from the
// capsule's axis its skinned place has, up to KEEP past the surface plus skin. The particles are
// 5..20 cm apart, so with each one only just outside a limb the flat triangles between them
// cut into it (the owner's "Not fixed": knees through a robe, Rohen's robe through his cape);
// the skinned drape's own clearance keeps the triangles out as the mesh's author made them.
fn collide(p0: vec3<f32>, tg: vec3<f32>) -> vec3<f32> {
    var p = p0;
    let skin = SKIN * job.turn.z;
    let keep = KEEP * job.turn.z;
    for (var c = 0u; c < job.counts.z; c = c + 1u) {
        let a = cap_a[c];
        let ab = cap_ab[c];
        let l2 = max(dot(ab, ab), 1e-9);
        let t = dot(p - a, ab) / l2;
        let q = a + ab * clamp(t, 0.0, 1.0);
        let d = p - q;
        let dl = length(d);
        if (dl >= cap_max[c] + skin + keep) {
            continue;
        }
        let tt = dot(tg - a, ab) / l2;
        let dt = tg - (a + ab * clamp(tt, 0.0, 1.0));
        let home = length(dt);
        let r = radius_at(c, t, d) + skin;
        if (dl >= max(r, min(home, r + keep))) {
            continue;
        }
        var dir = unit(d, cap_u[c]);
        if (home > 1e-5 && (dl < 1e-5 || (dot(d, dt) < 0.0 && dl < 0.5 * r))) {
            dir = dt / home;
        }
        let out = radius_at(c, t, dir) + skin;
        p = q + dir * max(out, min(home, out + keep));
    }
    return p;
}

// How much a skinned place `tg` lies on the wearer's body (r70 cloth2): 1 at the surface plus
// skin or inside, falling to 0 at KEEP beyond it (the nearest capsule decides).
fn touch(tg: vec3<f32>) -> f32 {
    let skin = SKIN * job.turn.z;
    let keep = KEEP * job.turn.z;
    var gap = keep;
    for (var c = 0u; c < job.counts.z; c = c + 1u) {
        let a = cap_a[c];
        let ab = cap_ab[c];
        let t = dot(tg - a, ab) / max(dot(ab, ab), 1e-9);
        let d = tg - (a + ab * clamp(t, 0.0, 1.0));
        let dl = length(d);
        if (dl >= cap_max[c] + skin + keep) {
            continue;
        }
        gap = min(gap, dl - (radius_at(c, t, d) + skin));
    }
    return clamp(1.0 - gap / max(keep, 1e-6), 0.0, 1.0);
}

// `p` out of the bodies of the figures near this one (RENDER-10-J): each posed capsule as a plain
// round one of radius half way between its mean and widest, plus the skin.
fn collide_others(p0: vec3<f32>) -> vec3<f32> {
    var p = p0;
    let skin = SKIN * job.turn.z;
    for (var n = 0u; n < job.ids.y; n = n + 1u) {
        let slot = job.near[n];
        let count = job.near_n[n];
        for (var c = 0u; c < count; c = c + 1u) {
            let e = (slot * 16u + c) * 2u;
            let a = posed[e].xyz - job.origin.xyz;
            let ab = posed[e + 1u].xyz - job.origin.xyz - a;
            let r = posed[e].w + skin;
            let t = clamp(dot(p - a, ab) / max(dot(ab, ab), 1e-9), 0.0, 1.0);
            let q = a + ab * t;
            let d = p - q;
            if (dot(d, d) < r * r) {
                p = q + unit(d, vec3<f32>(0.0, 1.0, 0.0)) * r;
            }
        }
    }
    return p;
}

// This figure's capsules posed into the frame's slot, for the cloth of the figures near it.
@compute @workgroup_size(16)
fn pose_body(@builtin(local_invocation_id) lid: vec3<u32>) {
    let t = lid.x;
    if (t >= job.counts.z) {
        return;
    }
    let c = capsules[t];
    let base = job.counts.w;
    let ma = palette[base + c.bones.x];
    let mb = palette[base + c.bones.y];
    var sum = 0.0;
    var widest = 0.0;
    for (var k = 0u; k < 6u; k = k + 1u) {
        let r = c.radii[k];
        sum = sum + r.x + r.y + r.z + r.w;
        widest = max(widest, max(max(r.x, r.y), max(r.z, r.w)));
    }
    let e = (job.ids.x * 16u + t) * 2u;
    posed[e] = vec4<f32>(orient((ma * vec4<f32>(c.a.xyz, 1.0)).xyz) + job.origin.xyz, 0.5 * (sum / 24.0 + widest) * job.turn.z);
    posed[e + 1u] = vec4<f32>(orient((mb * vec4<f32>(c.b.xyz, 1.0)).xyz) + job.origin.xyz, 0.0);
}

// How deep `p` is inside the body (the most over the capsules; negative outside all).
fn depth(p: vec3<f32>) -> f32 {
    var most = -1e9;
    for (var c = 0u; c < job.counts.z; c = c + 1u) {
        let a = cap_a[c];
        let ab = cap_ab[c];
        let t = dot(p - a, ab) / max(dot(ab, ab), 1e-9);
        let d = p - (a + ab * clamp(t, 0.0, 1.0));
        let dl = length(d);
        // Farther out than the widest radius: an upper bound, outside either way.
        if (dl >= cap_max[c]) {
            most = max(most, cap_max[c] - dl);
            continue;
        }
        most = max(most, radius_at(c, t, d) - dl);
    }
    return most;
}

@compute @workgroup_size(128)
fn cloth(@builtin(local_invocation_id) lid: vec3<u32>) {
    let t = lid.x;
    let n = job.counts.x;
    let scale = job.turn.z;
    if (t < job.counts.z) {
        let c = capsules[t];
        let base = job.counts.w;
        let ma = palette[base + c.bones.x];
        let mb = palette[base + c.bones.y];
        let a = orient((ma * vec4<f32>(c.a.xyz, 1.0)).xyz);
        let b = orient((mb * vec4<f32>(c.b.xyz, 1.0)).xyz);
        let ab = b - a;
        let axis = unit(ab, vec3<f32>(0.0, 1.0, 0.0));
        let v3 = cross(unit(c.b.xyz - c.a.xyz, vec3<f32>(0.0, 0.0, 1.0)), c.frame.xyz);
        let uw = turned((ma * vec4<f32>(c.frame.xyz, 0.0)).xyz);
        let u = unit(uw - axis * dot(uw, axis), vec3<f32>(1.0, 0.0, 0.0));
        let vw = turned((ma * vec4<f32>(v3, 0.0)).xyz);
        let v0 = vw - axis * dot(vw, axis);
        cap_a[t] = a;
        cap_ab[t] = ab;
        cap_u[t] = u;
        cap_v[t] = unit(v0 - u * dot(v0, u), cross(axis, u));
        var widest = 0.0;
        for (var k = 0u; k < 6u; k = k + 1u) {
            let r = c.radii[k] * scale;
            cap_r[t][k * 4u] = r.x;
            cap_r[t][k * 4u + 1u] = r.y;
            cap_r[t][k * 4u + 2u] = r.z;
            cap_r[t][k * 4u + 3u] = r.w;
            widest = max(widest, max(max(r.x, r.y), max(r.z, r.w)));
        }
        cap_max[t] = widest;
    }
    let reset = job.drive.w > 0.5;
    // The part of the figure's turn the cloth is carried round with (beyond the lag it may keep;
    // a fast turn otherwise swings the body through the hanging cloth).
    let cs = job.carry.x;
    let cc = job.carry.y;
    var prior: array<vec3<f32>, 4>;
    for (var k = 0u; k < 4u; k = k + 1u) {
        let i = t + k * 128u;
        if (i < n) {
            let tg = target_of(i);
            var x = sim_state[2u * i].xyz - job.drive.xyz;
            var p = sim_state[2u * i + 1u].xyz - job.drive.xyz;
            x = vec3<f32>(x.x * cc - x.z * cs, x.y, x.x * cs + x.z * cc);
            p = vec3<f32>(p.x * cc - p.z * cs, p.y, p.x * cs + p.z * cc);
            if (reset) {
                x = tg;
                p = tg;
            }
            pos[i] = x;
            prior[k] = p;
        }
    }
    workgroupBarrier();
    // The contact (r70 cloth2): where the skinned drape lies on a limb, the cloth goes with it.
    // A free particle whose skinned place is within KEEP of the body's surface plus skin follows
    // that place in proportion (all of it at the surface), so a striding shin pushes the skirt
    // over it forward as the original's skinned skirt does, instead of the particles sliding off
    // round the capsule and the leg coming out between them.
    var contact: array<f32, 4>;
    for (var k = 0u; k < 4u; k = k + 1u) {
        let i = t + k * 128u;
        contact[k] = 0.0;
        if (i < n && particles[i].pin < FIRM) {
            contact[k] = touch(target_of(i));
        }
    }
    let steps = u32(job.shape.w);
    let h = job.turn.w / f32(steps);
    let top_speed = job.carry.z * scale * h;
    for (var s = 0u; s < steps; s = s + 1u) {
        // Verlet step, the step's move limited.
        for (var k = 0u; k < 4u; k = k + 1u) {
            let i = t + k * 128u;
            if (i < n) {
                let x = pos[i];
                let loose = 1.0 - particles[i].pin;
                let flutter = 0.7 + 0.3 * sin(job.wind.w * 2.3 + f32(i) * 0.83);
                let a = vec3<f32>(0.0, -job.shape.y, 0.0) + job.wind.xyz * flutter;
                var vel = (x - prior[k]) * job.shape.x;
                let vl = length(vel);
                if (vl > top_speed) {
                    vel = vel * (top_speed / vl);
                }
                prior[k] = x;
                pos[i] = x + vel + a * (h * h) * loose;
            }
        }
        // Constraint sweeps (Jacobi: read all, then write all).
        for (var it = 0u; it < 4u; it = it + 1u) {
            workgroupBarrier();
            var nexts: array<vec3<f32>, 4>;
            for (var k = 0u; k < 4u; k = k + 1u) {
                let i = t + k * 128u;
                if (i < n) {
                    let part = particles[i];
                    var p = pos[i];
                    var corr = vec3<f32>(0.0);
                    let mine = 1.0 - part.pin + 0.02;
                    for (var l = part.first; l < part.first + part.count; l = l + 1u) {
                        let lk = links[l];
                        let q = pos[lk.other];
                        let d = q - p;
                        let dl = length(d);
                        if (dl > 1e-5) {
                            let theirs = 1.0 - particles[lk.other].pin + 0.02;
                            let share = mine / (mine + theirs);
                            corr = corr + d * ((dl - lk.rest * scale) / dl) * share;
                        }
                    }
                    p = p + corr * (job.shape.z / max(f32(part.count), 1.0));
                    let tg = target_of(i);
                    p = mix(p, tg, max(part.pin, contact[k]));
                    // The tether (r65): a particle stays within TETHER metres x its looseness of
                    // its skinned place. Four Jacobi sweeps leave the links stretchy, so a free
                    // panel (a slit robe's side) trailed a metre over the ground behind a walking
                    // figure and pulled long slivers out of the hem (Screenshots/cloth_glitch.png).
                    let off = p - tg;
                    let reach = TETHER * scale * (1.0 - part.pin);
                    let ol = length(off);
                    if (ol > reach) {
                        p = tg + off * (reach / max(ol, 1e-6));
                    }
                    // The body last, so what is drawn is outside it (r68).
                    // Twice: a push out of one capsule may land in its neighbour (between the
                    // thighs, at the hip).
                    // Still inside, squeezed where two capsules overlap (a thigh and the other
                    // calf in a stride): its skinned place pushed out, if that is shallower.
                    if (part.pin < FIRM) {
                        p = collide_others(p);
                        p = collide(collide(p, tg), tg);
                        let deep = depth(p);
                        if (deep > 0.0) {
                            let home = collide(tg, tg);
                            if (depth(home) < deep) {
                                p = home;
                            }
                        }
                    }
                    nexts[k] = p;
                }
            }
            workgroupBarrier();
            for (var k = 0u; k < 4u; k = k + 1u) {
                let i = t + k * 128u;
                if (i < n) {
                    pos[i] = nexts[k];
                }
            }
        }
        workgroupBarrier();
    }
    for (var k = 0u; k < 4u; k = k + 1u) {
        let i = t + k * 128u;
        if (i < n) {
            sim_state[2u * i] = vec4<f32>(pos[i], 1.0);
            sim_state[2u * i + 1u] = vec4<f32>(prior[k], 1.0);
        }
    }
    // From here `pos` holds how far each particle is from its skinned place (read before any vertex
    // is written).
    for (var k = 0u; k < 4u; k = k + 1u) {
        let i = t + k * 128u;
        if (i < n) {
            pos[i] = pos[i] - target_of(i);
        }
    }
    workgroupBarrier();
    storageBarrier();
    for (var v = t; v < job.counts.y; v = v + 128u) {
        let o = verts[3u * v] * 8u;
        let corners = verts[3u * v + 1u];
        let steps = verts[3u * v + 2u];
        let tg = vec3<f32>(dst[o], dst[o + 1u], dst[o + 2u]);
        var p = tg;
        if (steps == ALL_STEPS) {
            p = sim_state[2u * (corners & NO_PARTICLE)].xyz;
        } else {
            // Between the corners of its file triangle: as far from its own skinned place as they
            // are from theirs, a corner that is no cloth not at all (RENDER-10-L).
            var pin = 0.0;
            for (var c = 0u; c < 3u; c = c + 1u) {
                let i = (corners >> (10u * c)) & NO_PARTICLE;
                let w = f32((steps >> (8u * c)) & 255u) / f32(ALL_STEPS);
                if (i == NO_PARTICLE) {
                    pin = pin + w;
                } else {
                    pin = pin + w * particles[i].pin;
                    p = p + w * pos[i];
                }
            }
            // The corners are outside the body, the triangle between them may cut into it: the same
            // contact and the same push as theirs, less where the cloth is held.
            if (pin < FIRM) {
                p = mix(p, tg, touch(tg));
                p = mix(p, collide(collide(p, tg), tg), min((FIRM - pin) * 4.0, 1.0));
            }
        }
        // A particle that left the pose by more than two metres (or is not a number) is drawn
        // at its skinned place: a vertex is never lost (r44 figanim).
        let off = p - tg;
        if (!(dot(off, off) <= 4.0)) {
            p = tg;
        }
        // A figure going over to plain skinning or back (carry.w: how much of the cloth shows).
        if (job.carry.w < 1.0) {
            p = mix(tg, p, job.carry.w);
        }
        dst[o] = p.x;
        dst[o + 1u] = p.y;
        dst[o + 2u] = p.z;
    }
}
"#;

/// A figure mesh's uploaded cloth and its simulation state.
struct MeshCloth {
    source_id: u64,
    target: crate::skinning::PosedRange,
    _buffers: Vec<wgpu::Buffer>,
    group: wgpu::BindGroup,
    particles: u32,
    verts: u32,
    capsules: u32,
    /// Of them, the body's (the rest are the weapon and the shield).
    body: u32,
    /// Where the figure's node was at the last step, and when (the pass's clock), and its turn.
    last: Option<([f32; 3], f64, f32)>,
}

/// How a cloth figure is seen this frame (PERF-01-106).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClothView {
    /// Whether any of it can be in the picture or the water's mirror (with a margin).
    pub visible: bool,
    /// Its standing height as a share of the picture's height.
    pub screen_share: f32,
}

/// The seconds a figure takes to blend from its cloth to plain skinning, or back.
const LOD_BLEND_SECONDS: f32 = 0.25;

/// How much of figure `view`'s cloth shows this step, from its weight before (`None`: it was not
/// stepped, being unseen or new) and the threshold share (0: off): `(weight, wants full cloth)`.
/// A figure unseen last time takes its side at once; a seen one changes side only past the
/// threshold's margin and blends.
fn lod_weight(held: Option<(f32, bool)>, share: f32, threshold: f32, dt: f32) -> (f32, bool) {
    if threshold <= 0.0 {
        return (1.0, true);
    }
    let full = match held {
        Some((_, true)) => share >= threshold * 0.9,
        Some((_, false)) => share > threshold * 1.1,
        None => share >= threshold,
    };
    let target = if full { 1.0 } else { 0.0 };
    let weight = match held {
        Some((weight, _)) => {
            let step = dt / LOD_BLEND_SECONDS;
            if target > weight {
                (weight + step).min(target)
            } else {
                (weight - step).max(target)
            }
        }
        None => target,
    };
    (weight, full)
}

#[cfg(test)]
mod switch_tests {
    use super::{in_margin, lod_weight};

    /// The margin the counter names is the one the rule keeps a figure's side in.
    #[test]
    fn inside_the_margin_a_figure_keeps_its_side() {
        let threshold = 0.028;
        for share in [0.0253, 0.028, 0.0307] {
            assert!(in_margin(share, threshold), "{share}");
            for full in [false, true] {
                let held = Some((f32::from(u8::from(full)), full));
                assert_eq!(lod_weight(held, share, threshold, 0.1).1, full, "{share}");
            }
        }
        for (share, side) in [(0.0251, false), (0.0309, true)] {
            assert!(!in_margin(share, threshold), "{share}");
            let held = Some((f32::from(u8::from(!side)), !side));
            assert_eq!(lod_weight(held, share, threshold, 0.1).1, side, "{share}");
        }
        assert!(!in_margin(0.028, 0.0), "the rule is off");
    }
}

/// One figure's job this frame, as the skinner hands it over.
pub struct ClothJob<'a> {
    pub mesh: usize,
    pub source: &'a Arc<ClothSource>,
    /// The figure's posed vertex range in the shared arena (perf5-r41).
    pub vertex_buffer: crate::skinning::PosedRange,
    /// Element index in the palette of the body part's rig.
    pub palette_base: u32,
    pub turn: (f32, f32),
    pub scale: f32,
    /// The figure's node position (renderer space), if the scene has one.
    pub position: Option<[f32; 3]>,
}

/// The GPU side: the pipeline, each figure's upload and state, the frame's jobs.
pub struct GpuCloth {
    pipeline: wgpu::ComputePipeline,
    /// How this frame's cloth figures are seen, by mesh (empty: all in full view).
    views: std::collections::HashMap<usize, ClothView>,
    /// Each seen cloth figure's `(weight, wants full cloth)` ([`lod_weight`]).
    lod: std::collections::HashMap<usize, (f32, bool)>,
    /// When a seen figure last changed side, by the pass's clock ([`SwitchCounts::back`]).
    switched: std::collections::HashMap<usize, f64>,
    /// The threshold `lod` was decided with.
    lod_threshold: Option<f32>,
    /// Poses a figure's capsules for the cloth of the figures near it (RENDER-10-J).
    pose_pipeline: wgpu::ComputePipeline,
    /// The frame's posed bodies, MAX_CAPSULES slots of two vec4s per active figure.
    posed: Option<(wgpu::Buffer, u64)>,
    mesh_layout: wgpu::BindGroupLayout,
    frame_layout: wgpu::BindGroupLayout,
    meshes: BTreeMap<usize, MeshCloth>,
    jobs: Option<(wgpu::Buffer, u64)>,
    clock: Option<std::time::Instant>,
    /// The scenario clock's step count at the last frame ([`set_scenario_clock`]).
    scenario_steps: Option<i64>,
    seconds: f64,
}

impl GpuCloth {
    pub fn new(device: &wgpu::Device) -> GpuCloth {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sf-render cloth"),
            source: wgpu::ShaderSource::Wgsl(CLOTH_WGSL.into()),
        });
        let storage = |binding: u32, read_only: bool| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let mesh_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sf-render cloth mesh"),
            entries: &[
                storage(0, true),
                storage(1, true),
                storage(2, true),
                storage(3, true),
                storage(4, false),
                storage(5, false),
            ],
        });
        let frame_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sf-render cloth frame"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: wgpu::BufferSize::new(
                            std::mem::size_of::<JobHeader>() as u64
                        ),
                    },
                    count: None,
                },
                storage(1, true),
                storage(2, false),
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sf-render cloth"),
            bind_group_layouts: &[Some(&mesh_layout), Some(&frame_layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("sf-render cloth"),
            layout: Some(&layout),
            module: &module,
            entry_point: Some("cloth"),
            compilation_options: Default::default(),
            cache: None,
        });
        let pose_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("sf-render cloth pose"),
            layout: Some(&layout),
            module: &module,
            entry_point: Some("pose_body"),
            compilation_options: Default::default(),
            cache: None,
        });
        GpuCloth {
            pipeline,
            views: Default::default(),
            lod: Default::default(),
            switched: Default::default(),
            lod_threshold: None,
            pose_pipeline,
            posed: None,
            mesh_layout,
            frame_layout,
            meshes: BTreeMap::new(),
            jobs: None,
            clock: None,
            scenario_steps: None,
            seconds: 0.0,
        }
    }

    /// How the cloth figures are seen from now on, by mesh ([`ClothView`]); a figure not
    /// named is in full view.
    pub fn set_views(&mut self, views: std::collections::HashMap<usize, ClothView>) {
        self.views = views;
    }

    /// Step every job's cloth once, inside the skinning pass (after the figures' meshes were
    /// skinned). `palette` is the skinner's frame palette.
    pub fn encode(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pass: &mut wgpu::ComputePass<'_>,
        palette: &wgpu::Buffer,
        jobs: &[ClothJob<'_>],
    ) {
        if jobs.is_empty() {
            return;
        }
        let now = std::time::Instant::now();
        let (dt, steps) = if let Some(clock) = scenario_clock() {
            // A scenario's clock: as many steps as the clock advanced by since the last frame
            // (none on a frame inside one clock step; the shader then only poses), never as
            // many as the frames the machine drew.
            let total = (clock / SCENARIO_STEP).floor() as i64;
            let n = match self.scenario_steps.replace(total) {
                Some(before) => (total - before).clamp(0, 36) as u32,
                None => 1,
            };
            (n as f32 * SCENARIO_STEP as f32, n)
        } else {
            self.scenario_steps = None;
            let dt = fixed_step()
                .unwrap_or_else(|| {
                    self.clock
                        .map_or(1.0 / 60.0, |c| now.duration_since(c).as_secs_f32() * pace())
                })
                .clamp(0.002, 0.05);
            (dt, ((dt * 60.0).round() as u32).clamp(1, 3))
        };
        self.clock = Some(now);
        self.seconds += f64::from(dt);
        // The figures this frame: every cloth figure, then the plain bodies near one (a cloth
        // meets the bodies of the figures within reach, RENDER-10-J).
        let extras = extra_collision();
        // Which figures run their cloth (PERF-01-106): those in view and large enough
        // on screen. The rest keep the skinned pose the skinning pass just wrote; their solver
        // starts again from it when they come back.
        let threshold = simplify_share();
        if self.lod_threshold.replace(threshold) != Some(threshold) {
            // A changed rule decides every figure anew: the margin belongs to the old one.
            self.lod.clear();
            self.switched.clear();
        }
        let mut weights: std::collections::HashMap<usize, f32> = Default::default();
        let mut counts = [0u32; 3];
        let mut margin = 0u32;
        for job in jobs.iter().filter(|j| !j.source.particles.is_empty()) {
            let view = self.views.get(&job.mesh).copied().unwrap_or(ClothView {
                visible: true,
                screen_share: 1.0,
            });
            if !view.visible {
                counts[2] += 1;
                self.lod.remove(&job.mesh);
                self.switched.remove(&job.mesh);
                if let Some(entry) = self.meshes.get_mut(&job.mesh) {
                    entry.last = None;
                }
                continue;
            }
            let held = self.lod.get(&job.mesh).copied();
            let (weight, full) = lod_weight(held, view.screen_share, threshold, dt);
            self.lod.insert(job.mesh, (weight, full));
            margin += u32::from(in_margin(view.screen_share, threshold));
            if held.is_some_and(|(_, before)| before != full) {
                let [_, up, down, back] = &SWITCHES;
                if full { up } else { down }.fetch_add(1, Ordering::Relaxed);
                if self
                    .switched
                    .insert(job.mesh, self.seconds)
                    .is_some_and(|at| self.seconds - at < BACK_SECONDS)
                {
                    back.fetch_add(1, Ordering::Relaxed);
                }
            }
            if weight > 0.0 {
                counts[0] += 1;
                weights.insert(job.mesh, weight);
            } else {
                counts[1] += 1;
                if let Some(entry) = self.meshes.get_mut(&job.mesh) {
                    entry.last = None;
                }
            }
        }
        for (held, now) in FIGURES.iter().zip(counts) {
            held.store(now, Ordering::Relaxed);
        }
        SWITCHES[0].store(margin, Ordering::Relaxed);
        let mut active: Vec<&ClothJob<'_>> = jobs
            .iter()
            .filter(|j| weights.contains_key(&j.mesh))
            .take(MAX_FIGURES)
            .collect();
        let cloth_count = active.len();
        // The bodies a cloth may meet: the plain ones, and the figures whose cloth rests.
        let bodies: Vec<&ClothJob<'_>> = jobs
            .iter()
            .filter(|j| !weights.contains_key(&j.mesh) && !j.source.capsules.is_empty())
            .collect();
        // Each cloth figure's nearest neighbours among the cloth and plain bodies: (the slot in
        // `active`, once the plain ones are added, and the distance).
        let place_of = |j: &ClothJob<'_>| j.position;
        let mut near: Vec<Vec<usize>> = vec![Vec::new(); cloth_count];
        let mut wanted: Vec<usize> = Vec::new();
        if extras {
            for i in 0..cloth_count {
                let Some(at) = active.get(i).and_then(|j| place_of(j)) else {
                    continue;
                };
                let mut found: Vec<(f32, usize)> = Vec::new();
                for (k, other) in active.iter().take(cloth_count).enumerate() {
                    if k != i {
                        if let Some(o) = place_of(other) {
                            let d = len(sub(o, at));
                            if d < NEIGHBOUR_REACH {
                                found.push((d, k));
                            }
                        }
                    }
                }
                for (k, other) in bodies.iter().enumerate() {
                    if let Some(o) = place_of(other) {
                        let d = len(sub(o, at));
                        if d < NEIGHBOUR_REACH {
                            found.push((d, cloth_count + k));
                        }
                    }
                }
                found.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
                for (_, k) in found.into_iter().take(MAX_NEIGHBOURS) {
                    if k >= cloth_count && !wanted.contains(&k) {
                        wanted.push(k);
                    }
                    if let Some(list) = near.get_mut(i) {
                        list.push(k);
                    }
                }
            }
        }
        // Slots: the cloth figures, then the plain bodies somebody meets.
        wanted.sort_unstable();
        for k in &wanted {
            if let Some(b) = bodies.get(k - cloth_count) {
                active.push(b);
            }
        }
        let slot_of = |k: usize| -> usize {
            if k < cloth_count {
                k
            } else {
                cloth_count + wanted.iter().position(|w| *w == k).unwrap_or(0)
            }
        };
        let posing: BTreeSet<usize> = near.iter().flatten().map(|k| slot_of(*k)).collect();
        let mut headers: Vec<u8> = Vec::new();
        // (mesh, runs the cloth, poses its capsules for the others)
        let mut used: Vec<(usize, bool, bool)> = Vec::new();
        for (slot, job) in active.iter().enumerate() {
            let (particles, verts, capsules, body_capsules, last) = {
                let Some(entry) = self.mesh_cloth(device, queue, job) else {
                    // Keep the slot: a zero header, nothing run.
                    headers.resize(headers.len() + JOB_STRIDE as usize, 0);
                    used.push((job.mesh, false, false));
                    continue;
                };
                (
                    entry.particles,
                    entry.verts,
                    entry.capsules,
                    entry.body,
                    entry.last,
                )
            };
            // The capsules in use: the body's alone with the extra collision off.
            let capsules = if extras { capsules } else { body_capsules };
            let position = job.position.unwrap_or([0.0; 3]);
            let heading = job.turn.0.atan2(job.turn.1);
            let (mut reset, mut delta, mut carry) = (true, [0.0f32; 3], 0.0f32);
            if let Some((last, at, last_heading)) = last.filter(|_| slot < cloth_count) {
                let d = [
                    position[0] - last[0],
                    position[1] - last[1],
                    position[2] - last[2],
                ];
                // A figure that jumped (a teleport, a new place) or was not seen for a while
                // starts again from its pose.
                if len(d) < 4.0 && self.seconds - at < 0.5 {
                    reset = false;
                    // A scenario clock's frame inside one clock step moves nothing and turns
                    // nothing: the move and the turn are taken at the step that integrates
                    // them, whole, with that step's time (the carried turn's lag is per time,
                    // so frames that split it differently gave other cloth; nondet28).
                    if steps > 0 || scenario_clock().is_none() {
                        delta = d;
                        carry = carried_turn(heading - last_heading, dt);
                    }
                }
            }
            if slot < cloth_count && (steps > 0 || scenario_clock().is_none()) {
                if let Some(entry) = self.meshes.get_mut(&job.mesh) {
                    entry.last = Some((position, self.seconds, heading));
                }
            }
            let wind = wind_push(position, self.seconds as f32);
            let (mut ids, mut neighbours, mut counts) =
                ([slot as u32, 0, 0, 0], [0u32; 4], [0u32; 4]);
            for k in near.get(slot).into_iter().flatten().take(MAX_NEIGHBOURS) {
                let s = slot_of(*k);
                let n = active
                    .get(s)
                    .and_then(|j| self.meshes.get(&j.mesh))
                    .map_or(0, |e| e.capsules);
                if let (Some(n_slot), Some(n_count)) = (
                    neighbours.get_mut(ids[1] as usize),
                    counts.get_mut(ids[1] as usize),
                ) {
                    *n_slot = s as u32;
                    *n_count = n;
                    ids[1] += 1;
                }
            }
            let header = JobHeader {
                counts: [particles, verts, capsules, job.palette_base],
                turn: [job.turn.0, job.turn.1, job.scale, dt],
                drive: [delta[0], delta[1], delta[2], if reset { 1.0 } else { 0.0 }],
                wind: [wind[0], wind[1], wind[2], self.seconds as f32],
                shape: [tune::DAMPING, tune::GRAVITY, tune::RELAX, steps as f32],
                carry: [
                    carry.sin(),
                    carry.cos(),
                    tune::TOP_SPEED,
                    weights.get(&job.mesh).copied().unwrap_or(1.0),
                ],
                origin: [position[0], position[1], position[2], 0.0],
                ids,
                near: neighbours,
                near_n: counts,
            };
            headers.extend_from_slice(bytemuck::bytes_of(&header));
            headers.resize(
                headers.len() + JOB_STRIDE as usize - std::mem::size_of::<JobHeader>(),
                0,
            );
            used.push((job.mesh, particles > 0, posing.contains(&slot)));
        }
        if used.is_empty() {
            return;
        }
        let need = headers.len() as u64;
        if self.jobs.as_ref().is_none_or(|(_, cap)| *cap < need) {
            let cap = need.next_power_of_two().max(JOB_STRIDE * 8);
            self.jobs = Some((
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("sf-render cloth jobs"),
                    size: cap,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }),
                cap,
            ));
        }
        let Some((jobs_buffer, _)) = self.jobs.as_ref() else {
            return;
        };
        queue.write_buffer(jobs_buffer, 0, &headers);
        // The posed bodies: MAX_CAPSULES slots of two vec4s for each figure of the frame.
        let posed_need = (used.len() * MAX_CAPSULES * 32) as u64;
        if self.posed.as_ref().is_none_or(|(_, cap)| *cap < posed_need) {
            let cap = posed_need.next_power_of_two().max(4096);
            self.posed = Some((
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("sf-render cloth posed"),
                    size: cap,
                    usage: wgpu::BufferUsages::STORAGE,
                    mapped_at_creation: false,
                }),
                cap,
            ));
        }
        let Some((posed_buffer, _)) = self.posed.as_ref() else {
            return;
        };
        let frame_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sf-render cloth frame"),
            layout: &self.frame_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: jobs_buffer,
                        offset: 0,
                        size: wgpu::BufferSize::new(std::mem::size_of::<JobHeader>() as u64),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: palette.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: posed_buffer.as_entire_binding(),
                },
            ],
        });
        // The bodies the cloths meet are posed first (a dispatch's writes are seen by the next).
        pass.set_pipeline(&self.pose_pipeline);
        for (k, (mesh, _, poses)) in used.iter().enumerate() {
            let Some(entry) = self.meshes.get(mesh).filter(|_| *poses) else {
                continue;
            };
            pass.set_bind_group(0, &entry.group, &[]);
            pass.set_bind_group(1, &frame_group, &[k as u32 * JOB_STRIDE as u32]);
            pass.dispatch_workgroups(1, 1, 1);
        }
        pass.set_pipeline(&self.pipeline);
        for (k, (mesh, runs, _)) in used.iter().enumerate() {
            let Some(entry) = self.meshes.get(mesh).filter(|_| *runs) else {
                continue;
            };
            pass.set_bind_group(0, &entry.group, &[]);
            pass.set_bind_group(1, &frame_group, &[k as u32 * JOB_STRIDE as u32]);
            pass.dispatch_workgroups(1, 1, 1);
        }
        // Benchmark only (`OPENFORCE_CLOTH_BENCH=N`): run the first figure's step N times in
        // all, to time a crowd of cloth figures with one on screen. The picture is not valid.
        if let (Some(n), Some(first)) = (bench_repeat(), used.iter().find(|u| u.1)) {
            if let Some(entry) = self.meshes.get(&first.0) {
                pass.set_bind_group(0, &entry.group, &[]);
                pass.set_bind_group(1, &frame_group, &[0]);
                for _ in 1..n {
                    pass.dispatch_workgroups(1, 1, 1);
                }
            }
        }
    }

    /// The mesh's uploaded cloth, made (or remade for a new model or buffer) as needed.
    fn mesh_cloth(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        job: &ClothJob<'_>,
    ) -> Option<&MeshCloth> {
        let fresh = self
            .meshes
            .get(&job.mesh)
            .is_none_or(|m| m.source_id != job.source.id || m.target != job.vertex_buffer);
        if fresh {
            let capacity = job.vertex_buffer.vertices();
            let source = job.source;
            let verts: Vec<[u32; 3]> = source
                .verts
                .iter()
                .copied()
                .filter(|v| u64::from(v[0]) < capacity)
                .collect();
            let particles = source.particles.len();
            if particles > MAX_PARTICLES || (particles > 0 && verts.is_empty()) {
                self.meshes.remove(&job.mesh);
                return None;
            }
            let make = |label: &str, data: &[u8], extra: wgpu::BufferUsages| {
                let size = (data.len() as u64).max(16);
                let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(label),
                    size,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | extra,
                    mapped_at_creation: false,
                });
                if !data.is_empty() {
                    queue.write_buffer(&buffer, 0, data);
                }
                buffer
            };
            let none = wgpu::BufferUsages::empty();
            let b_particles = make(
                "cloth particles",
                bytemuck::cast_slice(&source.particles),
                none,
            );
            let b_links = make("cloth links", bytemuck::cast_slice(&source.links), none);
            let b_caps = make(
                "cloth capsules",
                bytemuck::cast_slice(&source.capsules),
                none,
            );
            let b_verts = make("cloth verts", bytemuck::cast_slice(&verts), none);
            let b_state = make("cloth state", &vec![0u8; particles * 32], none);
            let entries = [&b_particles, &b_links, &b_caps, &b_verts, &b_state];
            let mut group_entries: Vec<wgpu::BindGroupEntry<'_>> = entries
                .iter()
                .enumerate()
                .map(|(i, b)| wgpu::BindGroupEntry {
                    binding: i as u32,
                    resource: b.as_entire_binding(),
                })
                .collect();
            // The figure's range of the shared vertex arena, bound at its offset.
            group_entries.push(wgpu::BindGroupEntry {
                binding: entries.len() as u32,
                resource: job.vertex_buffer.binding(),
            });
            let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("sf-render cloth mesh"),
                layout: &self.mesh_layout,
                entries: &group_entries,
            });
            self.meshes.insert(
                job.mesh,
                MeshCloth {
                    source_id: source.id,
                    target: job.vertex_buffer.clone(),
                    _buffers: vec![b_particles, b_links, b_caps, b_verts, b_state],
                    group,
                    particles: particles as u32,
                    verts: verts.len() as u32,
                    capsules: source.capsules.len() as u32,
                    body: source.body_capsules as u32,
                    last: None,
                },
            );
        }
        self.meshes.get(&job.mesh)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shader_sizes_follow_max_capsules() {
        let n = MAX_CAPSULES;
        assert!(MAX_PARTICLES <= NO_PARTICLE as usize);
        for want in [
            format!("var<workgroup> pos: array<vec3<f32>, {MAX_PARTICLES}>;"),
            format!("const NO_PARTICLE: u32 = {NO_PARTICLE}u;"),
            format!("const ALL_STEPS: u32 = {FILE_STEPS}u;"),
            format!("var<workgroup> cap_a: array<vec3<f32>, {n}>;"),
            format!("var<workgroup> cap_max: array<f32, {n}>;"),
            format!("array<array<f32, 24>, {n}>;"),
            format!("(slot * {n}u + c) * 2u"),
            format!("(job.ids.x * {n}u + t) * 2u"),
            format!("@compute @workgroup_size({n})\nfn pose_body"),
        ] {
            assert!(CLOTH_WGSL.contains(&want), "{want}");
        }
    }

    /// The switch has a margin, blends over its seconds, and an unseen figure takes its side
    /// at once (PERF-01-106).
    #[test]
    fn a_small_figures_cloth_rests_with_a_margin_and_a_blend() {
        let t = 0.028;
        assert_eq!(lod_weight(None, 0.030, t, 0.01), (1.0, true));
        assert_eq!(lod_weight(None, 0.026, t, 0.01), (0.0, false));
        assert_eq!(lod_weight(None, 0.001, 0.0, 0.01), (1.0, true), "0 is off");
        // Between the margins each side keeps its own.
        assert_eq!(lod_weight(Some((1.0, true)), 0.0255, t, 0.01), (1.0, true));
        assert_eq!(
            lod_weight(Some((0.0, false)), 0.0305, t, 0.01),
            (0.0, false)
        );
        // Past them it blends, a quarter second from end to end.
        let (w, full) = lod_weight(Some((1.0, true)), 0.020, t, 0.05);
        assert!(!full && (w - 0.8).abs() < 1e-6, "{w}");
        let (w, full) = lod_weight(Some((0.0, false)), 0.040, t, 0.1);
        assert!(full && (w - 0.4).abs() < 1e-6, "{w}");
        assert_eq!(lod_weight(Some((0.9, true)), 0.040, t, 0.1), (1.0, true));
    }

    #[test]
    fn cloth_bones_are_the_free_chain_only() {
        assert!(is_cloth_bone("Bip_hero Bone01"));
        assert!(is_cloth_bone("Bip01 Bone20"));
        assert!(!is_cloth_bone("Bip_hero Spine1"));
        assert!(!is_cloth_bone("Bip_hero L Thigh"));
    }

    #[test]
    fn the_distance_to_a_segment_clamps_at_its_ends() {
        let (a, b) = ([0.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
        assert!((segment_distance([1.0, 0.0, 0.5], a, b) - 1.0).abs() < 1e-6);
        assert!((segment_distance([0.0, 0.0, 3.0], a, b) - 2.0).abs() < 1e-6);
    }

    #[test]
    fn a_job_header_matches_the_shaders_struct() {
        // Ten vec4s, 160 bytes, well inside the 256-byte stride.
        assert_eq!(std::mem::size_of::<JobHeader>(), 160);
        assert_eq!(std::mem::size_of::<Particle>(), 16);
        assert_eq!(std::mem::size_of::<BodyCapsule>(), 160);
    }

    /// A `w x h` grid of quads at `x0` (rows going down in z), appended to the mesh.
    fn grid(x0: f32, w: u32, h: u32, vertices: &mut Vec<Vertex>, indices: &mut Vec<u32>) -> u32 {
        let base = vertices.len() as u32;
        for j in 0..=h {
            for i in 0..=w {
                vertices.push(Vertex {
                    position: [x0 + i as f32 * 0.1, 0.0, 1.0 - j as f32 * 0.1],
                    normal: [0.0, 1.0, 0.0],
                    uv: [0.0, 0.0],
                });
            }
        }
        for j in 0..h {
            for i in 0..w {
                let a = base + j * (w + 1) + i;
                let (b, c, d) = (a + 1, a + w + 1, a + w + 2);
                indices.extend_from_slice(&[a, c, b, b, c, d]);
            }
        }
        base
    }

    /// RENDER-10-L: a coarse cloth is made of the file's polygons, a plain part's of its own.
    #[test]
    fn a_refined_part_offers_the_files_polygons_as_cloth() {
        let skeleton = Skeleton { bones: Vec::new() };
        // One plain triangle, then a file triangle cut into four (corners 3, 4, 5).
        let indices = [0, 1, 2, 3, 6, 8, 6, 4, 7, 8, 7, 5, 6, 7, 8];
        let half = FILE_STEPS / 2;
        let file = FileTable {
            triangles: vec![[0, 1, 2]],
            at: vec![
                ([0, 0], 0),
                ([FILE_STEPS, 0], 0),
                ([0, FILE_STEPS], 0),
                ([half, 0], 0),
                ([half, half], 0),
                ([0, half], 0),
            ],
        };
        let part = |range: Range<usize>, file| PartInput {
            stem: "figure",
            range,
            file,
            skin: None,
            skeleton: &skeleton,
        };
        let parts = [part(0..3, None), part(3..9, Some(&file))];
        assert_eq!(polygons(&indices, &parts), [0, 1, 2, 3, 4, 5]);
        assert_eq!(parts[0].corners(true), [0, 1, 2]);
        assert_eq!(parts[1].corners(true), [3, 4, 5]);
        assert_eq!(parts[1].corners(false), [3, 4, 5, 6, 7, 8]);
        // A table of another mesh is not believed.
        let parts = [part(0..3, None), part(3..8, Some(&file))];
        assert_eq!(polygons(&indices, &parts), indices);
        // Packed as the shader reads it: in the particles' order, the corner without cloth last.
        let read = |corners, steps| {
            let [vertex, corners, steps] = follower(9, corners, steps);
            assert_eq!(vertex, 9);
            let corners = [0, 10, 20].map(|by| (corners >> by) & NO_PARTICLE);
            (corners, [0, 8, 16].map(|by| (steps >> by) & 255))
        };
        let none = NO_PARTICLE;
        let (a, b, c) = (Some(4), Some(7), Some(511));
        assert_eq!(read([a, None, c], [2, 3, 7]), ([4, 511, none], [2, 7, 3]));
        // On a corner, whichever: that particle and nothing else, the shader's `ALL_STEPS`.
        for (corners, steps) in [
            ([a, b, c], [12, 0, 0]),
            ([None, a, b], [0, 12, 0]),
            ([c, b, a], [0, 0, 12]),
        ] {
            assert_eq!(read(corners, steps), ([4, none, none], [12, 0, 0]));
        }
        // On an edge, seen from the triangles at its two sides.
        assert_eq!(read([a, b, c], [4, 8, 0]), read([b, None, a], [8, 0, 4]));
        // Two corners the cloth welds are one particle.
        assert_eq!(read([b, b, None], [5, 7, 0]), ([7, none, none], [12, 0, 0]));
    }

    /// RENDER-10-L: a sheet of two file triangles in two submeshes, each with its own vertices and
    /// its corners in an order of its own: every vertex at one place has the same entry.
    #[test]
    fn copies_of_a_place_hang_on_the_cloth_alike() {
        let bone = |(index, (name, at)): (usize, (&str, [f32; 3]))| crate::scene::SkeletonBone {
            index,
            name: format!("Bip01 {name}"),
            id: None,
            parent: None,
            reference_position: Vec3::from_array(at),
            reference_rotation: crate::math::Quat::IDENTITY,
        };
        let bones = [
            ("Pelvis", [0.0, 0.0, 1.0]),
            ("Spine1", [0.0, 0.0, 1.3]),
            ("L Thigh", [0.1, 0.0, 1.0]),
            ("R Thigh", [-0.1, 0.0, 1.0]),
            ("L Calf", [0.1, 0.0, 0.5]),
            ("R Calf", [-0.1, 0.0, 0.5]),
        ];
        let skeleton = Skeleton {
            bones: bones.into_iter().enumerate().map(bone).collect(),
        };
        // The file's corners, half a metre before the body; the two triangles share the edge 1-2.
        let corner = [
            [-0.4, 0.5, 0.9],
            [0.4, 0.5, 0.8],
            [-0.4, 0.5, 0.1],
            [0.4, 0.5, 0.0],
        ];
        let cuts = 3u8;
        let step = FILE_STEPS / cuts;
        let (mut vertices, mut indices) = (Vec::new(), Vec::new());
        let mut file = FileTable::default();
        for (t, tri) in [[0usize, 1, 2], [3, 2, 1]].into_iter().enumerate() {
            let mut own = BTreeMap::new();
            for i in 0..=cuts {
                for j in 0..=cuts - i {
                    // From the smaller corner to the larger, as the refinement numbers an edge:
                    // both sides compute one place with the same bits.
                    let mut share = [cuts - i - j, i, j].map(f32::from);
                    share = share.map(|s| s / f32::from(cuts));
                    let mut by: Vec<(usize, f32)> = tri.into_iter().zip(share).collect();
                    by.sort_by_key(|(c, _)| *c);
                    let position =
                        [0, 1, 2].map(|k| by.iter().map(|(c, s)| corner[*c][k] * s).sum());
                    own.insert((i, j), vertices.len() as u32);
                    file.at.push(([i * step, j * step], t as u32));
                    vertices.push(Vertex {
                        position,
                        normal: [0.0, 1.0, 0.0],
                        uv: [t as f32, 0.0],
                    });
                }
            }
            file.triangles
                .push([own[&(0, 0)], own[&(cuts, 0)], own[&(0, cuts)]]);
            for (&(i, j), &a) in &own {
                if let (Some(&b), Some(&c)) = (own.get(&(i + 1, j)), own.get(&(i, j + 1))) {
                    indices.extend([a, b, c]);
                    if let Some(&d) = own.get(&(i + 1, j + 1)) {
                        indices.extend([b, d, c]);
                    }
                }
            }
        }
        let parts = [PartInput {
            stem: "figure_robe_test",
            range: 0..vertices.len(),
            file: Some(&file),
            skin: None,
            skeleton: &skeleton,
        }];
        let polygons = polygons(&indices, &parts);
        let cloth = made_of(&vertices, &polygons, &parts, true, &mut false);
        assert!(cloth.is_some(), "the robe's polygons gave no cloth");
        let Some(cloth) = cloth else { return };
        assert_eq!(cloth.particles.len(), 4);
        assert_eq!(cloth.verts.len(), vertices.len());
        let mut at: BTreeMap<[u32; 3], Vec<[u32; 2]>> = BTreeMap::new();
        for &[v, corners, steps] in &cloth.verts {
            let place = vertices[v as usize].position.map(f32::to_bits);
            at.entry(place).or_default().push([corners, steps]);
        }
        // Four places on the shared edge, two of them corners.
        assert_eq!(at.values().filter(|all| all.len() == 2).count(), 4);
        for all in at.values() {
            assert!(all.iter().all(|e| *e == all[0]), "{all:?}");
        }
        let whole = u32::from(FILE_STEPS);
        assert_eq!(cloth.verts.iter().filter(|v| v[2] == whole).count(), 6);
    }

    /// RENDER-10-L: the solid piece is measured on the file's corners, however finely it is drawn.
    #[test]
    fn a_solid_piece_is_measured_on_the_files_corners() {
        let bone = |(index, name): (usize, &str)| crate::scene::SkeletonBone {
            index,
            name: name.into(),
            id: None,
            parent: None,
            reference_position: Vec3::ZERO,
            reference_rotation: crate::math::Quat::IDENTITY,
        };
        let names = ["Bip01 Spine", "Bip01 Bone01"];
        let skeleton = Skeleton {
            bones: names.into_iter().enumerate().map(bone).collect(),
        };
        let on = |bone: u32| SkinVertex {
            bone: [bone, 0, 0, 0],
            weight: [1.0, 0.0, 0.0, 0.0],
        };
        // Twelve file corners and 48 vertices between them.
        let file = FileTable {
            triangles: vec![[0, 1, 2], [3, 4, 5], [6, 7, 8], [9, 10, 11]],
            at: vec![([0, 0], 0); 60],
        };
        let lump = |capes: &[u32]| {
            let mut skin = vec![on(0); 60];
            capes.iter().for_each(|&v| skin[v as usize] = on(1));
            let part = PartInput {
                stem: "figure",
                range: 0..60,
                file: Some(&file),
                skin: Some(&skin),
                skeleton: &skeleton,
            };
            has_lump(&part, capes)
        };
        assert!(
            lump(&[3, 4]),
            "two of twelve corners, though two of sixty vertices"
        );
        assert!(
            !lump(&(1..2).chain(20..40).collect::<Vec<_>>()),
            "one of twelve"
        );
    }

    #[test]
    fn a_patch_of_body_in_the_slit_is_no_skirt() {
        let (mut vertices, mut indices) = (Vec::new(), Vec::new());
        // A skirt: the waist row is body, the four rows under it hang free.
        let sheet = grid(0.0, 4, 4, &mut vertices, &mut indices);
        // A leg seen through the slit: one point ringed by skinned leg.
        let leg = grid(5.0, 4, 4, &mut vertices, &mut indices);
        let mut cloth = BTreeMap::new();
        for v in sheet + 5..sheet + 25 {
            cloth.insert(v, true);
        }
        let island = leg + 2 * 5 + 2;
        cloth.insert(island, true);
        let out = body_islands(&vertices, &indices, &cloth);
        assert_eq!(out, BTreeSet::from([island]));
    }

    #[test]
    fn the_foot_bones_are_the_foot_and_toes() {
        assert!(is_foot_bone("Bip_hero L Foot"));
        assert!(is_foot_bone("Bip01 R Toe0"));
        assert!(is_foot_bone("Bip01 R Toe0Nub"));
        assert!(!is_foot_bone("Bip_hero L Calf"));
        assert!(!is_foot_bone("Bip_hero Footsteps"));
    }

    #[test]
    fn wind_pushes_downwind_and_never_up() {
        let p = wind_push([10.0, 0.0, 10.0], 3.0);
        assert_eq!(p[1], 0.0);
        assert!(p[0].is_finite() && p[2].is_finite());
    }

    #[test]
    fn the_cloth_takes_the_frames_resolved_wind() {
        // RENDER-04 / RENDER-10-B step 2: the cloth's push is the frame's resolved wind (the
        // director's, which carries the map's drift and short gusts), times the shared gust
        // field, mixed by the frame's gustiness and read upwind by the carried distance.
        set_frame_wind([1.0, 0.0, 1.0, 12.0], 0.0, [0.0, 0.0]);
        let near = wind_push([0.0, 0.0, 0.0], 4.0);
        let far = wind_push([40.0, 0.0, 40.0], 4.0);
        assert!(
            (near[0] - 3.0).abs() < 1e-4,
            "12 u/s x 0.25, along the frame's +x: {}",
            near[0]
        );
        assert!(near[2].abs() < 1e-6, "the frame's wind blows along +x only");
        assert!(
            (near[0] - far[0]).abs() < 1e-5,
            "gustiness 0 is still air's field: one push everywhere"
        );
        set_frame_wind([1.0, 0.0, 1.0, 12.0], 1.0, [0.0, 0.0]);
        let base = wind_push([0.0, 0.0, 0.0], 4.0);
        let live = wind_push([40.0, 0.0, 40.0], 4.0);
        assert!(
            (live[0] - far[0]).abs() > 1e-4,
            "a lively field differs from place to place"
        );
        assert!(live[0] > 0.0, "and always pushes downwind");
        // The carried distance is the crowns' own: sampled upwind, the field at 40 is the base
        // point's, so a crest reaches the cape when it reaches the tree.
        set_frame_wind([1.0, 0.0, 1.0, 12.0], 1.0, [40.0, 40.0]);
        let carried = wind_push([40.0, 0.0, 40.0], 4.0);
        assert!(
            (carried[0] - base[0]).abs() < 1e-4,
            "a carried sample reads upwind: {carried:?} against {base:?}"
        );
        set_frame_wind([1.0, 0.0, 1.0, 0.0], 0.0, [0.0, 0.0]);
        assert_eq!(
            wind_push([5.0, 0.0, 5.0], 1.0),
            [0.0; 3],
            "calm air pushes nothing"
        );
    }
}
