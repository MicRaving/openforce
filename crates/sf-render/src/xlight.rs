// SPDX-License-Identifier: GPL-3.0-or-later
//! **Lighting Extreme** (ours, owner 2026-12-08, inspired by another modder's description of
//! their engine; `docs/spec/RENDER-01.md` RENDER-01-R34-xlight34-1..5). Opt-in; no lower level
//! reads anything here.
//!
//! * **The world light grid.** The standing lights (lanterns, map fires and torches, monuments,
//!   bindstones) are ranked over the map plane: every point of a lattice [`CELL`] units wide
//!   lists its [`PER_CELL`] strongest ([`FixedGrid`]), and the square between four points holds
//!   the union of their lists, each light with the corners that list it. A pixel reads its own
//!   square and weights each light by those corners, so a light one point dropped fades out
//!   towards it instead of ending in a seam. The grid is rebuilt only where a light came, went
//!   or changed its power, and a pixel's cost does not grow with the town.
//! * **Moving lights** (spells, projectiles, burning, carried torches) are the nearest 64 in
//!   view.
//! * **Fire shadows.** The [`point_shadow_count`] strongest fires and torches near the camera's
//!   focus cast shadows from a cube map each, all faces in one atlas. Lanterns cast none.
//! * **Sun and moon.** The High level's sun box stays as the wide cascade; a second, near one of
//!   the same side covers the ground round the focus, and both are read with a blocker search,
//!   so an edge is sharp where the caster touches and soft away from it. At night the maps are
//!   the moon's (the Modern sky draws the moon where `sun_dir` points), at the day's strength.
//!
//! The shadow parts act only while the Shadows level is High.
//!
//! The Extreme shaders are the world shaders with three functions renamed to `*_base` and new
//! ones of the old names appended ([`extreme_source`]): the shader text of every other level is
//! byte for byte what it was.

// The face bases, the grid cells and the places are fixed-size tables read by checked indices.
#![allow(clippy::indexing_slicing)]

use crate::math::{Mat4, Vec3};

/// A grid cell's side in world units: three map cells (ours; a lantern's Modern reach is about
/// ten units, so a cell is well inside it).
pub const CELL: f32 = 4.2;
/// The most standing lights one lattice point lists, the strongest there first (ours).
pub const PER_CELL: usize = 8;
/// The entries one square of the lattice holds: the union of its four corners' lists, all of it,
/// so nothing is ever cut. Near-by points share most of their lights, so a pixel usually reads
/// about a dozen (the shader stops at the first empty place).
pub const PER_SQUARE: usize = 4 * PER_CELL;
/// An empty place in a cell's list.
pub const EMPTY: u32 = u32::MAX;
/// The most standing lights of a map the grid holds.
pub const MAX_FIXED: usize = 1024;
/// The moving lights' places (the front of the light buffer).
pub const MAX_MOVING: usize = 64;
/// The most grid cells along a side (a 1024-cell map needs 342).
pub const GRID_MAX: u32 = 512;
/// A standing light that stops burning keeps its place this many frames, dark, so a flame
/// that flickers out for a moment does not rebuild its cells.
pub const KEPT_FRAMES: u32 = 90;
/// The default number of fires that cast (ours, chosen by measurement).
pub const POINT_SHADOWS: usize = 8;
/// The default side of one cube face in the atlas, texels.
pub const FACE_SIZE: u32 = 512;
/// The near plane of a light's faces: what stands closer to the light than this casts nothing
/// (a torch's own head, a campfire's embers).
pub const POINT_NEAR: f32 = 0.3;
/// The tangent of a face's half angle: a little over 45 degrees, so the filter's taps at a
/// face's rim stay inside the face.
pub const FACE_TAN: f32 = 1.08;
/// Two lights closer than this share one shadow map (a movie's two submissions).
pub const SHARE_DISTANCE: f32 = 0.6;
/// The near cascade's half width as a share of the sun box's focus distance, and its bounds.
pub const NEAR_SHARE: f32 = 0.5;
/// See [`NEAR_SHARE`].
pub const NEAR_HALF: (f32, f32) = (16.0, 36.0);
/// The step the near box's centre snaps to.
pub const NEAR_SNAP: f32 = 2.0;
/// The ground shadow's factor under the moon at Extreme (High: 0.4).
pub const MOON_SHADOW_FACTOR: f32 = 1.0;

/// An environment number for the measurements (`OPENFORCE_XLIGHT_SHADOWS`,
/// `OPENFORCE_XLIGHT_FACE`).
fn env_number(name: &str, default: u32, lo: u32, hi: u32) -> u32 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse::<u32>().ok())
        .unwrap_or(default)
        .clamp(lo, hi)
}

/// How many fires cast (`OPENFORCE_XLIGHT_SHADOWS`, read once).
pub fn point_shadow_count() -> usize {
    static N: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *N.get_or_init(|| env_number("OPENFORCE_XLIGHT_SHADOWS", POINT_SHADOWS as u32, 1, 24) as usize)
}

/// The side of one face (`OPENFORCE_XLIGHT_FACE`, read once).
pub fn face_size() -> u32 {
    static N: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *N.get_or_init(|| env_number("OPENFORCE_XLIGHT_FACE", FACE_SIZE, 64, 2048))
}

/// The near cascade's half width for a focus distance.
pub fn near_half_width(focus_distance: f32) -> f32 {
    (focus_distance * NEAR_SHARE).clamp(NEAR_HALF.0, NEAR_HALF.1)
}

/// One light as the Extreme shaders read it.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct GpuLight {
    /// Position and the data's reach (before the Modern light's reach scale).
    pub pos: [f32; 4],
    /// The encoded colour with its draws and emission folded in; alpha the stamp code.
    pub colour: [f32; 4],
    /// x: the shadow map's slot, or -1; y: that map's far plane; z: the drawn ground's height
    /// under the light, w: 1 when z is known (the lit-ground bounce, RENDER-01-R38-xgi38-2).
    pub shadow: [f32; 4],
}

/// The Extreme frame's own uniform (`XFrame` in [`XLIGHT_WGSL`]).
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct XFrame {
    /// The far (High) sun box's clip space to the near cascade's.
    pub near_from_far: [[f32; 4]; 4],
    /// The far (High) box's clip space to Extreme's own wide cascade's (lane
    /// shadowflicker82 follow-up): the far branch samples that map under this box.
    pub far_from_far: [[f32; 4]; 4],
    /// x: the grid's lights are on; y: the cascades are on; z: near half width; w: far half
    /// width.
    pub flags: [f32; 4],
    /// One over a cell's side, squares along a side, the moving lights' count, unused.
    pub grid: [f32; 4],
    /// The point maps: near plane, face tangent, rows (slots) of the atlas, face side.
    pub point: [f32; 4],
    /// One over the frame's width and height; zw unused.
    pub screen: [f32; 4],
    /// The HDR chain (RENDER-01-R38-xgi38-1): x on, y the lights' gain, z the ground's ceiling
    /// for them, w the lights' specular strength.
    pub hdr: [f32; 4],
    /// The indirect light (RENDER-01-R38-xgi38-2/3): x on, y the lit-ground bounce, z the
    /// night's share, w the contact shadows on.
    pub gi: [f32; 4],
    /// The lit windows (RENDER-01-R38-xgi38-5): x their glow (0 by day), y the share lit; z the
    /// HDR chain's gain of the lights on objects (`xtune::K::WallGain`); w the warm lights' lean
    /// (`xtune::K::LightWarmth`).
    pub win: [f32; 4],
}

const _: () = assert!(std::mem::size_of::<XFrame>() == 240);
const _: () = assert!(std::mem::size_of::<GpuLight>() == 48);

/// What names a standing light from frame to frame: its place and reach, in half units, and
/// which of several at one place it is.
type Key = (i32, i32, i32, i32, u32);

/// A standing light the grid holds.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Held {
    key: Key,
    x: f32,
    z: f32,
    /// The Modern reach.
    reach: f32,
    /// The brightness its cells were ranked with.
    power: f32,
    /// Frames since it was last seen.
    unseen: u32,
}

/// The standing lights over the map plane: persistent, rebuilt only where something changed.
#[derive(Clone, Debug)]
pub struct FixedGrid {
    dim: u32,
    places: Vec<Option<Held>>,
    by_key: std::collections::BTreeMap<Key, usize>,
    /// The lattice points' own lists (the cells' centres).
    cells: Vec<[u32; PER_CELL]>,
    /// The squares between the points, `(dim + 1)` along a side: place in the low half, the
    /// corners that list it in bits 16..20.
    squares: Vec<[u32; PER_SQUARE]>,
}

/// What one [`FixedGrid::update`] did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rebuilt {
    /// Per light given, its place ([`MAX_FIXED`] of them), `None` when there was none left.
    pub places: Vec<Option<usize>>,
    /// The lattice points whose lists changed.
    pub cells: Vec<usize>,
    /// The squares whose entries changed (what is uploaded).
    pub squares: Vec<usize>,
}

/// The ground's falloff as the shader's `natural_falloff` draws it.
fn falloff(dist: f32, reach: f32) -> f32 {
    let reach = reach.max(1e-3);
    let t = (dist / reach).clamp(0.0, 1.0);
    let window = (1.0 - t.powi(4)).powi(2);
    let core = 0.2 * reach;
    2.6 * window / (1.0 + dist * dist / (core * core))
}

impl FixedGrid {
    /// A grid over a map `extent` world units wide.
    pub fn new(extent: f32) -> Self {
        let dim = ((extent / CELL).ceil().max(1.0) as u32).min(GRID_MAX);
        Self {
            dim,
            places: Vec::new(),
            by_key: std::collections::BTreeMap::new(),
            cells: vec![[EMPTY; PER_CELL]; (dim * dim) as usize],
            squares: vec![[EMPTY; PER_SQUARE]; ((dim + 1) * (dim + 1)) as usize],
        }
    }

    /// Cells along a side.
    pub fn dim(&self) -> u32 {
        self.dim
    }

    /// Every square's entries, row by row (z), as the buffer holds them.
    pub fn squares(&self) -> &[[u32; PER_SQUARE]] {
        &self.squares
    }

    /// The share of every light the shader reads at `(x, z)`: the square's entries weighted by
    /// the corners that list them.
    pub fn shares(&self, x: f32, z: f32) -> Vec<(u32, f32)> {
        let side = self.dim + 1;
        let (gx, gz) = (x / CELL - 0.5, z / CELL - 0.5);
        let (bx, bz) = (gx.floor(), gz.floor());
        let (fx, fz) = (gx - bx, gz - bz);
        let index = |v: f32| ((v + 1.0).max(0.0) as u32).min(side - 1);
        let square = self.squares.get((index(bz) * side + index(bx)) as usize);
        let corner = [
            (1.0 - fx) * (1.0 - fz),
            fx * (1.0 - fz),
            (1.0 - fx) * fz,
            fx * fz,
        ];
        square
            .into_iter()
            .flatten()
            .take_while(|&&e| e != EMPTY)
            .map(|&e| {
                let share = (0..4)
                    .filter(|k| e >> (16 + k) & 1 == 1)
                    .map(|k| corner[k])
                    .sum();
                (e & 0xffff, share)
            })
            .collect()
    }

    /// The entries of the square `(x, z)` (0..=dim): its corners are the points
    /// `(x - 1 or x, z - 1 or z)`, the outer ones held at the map's edge.
    fn square_of(&self, x: u32, z: u32) -> [u32; PER_SQUARE] {
        let point = |v: u32, hi: bool| {
            let v = if hi { v } else { v.saturating_sub(1) };
            v.min(self.dim - 1)
        };
        let mut found: Vec<(u32, u32)> = Vec::new();
        for k in 0..4u32 {
            let i = point(z, k >> 1 == 1) * self.dim + point(x, k & 1 == 1);
            let list = self.cells.get(i as usize).into_iter().flatten();
            for &place in list.take_while(|&&p| p != EMPTY) {
                match found.iter_mut().find(|(p, _)| *p == place) {
                    Some((_, mask)) => *mask |= 1 << k,
                    None => found.push((place, 1 << k)),
                }
            }
        }
        let mut out = [EMPTY; PER_SQUARE];
        for (slot, (place, mask)) in out.iter_mut().zip(found) {
            *slot = place | mask << 16;
        }
        out
    }

    /// Bring the squares round the changed points up to date; returns the changed ones.
    fn join(&mut self, points: &[usize]) -> Vec<usize> {
        let side = self.dim + 1;
        let mut stale = std::collections::BTreeSet::new();
        for &i in points {
            let (x, z) = (i as u32 % self.dim, i as u32 / self.dim);
            for (dx, dz) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                stale.insert((z + dz) * side + x + dx);
            }
        }
        let mut changed = Vec::new();
        for i in stale {
            let square = self.square_of(i % side, i / side);
            if let Some(held) = self.squares.get_mut(i as usize) {
                if *held != square {
                    *held = square;
                    changed.push(i as usize);
                }
            }
        }
        changed
    }

    /// The list of the cell holding `(x, z)`, the empty places left out.
    pub fn at(&self, x: f32, z: f32) -> Vec<u32> {
        let index = |v: f32| ((v / CELL).floor().max(0.0) as u32).min(self.dim - 1);
        self.cells
            .get((index(z) * self.dim + index(x)) as usize)
            .map(|c| c.iter().copied().filter(|&i| i != EMPTY).collect())
            .unwrap_or_default()
    }

    /// How many standing lights hold a place.
    pub fn len(&self) -> usize {
        self.places.iter().flatten().count()
    }

    /// Whether no standing light holds a place.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The cells that may list a light: those whose pixels blend that cell's list (up to one
    /// cell from its centre) and lie within the light's reach. `(x0, x1, z0, z1)`.
    fn support(&self, light: &Held) -> (u32, u32, u32, u32) {
        let top = self.dim - 1;
        let low = |v: f32| (((v - light.reach) / CELL - 1.5).ceil().max(0.0) as u32).min(top);
        let high = |v: f32| (((v + light.reach) / CELL + 0.5).floor().max(0.0) as u32).min(top);
        (low(light.x), high(light.x), low(light.z), high(light.z))
    }

    fn mark(&self, light: &Held, dirty: &mut [bool]) {
        let (x0, x1, z0, z1) = self.support(light);
        for z in z0..=z1 {
            for x in x0..=x1 {
                if let Some(d) = dirty.get_mut((z * self.dim + x) as usize) {
                    *d = true;
                }
            }
        }
    }

    /// Take this frame's standing lights (the shader's reach is `pos.w * reach_scale`) and
    /// rebuild the cells of those that came, went or changed their power by half or more.
    pub fn update(&mut self, lights: &[GpuLight], reach_scale: f32) -> Rebuilt {
        let mut dirty = vec![false; self.cells.len()];
        for held in self.places.iter_mut().flatten() {
            held.unseen = held.unseen.saturating_add(1);
        }
        let half = |v: f32| (v * 2.0).round() as i32;
        let mut seen: std::collections::BTreeMap<(i32, i32, i32, i32), u32> = Default::default();
        let mut places = Vec::with_capacity(lights.len());
        let mut free = 0;
        for l in lights {
            let reach = l.pos[3] * reach_scale;
            if !(reach > 0.0 && reach.is_finite() && l.pos.iter().all(|v| v.is_finite())) {
                places.push(None);
                continue;
            }
            let at = (half(l.pos[0]), half(l.pos[1]), half(l.pos[2]), half(reach));
            let n = seen.entry(at).or_insert(0);
            let key = (at.0, at.1, at.2, at.3, *n);
            *n += 1;
            let power = crate::math::luminance([l.colour[0], l.colour[1], l.colour[2]]);
            if let Some(&place) = self.by_key.get(&key) {
                let Some(Some(held)) = self.places.get_mut(place) else {
                    places.push(None);
                    continue;
                };
                held.unseen = 0;
                if power > held.power * 2.0 || power < held.power * 0.5 {
                    held.power = power;
                    let held = *held;
                    self.mark(&held, &mut dirty);
                }
                places.push(Some(place));
                continue;
            }
            while self.places.get(free).is_some_and(Option::is_some) {
                free += 1;
            }
            if free >= MAX_FIXED {
                places.push(None);
                continue;
            }
            let held = Held {
                key,
                x: l.pos[0],
                z: l.pos[2],
                reach,
                power,
                unseen: 0,
            };
            if free == self.places.len() {
                self.places.push(Some(held));
            } else if let Some(slot) = self.places.get_mut(free) {
                *slot = Some(held);
            }
            self.by_key.insert(key, free);
            self.mark(&held, &mut dirty);
            places.push(Some(free));
        }
        for place in 0..self.places.len() {
            let Some(held) = self.places[place] else {
                continue;
            };
            if held.unseen > KEPT_FRAMES {
                self.mark(&held, &mut dirty);
                self.by_key.remove(&held.key);
                self.places[place] = None;
            }
        }
        let cells = self.rebuild(&dirty);
        let squares = self.join(&cells);
        Rebuilt {
            places,
            cells,
            squares,
        }
    }

    /// Rank the dirty cells again: the [`PER_CELL`] lights with the most to give at the cell's
    /// centre. Returns the cells whose lists changed.
    fn rebuild(&mut self, dirty: &[bool]) -> Vec<usize> {
        if !dirty.iter().any(|d| *d) {
            return Vec::new();
        }
        let mut found: Vec<Vec<(f32, u32)>> = vec![Vec::new(); self.cells.len()];
        for (place, held) in self.places.iter().enumerate() {
            let Some(held) = held else {
                continue;
            };
            let (x0, x1, z0, z1) = self.support(held);
            for z in z0..=z1 {
                for x in x0..=x1 {
                    let i = (z * self.dim + x) as usize;
                    if !dirty.get(i).copied().unwrap_or(false) {
                        continue;
                    }
                    let dx = held.x - (x as f32 + 0.5) * CELL;
                    let dz = held.z - (z as f32 + 0.5) * CELL;
                    let dist = (dx * dx + dz * dz).sqrt();
                    // A light that reaches the cell's pixels but not its centre still ranks,
                    // below every light that does.
                    let score = held.power * (falloff(dist, held.reach) + 1e-4 / (1.0 + dist));
                    if let Some(list) = found.get_mut(i) {
                        list.push((score, place as u32));
                    }
                }
            }
        }
        let mut changed = Vec::new();
        for (i, mut list) in found.into_iter().enumerate() {
            if !dirty.get(i).copied().unwrap_or(false) {
                continue;
            }
            list.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
            let mut cell = [EMPTY; PER_CELL];
            for (slot, (_, place)) in cell.iter_mut().zip(list) {
                *slot = place;
            }
            if let Some(held) = self.cells.get_mut(i) {
                if *held != cell {
                    *held = cell;
                    changed.push(i);
                }
            }
        }
        changed
    }
}

/// A light that may cast: where it is and how far its map must reach.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Candidate {
    pub pos: [f32; 3],
    pub far: f32,
}

/// The fires that cast this frame, by slot (ours, RENDER-01-R34-xlight34-3).
///
/// `candidates` come best first. Lights within [`SHARE_DISTANCE`] of each other are one place.
/// A place that held a slot last frame keeps it while it is still within the first one and a
/// half budgets, so a pan does not swap the shadows of two equal fires back and forth.
pub fn pick_shadow_lights(
    candidates: &[Candidate],
    held: &[Option<[f32; 3]>],
    budget: usize,
) -> Vec<Option<Candidate>> {
    let near = |a: [f32; 3], b: [f32; 3]| {
        (Vec3::from_array(a) - Vec3::from_array(b)).length() <= SHARE_DISTANCE
    };
    let mut places: Vec<Candidate> = Vec::new();
    for c in candidates {
        if let Some(p) = places.iter_mut().find(|p| near(p.pos, c.pos)) {
            p.far = p.far.max(c.far);
        } else if places.len() < budget + budget / 2 {
            places.push(*c);
        }
    }
    let mut slots: Vec<Option<Candidate>> = vec![None; budget];
    let mut taken = vec![false; places.len()];
    let mut used = 0;
    for (slot, held) in held.iter().take(budget).enumerate() {
        let Some(held) = held else {
            continue;
        };
        let found = places
            .iter()
            .enumerate()
            .find(|(i, p)| !taken[*i] && near(p.pos, *held));
        if let Some((i, p)) = found {
            slots[slot] = Some(*p);
            taken[i] = true;
            used += 1;
        }
    }
    for (i, p) in places.iter().enumerate() {
        if used >= budget {
            break;
        }
        if taken[i] {
            continue;
        }
        if let Some(slot) = slots.iter_mut().find(|s| s.is_none()) {
            *slot = Some(*p);
            used += 1;
        }
    }
    slots
}

/// The slot whose map a light at `pos` reads, if any.
pub fn slot_of(slots: &[Option<Candidate>], pos: [f32; 3]) -> Option<(usize, f32)> {
    slots.iter().enumerate().find_map(|(i, s)| {
        let s = s.as_ref()?;
        ((Vec3::from_array(s.pos) - Vec3::from_array(pos)).length() <= SHARE_DISTANCE)
            .then_some((i, s.far))
    })
}

/// A cube face's basis: right, up, forward. The order is +x, -x, +y, -y, +z, -z, as the shader's
/// `x_point_shadow` picks it.
pub const FACES: [([f32; 3], [f32; 3], [f32; 3]); 6] = [
    ([0.0, 0.0, -1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]),
    ([0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]),
    ([1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]),
    ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, -1.0, 0.0]),
    ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
    ([-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, -1.0]),
];

/// The view-projection of one face of a light at `pos` reaching to `far`.
pub fn face_matrix(pos: [f32; 3], face: usize, far: f32) -> Mat4 {
    let (r, u, f) = FACES[face % 6];
    let (r, u, f) = (
        Vec3::from_array(r),
        Vec3::from_array(u),
        Vec3::from_array(f),
    );
    let p = Vec3::from_array(pos);
    let far = far.max(POINT_NEAR * 2.0);
    let s = 1.0 / FACE_TAN;
    let a = far / (far - POINT_NEAR);
    let b = -POINT_NEAR * a;
    // clip = (r.d * s, u.d * s, a * f.d + b, f.d) with d = world - p, written by columns.
    Mat4([
        [r.x * s, u.x * s, f.x * a, f.x],
        [r.y * s, u.y * s, f.y * a, f.y],
        [r.z * s, u.z * s, f.z * a, f.z],
        [-r.dot(p) * s, -u.dot(p) * s, -f.dot(p) * a + b, -f.dot(p)],
    ])
}

/// The faces (bit per face) a sphere at `centre` with `radius` reaches in the cube of a light at
/// `pos` out to `far`.
pub fn faces_touched(pos: [f32; 3], far: f32, centre: Vec3, radius: f32) -> u8 {
    let d = centre - Vec3::from_array(pos);
    if d.length() - radius > far {
        return 0;
    }
    let slack = radius * (1.0 + FACE_TAN * FACE_TAN).sqrt();
    let mut mask = 0;
    for (i, (r, u, f)) in FACES.iter().enumerate() {
        let z = d.dot(Vec3::from_array(*f));
        let x = d.dot(Vec3::from_array(*r));
        let y = d.dot(Vec3::from_array(*u));
        if z + radius > POINT_NEAR
            && x.abs() - z * FACE_TAN <= slack
            && y.abs() - z * FACE_TAN <= slack
        {
            mask |= 1 << i;
        }
    }
    mask
}

/// The inverse of an affine matrix (a sun box's view-projection); the identity when degenerate.
pub fn affine_inverse(m: &Mat4) -> Mat4 {
    let c = m.0;
    let a = Vec3::new(c[0][0], c[0][1], c[0][2]);
    let b = Vec3::new(c[1][0], c[1][1], c[1][2]);
    let d = Vec3::new(c[2][0], c[2][1], c[2][2]);
    let det = a.dot(b.cross(d));
    if !(det.abs() > 1e-20 && det.is_finite()) {
        return Mat4::IDENTITY;
    }
    // The rows of the inverse of the 3x3 part.
    let r0 = b.cross(d).scale(1.0 / det);
    let r1 = d.cross(a).scale(1.0 / det);
    let r2 = a.cross(b).scale(1.0 / det);
    let t = Vec3::new(c[3][0], c[3][1], c[3][2]);
    Mat4([
        [r0.x, r1.x, r2.x, 0.0],
        [r0.y, r1.y, r2.y, 0.0],
        [r0.z, r1.z, r2.z, 0.0],
        [-r0.dot(t), -r1.dot(t), -r2.dot(t), 1.0],
    ])
}

/// The group-2 entries Extreme adds to the world's shadow group (bindings 7..=15).
pub fn layout_entries() -> [wgpu::BindGroupLayoutEntry; 9] {
    let buffer = |binding, ty| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    let depth = |binding| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Depth,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    let storage = wgpu::BufferBindingType::Storage { read_only: true };
    [
        buffer(7, wgpu::BufferBindingType::Uniform),
        depth(8),
        depth(9),
        buffer(10, storage),
        buffer(11, storage),
        // The occlusion and the bounce ([`crate::xscreen`]).
        buffer(12, storage),
        // The lit windows' boxes ([`crate::xwindows`]).
        buffer(13, storage),
        // Extreme's own wide cascade (lane shadowflicker82 follow-up): the sun's map drawn
        // under the frame's continuous sun, sampled in place of the held-sun wide map.
        depth(14),
        // The accumulated sun visibility (`crate::xscreen`), blended toward in the shaders.
        buffer(15, storage),
    ]
}

/// What the last Extreme frame did (the probe `render.xlight`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    /// Whether the grid's lights and the near cascade drew.
    pub lights_on: bool,
    pub sun_on: bool,
    /// Standing lights in the grid, and moving lights.
    pub fixed: u32,
    pub moving: u32,
    /// Fire shadow maps in use.
    pub shadowed: u32,
    /// Cells rebuilt this frame, and since the renderer was built.
    pub cells_rebuilt: u32,
    pub cells_total: u64,
    /// The CPU time of this frame's grid update and of the longest one so far, microseconds.
    pub update_us: f32,
    pub longest_us: f32,
    /// Draws into the near cascade and into the point atlas.
    pub near_draws: u32,
    pub point_draws: u32,
    /// Draws into Extreme's own wide cascade (lane shadowflicker82 follow-up).
    pub far_draws: u32,
}

static LAST: std::sync::Mutex<Option<Stats>> = std::sync::Mutex::new(None);

/// Record a frame's [`Stats`] (a frame without Extreme records the default).
pub(crate) fn record(stats: Stats) {
    if let Ok(mut last) = LAST.lock() {
        *last = Some(stats);
    }
}

/// The last frame's [`Stats`].
pub fn last_stats() -> Stats {
    LAST.lock().ok().and_then(|s| *s).unwrap_or_default()
}

/// The CPU side's state between frames.
struct Standing {
    grid: FixedGrid,
    /// The standing lights by place, as the buffer holds them.
    lights: Vec<GpuLight>,
    cells_total: u64,
    longest_us: f32,
    /// The places that held a shadow slot last frame.
    held: Vec<Option<[f32; 3]>>,
}

/// One frame's lights as [`Resources::lights`] laid them out.
pub struct FrameLights {
    /// The casting fires by atlas row.
    pub slots: Vec<Option<Candidate>>,
    pub fixed: u32,
    pub moving: u32,
    pub cells_rebuilt: u32,
    pub cells_total: u64,
    pub update_us: f32,
    pub longest_us: f32,
    /// Squares along a side.
    pub dim: u32,
}

/// A casting fire's rank: what it gives over how far it stands from the focus.
fn rank(light: &GpuLight, focus: Vec3) -> f32 {
    let at = Vec3::new(light.pos[0], light.pos[1], light.pos[2]);
    let d = (at - focus).length().max(4.0);
    crate::math::luminance([light.colour[0], light.colour[1], light.colour[2]]) * light.pos[3]
        / (d * d)
}

/// Lighting Extreme's GPU resources, made on the first frame that asks for them.
pub struct Resources {
    near_view: wgpu::TextureView,
    atlas_view: wgpu::TextureView,
    atlas_side: (u32, u32),
    xframe: wgpu::Buffer,
    lights: wgpu::Buffer,
    cells: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    /// Copies of the frame uniform with the near cascade's (0) and each face's matrix.
    frames: wgpu::Buffer,
    frame_groups: Vec<wgpu::BindGroup>,
    frame_stride: u64,
    standing: std::sync::Mutex<Standing>,
    screen: crate::xscreen::Screen,
    /// The near cascade's anchor of the last frame (`gpu::sun_view_projection_held`).
    pub near_anchor: std::sync::Mutex<Option<Vec3>>,
    /// Extreme's wide cascade's map and anchor (lane shadowflicker82 follow-up).
    far_view: wgpu::TextureView,
    pub far_anchor: std::sync::Mutex<Option<Vec3>>,
    /// The box the wide map was last drawn for (a pinned sun redraws nothing).
    far_drawn: std::sync::Mutex<Option<Mat4>>,
}

impl Resources {
    /// `base` are the world's own shadow-group entries (0..=6), `layout` the Extreme group's,
    /// `extent` the map's width in world units.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        frame_bgl: &wgpu::BindGroupLayout,
        frame_size: u64,
        near_side: u32,
        far_side: u32,
        extent: f32,
        base: &[wgpu::BindGroupEntry<'_>],
    ) -> Self {
        let depth = |width: u32, height: u32, label: &str| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: crate::gpu::SHADOW_FORMAT,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&wgpu::TextureViewDescriptor::default())
        };
        let limit = device.limits().max_texture_dimension_2d;
        let rows = point_shadow_count() as u32;
        let face = face_size().min(limit / 6).min(limit / rows.max(1));
        let atlas_side = (face * 6, face * rows);
        let near_view = depth(near_side, near_side, "sf-render xlight near cascade");
        let far_view = depth(far_side, far_side, "sf-render xlight wide cascade");
        let atlas_view = depth(atlas_side.0, atlas_side.1, "sf-render xlight point atlas");
        let buffer = |size: u64, usage: wgpu::BufferUsages, label: &str| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage: usage | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let grid = FixedGrid::new(extent);
        let xframe = buffer(
            std::mem::size_of::<XFrame>() as u64,
            wgpu::BufferUsages::UNIFORM,
            "sf-render xlight frame",
        );
        let lights = buffer(
            ((MAX_MOVING + MAX_FIXED) * std::mem::size_of::<GpuLight>()) as u64,
            wgpu::BufferUsages::STORAGE,
            "sf-render xlight lights",
        );
        let cells = buffer(
            (grid.squares().len() * PER_SQUARE * 4) as u64,
            wgpu::BufferUsages::STORAGE,
            "sf-render xlight cells",
        );
        queue.write_buffer(&cells, 0, bytemuck::cast_slice(grid.squares()));
        // The lit windows' boxes (`crate::xwindows`), written once: the table is the build's.
        let window_boxes = crate::xwindows::gpu_table();
        let windows = buffer(
            (window_boxes.len().max(1) * 16) as u64,
            wgpu::BufferUsages::STORAGE,
            "sf-render xlight windows",
        );
        if !window_boxes.is_empty() {
            queue.write_buffer(&windows, 0, bytemuck::cast_slice(&window_boxes));
        }
        let none = || wgpu::BindingResource::TextureView(&near_view);
        let screen = crate::xscreen::Screen::new(
            device,
            frame_bgl,
            // The wide cascade's own map (lane shadowflicker82 follow-up): the screen
            // pass's sun sampling and the air's shafts read the continuous sun's map.
            wgpu::BindingResource::TextureView(&far_view),
            base.get(1).map_or_else(none, |e| e.resource.clone()),
            wgpu::BindingResource::TextureView(&near_view),
        );
        let mut entries: Vec<wgpu::BindGroupEntry<'_>> = base.to_vec();
        let resources = [
            xframe.as_entire_binding(),
            wgpu::BindingResource::TextureView(&near_view),
            wgpu::BindingResource::TextureView(&atlas_view),
            lights.as_entire_binding(),
            cells.as_entire_binding(),
            screen.result().as_entire_binding(),
            windows.as_entire_binding(),
            wgpu::BindingResource::TextureView(&far_view),
            screen.sun_hist().as_entire_binding(),
        ];
        for (i, resource) in resources.into_iter().enumerate() {
            entries.push(wgpu::BindGroupEntry {
                binding: 7 + i as u32,
                resource,
            });
        }
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sf-render xlight shadow group"),
            layout,
            entries: &entries,
        });
        let align = u64::from(device.limits().min_uniform_buffer_offset_alignment.max(1));
        let frame_stride = frame_size.div_ceil(align) * align;
        // One more caster frame than the faces need: the last holds the wide cascade's box.
        let count = 1 + u64::from(rows) * 6 + 1;
        let frames = buffer(
            frame_stride * count,
            wgpu::BufferUsages::UNIFORM,
            "sf-render xlight caster frames",
        );
        let frame_groups = (0..count)
            .map(|i| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("sf-render xlight caster frame"),
                    layout: frame_bgl,
                    entries: &[wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &frames,
                            offset: i * frame_stride,
                            size: std::num::NonZeroU64::new(frame_size),
                        }),
                    }],
                })
            })
            .collect();
        Self {
            near_view,
            atlas_view,
            atlas_side,
            xframe,
            lights,
            cells,
            bind_group,
            frames,
            frame_groups,
            frame_stride,
            standing: std::sync::Mutex::new(Standing {
                grid,
                lights: vec![GpuLight::default(); MAX_FIXED],
                cells_total: 0,
                longest_us: 0.0,
                held: Vec::new(),
            }),
            screen,
            near_anchor: std::sync::Mutex::new(None),
            far_view,
            far_anchor: std::sync::Mutex::new(None),
            far_drawn: std::sync::Mutex::new(None),
        }
    }

    /// The world's shadow group at Extreme.
    pub fn bind_group(&self) -> &wgpu::BindGroup {
        &self.bind_group
    }

    pub fn near_view(&self) -> &wgpu::TextureView {
        &self.near_view
    }

    /// Extreme's wide cascade's map.
    pub fn far_view(&self) -> &wgpu::TextureView {
        &self.far_view
    }

    /// Whether the wide map must be drawn for `vp` (it was last drawn for another box).
    pub fn far_needs_draw(&self, vp: &Mat4) -> bool {
        let held = self
            .far_drawn
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        held.as_ref() != Some(vp)
    }

    /// Mark the wide map drawn for `vp`.
    pub fn far_drawn(&self, vp: Mat4) {
        if let Ok(mut held) = self.far_drawn.lock() {
            *held = Some(vp);
        }
    }

    /// The wide cascade's caster frame (the last frame slot).
    pub fn far_frame_group(&self) -> Option<&wgpu::BindGroup> {
        self.frame_groups.last()
    }

    /// The wide cascade's caster-frame slot index.
    pub fn far_frame_index(&self) -> usize {
        self.frame_groups.len().saturating_sub(1)
    }

    pub fn atlas_view(&self) -> &wgpu::TextureView {
        &self.atlas_view
    }

    /// The screen-space parts' resources.
    pub fn screen(&self) -> &crate::xscreen::Screen {
        &self.screen
    }

    /// The side of one face as the atlas was made.
    pub fn face_side(&self) -> u32 {
        self.atlas_side.0 / 6
    }

    /// The bind group of caster frame `i`: 0 the near cascade, `1 + slot * 6 + face` a face.
    pub fn frame_group(&self, i: usize) -> Option<&wgpu::BindGroup> {
        self.frame_groups.get(i)
    }

    /// Write caster frame `i` (the frame uniform's bytes).
    pub fn write_frame(&self, queue: &wgpu::Queue, i: usize, bytes: &[u8]) {
        if i < self.frame_groups.len() {
            queue.write_buffer(&self.frames, i as u64 * self.frame_stride, bytes);
        }
    }

    pub fn write_xframe(&self, queue: &wgpu::Queue, xframe: &XFrame) {
        queue.write_buffer(&self.xframe, 0, bytemuck::bytes_of(xframe));
    }

    /// Take the frame's lights (`(light, fire)`, coloured as drawn): update the grid where the
    /// standing lights changed, choose the casting fires near `focus` and upload both lists.
    /// `casting` is false while the Shadows level is below High.
    pub fn lights(
        &self,
        queue: &wgpu::Queue,
        fixed: &[(GpuLight, bool)],
        moving: &[(GpuLight, bool)],
        reach_scale: f32,
        focus: Vec3,
        casting: bool,
    ) -> FrameLights {
        let mut standing = self
            .standing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let started = std::time::Instant::now();
        let given: Vec<GpuLight> = fixed.iter().map(|(l, _)| *l).collect();
        let rebuilt = standing.grid.update(&given, reach_scale);
        let update_us = started.elapsed().as_secs_f32() * 1.0e6;
        // The casting fires: standing and moving alike. A step light casts nothing.
        let mut fires: Vec<(f32, GpuLight)> = fixed
            .iter()
            .chain(moving)
            .filter(|(l, fire)| {
                casting
                    && *fire
                    && l.pos[3] > 1.0
                    && !(2.0..=2.6).contains(&l.colour[3])
                    && crate::math::luminance([l.colour[0], l.colour[1], l.colour[2]]) > 0.02
            })
            .map(|(l, _)| (rank(l, focus), *l))
            .collect();
        fires.sort_by(|a, b| {
            b.0.total_cmp(&a.0)
                .then(a.1.pos[0].total_cmp(&b.1.pos[0]))
                .then(a.1.pos[2].total_cmp(&b.1.pos[2]))
        });
        let candidates: Vec<Candidate> = fires
            .iter()
            .map(|(_, l)| Candidate {
                pos: [l.pos[0], l.pos[1], l.pos[2]],
                far: l.pos[3] * reach_scale,
            })
            .collect();
        let slots = pick_shadow_lights(&candidates, &standing.held, point_shadow_count());
        standing.held = slots.iter().map(|s| s.map(|s| s.pos)).collect();
        let shadowed = |l: &GpuLight, fire: bool| {
            let mut l = *l;
            // zw: the ground under the light (RENDER-01-R38-xgi38-2), kept.
            l.shadow = [-1.0, 0.0, l.shadow[2], l.shadow[3]];
            if let Some((slot, far)) = fire
                .then(|| slot_of(&slots, [l.pos[0], l.pos[1], l.pos[2]]))
                .flatten()
            {
                l.shadow = [slot as f32, far, l.shadow[2], l.shadow[3]];
            }
            l
        };
        for l in &mut standing.lights {
            // A place whose light is out for the moment stays dark.
            l.colour = [0.0; 4];
        }
        for ((l, fire), place) in fixed.iter().zip(&rebuilt.places) {
            let l = shadowed(l, *fire);
            if let Some(slot) = place.and_then(|p| standing.lights.get_mut(p)) {
                *slot = l;
            }
        }
        let moving: Vec<GpuLight> = moving
            .iter()
            .take(MAX_MOVING)
            .map(|(l, fire)| shadowed(l, *fire))
            .collect();
        if !moving.is_empty() {
            queue.write_buffer(&self.lights, 0, bytemuck::cast_slice(&moving));
        }
        let stride = std::mem::size_of::<GpuLight>();
        queue.write_buffer(
            &self.lights,
            (MAX_MOVING * stride) as u64,
            bytemuck::cast_slice(&standing.lights),
        );
        let squares = standing.grid.squares();
        if rebuilt.squares.len() > 256 {
            queue.write_buffer(&self.cells, 0, bytemuck::cast_slice(squares));
        } else {
            for &i in &rebuilt.squares {
                if let Some(square) = squares.get(i) {
                    queue.write_buffer(
                        &self.cells,
                        (i * PER_SQUARE * 4) as u64,
                        bytemuck::cast_slice(square),
                    );
                }
            }
        }
        standing.cells_total += rebuilt.cells.len() as u64;
        standing.longest_us = standing.longest_us.max(update_us);
        FrameLights {
            slots,
            fixed: standing.grid.len() as u32,
            moving: moving.len() as u32,
            cells_rebuilt: rebuilt.cells.len() as u32,
            cells_total: standing.cells_total,
            update_us,
            longest_us: standing.longest_us,
            dim: standing.grid.dim() + 1,
        }
    }
}

/// The Extreme module's declarations and the three functions that replace the base ones.
pub const XLIGHT_WGSL: &str = r#"
struct XFrame {
    near_from_far: mat4x4<f32>,
    far_from_far: mat4x4<f32>,
    flags: vec4<f32>,
    grid: vec4<f32>,
    point: vec4<f32>,
    screen: vec4<f32>,
    hdr: vec4<f32>,
    gi: vec4<f32>,
    win: vec4<f32>,
};
struct XLight {
    pos: vec4<f32>,
    colour: vec4<f32>,
    shadow: vec4<f32>,
};
@group(2) @binding(7) var<uniform> xframe: XFrame;
@group(2) @binding(8) var x_near_map: texture_depth_2d;
@group(2) @binding(9) var x_point_atlas: texture_depth_2d;
@group(2) @binding(10) var<storage, read> x_lights: array<XLight>;
@group(2) @binding(11) var<storage, read> x_cells: array<array<u32, 32>>;
// The occlusion and the bounce of `crate::xscreen`: (occlusion, view depth, bounce r and g,
// bounce b), 960 x 540.
@group(2) @binding(12) var<storage, read> x_screen: array<vec4<f32>>;
// The lit windows' boxes (`crate::xwindows`): 16 per texture, (u0, v0, u1 + 2 if stained, v1).
@group(2) @binding(13) var<storage, read> x_windows: array<vec4<f32>>;
// Extreme's own wide cascade (lane shadowflicker82 follow-up): the sun's map under the
// frame's continuous sun and held anchor; sampled in place of the wide map when on.
@group(2) @binding(14) var x_far_map: texture_depth_2d;
// The accumulated sun visibility (`crate::xscreen`): (visibility, history valid, 0, 0)
// per 960 x 540 texel; the cascade results blend toward it where the history is valid.
@group(2) @binding(15) var<storage, read> x_sun_hist: array<vec4<f32>>;

// What the lights of the last `effect_light_on` call left for the caller: their specular
// highlight (RENDER-01-R38-xgi38-1), not multiplied by the surface's colour.
var<private> x_spec: vec3<f32>;
// The contact shadow the last `x_screen_at` read (1 lit, 0 shaded; RENDER-01-R38-xgi38-3).
var<private> x_contact: f32 = 1.0;

// The screen image at a fragment: (bounce, occlusion), from the four texels round it that lie
// at the fragment's own depth; (0, 0, 0, 1) where none does (a leaf card, a pane). The contact
// shadow goes to `x_contact`.
fn x_screen_at(clip: vec2<f32>, world: vec3<f32>) -> vec4<f32> {
    let z = dot(world - frame.eye.xyz, frame.cam_forward.xyz);
    let g = clip * xframe.screen.xy * vec2<f32>(960.0, 540.0) - vec2<f32>(0.5);
    let base = floor(g);
    let f = g - base;
    var sum = vec4<f32>(0.0);
    var contact = 0.0;
    var total = 0.0;
    for (var k = 0; k < 4; k = k + 1) {
        let o = vec2<i32>(k & 1, k >> 1u);
        let q = clamp(vec2<i32>(base) + o, vec2<i32>(0), vec2<i32>(959, 539));
        let t = x_screen[q.y * 960 + q.x];
        let side = select(vec2<f32>(1.0) - f, f, o == vec2<i32>(1));
        let near = max(1.0 - abs(t.y - z) / (0.4 + 0.012 * z), 0.0);
        let w = (side.x * side.y + 0.01) * near;
        let bc = unpack2x16float(bitcast<u32>(t.w));
        let gi = vec3<f32>(unpack2x16float(bitcast<u32>(t.z)), bc.x);
        sum = sum + vec4<f32>(gi, t.x) * w;
        contact = contact + bc.y * w;
        total = total + w;
    }
    if (total < 1e-4) {
        x_contact = 1.0;
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    x_contact = select(1.0, clamp(contact / total, 0.0, 1.0), xframe.gi.w > 0.5);
    return sum / total;
}

// The ground's cover by a contact shadow (0 lit): the screen image's, under the sun or moon.
fn x_ground_contact(clip: vec2<f32>, world: vec3<f32>) -> f32 {
    if (xframe.gi.w < 0.5) {
        return 0.0;
    }
    _ = x_screen_at(clip, world);
    return 1.0 - x_contact;
}

// The hash of a window: lit or dark, per a building's patch of ground and the window's place.
fn x_window_hash(p: vec2<f32>, i: u32) -> f32 {
    let q = vec2<f32>(floor(p / 9.0)) + vec2<f32>(f32(i) * 7.13, f32(i) * 3.71);
    return fract(sin(dot(q, vec2<f32>(12.9898, 78.233))) * 43758.5453);
}

// A lit window's glow at a texel (RENDER-01-R38-xgi38-5): the material's slot in the window
// table (`material.normal.y`, 0 none), the texel's uv and colour, the fragment's place.
fn x_window(slot: f32, uv: vec2<f32>, texel: vec3<f32>, world: vec3<f32>) -> vec3<f32> {
    if (slot < 0.5 || xframe.win.x <= 0.0) {
        return vec3<f32>(0.0);
    }
    let base = (u32(slot + 0.5) - 1u) * 16u;
    let p = fract(uv);
    for (var i = 0u; i < 16u; i = i + 1u) {
        let r = x_windows[base + i];
        if (r.z <= 0.0) {
            break;
        }
        let stained = r.z > 1.5;
        let always = r.w > 1.5;
        let hi = vec2<f32>(r.z - select(0.0, 2.0, stained), r.w - select(0.0, 2.0, always));
        if (p.x < r.x || p.y < r.y || p.x > hi.x || p.y > hi.y) {
            continue;
        }
        if (!always && x_window_hash(world.xz, i) > xframe.win.y) {
            return vec3<f32>(0.0);
        }
        // Soft at the box's rim, so a box a texel too wide leaves no lit seam.
        let size = max(hi - r.xy, vec2<f32>(1e-4));
        let edge = min(min(p - r.xy, hi - p) / size, vec2<f32>(0.5)) * 2.0;
        let rim = smoothstep(0.0, 0.25, min(edge.x, edge.y));
        let l = dot(texel, vec3<f32>(0.2126, 0.7152, 0.0722));
        var glow: vec3<f32>;
        if (stained) {
            // Coloured glass passes its own colour; the leading (dark) stays dark.
            // Gated by the strongest channel, not the luminance: a deep blue or red pane is
            // dark in luminance but bright in its own hue.
            let m = max(texel.r, max(texel.g, texel.b));
            glow = texel / max(m, 0.04) * smoothstep(0.04, 0.30, m) * 0.55;
        } else {
            // Dark panes show the warm room behind them; the bars (lighter) less.
            glow = vec3<f32>(1.0, 0.56, 0.22) * (1.0 - smoothstep(0.025, 0.14, l));
        }
        return glow * rim * xframe.win.x;
    }
    return vec3<f32>(0.0);
}

// How much of the sun an object's fragment takes. Figures receive too at Extreme
// (RENDER-01-R35-xlight35-2): their lookup stands a little towards the sun, so a figure's own
// layers (a cloak over the legs) do not shade each other in patches.
fn x_object_shadow(light_pos: vec4<f32>, world: vec3<f32>, figure: f32, cutout: f32) -> f32 {
    if (figure < 0.5) {
        // A cut-out receiver (a leaf card) is filtered over at least a leaf's width
        // (lane shadowflicker82 follow-up): its own texel-scale penumbra flipped tap by
        // tap as the sun turned the maps - the rim flicker the accumulation cannot
        // reach (the screen depth leaves holes out, so no history is sampled there).
        if (cutout > 0.5) {
            x_soft_min = X_FIGURE_SOFT;
        }
        let lit = x_hist_blend(sun_visibility(light_pos), world);
        x_soft_min = 0.0;
        return lit;
    }
    if (xframe.flags.y < 0.5) {
        return 1.0;
    }
    // A figure's shade is filtered over a fixed width (lane xlight62): a shadow edge that crosses
    // a face or a helmet fades over it instead of cutting it in the map's texels.
    x_soft_min = X_FIGURE_SOFT;
    let lit = sun_visibility(frame.light_vp * vec4<f32>(world + frame.sun_dir.xyz * 0.45, 1.0));
    x_soft_min = 0.0;
    return x_hist_blend(lit, world);
}

// The least width of the sun's filter on a figure, world units (ours, lane xlight62): about half
// a head, so a shadow edge over a face is a gradient, not a block of the map's texels (a texel
// of the wide map is 0.04 units, a quarter of a face).
const X_FIGURE_SOFT: f32 = 0.12;
// The least filter width the next `x_cascade` takes, world units (0: the caster's own width).
var<private> x_soft_min: f32 = 0.0;

// The sun box is 1200 units deep (`gpu::sun_view_projection_snapped`).
const X_SUN_DEPTH: f32 = 1200.0;
// The penumbra's width per unit between the caster and the receiver (ours: a sun about ten
// times its real size, so a tree's crown casts a visibly soft edge and a foot a sharp one).
const X_SUN_SPREAD: f32 = 0.045;
// The widest penumbra and the blocker search's radius, world units.
const X_SUN_SOFTEST: f32 = 0.7;
const X_SUN_SEARCH: f32 = 0.45;

// Point `i` of `n` on the unit disc (Vogel's spiral).
fn x_disc(i: u32, n: u32) -> vec2<f32> {
    let r = sqrt((f32(i) + 0.5) / f32(n));
    let a = f32(i) * 2.39996323;
    return vec2<f32>(cos(a), sin(a)) * r;
}

// The map's depth at `uv`, blended over the four texel centres round it (lane
// shadowflicker82, ours): the blocker search reads it at disc points that glide sub-texel
// as the sun turns, and a plain texel load snapped each read to one texel, so the counts
// below flipped tap by tap and the penumbra width jumped - the ripple on a still camera's
// large shadows. Blended, the read moves continuously with the point.
fn x_blocker_depth(map: texture_depth_2d, uv: vec2<f32>) -> f32 {
    let size = vec2<f32>(textureDimensions(map));
    let top = vec2<i32>(size) - vec2<i32>(1);
    let p = uv * size - vec2<f32>(0.5);
    let base = vec2<i32>(floor(p));
    let f = p - vec2<f32>(base);
    var sum = 0.0;
    for (var k = 0; k < 4; k = k + 1) {
        let o = vec2<i32>(k & 1, k >> 1);
        let q = clamp(base + o, vec2<i32>(0), top);
        let side = select(vec2<f32>(1.0) - f, f, o == vec2<i32>(1));
        sum = sum + textureLoad(map, q, 0) * (side.x * side.y);
    }
    return sum;
}

// How much of the sun reaches (uv, z) in one cascade of half width `half`: the mean depth of the
// blockers round the point says how wide the penumbra is (a contact edge stays sharp).
fn x_cascade(map: texture_depth_2d, uv: vec2<f32>, z: f32, half: f32) -> f32 {
    let size = vec2<f32>(textureDimensions(map));
    let texel = 1.0 / size.x;
    let search = max(X_SUN_SEARCH / (2.0 * half), texel * 2.0);
    var depth = 0.0;
    var found = 0.0;
    for (var i = 0u; i < 8u; i = i + 1u) {
        let d = x_blocker_depth(map, uv + x_disc(i, 8u) * search);
        // Soft blocker weight (lane shadowflicker82): a tap at the compare threshold fades
        // in instead of flipping the count, so the width below is continuous in the sun's
        // turn. The fade spans the bias, the depth range a grazing texel already straddles.
        let w = smoothstep(0.0, SHADOW_BIAS * 4.0, (z - SHADOW_BIAS) - d);
        depth = depth + d * w;
        found = found + w;
    }
    // No blocker round the point: only the point's own texels can still shade it, and a lit
    // pixel (most of them) is done here. A figure's (`x_soft_min`) always takes the filter.
    // The single-tap answer is kept for the blend below (lane shadowflicker82 follow-up):
    // flipping between it and the filter at a hard threshold stepped the shade as the
    // sun glided across the boundary.
    let single = textureSampleCompareLevel(map, shadow_sampler, uv, z - SHADOW_BIAS);
    if (found < 0.01 && x_soft_min <= 0.0) {
        return single;
    }
    let gap = max(z - depth / max(found, 1e-4), 0.0) * X_SUN_DEPTH * min(found, 1.0);
    // The lighting lab's softness multiplier (`xframe.screen.z`, 1 = as shipped).
    let soft = xframe.screen.z;
    let width = max(
        max(min(gap * X_SUN_SPREAD * soft, X_SUN_SOFTEST * soft) / (2.0 * half), texel * 1.2),
        x_soft_min / (2.0 * half),
    );
    // 24 taps (lane shadowflicker82): a tap flipping as the map's texels turn under the
    // gliding sun stepped the shade by a twelfth of the shadow's contrast at 12 taps; at
    // 24 the step halves. (A soft depth compare was tried here and measured worse: the
    // bilinear depth itself steps when a caster texel flips coverage.)
    var lit = 0.0;
    for (var i = 0u; i < 24u; i = i + 1u) {
        lit = lit + textureSampleCompareLevel(map, shadow_sampler, uv + x_disc(i, 24u) * width, z - SHADOW_BIAS);
    }
    // Blend the single tap in as the blocker weight fades (above), so no threshold flips.
    let k = smoothstep(0.01, 0.2, found);
    return mix(single, lit / 24.0, k);
}

// The sun (or the moon) through the cascades: the near one round the focus, blending into the
// wide one at its rim.
fn x_sun_lit(light_pos: vec4<f32>) -> f32 {
    let near_pos = xframe.near_from_far * light_pos;
    let nn = near_pos.xyz / near_pos.w;
    let rim = max(abs(nn.x), abs(nn.y));
    let near_share = 1.0 - smoothstep(0.82, 0.95, rim);
    var lit = 0.0;
    if (near_share > 0.0) {
        var near = 1.0;
        if (nn.z < 1.0 && nn.z > 0.0) {
            let uv = vec2<f32>(nn.x * 0.5 + 0.5, 0.5 - nn.y * 0.5);
            near = x_cascade(x_near_map, uv, nn.z, xframe.flags.z);
        }
        lit = near * near_share;
    }
    if (near_share < 1.0) {
        var far = 1.0;
        // Extreme's own wide cascade (lane shadowflicker82 follow-up) when it drew: the
        // continuous sun's map, sampled under its own box. `xframe.screen.w` is its word.
        if (xframe.screen.w > 0.5) {
            let fp = xframe.far_from_far * light_pos;
            let fn2 = fp.xyz / fp.w;
            let fuv = vec2<f32>(fn2.x * 0.5 + 0.5, 0.5 - fn2.y * 0.5);
            if (fuv.x > 0.0 && fuv.x < 1.0 && fuv.y > 0.0 && fuv.y < 1.0 && fn2.z < 1.0) {
                far = x_cascade(x_far_map, fuv, fn2.z, xframe.flags.w);
            }
        } else {
            let ndc = light_pos.xyz / light_pos.w;
            let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
            if (uv.x > 0.0 && uv.x < 1.0 && uv.y > 0.0 && uv.y < 1.0 && ndc.z < 1.0) {
                far = x_cascade(shadow_map, uv, ndc.z, xframe.flags.w);
            }
        }
        lit = lit + far * (1.0 - near_share);
    }
    return lit;
}

// The accumulated sun visibility at a fragment (lane shadowflicker82 follow-up): the
// screen pass samples the cascades at each texel's world point and accumulates the
// reading over frames (reprojected, depth-gated, clamped to this frame's neighbourhood
// so a moved caster cannot ghost past a quarter of its shade range). Blending toward it
// - 85 % where the history is valid - averages out the texel-coverage flips that step
// the shade as the gliding sun turns the maps under a still receiver. Off at a pinned
// clock (the accumulation's valid word stays 0), so captures keep the cascade result.
fn x_sun_hist_at(clip: vec2<f32>, world: vec3<f32>) -> vec2<f32> {
    // Bilinear over the four texels round the fragment (lane shadowflicker82 follow-up),
    // depth-gated like `x_screen_at`: the screen depth leaves out holed materials, so a
    // leaf fragment's texel holds the surface behind it and blending that visibility
    // onto leaves changed their self-shading wholesale (measured: 15 % of pixels).
    // Foliage receivers are stabilised in `x_object_shadow` instead (a minimum filter
    // width), where the accumulation cannot reach.
    let g = clip * xframe.screen.xy * vec2<f32>(960.0, 540.0) - vec2<f32>(0.5);
    let base = vec2<i32>(floor(g));
    let f = g - vec2<f32>(base);
    let z = dot(world - frame.eye.xyz, frame.cam_forward.xyz);
    var sum = vec2<f32>(0.0);
    var total = 0.0;
    for (var k = 0; k < 4; k = k + 1) {
        let o = vec2<i32>(k & 1, k >> 1);
        let q = clamp(base + o, vec2<i32>(0), vec2<i32>(959, 539));
        let t = x_sun_hist[q.y * 960 + q.x].xy;
        let texel_depth = x_screen[q.y * 960 + q.x].y;
        let side = select(vec2<f32>(1.0) - f, f, o == vec2<i32>(1));
        let w = (side.x * side.y) * clamp(1.0 - abs(texel_depth - z) / (0.4 + 0.012 * z), 0.0, 1.0);
        sum = sum + t * w;
        total = total + w;
    }
    if (total < 1e-4) {
        return vec2<f32>(0.0);
    }
    return sum / total;
}

fn x_hist_blend(lit: f32, world: vec3<f32>) -> f32 {
    if (xframe.flags.y < 0.5) {
        return lit;
    }
    let c = frame.view_proj * vec4<f32>(world, 1.0);
    let clip = (c.xy / c.w * 0.5 + 0.5) / xframe.screen.xy;
    let h = x_sun_hist_at(clip, world);
    return mix(lit, h.x, h.y * 0.85);
}

fn x_ground_cover(light_pos: vec4<f32>, clip: vec2<f32>, world: vec3<f32>) -> f32 {
    let cover = ground_shadow_cover(light_pos);
    if (xframe.flags.y < 0.5) {
        return cover;
    }
    let h = x_sun_hist_at(clip, world);
    return mix(cover, 1.0 - h.x, h.y * 0.85);
}

fn sun_visibility(light_pos: vec4<f32>) -> f32 {
    if (xframe.flags.y < 0.5) {
        return sun_visibility_base(light_pos);
    }
    if (frame.sun_dir.w < 0.5) {
        return 1.0;
    }
    return 1.0 - clamp((1.0 - x_sun_lit(light_pos)) * frame.terrain2.z * SHADOW_GAIN, 0.0, 1.0);
}

fn ground_shadow_cover(light_pos: vec4<f32>) -> f32 {
    if (xframe.flags.y < 0.5) {
        return ground_shadow_cover_base(light_pos);
    }
    if (frame.sun_dir.w < 0.5) {
        return 0.0;
    }
    return 1.0 - x_sun_lit(light_pos);
}

// The share of a fire's light that reaches `world` past what its cube map holds.
fn x_point_shadow(light: XLight, world: vec3<f32>, n: vec3<f32>) -> f32 {
    if (light.shadow.x < 0.0) {
        return 1.0;
    }
    let near = xframe.point.x;
    let tangent = xframe.point.y;
    let d = world + n * 0.04 - light.pos.xyz;
    let a = abs(d);
    var face = 0u;
    var right = vec3<f32>(0.0, 0.0, -1.0);
    var up = vec3<f32>(0.0, 1.0, 0.0);
    var forward = vec3<f32>(1.0, 0.0, 0.0);
    if (a.x >= a.y && a.x >= a.z) {
        if (d.x < 0.0) {
            face = 1u;
            right = vec3<f32>(0.0, 0.0, 1.0);
            forward = vec3<f32>(-1.0, 0.0, 0.0);
        }
    } else if (a.y >= a.z) {
        right = vec3<f32>(1.0, 0.0, 0.0);
        if (d.y >= 0.0) {
            face = 2u;
            up = vec3<f32>(0.0, 0.0, -1.0);
            forward = vec3<f32>(0.0, 1.0, 0.0);
        } else {
            face = 3u;
            up = vec3<f32>(0.0, 0.0, 1.0);
            forward = vec3<f32>(0.0, -1.0, 0.0);
        }
    } else {
        if (d.z >= 0.0) {
            face = 4u;
            right = vec3<f32>(1.0, 0.0, 0.0);
            forward = vec3<f32>(0.0, 0.0, 1.0);
        } else {
            face = 5u;
            right = vec3<f32>(-1.0, 0.0, 0.0);
            forward = vec3<f32>(0.0, 0.0, -1.0);
        }
    }
    let z = dot(d, forward);
    let far = light.shadow.y;
    if (z <= near || z >= far) {
        return 1.0;
    }
    let ndc = vec2<f32>(dot(d, right), dot(d, up)) / (z * tangent);
    let centre = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    let biased = max(z - (0.03 + 0.012 * z), near);
    let depth = far / (far - near) * (1.0 - near / biased);
    // The flame's own size softens the edge, and more the farther the receiver stands.
    let radius = (0.025 + 0.018 * z) / (2.0 * z * tangent);
    let rows = xframe.point.z;
    let edge = 1.0 / xframe.point.w;
    var lit = 0.0;
    for (var i = 0u; i < 12u; i = i + 1u) {
        let p = clamp(centre + x_disc(i, 12u) * radius, vec2<f32>(edge), vec2<f32>(1.0 - edge));
        let uv = (vec2<f32>(f32(face), light.shadow.x) + p) / vec2<f32>(6.0, rows);
        lit = lit + textureSampleCompareLevel(x_point_atlas, shadow_sampler, uv, depth);
    }
    return lit / 12.0;
}

// A warm light (red above blue: fires, lanterns) leaned towards a flame's deep orange at the
// HDR chain's warmth (`xframe.win.w`), its luminance kept; cool and violet lights unchanged.
fn x_warm(c: vec3<f32>) -> vec3<f32> {
    if (xframe.win.w <= 0.0 || xframe.hdr.x < 0.5) {
        return c;
    }
    let warm = smoothstep(0.0, 0.35, (c.r - c.b) / max(c.r, 1e-4));
    let l = dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
    // A flame's orange (ours, about 1600 K, a wood fire's or an oil lamp's), of luminance 1.
    // Redder than the light's hue alone needs: on green grass (albedo about 0.10, 0.16, 0.04)
    // the product of 1900 K light read yellow-olive; this keeps it orange (hue about 35 deg).
    let flame = vec3<f32>(1.0, 0.38, 0.08) / 0.4902;
    return mix(c, flame * l, warm * xframe.win.w);
}

// One light on the point, with what its cube map lets through. The same three shapes the lower
// levels draw: the step light's disc, the ground's and the objects' natural falloff.
fn x_one(l: XLight, world: vec3<f32>, n: vec3<f32>, ground: bool) -> vec3<f32> {
    let reach = l.pos.w * frame.exposure.z;
    let d = l.pos.xyz - world;
    if (dot(d, d) >= reach * reach) {
        return vec3<f32>(0.0);
    }
    let dist = length(d);
    let dir = d / max(dist, 0.001);
    let ndl = max(dot(n, dir), 0.0);
    if ((l.colour.a >= 2.0) && (l.colour.a <= 2.6)) {
        let inside = 1.0 - smoothstep(0.9, 1.0, dist / reach);
        return l.colour.rgb * (inside * select(ndl * 0.75 + 0.25, 1.0, ground));
    }
    // The warm lights lean to a flame's deep orange in the HDR chain (RENDER-01-R38-xgi38-1).
    let col = x_warm(l.colour.rgb);
    var term: vec3<f32>;
    let fall = natural_falloff(dist, reach);
    if (ground) {
        term = col * fall * ndl;
    } else {
        let wrapped = clamp(ndl + 0.5, 0.0, 1.0);
        let back = vec3<f32>(dir.x, -dir.y, dir.z);
        let bounce = max(dot(n, back), 0.0) * 0.5 * (max(dir.y, 0.0) + 0.12);
        term = col * fall * frame.exposure.w * (wrapped + bounce);
    }
    // The HDR chain's gain: the lights are scene-referred, brighter than white near their
    // source, and the tone curve rolls them off (RENDER-01-R38-xgi38-1).
    let gain = select(1.0, select(xframe.win.z, xframe.hdr.y, ground), xframe.hdr.x > 0.5);
    // The lit-ground bounce (RENDER-01-R38-xgi38-2): the pool a light lays on the ground under
    // it lights what faces it - walls, figures, undersides - as a disc emitter of the ground's
    // mean albedo. The ground itself takes none from its own pool.
    var indirect = vec3<f32>(0.0);
    if (!ground && xframe.gi.x > 0.5 && xframe.gi.y > 0.0 && l.shadow.w > 0.5) {
        let h = max(l.pos.y - l.shadow.z, 0.3);
        let pool = vec3<f32>(l.pos.x, l.shadow.z, l.pos.z);
        let to_pool = pool - world;
        let dp = max(length(to_pool), 0.05);
        let up = to_pool / dp;
        let facing = clamp(dot(n, up) * 0.75 + 0.25, 0.0, 1.0);
        let above = clamp(-up.y, 0.0, 1.0);
        let radius = 0.45 * reach;
        let form = radius * radius / (dp * dp + radius * radius);
        indirect = col * natural_falloff(h, reach) * X_GROUND_ALBEDO * form * facing * above * xframe.gi.y;
    }
    if (max(term.r, max(term.g, term.b)) < 0.002) {
        return (term + indirect) * gain;
    }
    let lit = x_point_shadow(l, world, n);
    // The highlight (Blinn-Phong; RENDER-01-R38-xgi38-1): on the lit side, as shadowed.
    if (xframe.hdr.w > 0.0 && ndl > 0.0) {
        let v = normalize(frame.eye.xyz - world);
        let half_v = normalize(dir + v);
        let s = pow(max(dot(n, half_v), 0.0), 36.0) * ndl * fall * xframe.hdr.w;
        x_spec = x_spec + col * (s * lit * gain);
    }
    return (term * lit + indirect) * gain;
}

// The ground's mean albedo the lit-ground bounce takes (ours: grass, earth and cobbles of the
// shipped ground textures are 0.2 - 0.4 linear).
const X_GROUND_ALBEDO: f32 = 0.3;

fn effect_light_on(world: vec3<f32>, n: vec3<f32>, ground: bool) -> vec3<f32> {
    x_spec = vec3<f32>(0.0);
    if (xframe.flags.x < 0.5 || frame.sky_layer.z < 0.5) {
        return effect_light_on_base(world, n, ground);
    }
    var sum = vec3<f32>(0.0);
    // The moving lights.
    let moving = u32(xframe.grid.z);
    for (var i = 0u; i < moving; i = i + 1u) {
        sum = sum + x_one(x_lights[i], world, n, ground);
    }
    // The standing lights of the square between the four lattice points round the pixel, each
    // with the share of the corners that list it.
    let side = i32(xframe.grid.y);
    let g = world.xz * xframe.grid.x - vec2<f32>(0.5);
    let base = floor(g);
    let f = g - base;
    let c = clamp(vec2<i32>(base) + vec2<i32>(1), vec2<i32>(0), vec2<i32>(side - 1));
    let index = c.y * side + c.x;
    let corner = vec4<f32>((1.0 - f.x) * (1.0 - f.y), f.x * (1.0 - f.y), (1.0 - f.x) * f.y, f.x * f.y);
    for (var k = 0; k < 32; k = k + 1) {
        let e = x_cells[index][k];
        if (e == 0xffffffffu) {
            break;
        }
        let listed = vec4<f32>((vec4<u32>(e >> 16u) & vec4<u32>(1u, 2u, 4u, 8u)) != vec4<u32>(0u));
        let share = dot(listed, corner);
        if (share <= 0.0) {
            continue;
        }
        sum = sum + x_one(x_lights[64u + (e & 0xffffu)], world, n, ground) * share;
    }
    // The ground's lights saturate at 1 a channel (phase 1); the HDR chain lets them climb to
    // its ceiling, so a pool under a fire is brighter than white and the curve rolls it off.
    if (xframe.hdr.x < 0.5) {
        return select(sum, min(sum, vec3<f32>(1.0)), ground);
    }
    // In the HDR chain the ceiling scales the whole colour (RENDER-01-R38-xgi38-1): a channel
    // clipped on its own turned an orange pool yellow (red held, green still rising).
    let top = max(sum.r, max(sum.g, sum.b));
    return select(sum, sum * min(1.0, xframe.hdr.z / max(top, 1e-5)), ground);
}
"#;

/// The world shaders' lines the Extreme module rewrites: what stands there, and what
/// replaces it. A line that is not in a shader is left alone (the other shader's).
pub(crate) const REWRITTEN: [(&str, &str); 6] = [
    // Figures receive the sun's shadow; the contact shadow (RENDER-01-R38-xgi38-3) on top.
    (
        "let shadowed = select(sun_visibility(in.light_pos), 1.0, in.figure > 0.5);",
        "let x_seen = x_screen_at(in.clip.xy, in.world);\n    let shadowed = x_object_shadow(in.light_pos, in.world, in.figure, select(1.0, 0.0, material.alpha_cut <= 0.0 && material.swing.w <= 0.5)) * select(x_contact, 1.0, in.figure > 0.5);",
    ),
    // The ambient term under the Extreme occlusion (the minimal one is not read).
    (
        "ambient = ambient * mix(1.0, ambient_occlusion(in.clip.xy), frame.post.w);\n    }",
        "}\n    ambient = ambient * x_seen.a;",
    ),
    // The lamps' light is held back in the creases too, one bounce is added, and the lights'
    // highlight (RENDER-01-R38-xgi38-1).
    (
        "lit = lit + c.rgb * lit_decode(effect_light(in.world, n));",
        "lit = lit + c.rgb * lit_decode(effect_light(in.world, n)) * (0.5 + 0.5 * x_seen.a);\n    lit = lit + x_spec * (0.5 + 0.5 * x_seen.a);\n    lit = lit + c.rgb * x_seen.rgb;",
    ),
    // The lit windows (RENDER-01-R38-xgi38-5).
    (
        "lit = lit + glow;",
        "lit = lit + glow;\n    lit = lit + x_window(material.normal.y, in.uv, tex.rgb, in.world);",
    ),
    // The ground: contact shadows under what stands on it, the bounce and the highlight.
    (
        "var ground = colour * factor + colour * point;",
        "let x_ground_spec = x_spec;\n    let x_seen = x_screen_at(in.clip.xy, in.world);\n    var ground = colour * factor * mix(1.0, x_seen.a, 0.85) + colour * point * (0.4 + 0.6 * x_seen.a) + colour * x_seen.rgb + x_ground_spec * 0.5;",
    ),
    // The ground's sun shadow takes the contact shadow too.
    (
        "let shade = clamp(ground_shadow_cover(in.light_pos) * frame.reflection.z",
        "let shade = clamp(max(x_ground_cover(in.light_pos, in.clip.xy, in.world), x_ground_contact(in.clip.xy, in.world)) * frame.reflection.z",
    ),
];

/// The three base functions the Extreme module replaces.
const REPLACED: [&str; 3] = ["sun_visibility", "ground_shadow_cover", "effect_light_on"];

/// A world shader's Extreme text: the base functions renamed and [`XLIGHT_WGSL`] appended.
pub fn extreme_source(base: &str) -> String {
    let mut out = base.replace("\r\n", "\n");
    for name in REPLACED {
        out = out.replacen(&format!("fn {name}("), &format!("fn {name}_base("), 1);
    }
    for (line, with) in REWRITTEN {
        out = out.replacen(line, with, 1);
    }
    out.push_str(XLIGHT_WGSL);
    out
}

/// The terrain's depth-only vertex stage for a light's faces: the placement seen through
/// `frame.light_vp`, as the objects' `vs_shadow` does.
pub const TERRAIN_DEPTH_WGSL: &str = r#"
@vertex
fn vs_terrain_depth(@location(0) position: vec3<f32>, inst: Instance) -> @builtin(position) vec4<f32> {
    return frame.light_vp * (model_of(inst) * vec4<f32>(position, 1.0));
}
"#;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    fn light(x: f32, z: f32, reach: f32) -> GpuLight {
        GpuLight {
            pos: [x, 2.0, z, reach],
            colour: [1.0, 0.8, 0.5, 1.0],
            shadow: [-1.0, 0.0, 0.0, 0.0],
        }
    }

    /// A town of 200 lanterns: no cell lists more than eight, and each lantern is listed where
    /// it stands. The cost of a pixel does not grow with the town.
    #[test]
    fn a_cell_lists_the_strongest_eight_and_every_light_where_it_stands() {
        let lights: Vec<GpuLight> = (0..200)
            .map(|i| {
                light(
                    10.0 + (i % 20) as f32 * 6.0,
                    10.0 + (i / 20) as f32 * 6.0,
                    7.0,
                )
            })
            .collect();
        let mut grid = FixedGrid::new(400.0);
        let built = grid.update(&lights, 1.45);
        assert_eq!(grid.len(), 200);
        for (l, place) in lights.iter().zip(&built.places) {
            let here = grid.at(l.pos[0], l.pos[2]);
            assert!(here.len() <= PER_CELL);
            assert!(here.contains(&(place.unwrap() as u32)), "{:?}", l.pos);
        }
        assert!(grid.at(390.0, 390.0).is_empty());
        // Nothing changed: nothing is rebuilt.
        assert!(grid.update(&lights, 1.45).cells.is_empty());
    }

    /// fxpos36 (the owner's "light effects displaced" report): a light placed at a known map
    /// cell is read back, by the lookup the shader mirrors, at that cell and not at a
    /// neighbour a few cells away, and its volume keeps the same position. The lookups use the
    /// renderer's `x`/`z` plane, the cell's centre at `cell * CELL_SIZE` (`SetEffect`'s map
    /// target, `cell_frame`), with no half-cell shift and no flipped axis.
    #[test]
    fn a_light_at_a_cell_lights_that_cell_and_its_volume_starts_there() {
        let size = crate::std_camera::CELL_SIZE;
        for (cx, cy) in [(62.0_f32, 251.0_f32), (187.0, 295.0), (470.0, 340.0)] {
            let at = (cx * size, cy * size);
            let mut grid = FixedGrid::new(1024.0 * size);
            grid.update(&[light(at.0, at.1, 7.0)], 1.45);
            let here: f32 = grid.shares(at.0, at.1).iter().map(|s| s.1).sum();
            assert!((here - 1.0).abs() < 1e-3, "cell {cx},{cy}: {here}");
            for (dx, dy) in [(20.0, 0.0), (-20.0, 0.0), (0.0, 20.0), (0.0, -20.0)] {
                let far: f32 = grid
                    .shares(at.0 + dx * size, at.1 + dy * size)
                    .iter()
                    .map(|s| s.1)
                    .sum();
                assert!(far < 1e-3, "cell {cx},{cy} + {dx},{dy}: {far}");
            }
            assert_eq!(grid.at(at.0, at.1).len(), 1);
            let mut air = crate::xvolume::Volume::default();
            air.take_lights(
                &[crate::xvolume::AirLight {
                    pos: [at.0, 2.0, at.1],
                    radius: 6.0,
                    colour: [1.0, 1.0, 1.0],
                    stretch: 1.0,
                }],
                crate::math::Vec3::new(at.0, 0.0, at.1),
            );
            assert_eq!(air.lights[0][0][..3], [at.0, 2.0, at.1]);
        }
    }

    /// Where a world point stands inside its near-map texel, per axis (0..1).
    fn near_phase(m: &crate::math::Mat4, p: Vec3, side: f32) -> [f32; 2] {
        let q = m.transform_point4(p);
        let at = |v: f32| ((v / q[3]) * 0.5 * side).rem_euclid(1.0);
        [at(q[0]), at(q[1])]
    }

    /// The near box as `extreme_frame` builds it for a focus walking `x` across a
    /// `SHADOW_ANCHOR` border, and the largest move of a fixed world point inside its texel
    /// between two frames (in texels): `held` uses the held anchor, else a fresh one per frame.
    fn largest_texel_move(held: bool) -> f32 {
        let sun = Vec3::new(0.5, 0.7, 0.3).normalize_or(Vec3::Y);
        let half = near_half_width(45.0);
        let side = 2048.0;
        let texel = 2.0 * half / side;
        let snap = (NEAR_SNAP / texel).floor().max(1.0) * texel * 1.000_1;
        let point = Vec3::new(130.0, 20.0, 305.0);
        let mut anchor = None;
        let mut last: Option<[f32; 2]> = None;
        let mut largest = 0.0f32;
        for step in 0..=64 {
            let focus = Vec3::new(120.0 + step as f32 * 0.25, 20.0, 300.0);
            let m = if held {
                let (m, a) = crate::gpu::sun_view_projection_held(
                    sun,
                    focus,
                    half,
                    snap,
                    anchor,
                    crate::gpu::SHADOW_ANCHOR,
                );
                anchor = Some(a);
                m
            } else {
                crate::gpu::sun_view_projection_snapped(sun, focus, half, snap)
            };
            let now = near_phase(&m, point, side);
            if let Some(before) = last {
                for (a, b) in before.iter().zip(now) {
                    let d = (a - b).abs();
                    largest = largest.max(d.min(1.0 - d));
                }
            }
            last = Some(now);
        }
        largest
    }

    /// Lane xlight62 (the owner's "shadows flicker and slightly glitch"): a fresh anchor at each
    /// `SHADOW_ANCHOR` cell moved the near map's texel grid under the world by a fraction of a
    /// texel when the focus crossed a cell border - every near shadow edge jumped. The held anchor
    /// keeps the grid where it was: a world point stays at the same place in its texel.
    #[test]
    fn the_near_grid_does_not_move_when_the_focus_crosses_an_anchor_cell() {
        let fresh = largest_texel_move(false);
        let held = largest_texel_move(true);
        assert!(fresh > 0.02, "the fresh anchor's jump: {fresh}");
        assert!(held < 2e-3, "the held anchor's largest move: {held} texel");
    }

    /// Lane shadowflicker82 (the owner's "shadows gradually updating and rippling" on a still
    /// camera): the near cascade takes the frame's continuous sun, not the held one. At the
    /// game's pace (about 0.25 degrees a second) and 60 fps the held sun's 0.01-degree steps
    /// land every two or three frames as one jump of a sixth of a near texel at a point a
    /// farmhouse's shadow spans, and stand still between - the crawl. The continuous sun
    /// drifts the same distance in equal small steps. The wide box keeps the held sun: its
    /// kept map is what the hold saves, and High's pictures stand.
    #[test]
    fn the_near_sun_glides_where_the_held_sun_steps() {
        fn jumps(held_sun: bool) -> (f32, f32) {
            let sun0 = Vec3::new(0.55, 0.62, 0.35).normalize_or(Vec3::Y);
            let half = near_half_width(45.0);
            let side = 2048.0;
            let texel = 2.0 * half / side;
            let snap = (NEAR_SNAP / texel).floor().max(1.0) * texel * 1.000_1;
            let focus = Vec3::new(300.0, 20.0, 400.0);
            let point = Vec3::new(308.0, 24.0, 404.0);
            let per_frame = (0.25f32 / 60.0).to_radians();
            let turn = |a: f32| {
                let (s, c) = a.sin_cos();
                Vec3::new(sun0.x * c + sun0.z * s, sun0.y, -sun0.x * s + sun0.z * c)
                    .normalize_or(Vec3::Y)
            };
            // Both suns from the anchor the held one had, its 64-unit cell's middle: since
            // RENDER-01-100 a fresh anchor stands by the focus, which alone calms the step.
            let mut anchor = Some(Vec3::new(288.0, 32.0, 416.0));
            let mut held = None;
            let mut last: Option<[f32; 2]> = None;
            let (mut largest, mut still, mut frames) = (0.0f32, 0u32, 0u32);
            for k in 0..600 {
                let live = turn(per_frame * k as f32);
                let sun = if held_sun {
                    *held.insert(crate::gpu::held_shadow_sun(held, live))
                } else {
                    live.to_array()
                };
                let sun = Vec3::from_array(sun);
                let (m, a) = crate::gpu::sun_view_projection_held(
                    sun,
                    focus,
                    half,
                    snap,
                    anchor,
                    crate::gpu::SHADOW_ANCHOR,
                );
                anchor = Some(a);
                let now = near_phase(&m, point, side);
                if let Some(before) = last {
                    frames += 1;
                    let mut moved = false;
                    for (x, y) in before.iter().zip(now) {
                        let d = (x - y).abs();
                        let d = d.min(1.0 - d);
                        largest = largest.max(d);
                        moved |= d > 1e-4;
                    }
                    if !moved {
                        still += 1;
                    }
                }
                last = Some(now);
            }
            (largest, still as f32 / frames.max(1) as f32)
        }
        let (held_jump, held_still) = jumps(true);
        let (live_jump, live_still) = jumps(false);
        println!("held sun: jump {held_jump:.3} texel, still {held_still:.2} of frames");
        println!("live sun: jump {live_jump:.3} texel, still {live_still:.2} of frames");
        assert!(held_jump > 0.14, "the held jump: {held_jump}");
        assert!(
            held_still > 0.45,
            "the held sun stands between steps: {held_still}"
        );
        assert!(live_jump < 0.11, "the live drift per frame: {live_jump}");
        assert!(live_still < 0.1, "the live sun never stands: {live_still}");
    }

    /// Lane shadowflicker82 follow-up: Extreme's own wide cascade takes the continuous sun
    /// with the anchor held to the near reach, so at play distance - where most shadowed
    /// pixels (farmhouses included) lie beyond the near box - the wide texel grid glides
    /// instead of stepping by the held sun's 0.01 degrees. Same simulation as the near
    /// glide, at the wide box's radius and a point 70 m from the anchor.
    #[test]
    fn the_wide_sun_glides_where_the_held_sun_steps() {
        fn jumps(held_sun: bool) -> (f32, f32) {
            let sun0 = Vec3::new(0.55, 0.62, 0.35).normalize_or(Vec3::Y);
            let half = 80.0;
            let side = 4096.0;
            let focus = Vec3::new(300.0, 20.0, 400.0);
            let point = Vec3::new(365.0, 26.0, 435.0);
            let per_frame = (0.25f32 / 60.0).to_radians();
            let turn = |a: f32| {
                let (s, c) = a.sin_cos();
                Vec3::new(sun0.x * c + sun0.z * s, sun0.y, -sun0.x * s + sun0.z * c)
                    .normalize_or(Vec3::Y)
            };
            let mut anchor = None;
            let mut held = None;
            let mut last: Option<[f32; 2]> = None;
            let (mut largest, mut still, mut frames) = (0.0f32, 0u32, 0u32);
            for k in 0..600 {
                let live = turn(per_frame * k as f32);
                let sun = if held_sun {
                    *held.insert(crate::gpu::held_shadow_sun(held, live))
                } else {
                    live.to_array()
                };
                let sun = Vec3::from_array(sun);
                let (m, a) = crate::gpu::sun_view_projection_held(
                    sun,
                    focus,
                    half,
                    crate::gpu::SHADOW_SNAP,
                    anchor,
                    16.0,
                );
                anchor = Some(a);
                let now = near_phase(&m, point, side);
                if let Some(before) = last {
                    frames += 1;
                    let mut moved = false;
                    for (x, y) in before.iter().zip(now) {
                        let d = (x - y).abs();
                        let d = d.min(1.0 - d);
                        largest = largest.max(d);
                        moved |= d > 1e-4;
                    }
                    if !moved {
                        still += 1;
                    }
                }
                last = Some(now);
            }
            (largest, still as f32 / frames.max(1) as f32)
        }
        let (held_jump, held_still) = jumps(true);
        let (live_jump, live_still) = jumps(false);
        println!("wide held sun: jump {held_jump:.3} texel, still {held_still:.2}");
        println!("wide live sun: jump {live_jump:.3} texel, still {live_still:.2}");
        assert!(held_jump > 0.25, "the held wide jump: {held_jump}");
        assert!(
            held_jump > 2.0 * live_jump,
            "the held jump dwarfs the live drift: {held_jump} vs {live_jump}"
        );
        assert!(live_jump < 0.2, "the live wide drift: {live_jump}");
        assert!(
            live_still < 0.1,
            "the live wide sun never stands: {live_still}"
        );
    }

    /// Lane shadowflicker82: the penumbra's blocker search reads blended depths with soft
    /// weights (no integer tap can flip the width), and the near cascade's shadow pass
    /// discards cut-outs by the drawn outline. Both are Extreme text only; the base
    /// shaders' own shadow entries keep their shape.
    #[test]
    fn the_cascade_blockers_and_the_near_outline_are_continuous() {
        let extreme = extreme_source(&crate::shaders::object_source());
        assert!(
            extreme.contains("fn x_blocker_depth"),
            "blended blocker reads"
        );
        assert!(
            extreme.contains("smoothstep(0.0, SHADOW_BIAS * 4.0"),
            "soft blocker weights"
        );
        assert!(
            extreme.contains("shadow_outline > 0.5"),
            "the outline shadow branch"
        );
        assert!(
            extreme.contains("mix(single, lit / 24.0, k)"),
            "the early-out blend"
        );
        assert!(extreme.contains("x_far_map"), "Extreme's own wide cascade");
        assert!(extreme.contains("far_from_far"), "the wide cascade's box");
        let base = crate::shaders::object_source();
        assert!(
            !base.contains("x_blocker_depth"),
            "no cascade below Extreme"
        );
        assert!(
            base.contains("override shadow_outline: f32 = 0.0;"),
            "the outline word"
        );
    }

    /// RENDER-01-100: a fresh anchor stands just over the focus, among the casters, it stays while
    /// the focus is within the reach, and a new one follows the focus.
    ///
    /// Retired 2026-12-24: `the_held_box_starts_as_the_stateless_one_and_keeps_its_anchor` asked
    /// for the first anchor in the middle of the focus's 64-unit cell (RENDER-01-98's rule, ours).
    /// That middle can lie 55 units away, and the texel grid slid under every leaf by that
    /// distance times the sun's turn. What it said of keeping and following stands below.
    #[test]
    fn a_held_anchor_stands_by_the_focus_and_is_kept() {
        let sun = Vec3::new(-0.3, 0.8, 0.4).normalize_or(Vec3::Y);
        let focus = Vec3::new(500.0, 30.0, 700.0);
        let reach = crate::gpu::SHADOW_ANCHOR;
        let held =
            |at, anchor| crate::gpu::sun_view_projection_held(sun, at, 22.5, 2.0, anchor, reach).1;
        let a = held(focus, None);
        assert_eq!(
            a.to_array(),
            (focus + Vec3::new(0.0, 2.0, 0.0)).to_array(),
            "two units over the focus"
        );
        let kept = held(focus + Vec3::new(20.0, 0.0, -20.0), Some(a));
        assert_eq!(kept.to_array(), a.to_array());
        let far = focus + Vec3::new(90.0, 0.0, 0.0);
        let moved = held(far, Some(a));
        assert!(
            (moved - far).length() < 5.0,
            "the new anchor stands by the focus: {moved:?}"
        );
    }

    /// Overflowing points drop their weakest, and the shares the shader reads stay continuous:
    /// walking across a crowded town in small steps, no light's share jumps.
    #[test]
    fn a_dropped_light_fades_out_instead_of_ending_in_a_seam() {
        let lights: Vec<GpuLight> = (0..120)
            .map(|i| {
                light(
                    20.0 + (i % 12) as f32 * 3.0,
                    20.0 + (i / 12) as f32 * 3.0,
                    8.0,
                )
            })
            .collect();
        let mut grid = FixedGrid::new(120.0);
        grid.update(&lights, 1.45);
        let mut last: std::collections::BTreeMap<u32, f32> = Default::default();
        for step in 0..2000 {
            let x = 14.0 + step as f32 * 0.025;
            let now: std::collections::BTreeMap<u32, f32> =
                grid.shares(x, 37.3).into_iter().collect();
            assert!(now.len() <= PER_SQUARE);
            if step > 0 {
                for id in now.keys().chain(last.keys()) {
                    let a = last.get(id).copied().unwrap_or(0.0);
                    let b = now.get(id).copied().unwrap_or(0.0);
                    assert!((a - b).abs() < 0.02, "light {id} jumps at x {x}: {a} {b}");
                }
            }
            last = now;
        }
    }

    /// RENDER-01-R38-xgi38-*: the lower levels stay byte-identical. Their world shaders read
    /// none of phase 5 (the material's window slot in `normal.y`, the windows, the registry's
    /// rows); only the Extreme text does.
    #[test]
    fn the_lower_levels_read_nothing_of_phase_five() {
        for base in [
            crate::shaders::object_source(),
            crate::shaders::terrain_source(),
        ] {
            for word in [
                "material.normal.y",
                "x_window",
                "x_spec",
                "x_contact",
                "xframe",
            ] {
                assert!(!base.contains(word), "{word} in a base shader");
            }
        }
        let extreme = extreme_source(&crate::shaders::object_source());
        assert!(extreme.contains("x_window(material.normal.y"));
    }

    /// Every line the Extreme module rewrites stands in one of the two world shaders: a
    /// change to those shaders cannot drop a part of Extreme unseen.
    #[test]
    fn every_rewritten_line_is_in_a_world_shader() {
        let sources = [
            crate::shaders::object_source(),
            crate::shaders::terrain_source(),
        ];
        for (line, with) in REWRITTEN {
            let hit = sources
                .iter()
                .position(|s| s.replace("\r\n", "\n").contains(line));
            let i = hit.unwrap_or_else(|| panic!("not found: {line}"));
            let out = extreme_source(&sources[i]);
            assert!(out.contains(with), "{line}");
        }
    }

    #[test]
    fn the_grid_is_rebuilt_only_where_a_light_came_went_or_changed_its_power() {
        let town = vec![light(20.0, 20.0, 7.0), light(200.0, 200.0, 7.0)];
        let mut grid = FixedGrid::new(400.0);
        grid.update(&town, 1.0);
        // A third lantern: only the cells round it.
        let mut more = town.clone();
        more.push(light(100.0, 20.0, 7.0));
        let built = grid.update(&more, 1.0);
        assert!(!built.cells.is_empty() && built.cells.len() < 64);
        assert_eq!(grid.at(100.0, 20.0).len(), 1);
        assert_eq!(grid.at(200.0, 200.0).len(), 1);
        // A flame's flicker rebuilds nothing.
        let mut flicker = more.clone();
        flicker[0].colour = [0.8, 0.6, 0.4, 1.0];
        assert!(grid.update(&flicker, 1.0).cells.is_empty());
        // Gone: it keeps its place for a while, then its cells empty.
        for _ in 0..KEPT_FRAMES {
            assert!(grid.update(&town, 1.0).cells.is_empty());
        }
        assert!(!grid.update(&town, 1.0).cells.is_empty());
        assert!(grid.at(100.0, 20.0).is_empty());
        assert_eq!(grid.len(), 2);
    }

    /// A night town's fires flicker for a minute of frames (the same three sines our flame
    /// uses, RENDER-01-R36-xlight36-3): the grid settles on the first frames and is never
    /// rebuilt again. Flicker changes a light's brightness within half to double, which is
    /// what its cells were ranked with, so it must modulate the light and not the grid.
    #[test]
    fn a_flickering_town_settles_its_grid_once() {
        let town: Vec<GpuLight> = (0..150)
            .map(|i| {
                light(
                    10.0 + (i % 15) as f32 * 6.0,
                    10.0 + (i / 15) as f32 * 6.0,
                    7.0,
                )
            })
            .collect();
        let mut grid = FixedGrid::new(400.0);
        grid.update(&town, 1.45);
        let mut rebuilt = 0usize;
        for frame in 1..600 {
            let now = frame as f32 / 60.0;
            let lights: Vec<GpuLight> = town
                .iter()
                .enumerate()
                .map(|(i, l)| {
                    let f = crate::effects::glow::flicker(i as u32, now);
                    GpuLight {
                        colour: [
                            l.colour[0] * f,
                            l.colour[1] * f,
                            l.colour[2] * f,
                            l.colour[3],
                        ],
                        ..*l
                    }
                })
                .collect();
            rebuilt += grid.update(&lights, 1.45).cells.len();
        }
        assert_eq!(rebuilt, 0, "a flickering flame rebuilt cells");
        assert_eq!(grid.len(), 150);
    }

    #[test]
    fn a_shadow_slot_is_kept_and_close_lights_share_one() {
        let c = |x: f32| Candidate {
            pos: [x, 2.0, 0.0],
            far: 5.0,
        };
        let first = pick_shadow_lights(&[c(0.0), c(0.2), c(10.0), c(20.0)], &[], 2);
        assert_eq!(first[0].map(|s| s.pos[0]), Some(0.0));
        assert_eq!(first[1].map(|s| s.pos[0]), Some(10.0), "0.2 shares slot 0");
        assert_eq!(slot_of(&first, [0.2, 2.0, 0.0]), Some((0, 5.0)));
        assert_eq!(slot_of(&first, [20.0, 2.0, 0.0]), None);
        // The order of the best changes: the held slots stay where they are.
        let held: Vec<_> = first.iter().map(|s| s.map(|s| s.pos)).collect();
        let next = pick_shadow_lights(&[c(20.0), c(10.0), c(0.0)], &held, 2);
        assert_eq!(next[0].map(|s| s.pos[0]), Some(0.0));
        assert_eq!(next[1].map(|s| s.pos[0]), Some(10.0));
    }

    /// The face the shader picks for a direction, its matrix and its uv agree.
    #[test]
    fn a_face_matrix_projects_a_point_the_way_the_shader_reads_it() {
        let pos = [10.0, 3.0, -4.0];
        let far = 8.0;
        for (face, (r, u, f)) in FACES.iter().enumerate() {
            let (r, u, f) = (
                Vec3::from_array(*r),
                Vec3::from_array(*u),
                Vec3::from_array(*f),
            );
            let d = f.scale(3.0) + r.scale(1.2) + u.scale(-0.7);
            let world = Vec3::from_array(pos) + d;
            let m = face_matrix(pos, face, far).0;
            let clip: Vec<f32> = (0..4)
                .map(|row| {
                    m[0][row] * world.x + m[1][row] * world.y + m[2][row] * world.z + m[3][row]
                })
                .collect();
            assert!((clip[3] - 3.0).abs() < 1e-4, "face {face} w {}", clip[3]);
            assert!((clip[0] / clip[3] - 1.2 / (3.0 * FACE_TAN)).abs() < 1e-5);
            assert!((clip[1] / clip[3] - -0.7 / (3.0 * FACE_TAN)).abs() < 1e-5);
            let depth = far / (far - POINT_NEAR) * (1.0 - POINT_NEAR / 3.0);
            assert!((clip[2] / clip[3] - depth).abs() < 1e-5);
            assert_ne!(
                faces_touched(pos, far, world, 0.1) & (1 << face),
                0,
                "face {face} culls its own centre"
            );
        }
        // A sphere below the light touches the down face and not the up face.
        let mask = faces_touched(pos, far, Vec3::new(10.0, 0.0, -4.0), 0.2);
        assert_eq!(mask & (1 << 3), 1 << 3);
        assert_eq!(mask & (1 << 2), 0);
        assert_eq!(faces_touched(pos, far, Vec3::new(30.0, 3.0, -4.0), 0.2), 0);
    }

    #[test]
    fn the_affine_inverse_undoes_a_sun_box() {
        let sun = Vec3::new(0.4, 0.7, 0.2).normalize_or(Vec3::Y);
        let m =
            crate::gpu::sun_view_projection_snapped(sun, Vec3::new(120.0, 20.0, 300.0), 80.0, 8.0);
        let id = (affine_inverse(&m) * m).0;
        for (c, column) in id.iter().enumerate() {
            for (r, v) in column.iter().enumerate() {
                let want = if c == r { 1.0 } else { 0.0 };
                assert!((v - want).abs() < 1e-3, "[{c}][{r}] {v}");
            }
        }
    }

    /// The Extreme shaders compile, and the base shader text of every other level is untouched.
    #[test]
    fn the_extreme_shaders_are_valid_and_keep_the_base_text_apart() {
        for (name, base) in [
            ("object", crate::shaders::object_source()),
            ("terrain", crate::shaders::terrain_source()),
        ] {
            let extreme = extreme_source(&base);
            for replaced in REPLACED {
                assert!(
                    base.contains(&format!("fn {replaced}(")),
                    "{name} lacks {replaced}"
                );
                assert!(extreme.contains(&format!("fn {replaced}_base(")));
            }
            assert!(!base.contains("xframe"), "{name}: the base text is clean");
            let source = if name == "terrain" {
                format!("{extreme}{TERRAIN_DEPTH_WGSL}")
            } else {
                extreme
            };
            let module = naga::front::wgsl::parse_str(&source)
                .unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(&source)));
            naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::all(),
            )
            .validate(&module)
            .unwrap_or_else(|e| panic!("{name}: {e:?}"));
        }
    }
}
