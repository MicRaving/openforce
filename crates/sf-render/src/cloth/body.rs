// SPDX-License-Identifier: GPL-3.0-or-later
//! The wearer's body as the cloth meets it (ours, r68 cloth-r68; `docs/spec/RENDER-10-CLOTH.md`
//! RENDER-10-I).
//!
//! A body capsule runs along one bone (a thigh, a calf, an arm, the pelvis, the chest, a
//! clavicle). Its cross-section is not a circle: the radius is kept per **sector** around the axis
//! ([`SECTORS`]) and per **band** along it ([`BANDS`]), read off the skinned mesh itself - the
//! vertices whose strongest bone is the capsule's bone, at the [`FIT_PERCENTILE`] of their
//! distances from the axis in each cell. A flat chest, a tunic's skirt on the thigh, a broad
//! shoulder all come out of the mesh; nothing is set per figure. Where the model's own cloth
//! lies inside that fit at bind (a cape drawn hugging the back), the cells under it shrink to
//! the cloth less the skin offset, so the cloth never starts inside the body.
//!
//! The cloth shader keeps every free particle outside each capsule's surface plus
//! [`SKIN_OFFSET`]; [`PosedBody`] is the same body posed on the CPU, for the measurement
//! (`tests/cloth_collision.rs`).

use super::{dot, len, lower, sub};
use crate::math::{Mat4, Vec3};
use crate::scene::{Skeleton, SkinVertex, Vertex};

/// Sectors of a capsule's cross-section, sector 0 on the capsule's frame vector.
pub const SECTORS: usize = 8;
/// Bands along a capsule's axis.
pub const BANDS: usize = 3;
/// How far outside the body surface a free particle is held, metres of the model.
pub const SKIN_OFFSET: f32 = 0.012;
/// The share of a cell's vertices inside its radius: the body's outline without the odd spike
/// (a buckle, a pauldron's tip).
pub const FIT_PERCENTILE: f32 = 0.9;
/// A capsule needs this many of its bone's vertices to be measured; fewer, it keeps the
/// bone-length formula.
const MIN_FIT: usize = 12;
/// The smallest radius a cell may shrink to, metres.
const MIN_RADIUS: f32 = 0.02;
/// How far past its ends, as a share of its length, a capsule takes vertices for its end bands.
const END_REACH: f32 = 0.1;
/// A particle pinned at least this hard is the skinned pose's (the shader skips it).
pub const FIRM_PIN: f32 = 0.95;

/// One body capsule as the shader reads it: the bind ends (mesh space, z up) at the bones
/// `bones[0]` and `bones[1]`, the frame vector (bind, perpendicular to the axis: sector 0), and
/// the radii, band-major, metres of the model.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct BodyCapsule {
    pub a: [f32; 4],
    pub b: [f32; 4],
    pub frame: [f32; 4],
    pub bones: [u32; 4],
    pub radii: [f32; SECTORS * BANDS],
}

/// The capsules of a hero-rig body: `(from bone, to bone, the bones whose vertices it wraps,
/// radius over length when too few vertices are found)`. The formula ratios are r41's (the naked
/// hero's thigh, calf and arm radii over their bone lengths); a clavicle has none and is left out
/// without vertices.
const BODY_BONES: &[(&str, &str, &[&str], f32)] = &[
    ("l thigh", "l calf", &["l thigh"], 0.21),
    ("r thigh", "r calf", &["r thigh"], 0.21),
    ("l calf", "l foot", &["l calf"], 0.15),
    ("r calf", "r foot", &["r calf"], 0.15),
    ("l upperarm", "l forearm", &["l upperarm"], 0.17),
    ("r upperarm", "r forearm", &["r upperarm"], 0.17),
    ("l forearm", "l hand", &["l forearm"], 0.14),
    ("r forearm", "r hand", &["r forearm"], 0.14),
    ("pelvis", "spine1", &["pelvis", "spine"], 0.30),
    ("spine1", "neck", &["spine1", "spine2", "spine3"], 0.35),
    ("l clavicle", "l upperarm", &["l clavicle"], 0.0),
    ("r clavicle", "r upperarm", &["r clavicle"], 0.0),
];

/// Whether a bone's name (lower case, underscores as spaces) is `suffix`'s bone.
fn names(name: &str, suffix: &str) -> bool {
    name == suffix || name.ends_with(&format!(" {suffix}"))
}

fn bone_named(skeleton: &Skeleton, suffix: &str) -> Option<usize> {
    skeleton
        .bones
        .iter()
        .position(|b| names(&lower(&b.name), suffix))
}

fn scaled(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn unit(a: [f32; 3]) -> [f32; 3] {
    let l = len(a);
    if l > 1e-9 {
        scaled(a, 1.0 / l)
    } else {
        [0.0, 0.0, 1.0]
    }
}

/// A capsule's axis and frame in one space: the end `a`, the axis `ab`, the frame `u`, `v`.
#[derive(Clone, Copy, Debug)]
struct Frame {
    a: [f32; 3],
    ab: [f32; 3],
    u: [f32; 3],
    v: [f32; 3],
}

/// Where a point lies about a capsule: along the axis (`t`, not clamped), the distance from the
/// clamped axis point, the sector coordinate (`0..SECTORS`) and the unit direction out.
#[derive(Clone, Copy, Debug)]
struct Place {
    t: f32,
    distance: f32,
    sector: f32,
    out: [f32; 3],
}

impl Frame {
    fn place(&self, p: [f32; 3]) -> Place {
        let l2 = dot(self.ab, self.ab).max(1e-12);
        let t = dot(sub(p, self.a), self.ab) / l2;
        let q = add(self.a, scaled(self.ab, t.clamp(0.0, 1.0)));
        let d = sub(p, q);
        let distance = len(d);
        // The sector from the part of `d` across the axis (at the ends `d` may lean along it).
        let (x, y) = (dot(d, self.u), dot(d, self.v));
        let angle = y.atan2(x).rem_euclid(std::f32::consts::TAU);
        let out = if distance > 1e-9 {
            scaled(d, 1.0 / distance)
        } else {
            self.u
        };
        Place {
            t,
            distance,
            sector: angle / std::f32::consts::TAU * SECTORS as f32,
            out,
        }
    }
}

/// The four cells around `(t, sector)` and their bilinear weights (band centres at
/// `(k + 0.5) / BANDS`, sector centres at whole sectors). The shader reads the radii the same way.
fn cells(t: f32, sector: f32) -> [(usize, f32); 4] {
    let fb = (t * BANDS as f32 - 0.5).clamp(0.0, (BANDS - 1) as f32);
    let b0 = (fb.floor() as usize).min(BANDS - 1);
    let b1 = (b0 + 1).min(BANDS - 1);
    let wb = fb - b0 as f32;
    let fs = sector.rem_euclid(SECTORS as f32);
    let s0 = (fs.floor() as usize) % SECTORS;
    let s1 = (s0 + 1) % SECTORS;
    let ws = fs - fs.floor();
    [
        (b0 * SECTORS + s0, (1.0 - wb) * (1.0 - ws)),
        (b0 * SECTORS + s1, (1.0 - wb) * ws),
        (b1 * SECTORS + s0, wb * (1.0 - ws)),
        (b1 * SECTORS + s1, wb * ws),
    ]
}

fn radius_at(radii: &[f32; SECTORS * BANDS], t: f32, sector: f32) -> f32 {
    cells(t, sector)
        .iter()
        .map(|(i, w)| radii.get(*i).copied().unwrap_or(0.0) * w)
        .sum()
}

/// The cell a measured vertex counts in: the nearest band and sector centre.
fn cell_of(t: f32, sector: f32) -> usize {
    let band = ((t * BANDS as f32).floor().max(0.0) as usize).min(BANDS - 1);
    let s = (sector.rem_euclid(SECTORS as f32).round() as usize) % SECTORS;
    band * SECTORS + s
}

/// One part of the model as the fit reads it.
pub(super) struct FitPart<'a> {
    pub range: std::ops::Range<usize>,
    pub skin: Option<&'a [SkinVertex]>,
    pub skeleton: &'a Skeleton,
}

/// The body capsules of a model: `body` is the rig the capsules' bones index, `is_cloth` tells
/// the cloth's vertices (they are not body), `cloth_points` the cloth's particles at bind (the
/// cells under them shrink so they start outside).
pub(super) fn fit(
    body: &Skeleton,
    vertices: &[Vertex],
    parts: &[FitPart<'_>],
    is_cloth: impl Fn(u32) -> bool,
    cloth_points: &[[f32; 3]],
    max: usize,
) -> Vec<BodyCapsule> {
    let world = body.world_reference();
    let at = |bone: usize| -> Option<[f32; 3]> {
        Some(world.get(bone)?.transform_point(Vec3::ZERO).to_array())
    };
    // Each capsule's bones and frame.
    struct Spec {
        bones: [u32; 2],
        frame: Frame,
        ratio: f32,
        found: Vec<Vec<f32>>,
    }
    let mut specs: Vec<(Spec, &[&str])> = Vec::new();
    for (from, to, wraps, ratio) in BODY_BONES {
        let (Some(ia), Some(ib)) = (bone_named(body, from), bone_named(body, to)) else {
            continue;
        };
        let (Some(pa), Some(pb)) = (at(ia), at(ib)) else {
            continue;
        };
        let ab = sub(pb, pa);
        if len(ab) < 0.05 {
            continue;
        }
        let axis = unit(ab);
        let reference = if axis[0].abs() < 0.9 {
            [1.0, 0.0, 0.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        let u = unit(sub(reference, scaled(axis, dot(reference, axis))));
        let v = cross(axis, u);
        specs.push((
            Spec {
                bones: [ia as u32, ib as u32],
                frame: Frame { a: pa, ab, u, v },
                ratio: *ratio,
                found: vec![Vec::new(); SECTORS * BANDS],
            },
            wraps,
        ));
    }
    // Every body vertex counts in the capsule of its strongest bone.
    for part in parts {
        let owner: Vec<Option<usize>> = part
            .skeleton
            .bones
            .iter()
            .map(|b| {
                let name = lower(&b.name);
                specs
                    .iter()
                    .position(|(_, wraps)| wraps.iter().any(|w| names(&name, w)))
            })
            .collect();
        let Some(skin) = part.skin else { continue };
        for (k, v) in part.range.clone().enumerate() {
            if is_cloth(v as u32) {
                continue;
            }
            let (Some(vertex), Some(s)) = (vertices.get(v), skin.get(k)) else {
                continue;
            };
            let strongest = s
                .bone
                .iter()
                .zip(s.weight)
                .filter(|(_, w)| *w > 0.0)
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(b, _)| *b as usize);
            let Some(Some(c)) = strongest.and_then(|b| owner.get(b)) else {
                continue;
            };
            let Some((spec, _)) = specs.get_mut(*c) else {
                continue;
            };
            let place = spec.frame.place(vertex.position);
            if !(-END_REACH..=1.0 + END_REACH).contains(&place.t) {
                continue;
            }
            if let Some(cell) = spec.found.get_mut(cell_of(place.t, place.sector)) {
                cell.push(place.distance);
            }
        }
    }
    let mut out = Vec::new();
    for (spec, _) in specs {
        let total: usize = spec.found.iter().map(Vec::len).sum();
        let length = len(spec.frame.ab);
        let mut radii = if total >= MIN_FIT {
            cell_radii(spec.found, MIN_RADIUS)
        } else if spec.ratio > 0.0 {
            [spec.ratio * length; SECTORS * BANDS]
        } else {
            continue;
        };
        shrink_under(&mut radii, &spec.frame, cloth_points, MIN_RADIUS);
        if out.len() < max {
            let f = spec.frame;
            out.push(BodyCapsule {
                a: [f.a[0], f.a[1], f.a[2], 0.0],
                b: [f.a[0] + f.ab[0], f.a[1] + f.ab[1], f.a[2] + f.ab[2], 0.0],
                frame: [f.u[0], f.u[1], f.u[2], 0.0],
                bones: [spec.bones[0], spec.bones[1], 0, 0],
                radii,
            });
        }
    }
    out
}

/// The radii of a capsule's cells from the distances found in them: the [`FIT_PERCENTILE`]. An
/// empty cell takes the smaller of its filled neighbours in the band, then the nearest filled
/// band's (the body is not there, so the smaller value); none is below `floor`.
fn cell_radii(found: Vec<Vec<f32>>, floor: f32) -> [f32; SECTORS * BANDS] {
    let mut known: Vec<Option<f32>> = found
        .into_iter()
        .map(|mut d| {
            if d.is_empty() {
                return None;
            }
            d.sort_by(f32::total_cmp);
            let k = ((d.len() as f32 * FIT_PERCENTILE).ceil() as usize).clamp(1, d.len()) - 1;
            d.get(k).copied()
        })
        .collect();
    for _ in 0..SECTORS {
        let before = known.clone();
        for b in 0..BANDS {
            for s in 0..SECTORS {
                if before[b * SECTORS + s].is_some() {
                    continue;
                }
                let l = before[b * SECTORS + (s + SECTORS - 1) % SECTORS];
                let r = before[b * SECTORS + (s + 1) % SECTORS];
                known[b * SECTORS + s] = match (l, r) {
                    (Some(x), Some(y)) => Some(x.min(y)),
                    (x, y) => x.or(y),
                };
            }
        }
    }
    let mut radii = [0.0f32; SECTORS * BANDS];
    for b in 0..BANDS {
        for s in 0..SECTORS {
            let near = (0..BANDS)
                .filter_map(|o| known[o * SECTORS + s].map(|r| (o.abs_diff(b), r)))
                .min_by(|x, y| x.0.cmp(&y.0).then(x.1.total_cmp(&y.1)));
            radii[b * SECTORS + s] = near.map_or(0.0, |(_, r)| r).max(floor);
        }
    }
    radii
}

/// The cloth starts outside: the cells under a bind particle shrink to it (not below `floor`).
fn shrink_under(
    radii: &mut [f32; SECTORS * BANDS],
    frame: &Frame,
    cloth_points: &[[f32; 3]],
    floor: f32,
) {
    for p in cloth_points {
        let place = frame.place(*p);
        let room = (place.distance - SKIN_OFFSET).max(floor);
        if radius_at(radii, place.t, place.sector) > room {
            for (i, w) in cells(place.t, place.sector) {
                if w > 0.0 {
                    if let Some(r) = radii.get_mut(i) {
                        *r = r.min(room);
                    }
                }
            }
        }
    }
}

/// A rigid item (weapon, shield) needs this many vertices to be measured.
const MIN_ITEM_VERTICES: usize = 8;
/// The thinnest cell radius of an item, metres: a blade is a centimetre thick.
const MIN_ITEM_RADIUS: f32 = 0.008;
/// The shortest item capsule, metres.
const MIN_ITEM_LENGTH: f32 = 0.04;

/// The dominant direction of a symmetric matrix (power iteration from a fixed start).
fn dominant(m: &[[f32; 3]; 3]) -> [f32; 3] {
    let mut v = [0.577, 0.5, 0.64];
    for _ in 0..48 {
        let w = [
            m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
            m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
            m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
        ];
        if len(w) < 1e-20 {
            break;
        }
        v = unit(w);
    }
    v
}

/// The capsule of a rigid item hung on `bone` (RENDER-10-J): the mesh's own vertices (bind pose,
/// mesh space, `range` of `vertices`) give its axis (the principal direction of their spread),
/// its ends (their extent along it, drawn in by the end caps) and the cross-section per sector
/// and band, the same cells as a limb's, so a blade is thin and a shield wide the way the mesh
/// is. Nothing is set per item. `None` for an item of too few vertices.
pub(super) fn fit_item(
    bone: usize,
    vertices: &[Vertex],
    range: std::ops::Range<usize>,
    cloth_points: &[[f32; 3]],
) -> Option<BodyCapsule> {
    let points: Vec<[f32; 3]> = range
        .filter_map(|v| vertices.get(v).map(|x| x.position))
        .collect();
    if points.len() < MIN_ITEM_VERTICES {
        return None;
    }
    let n = points.len() as f32;
    let centre = scaled(points.iter().fold([0.0; 3], |s, p| add(s, *p)), 1.0 / n);
    let mut cov = [[0.0f32; 3]; 3];
    for p in &points {
        let d = sub(*p, centre);
        for (i, row) in cov.iter_mut().enumerate() {
            for (j, c) in row.iter_mut().enumerate() {
                *c += d[i] * d[j] / n;
            }
        }
    }
    let axis = dominant(&cov);
    // The second direction: the dominant one of the spread with the first taken out.
    let lambda = {
        let t = [
            cov[0][0] * axis[0] + cov[0][1] * axis[1] + cov[0][2] * axis[2],
            cov[1][0] * axis[0] + cov[1][1] * axis[1] + cov[1][2] * axis[2],
            cov[2][0] * axis[0] + cov[2][1] * axis[1] + cov[2][2] * axis[2],
        ];
        dot(axis, t)
    };
    let mut rest = cov;
    for (i, row) in rest.iter_mut().enumerate() {
        for (j, c) in row.iter_mut().enumerate() {
            *c -= lambda * axis[i] * axis[j];
        }
    }
    let second = dominant(&rest);
    let u = unit(sub(second, scaled(axis, dot(second, axis))));
    let v = cross(axis, u);
    let along: Vec<f32> = points.iter().map(|p| dot(sub(*p, centre), axis)).collect();
    let (lo, hi) = along
        .iter()
        .fold((f32::MAX, f32::MIN), |(l, h), t| (l.min(*t), h.max(*t)));
    if hi - lo < MIN_ITEM_LENGTH {
        return None;
    }
    let measure = |frame: &Frame| -> [f32; SECTORS * BANDS] {
        let mut found: Vec<Vec<f32>> = vec![Vec::new(); SECTORS * BANDS];
        for p in &points {
            let place = frame.place(*p);
            if let Some(cell) = found.get_mut(cell_of(place.t, place.sector)) {
                cell.push(place.distance);
            }
        }
        cell_radii(found, MIN_ITEM_RADIUS)
    };
    let frame_between = |from: f32, to: f32| Frame {
        a: add(centre, scaled(axis, from)),
        ab: scaled(axis, to - from),
        u,
        v,
    };
    // Measured over the whole extent first, then the ends drawn in by the radius there: the end
    // caps are round, so the capsule's tip would otherwise stand a radius past the mesh's.
    let first = measure(&frame_between(lo, hi));
    let end = |band: usize| {
        let cells = first
            .get(band * SECTORS..(band + 1) * SECTORS)
            .unwrap_or(&[]);
        cells.iter().sum::<f32>() / cells.len().max(1) as f32
    };
    let room = 0.4 * (hi - lo);
    let (lo2, hi2) = (lo + end(0).min(room), hi - end(BANDS - 1).min(room));
    let frame = frame_between(lo2, hi2);
    let mut radii = measure(&frame);
    shrink_under(&mut radii, &frame, cloth_points, MIN_ITEM_RADIUS);
    Some(BodyCapsule {
        a: [frame.a[0], frame.a[1], frame.a[2], 0.0],
        b: [
            frame.a[0] + frame.ab[0],
            frame.a[1] + frame.ab[1],
            frame.a[2] + frame.ab[2],
            0.0,
        ],
        frame: [u[0], u[1], u[2], 0.0],
        bones: [bone as u32, bone as u32, 0, 0],
        radii,
    })
}

/// A capsule posed: its frame in the renderer's figure space and its radii scaled.
#[derive(Clone, Copy, Debug)]
struct Posed {
    frame: Frame,
    radii: [f32; SECTORS * BANDS],
    scale: f32,
}

/// The body posed on the CPU (the shader's rule), to measure the cloth against it.
#[derive(Clone, Debug, Default)]
pub struct PosedBody {
    capsules: Vec<Posed>,
}

/// The renderer's figure space from mesh space: the turn about z, z up to y up, the size.
fn orient(p: [f32; 3], turn: (f32, f32), scale: f32) -> [f32; 3] {
    let (s, c) = turn;
    [
        (p[0] * c - p[1] * s) * scale,
        p[2] * scale,
        (p[0] * s + p[1] * c) * scale,
    ]
}

impl PosedBody {
    /// The capsules posed by `palette` (the body rig's block of the pose's palette).
    pub fn new(capsules: &[BodyCapsule], palette: &[Mat4], turn: (f32, f32), scale: f32) -> Self {
        let posed = capsules
            .iter()
            .filter_map(|c| {
                let ma = palette.get(c.bones[0] as usize)?;
                let mb = palette.get(c.bones[1] as usize)?;
                let a3 = [c.a[0], c.a[1], c.a[2]];
                let b3 = [c.b[0], c.b[1], c.b[2]];
                let u3 = [c.frame[0], c.frame[1], c.frame[2]];
                let v3 = cross(unit(sub(b3, a3)), u3);
                let a = orient(
                    ma.transform_point(Vec3::from_array(a3)).to_array(),
                    turn,
                    scale,
                );
                let b = orient(
                    mb.transform_point(Vec3::from_array(b3)).to_array(),
                    turn,
                    scale,
                );
                let ab = sub(b, a);
                let axis = unit(ab);
                let across = |w: [f32; 3]| {
                    let w = orient(
                        ma.transform_vector(Vec3::from_array(w)).to_array(),
                        turn,
                        1.0,
                    );
                    unit(sub(w, scaled(axis, dot(w, axis))))
                };
                let u = across(u3);
                let v0 = across(v3);
                let v = unit(sub(v0, scaled(u, dot(v0, u))));
                Some(Posed {
                    frame: Frame { a, ab, u, v },
                    radii: c.radii,
                    scale,
                })
            })
            .collect();
        PosedBody { capsules: posed }
    }

    /// How deep `p` is inside the body, in metres of the model: the most over the capsules of
    /// the radius there less the distance from the axis (negative outside every capsule).
    pub fn depth(&self, p: [f32; 3]) -> f32 {
        self.depths(p).into_iter().fold(f32::MIN, f32::max)
    }

    /// [`PosedBody::depth`] per capsule.
    pub fn depths(&self, p: [f32; 3]) -> Vec<f32> {
        self.capsules
            .iter()
            .map(|c| {
                let place = c.frame.place(p);
                (radius_at(&c.radii, place.t, place.sector) * c.scale - place.distance)
                    / c.scale.max(1e-6)
            })
            .collect()
    }

    /// `p` pushed out of every capsule to its surface plus the skin offset (the shader's rule,
    /// for the tools and the tests).
    pub fn push_out(&self, mut p: [f32; 3]) -> [f32; 3] {
        for c in &self.capsules {
            let place = c.frame.place(p);
            let r = (radius_at(&c.radii, place.t, place.sector) + SKIN_OFFSET) * c.scale;
            if place.distance < r {
                p = add(p, scaled(place.out, r - place.distance));
            }
        }
        p
    }

    pub fn len(&self) -> usize {
        self.capsules.len()
    }

    pub fn is_empty(&self) -> bool {
        self.capsules.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tube() -> Posed {
        let mut radii = [0.1; SECTORS * BANDS];
        // Sector 2 (90 degrees, along v) is twice as far out in every band.
        for b in 0..BANDS {
            radii[b * SECTORS + 2] = 0.2;
        }
        Posed {
            frame: Frame {
                a: [0.0, 0.0, 0.0],
                ab: [0.0, 0.0, 1.0],
                u: [1.0, 0.0, 0.0],
                v: [0.0, 1.0, 0.0],
            },
            radii,
            scale: 1.0,
        }
    }

    #[test]
    fn the_radius_follows_the_sector() {
        let body = PosedBody {
            capsules: vec![tube()],
        };
        // Along u the radius is 0.1, along v 0.2, half way between them interpolated.
        assert!((body.depth([0.05, 0.0, 0.5]) - 0.05).abs() < 1e-5);
        assert!((body.depth([0.0, 0.15, 0.5]) - 0.05).abs() < 1e-5);
        assert!(body.depth([0.0, 0.25, 0.5]) < 0.0);
        let p = body.push_out([0.0, 0.15, 0.5]);
        assert!((p[1] - (0.2 + SKIN_OFFSET)).abs() < 1e-5, "{p:?}");
    }

    #[test]
    fn the_cells_weigh_to_one_and_wrap_round() {
        for (t, s) in [(0.0, 0.0), (0.5, 7.5), (1.2, 3.3), (-0.4, 7.99)] {
            let w: f32 = cells(t, s).iter().map(|c| c.1).sum();
            assert!((w - 1.0).abs() < 1e-5);
            assert!(cells(t, s).iter().all(|c| c.0 < SECTORS * BANDS));
        }
        // Between sector 7 and sector 0.
        let c = cells(0.5, 7.5);
        assert!(c.iter().any(|x| x.0 % SECTORS == 0 && x.1 > 0.4));
    }

    #[test]
    fn a_capsule_struct_is_ten_vec4s() {
        assert_eq!(std::mem::size_of::<BodyCapsule>(), 160);
    }
}
