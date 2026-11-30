// SPDX-License-Identifier: GPL-3.0-or-later
//! Where a working figure is drawn and which way it faces (RTS-01-97, O5-25).
//!
//! The sim keeps a worker on a cell, as the engine does; the engine's drawing object moves it off
//! that cell while it works, and so does ours. Nothing here writes the sim: the stand cells, the
//! jobs, the sim facing and the sync hash are untouched.
//!
//! - **At an object** (the engine, 0x007D8B00 -> 0x007D9930): in the jobs [`ENGINE_OBJECT_JOBS`] the
//!   figure is drawn on the line from the target to its cell, half its select size from the
//!   target, each axis within 0.4 of its cell, facing the target; it slides there at 1.5 cells/s.
//!   The stone cutter, the miner and the fisher are not in the engine's list, and the half select
//!   size knows nothing of the tool: the original misses by the clip's reach. **Ours** measures
//!   the reach on the figure's own work clip ([`measure_reach`]: the tool tip at the hit frame)
//!   and the target's surface ([`surface_distance`]) and places the figure so the tip meets the
//!   surface, for every job of [`OBJECT_WORK_JOBS`] ([`object_place`]).
//! - **In a building** (0x007DCFB0 -> 0x007DCC30): in the jobs [`BUILDING_WORK_JOBS`] the figure is
//!   drawn on the building's last `Bip Bone work NN` bone at the bone's height, facing the bone's
//!   third axis ([`work_bones`], [`building_place`]); the door dwell (job 68) walks the bones in
//!   order (0x007DC850).

use crate::art::Art;
use crate::figure_anim::ClipKind;
use crate::figure_model::{BoneLookup, FigureModel, MESH_FORWARD_YAW};
use crate::math::{Mat4, Vec3};
use crate::objects::ObjectLibrary;
use crate::scene::{Mesh, Skeleton};
use crate::std_camera::CELL_SIZE;
use sf_game::World;
use std::collections::BTreeMap;

/// The object-work jobs the engine's drawing offsets toward the target (the cases of 0x007D8B00
/// that call 0x007D9930 with mode 0): cut tree, take Aria/Lenya, pick berries, plant, the corpse
/// collector's and the hunter's cut.
pub const ENGINE_OBJECT_JOBS: [u16; 6] = [26, 54, 60, 78, 87, 122];

/// Every job ours places at its target: the engine's, plus the stone cutter (35), the miner (113)
/// and the fisher (98) the engine leaves on their cell centre (ours, O5-25).
pub const OBJECT_WORK_JOBS: [u16; 9] = [26, 35, 54, 60, 78, 87, 98, 113, 122];

/// The jobs the engine draws on the building's work bones (0x007DCFB0's first list; the sim's
/// own copy decides who comes out through the door, RACE-01-38).
pub const BUILDING_WORK_JOBS: [u16; 14] = sf_game::rts::workers::INSIDE_JOBS;

/// The door dwell (RACE-01-37): the figure walks the bones in order (0x007DC850).
pub const ENTER_JOB: u16 = 68;

/// The way out (RACE-01-38): the figure walks the bones backwards to its own cell (0x007DCA00).
pub const EXIT_JOB: u16 = 69;

/// The engine's clamp of the work offset, per axis, in **world units** (0x007D8B00 passes
/// `0x3ecccccd` = 0.4 to 0x007D9930; the point it clamps is in metres, one cell = 1.4).
pub const ENGINE_CLAMP: f32 = 0.4;

/// The engine's clamp of the fight offset, per axis, world units (0x007D8B00's fight cases pass
/// `0x3f000000` = 0.5; RTS-01-97).
pub const FIGHT_CLAMP: f32 = 0.5;

/// Ours: the clamp the reach rule uses. The engine's 0.4 leaves a figure on a diagonal neighbour
/// short of a tree by about 0.3 m; 0.75 lets it close in while it never leaves the half of the
/// way between its cell and the next.
pub const REACH_CLAMP: f32 = 0.75;

/// The pace a working figure slides to its place (0x007D8B00: 1.5 to 0x007DBC10), cells/s.
pub const WORK_SLIDE: f32 = 1.5;

/// The pace a fighting figure slides to its place (0x007D8B00's fight cases: 0.2), cells/s.
pub const FIGHT_SLIDE: f32 = 0.2;

/// The fight jobs whose drawn place is 0x007D9930's mode 1 (0x007D8B00's cases `0x28` and
/// `0x6f`): a fighter stands `(own + target) / 2` select sizes from its target.
pub const FIGHT_JOBS: [u16; 2] = [40, 111];

/// The engine's offset from the target without a measured reach: **half the figure's select
/// extent** (0x008AC3D0 through 0x007D9930: `extent * 0.5 + 0.0`), world units.
pub fn engine_half_select(extent: f32) -> f32 {
    extent * 0.5
}

/// How many poses of a work clip are measured for its hit frame.
pub const REACH_SAMPLES: u32 = 40;

/// A work clip's reach at its hit frame, in the figure's own frame (facing +x, metres): how far
/// in front of the feet the tool tip is, how far to the side (+ left, game axes), how high.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reach {
    pub forward: f32,
    pub side: f32,
    pub height: f32,
    /// The hit frame's time in the clip.
    pub seconds: f32,
    /// Whether the tip is a held item's vertex (`false`: the right hand bone).
    pub tool: bool,
}

impl Reach {
    /// The distance from the feet to the tip, on the ground plane.
    pub fn length(&self) -> f32 {
        self.forward.hypot(self.side)
    }

    /// The turn (radians) between the figure's facing and the line to its tip.
    pub fn bearing(&self) -> f32 {
        self.side.atan2(self.forward)
    }
}

/// Where a working figure is drawn: a point in cells (game x/y), the heading it turns to (game
/// heading, `atan2(dy, dx)`), an optional height in metres (a building bone's own), and how it
/// gets there.
#[derive(Clone, Debug, PartialEq)]
pub enum WorkPlace {
    /// Slide to `point` at `speed` cells/s (work at an object).
    Slide {
        point: [f32; 2],
        heading: f32,
        speed: f32,
    },
    /// Stand on `point` (a building's work bone).
    Stand {
        point: [f32; 2],
        heading: f32,
        height: Option<f32>,
    },
    /// Walk the polyline over the job's time (the door dwell, job 68), facing the motion.
    Path { points: Vec<[f32; 3]> },
}

impl WorkPlace {
    /// The drawn height the place asks for (metres), when it is not the ground's.
    pub fn height(&self) -> Option<f32> {
        match self {
            WorkPlace::Stand { height, .. } => *height,
            _ => None,
        }
    }
}

/// The game-space tip of a posed frame: renderer x is game x, renderer z is game y, renderer y up.
fn game(p: [f32; 3]) -> [f32; 3] {
    [p[0], p[2], p[1]]
}

/// The reach of `model`'s clip `kind` (O5-25, ours): the clip posed at [`REACH_SAMPLES`] times over
/// its length facing game +x; at each, the tip is the farthest-forward vertex of the items the
/// right hand holds ([`FigureModel::hand_tool_ranges`]), or the right hand bone when it holds
/// none; the hit frame is the one whose tip reaches farthest. `None` when the model ships no clip
/// of that kind.
pub fn measure_reach(model: &FigureModel, kind: ClipKind) -> Option<Reach> {
    let (got, _) = model.clip(kind)?;
    if got != kind {
        return None;
    }
    let duration = model.clip_duration(kind)?;
    if !(duration.is_finite() && duration > 0.0) {
        return None;
    }
    let tools = model.hand_tool_ranges();
    let mut best: Option<Reach> = None;
    for k in 0..REACH_SAMPLES {
        let seconds = duration * k as f32 / REACH_SAMPLES as f32;
        let tip = if tools.is_empty() {
            // The bone is in mesh space (facing game +y, z up): turned to face +x.
            let at = model
                .bone_points(Some(kind), seconds, &[BoneLookup::Name(" R Hand")])
                .into_iter()
                .next()
                .flatten();
            at.map(|p| {
                let (s, c) = (-MESH_FORWARD_YAW).sin_cos();
                [p[0] * c - p[1] * s, p[0] * s + p[1] * c, p[2]]
            })
        } else {
            let posed = model.pose(Some(kind), seconds, 0.0);
            tools
                .iter()
                .filter_map(|r| posed.get(r.clone()))
                .flatten()
                .map(|v| game(v.position))
                .filter(|p| p.iter().all(|c| c.is_finite()))
                .max_by(|a, b| a[0].total_cmp(&b[0]))
        };
        let Some(tip) = tip else { continue };
        if best.is_none_or(|b| tip[0] > b.forward) {
            best = Some(Reach {
                forward: tip[0],
                side: tip[1],
                height: tip[2],
                seconds,
                tool: !tools.is_empty(),
            });
        }
    }
    best.filter(|r| r.forward > 0.0)
}

/// How far out (metres) the surface ray of [`surface_distance`] starts.
const RAY_START: f32 = 12.0;

/// The ray-triangle hit (Moller-Trumbore): the ray parameter, when the ray `o + t d` meets the
/// triangle `a b c` at `t >= 0`.
fn ray_hit(o: Vec3, d: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
    let e1 = b - a;
    let e2 = c - a;
    let p = d.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-9 {
        return None;
    }
    let inv = 1.0 / det;
    let s = o - a;
    let u = s.dot(p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = d.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = e2.dot(q) * inv;
    (t >= 0.0).then_some(t)
}

/// Where a target's surface is, seen from a figure (ours, O5-25): the distance (metres) from the
/// target's origin, along `bearing` (game heading from the target toward the figure), at which a
/// level ray at `height` coming in from the figure's side first meets the target's meshes (drawn
/// at `scale`, turned by `angle` degrees as [`crate::objects::object_transform`] turns them). A
/// target lower than `height` is met at 80 % of its own top instead. 0 when the ray meets nothing
/// (the tool aims at the origin).
pub fn surface_distance(meshes: &[Mesh], scale: f32, angle: f32, height: f32, bearing: f32) -> f32 {
    let top = meshes
        .iter()
        .flat_map(|m| m.vertices.iter())
        .map(|v| v.position[2] * scale)
        .filter(|z| z.is_finite())
        .fold(f32::NEG_INFINITY, f32::max);
    if !top.is_finite() {
        return 0.0;
    }
    let z = height.min(top * 0.8);
    // Into the mesh's own frame: the game turn by -angle.
    let local = bearing - angle.to_radians();
    let dir = Vec3::new(local.cos(), local.sin(), 0.0);
    let origin = Vec3::new(dir.x * RAY_START, dir.y * RAY_START, z);
    let toward = Vec3::new(-dir.x, -dir.y, 0.0);
    let mut first: Option<f32> = None;
    for m in meshes {
        let at = |i: u32| {
            m.vertices
                .get(i as usize)
                .map(|v| Vec3::from_array(v.position.map(|c| c * scale)))
        };
        for &[i, j, k] in m.indices.as_chunks::<3>().0 {
            let (Some(a), Some(b), Some(c)) = (at(i), at(j), at(k)) else {
                continue;
            };
            if let Some(t) = ray_hit(origin, toward, a, b, c) {
                if t <= RAY_START && first.is_none_or(|f| t < f) {
                    first = Some(t);
                }
            }
        }
    }
    first.map_or(0.0, |t| (RAY_START - t).max(0.0))
}

/// The clamp of the reach rule for one figure (ours): [`REACH_CLAMP`], grown by whatever its
/// reach exceeds a cell by. A figure whose tool reaches farther than a cell (the troll's 3 m
/// pick) is bigger than a cell itself, and from a neighbour cell would drive its tool through
/// the target.
pub fn reach_clamp(r: &Reach) -> f32 {
    REACH_CLAMP + (r.length() / CELL_SIZE - 1.0).max(0.0)
}

/// Clamp `p` to within `limit` of `centre` on each axis.
fn clamp_axes(p: [f32; 2], centre: [f32; 2], limit: f32) -> [f32; 2] {
    [
        p[0].clamp(centre[0] - limit, centre[0] + limit),
        p[1].clamp(centre[1] - limit, centre[1] + limit),
    ]
}

/// Where a figure standing on `cell` and working at `target` (both in cells) is drawn, and its
/// heading. With a `reach`, ours: the tip meets the target's surface `radius` (metres) on the
/// line from the target to the cell, the figure turned by the tip's bearing; each axis within
/// [`REACH_CLAMP`] of the cell. Without, the engine's: `half_select` (world units, half the
/// figure's select extent - [`engine_half_select`]) from the target, each axis within
/// [`ENGINE_CLAMP`], facing the target. `None` when the figure stands on its target.
pub fn object_place(
    cell: [f32; 2],
    target: [f32; 2],
    reach: Option<Reach>,
    radius: f32,
    half_select: f32,
) -> Option<([f32; 2], f32)> {
    let away = [cell[0] - target[0], cell[1] - target[1]];
    let len = away[0].hypot(away[1]);
    if !(len.is_finite() && len > 1e-4) {
        return None;
    }
    let u = [away[0] / len, away[1] / len];
    // The engine's offset and clamp are in world units, the place in cells (one cell = 1.4).
    let (distance, limit, bearing) = match reach {
        Some(r) => (
            (r.length() + radius.max(0.0)) / CELL_SIZE,
            reach_clamp(&r),
            r.bearing(),
        ),
        None => (
            half_select.max(0.0) / CELL_SIZE,
            ENGINE_CLAMP / CELL_SIZE,
            0.0,
        ),
    };
    let want = [target[0] + u[0] * distance, target[1] + u[1] * distance];
    let point = clamp_axes(want, cell, limit);
    let to = [target[0] - point[0], target[1] - point[1]];
    let heading = to[1].atan2(to[0]) - bearing;
    Some((point, wrap(heading)))
}

/// The engine's fighter spacing (0x007D9930's mode 1, in 0x007D8B00's fight cases): a figure in
/// a [`FIGHT_JOBS`] job whose target is **another figure** stands `(own + target) / 2` select
/// extents from it (both in world units), on the line from the target to its cell, each axis
/// within [`FIGHT_CLAMP`] of its own cell, facing the target. A target that is not a figure (a
/// building, an object) or the fighter itself takes no offset - the engine returns the point
/// unchanged.
pub fn fight_place(
    cell: [f32; 2],
    target: [f32; 2],
    own_extent: f32,
    target_extent: f32,
) -> Option<([f32; 2], f32)> {
    let away = [cell[0] - target[0], cell[1] - target[1]];
    let len = away[0].hypot(away[1]);
    if !(len.is_finite() && len > 1e-4) {
        return None;
    }
    let u = [away[0] / len, away[1] / len];
    let distance = engine_half_select(own_extent) + engine_half_select(target_extent);
    let want = [
        target[0] + u[0] * distance / CELL_SIZE,
        target[1] + u[1] * distance / CELL_SIZE,
    ];
    let point = clamp_axes(want, cell, FIGHT_CLAMP / CELL_SIZE);
    let to = [target[0] - point[0], target[1] - point[1]];
    Some((point, wrap(to[1].atan2(to[0]))))
}

fn wrap(a: f32) -> f32 {
    let mut a = a % std::f32::consts::TAU;
    if a > std::f32::consts::PI {
        a -= std::f32::consts::TAU;
    }
    if a <= -std::f32::consts::PI {
        a += std::f32::consts::TAU;
    }
    a
}

/// The number of a work bone's name (`Bip Bone work 03`, `Bip Bone work03`, `Bip Bone Work 01`):
/// the collector's test (0x0089BFB0: a name longer than 13 characters starting `Bip Bone work`
/// or `Bip Bone Work`, the number read after the 13th).
pub fn work_bone_number(name: &str) -> Option<u32> {
    let rest = name
        .strip_prefix("Bip Bone work")
        .or_else(|| name.strip_prefix("Bip Bone Work"))?;
    if rest.is_empty() {
        return None;
    }
    let digits: String = rest
        .trim_start()
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    Some(digits.parse().unwrap_or(0))
}

/// A building kind's work bones in the order of their numbers (0x0089BFB0 keeps the list sorted),
/// their reference frames in the mesh's space (game axes, z up), read from the `.bor` of each
/// body stem (the decal and the scaffold skipped).
pub fn work_bones(art: &Art, stems: &[String]) -> Vec<Mat4> {
    let mut found: Vec<(u32, usize, Mat4)> = Vec::new();
    for stem in stems {
        if stem.contains("decal") || stem.contains("frame") {
            continue;
        }
        let Some(bytes) = art.read(&format!("animation/{stem}.bor")) else {
            continue;
        };
        let Ok(bor) = sf_assets::BorDocument::parse(&bytes) else {
            continue;
        };
        let skeleton = Skeleton::from_bor(&bor);
        let world = skeleton.world_reference();
        for (bone, m) in skeleton.bones.iter().zip(&world) {
            if let Some(n) = work_bone_number(&bone.name) {
                let at = m.transform_point(Vec3::ZERO);
                if [at.x, at.y, at.z].iter().all(|c| c.is_finite()) {
                    found.push((n, found.len(), *m));
                }
            }
        }
    }
    // A stable sort by number: equal numbers keep the stems' order (the list's insert puts a new
    // entry after the equal ones).
    found.sort_by_key(|(n, order, _)| (*n, *order));
    found.into_iter().map(|(_, _, m)| m).collect()
}

/// The point (game metres) and the heading of a work bone placed by the building's frame
/// (`building_effects::building_frame`): the bone's origin, and its third axis turned with the
/// building (0x00AF79B0 composes the frames; 0x007DCC30 turns `-axis` into the engine angle,
/// which is our heading `atan2(axis.y, axis.x)`).
pub fn bone_place(frame: &Mat4, bone: &Mat4) -> ([f32; 3], f32) {
    let p = frame.transform_point(bone.transform_point(Vec3::ZERO));
    let axis = frame.transform_vector(bone.transform_vector(Vec3::new(0.0, 0.0, 1.0)));
    let heading = if axis.x.abs() < 1e-6 && axis.y.abs() < 1e-6 {
        0.0
    } else {
        axis.y.atan2(axis.x)
    };
    ([p.x, p.y, p.z], heading)
}

/// The place of a worker in a building job (0x007DCC30): on the last work bone, at its height,
/// facing its axis; on the building's anchor cell when it has none (0x0089C5F0's empty list),
/// with the heading the engine's default axis `(1, 0, 0)` gives.
pub fn building_place(frame: &Mat4, bones: &[Mat4], anchor: [f32; 2]) -> WorkPlace {
    match bones.last() {
        Some(bone) => {
            let (p, heading) = bone_place(frame, bone);
            WorkPlace::Stand {
                point: [p[0] / CELL_SIZE, p[1] / CELL_SIZE],
                heading,
                height: Some(p[2]),
            }
        }
        None => WorkPlace::Stand {
            point: anchor,
            heading: 0.0,
            height: None,
        },
    }
}

/// The door dwell's path (0x007DC850, path 0): from `start` along the work bones in order; `None`
/// without bones. The engine's start slot is the building's own cell (0x0089C500 reads the
/// record's `+0x4`); ours passes the figure's cell, where the worker stands since the sim does not
/// teleport it onto the anchor (artisan21 fix), at that cell's ground `ground`.
pub fn enter_path(frame: &Mat4, bones: &[Mat4], start: [f32; 2], ground: f32) -> Option<WorkPlace> {
    if bones.is_empty() {
        return None;
    }
    let mut points = vec![[start[0], start[1], ground]];
    for bone in bones {
        let (p, _) = bone_place(frame, bone);
        points.push([p[0] / CELL_SIZE, p[1] / CELL_SIZE, p[2]]);
    }
    Some(WorkPlace::Path { points })
}

/// The way out's path (0x007DCA00, path 1 walked backwards by 0x0089C440): from the last work
/// bone back over the bones in reverse to `end` - the **figure's own cell** at the ground
/// `ground`: 0x007DCA00 reads the figure record's `+0x2` cell, turns it with 0x007D9000
/// (`x*1.4, y*1.4, (terrain_raw + 0) * 0.01`) and hands it to 0x0089C930 as the path's end slot
/// (the entry tagged `-1`); `None` without bones (the engine logs "Building has no waypoints!"
/// and leaves the figure where it stands).
pub fn exit_path(frame: &Mat4, bones: &[Mat4], end: [f32; 2], ground: f32) -> Option<WorkPlace> {
    if bones.is_empty() {
        return None;
    }
    let mut points: Vec<[f32; 3]> = bones
        .iter()
        .rev()
        .map(|bone| {
            let (p, _) = bone_place(frame, bone);
            [p[0] / CELL_SIZE, p[1] / CELL_SIZE, p[2]]
        })
        .collect();
    points.push([end[0], end[1], ground]);
    Some(WorkPlace::Path { points })
}

/// The point at fraction `t` of a polyline's length (cells for x/y, metres for z), and the
/// heading of the leg it is on.
pub fn along(points: &[[f32; 3]], t: f32) -> Option<([f32; 3], f32)> {
    let first = *points.first()?;
    let legs: Vec<f32> = points
        .windows(2)
        .map(|w| match w {
            [a, b] => (b[0] - a[0]).hypot(b[1] - a[1]),
            _ => 0.0,
        })
        .collect();
    let total: f32 = legs.iter().sum();
    if !(total.is_finite() && total > 1e-6) {
        return Some((first, 0.0));
    }
    let mut left = t.clamp(0.0, 1.0) * total;
    let last = legs.len().saturating_sub(1);
    for (i, (w, len)) in points.windows(2).zip(&legs).enumerate() {
        let [a, b] = w else { continue };
        let heading = (b[1] - a[1]).atan2(b[0] - a[0]);
        if left <= *len || i == last {
            let k = if *len > 1e-6 {
                (left / len).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let p = [
                a[0] + (b[0] - a[0]) * k,
                a[1] + (b[1] - a[1]) * k,
                a[2] + (b[2] - a[2]) * k,
            ];
            return Some((p, heading));
        }
        left -= len;
    }
    Some((first, 0.0))
}

/// The meshes (mesh space, game axes, z up) a resource object of `kind` is drawn with at amount
/// step `step`: the resource script's look, else the object row's.
pub fn target_meshes(art: &Art, library: &ObjectLibrary, kind: u16, step: u8) -> Vec<Mesh> {
    let stems = library
        .resource_art(kind, step)
        .filter(|a| !a.meshes.is_empty())
        .or_else(|| library.object(kind).cloned())
        .map(|a| a.meshes)
        .unwrap_or_default();
    stems
        .iter()
        .filter_map(|stem| {
            let bytes = art.read(&format!("mesh/{stem}.msb"))?;
            let doc = sf_assets::MsbDocument::parse(&bytes).ok()?;
            Some(Mesh::from_msb(&doc, stem.clone(), None).0)
        })
        .collect()
}

/// Whether the drawing places workers at all: on unless `OPENFORCE_WORK_POSE=off` (a review aid:
/// the before/after captures of O5-25 come from one build; read once).
pub fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("OPENFORCE_WORK_POSE")
            .map(|v| !matches!(v.trim(), "off" | "0" | "false"))
            .unwrap_or(true)
    })
}

/// The work places of the figures on show, kept in step with the world once a tick
/// ([`WorkPoses::sync`]), and what they are made from, measured once: each model's reach per work
/// clip, each building kind's work bones, each target look's surface radius.
#[derive(Default)]
pub struct WorkPoses {
    reach: BTreeMap<(usize, ClipKind), Option<Reach>>,
    bones: BTreeMap<u8, Vec<Mat4>>,
    meshes: BTreeMap<(u16, u8), Vec<Mesh>>,
    /// [`surface_distance`] answers by (kind, step, scale, angle, height, bearing) bits.
    radii: BTreeMap<RadiusKey, f32>,
    places: BTreeMap<u16, WorkPlace>,
}

type RadiusKey = (u16, u8, u32, u32, u32, u32);

/// How many surface answers are kept before the table starts over.
const MAX_RADII: usize = 4096;

/// One figure on show: its slot, the index of its model in the scene's models, and its drawn
/// select extent for the marks (FIG-STAT-T9: the body mesh's select size times the record
/// scale).
#[derive(Clone, Copy, Debug)]
pub struct Shown {
    pub index: u16,
    pub model: Option<usize>,
    pub select: f32,
}

impl WorkPoses {
    /// The place of the figure in slot `index` this tick, when its job puts it off its cell.
    pub fn place(&self, index: u16) -> Option<&WorkPlace> {
        self.places.get(&index)
    }

    /// The reach of a model's clip, measured once.
    pub fn reach(&mut self, models: &[FigureModel], model: usize, kind: ClipKind) -> Option<Reach> {
        *self
            .reach
            .entry((model, kind))
            .or_insert_with(|| models.get(model).and_then(|m| measure_reach(m, kind)))
    }

    /// The meshes a resource target of `kind` is drawn with at amount step `step` (the resource
    /// script's look, else the object row's), read once.
    fn target_meshes(
        &mut self,
        art: &Art,
        library: &ObjectLibrary,
        kind: u16,
        step: u8,
    ) -> &[Mesh] {
        self.meshes
            .entry((kind, step))
            .or_insert_with(|| target_meshes(art, library, kind, step))
    }

    /// A building kind's work bones, read once.
    fn kind_bones(&mut self, art: &Art, library: &ObjectLibrary, kind: u8) -> &[Mat4] {
        self.bones.entry(kind).or_insert_with(|| {
            let stems = library
                .building(kind)
                .map(|a| a.meshes.clone())
                .unwrap_or_default();
            work_bones(art, &stems)
        })
    }

    /// Recompute the places of the `shown` figures from the world (once a tick): the object
    /// workers' ([`object_place`]), the building workers' ([`building_place`]) and the door
    /// dwell's path ([`enter_path`]). A figure in any other job has none.
    pub fn sync(
        &mut self,
        world: &World,
        art: &Art,
        library: &ObjectLibrary,
        shown: &[Shown],
        models: &[FigureModel],
    ) {
        self.places.clear();
        if !enabled() {
            return;
        }
        for s in shown {
            let Some(f) = world.figure(s.index) else {
                continue;
            };
            let job = f.job.id.0;
            let cell = [f32::from(f.cell.x), f32::from(f.cell.y)];
            let place = if OBJECT_WORK_JOBS.contains(&job) {
                self.object_work(world, art, library, models, s, f, cell)
            } else if FIGHT_JOBS.contains(&job) {
                self.fight(world, shown, s, f, cell)
            } else if BUILDING_WORK_JOBS.contains(&job) || job == ENTER_JOB || job == EXIT_JOB {
                self.building_work(world, art, library, f, cell, job)
            } else {
                None
            };
            if let Some(place) = place {
                self.places.insert(s.index, place);
            }
        }
    }

    /// The engine's fighter spacing (0x007D9930's mode 1): the target's draw position is its
    /// cell (`world`'s figure), the target's own select extent is read off the figures on show
    /// (0 when the target is not drawn: only the fighter's own half then). Everything else is
    /// [`fight_place`].
    fn fight(
        &self,
        world: &World,
        shown: &[Shown],
        me: &Shown,
        f: &sf_game::Figure,
        cell: [f32; 2],
    ) -> Option<WorkPlace> {
        let t = f.job.target;
        if t.kind != 1 || t.index == me.index {
            return None;
        }
        let target = world.figure(t.index)?;
        let target_cell = [f32::from(target.cell.x), f32::from(target.cell.y)];
        let target_extent = shown
            .iter()
            .find(|s| s.index == t.index)
            .map_or(0.0, |s| s.select);
        let (point, heading) = fight_place(cell, target_cell, me.select, target_extent)?;
        Some(WorkPlace::Slide {
            point,
            heading,
            speed: FIGHT_SLIDE,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn object_work(
        &mut self,
        world: &World,
        art: &Art,
        library: &ObjectLibrary,
        models: &[FigureModel],
        s: &Shown,
        f: &sf_game::Figure,
        cell: [f32; 2],
    ) -> Option<WorkPlace> {
        let job = f.job.id.0;
        let t = f.job.target;
        // The target's draw position (0x0086E740): a resource object on its cell centre, a
        // figure (a corpse) on its cell.
        let (target, look) = match t.kind {
            3 => {
                let o = world.rts.objects.resources.get(&t.index)?;
                let step = crate::objects::resource_step(o.kind, o.amount, o.size);
                let scale = crate::objects::tree_scale(o.kind, o.size);
                (
                    [f32::from(o.cell.x), f32::from(o.cell.y)],
                    Some((o.kind, step, scale, f32::from(o.angle))),
                )
            }
            1 => {
                let g = world.figure(t.index)?;
                ([f32::from(g.cell.x), f32::from(g.cell.y)], None)
            }
            _ => return None,
        };
        let kind = crate::figure_anim::clip_for_job(job, f.job.flags);
        let reach = s.model.and_then(|m| self.reach(models, m, kind));
        let bearing = (cell[1] - target[1]).atan2(cell[0] - target[0]);
        let radius = match (look, reach) {
            (Some((kind, step, scale, angle)), Some(r)) => {
                // The ray walk over the target's triangles is the dearest part of a tick's
                // places: one answer per (look, tool height, bearing) is kept, so a worker that
                // keeps hitting the same tree costs a lookup.
                let key = (
                    kind,
                    step,
                    scale.to_bits(),
                    angle.to_bits(),
                    r.height.to_bits(),
                    bearing.to_bits(),
                );
                if let Some(radius) = self.radii.get(&key) {
                    *radius
                } else {
                    let radius = surface_distance(
                        self.target_meshes(art, library, kind, step),
                        scale,
                        angle,
                        r.height,
                        bearing,
                    );
                    if self.radii.len() >= MAX_RADII {
                        self.radii.clear();
                    }
                    self.radii.insert(key, radius);
                    radius
                }
            }
            _ => 0.0,
        };
        let (point, heading) =
            object_place(cell, target, reach, radius, engine_half_select(s.select))?;
        Some(WorkPlace::Slide {
            point,
            heading,
            speed: WORK_SLIDE,
        })
    }

    fn building_work(
        &mut self,
        world: &World,
        art: &Art,
        library: &ObjectLibrary,
        f: &sf_game::Figure,
        cell: [f32; 2],
        job: u16,
    ) -> Option<WorkPlace> {
        // A worker on its way out has left its building already: the building is the job's own
        // (x-data `0x10` in the engine, read by 0x007DCA00).
        let building = if job == EXIT_JOB {
            let t = f.job.target;
            if t.kind == 2 {
                t.index
            } else {
                0
            }
        } else {
            f.building
        };
        if building == 0 {
            return None;
        }
        let record = world.rts.records.get(&building)?;
        let (kind, at, angle) = (record.kind, record.cell, record.angle);
        let frame = crate::building_effects::building_frame(world, kind, at, angle);
        let bones = self.kind_bones(art, library, kind);
        if job == ENTER_JOB || job == EXIT_JOB {
            // The engine feeds 0x007D9000 with the **building's** cell for the way in (0x0089C500,
            // the record's `+0x4`) and with the **figure's** cell for the way out (0x007DCA00, the
            // figure record's `+0x2`); the other slot is the zero point, unused by the path's
            // direction. Ours keeps the sim figure on its door cell (no teleport onto the anchor,
            // artisan21 fix), so both walks start and end on the figure's own cell - the drawn
            // walk leaves from where the body stands and the terrain height is that cell's.
            let ground = f32::from(world.grid.height(f.cell)) * crate::std_camera::HEIGHT_UNIT;
            return if job == ENTER_JOB {
                enter_path(&frame, bones, cell, ground)
            } else {
                exit_path(&frame, bones, cell, ground)
            };
        }
        Some(building_place(
            &frame,
            bones,
            [f32::from(at.x), f32::from(at.y)],
        ))
    }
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

    fn reach(forward: f32, side: f32) -> Reach {
        Reach {
            forward,
            side,
            height: 1.0,
            seconds: 0.0,
            tool: true,
        }
    }

    /// The tip lands on the target's surface on the line from the target, orthogonal and
    /// diagonal stands alike, and the figure faces so the tip (not its nose) points there.
    #[test]
    fn the_work_place_puts_the_tip_on_the_surface() {
        let r = reach(0.9, 0.2);
        let radius = 0.15;
        for cell in [[11.0, 10.0], [10.0, 11.0], [11.0, 11.0], [9.0, 9.0]] {
            let target = [10.0, 10.0];
            let (p, h) = object_place(cell, target, Some(r), radius, 0.5).unwrap();
            let (s, c) = (h + r.bearing()).sin_cos();
            let tip = [
                p[0] + c * r.length() / CELL_SIZE,
                p[1] + s * r.length() / CELL_SIZE,
            ];
            let gap = ((tip[0] - target[0]).hypot(tip[1] - target[1]) * CELL_SIZE - radius).abs();
            assert!(gap < 0.01, "{cell:?}: the tip is {gap} m off the surface");
            assert!((p[0] - cell[0]).abs() <= REACH_CLAMP + 1e-5);
        }
    }

    /// The engine's offset without a measured reach (0x007D9930, 0x007D8B00's work cases):
    /// half the figure's select extent from the target, each axis within 0.4 **world units**
    /// (`0x3ecccccd`) of its cell. A worker one cell from its target is held by the clamp;
    /// closer, the half size shows.
    #[test]
    fn without_a_reach_the_engines_half_select_and_clamp() {
        // The half: extent x 0.5 (0x008AC3D0 through 0x007D9930's `* 0.5 + 0.0`).
        assert!((engine_half_select(1.8) - 0.9).abs() < 1e-6);
        assert!((engine_half_select(1.0) - 0.5).abs() < 1e-6);
        // A human one cell (1.4 units) from its target: the 0.5 it wants is 0.9 units from its
        // own cell - the 0.4 clamp holds it 0.4 units (0.286 cells) off the cell.
        let (p, h) = object_place([11.0, 10.0], [10.0, 10.0], None, 0.0, 0.5).unwrap();
        assert!(
            (p[0] - (11.0 - ENGINE_CLAMP / CELL_SIZE)).abs() < 1e-5 && (p[1] - 10.0).abs() < 1e-5,
            "{p:?}"
        );
        assert!(
            (h.abs() - std::f32::consts::PI).abs() < 1e-5,
            "faces -x: {h}"
        );
        // A base titan's 0.9 units is held by the same clamp from a neighbour cell.
        let (p, _) = object_place([11.0, 10.0], [10.0, 10.0], None, 0.0, 0.9).unwrap();
        assert!(
            (p[0] - (11.0 - ENGINE_CLAMP / CELL_SIZE)).abs() < 1e-5,
            "{p:?}"
        );
        // Closer, the half select is not clamped: a human 0.157 cells off its cell, a titan
        // 0.44 (held at 0.286).
        let (small, _) = object_place([10.2, 10.0], [10.0, 10.0], None, 0.0, 0.5).unwrap();
        assert!(
            (small[0] - (10.0 + 0.5 / CELL_SIZE)).abs() < 1e-5,
            "{small:?}"
        );
        let (big, _) = object_place([10.2, 10.0], [10.0, 10.0], None, 0.0, 0.9).unwrap();
        assert!(
            (big[0] - (10.2 + ENGINE_CLAMP / CELL_SIZE)).abs() < 1e-5,
            "{big:?}"
        );
        assert!(object_place([10.0, 10.0], [10.0, 10.0], None, 0.0, 0.5).is_none());
    }

    /// The fight mode of the same function (0x007D9930's mode 1, 0x007D8B00's fight cases,
    /// clamp `0x3f000000`): `(own + target) / 2` select extents from the target, each axis
    /// within 0.5 world units of the fighter's cell.
    #[test]
    fn a_fighter_stands_half_of_both_select_sizes_from_its_target() {
        // Two humans: 0.5 + 0.5 = 1.0 units wanted = 0.714 cells, 0.4 units off the cell - under
        // the 0.5 clamp, so not held.
        let (p, h) = fight_place([11.0, 10.0], [10.0, 10.0], 1.0, 1.0).unwrap();
        assert!((p[0] - (10.0 + 1.0 / CELL_SIZE)).abs() < 1e-5, "{p:?}");
        assert!((p[1] - 10.0).abs() < 1e-5);
        assert!(
            (h.abs() - std::f32::consts::PI).abs() < 1e-5,
            "faces -x: {h}"
        );
        // A titan against a human wants 0.9 + 0.5 = 1.4 units, a whole cell: it stands on its
        // own cell (the pair touches), the human's 0.5 held by its own clamp.
        let (p, _) = fight_place([11.0, 10.0], [10.0, 10.0], 1.8, 1.0).unwrap();
        assert!((p[0] - 11.0).abs() < 1e-5, "{p:?}");
        // A target three cells away is drawn 0.5 units (0.357 cells) closer, clamped.
        let (far, _) = fight_place([13.0, 10.0], [10.0, 10.0], 1.8, 1.0).unwrap();
        assert!(
            (far[0] - (13.0 - FIGHT_CLAMP / CELL_SIZE)).abs() < 1e-5,
            "{far:?}"
        );
        // Two rabbits (0.4 each): 0.4 units wanted = 0.286 cells from the target, 1.0 units
        // off the fighter's own cell - wider than the 0.5 clamp, so held at 0.357 cells.
        let (small, _) = fight_place([11.0, 10.0], [10.0, 10.0], 0.4, 0.4).unwrap();
        assert!(
            (small[0] - (11.0 - FIGHT_CLAMP / CELL_SIZE)).abs() < 1e-5,
            "{small:?}"
        );
    }

    #[test]
    fn work_bone_names_are_the_collectors() {
        assert_eq!(work_bone_number("Bip Bone work 03"), Some(3));
        assert_eq!(work_bone_number("Bip Bone work02"), Some(2));
        assert_eq!(work_bone_number("Bip Bone Work 06"), Some(6));
        assert_eq!(work_bone_number("Bip Bone light 01"), None);
        assert_eq!(work_bone_number("Bip Bone work"), None);
    }

    /// The way out walks the bones backwards and ends on the figure's own cell at the ground
    /// (0x007DCA00: path 1, the last bone first, the cell as the path's end slot).
    #[test]
    fn the_way_out_walks_the_bones_backwards_to_the_cell() {
        let bone = |x: f32, y: f32, z: f32| Mat4::from_translation(Vec3::new(x, y, z));
        let bones = [bone(1.4, 0.0, 0.5), bone(2.8, 1.4, 1.0)];
        let Some(WorkPlace::Path { points }) = exit_path(&Mat4::IDENTITY, &bones, [5.0, 5.0], 0.25)
        else {
            panic!("a path");
        };
        assert_eq!(points.len(), 3);
        assert!((points[0][0] - 2.0).abs() < 1e-5 && (points[0][2] - 1.0).abs() < 1e-5);
        assert!((points[1][0] - 1.0).abs() < 1e-5);
        assert_eq!(points[2], [5.0, 5.0, 0.25]);
        assert!(exit_path(&Mat4::IDENTITY, &[], [5.0, 5.0], 0.0).is_none());
    }

    #[test]
    fn a_path_is_walked_by_length() {
        let pts = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 2.0]];
        let (p, h) = along(&pts, 0.25).unwrap();
        assert!((p[0] - 0.5).abs() < 1e-5 && h.abs() < 1e-5);
        let (p, h) = along(&pts, 0.75).unwrap();
        assert!((p[1] - 0.5).abs() < 1e-5 && (p[2] - 1.0).abs() < 1e-5);
        assert!((h - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
        let (p, _) = along(&pts, 1.0).unwrap();
        assert!((p[0] - 1.0).abs() < 1e-5 && (p[1] - 1.0).abs() < 1e-5);
    }
}
