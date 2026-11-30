// SPDX-License-Identifier: GPL-3.0-or-later
//! The procedural face shapes (FACE-01-05): each shape is a displacement field over bind space,
//! defined by the rig's landmarks, so it can be baked into morph targets for any mesh of that
//! head (original or HD). The magnitudes are **ours**, scaled by the face's own size.

use crate::rig::FaceRig;
use crate::track::Channel;
use crate::v3::{self, smoothstep, V3};

/// The morph targets a face has. The order is the GPU's target order; never renumber.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Shape {
    JawOpen = 0,
    LipWide = 1,
    LipRound = 2,
    LipClose = 3,
    LipTuck = 4,
    BrowUp = 5,
}

impl Shape {
    pub const ALL: [Shape; 6] = [
        Shape::JawOpen,
        Shape::LipWide,
        Shape::LipRound,
        Shape::LipClose,
        Shape::LipTuck,
        Shape::BrowUp,
    ];
    /// The lipsync channel that drives this shape directly.
    pub fn channel(self) -> Channel {
        match self {
            Shape::JawOpen => Channel::JawOpen,
            Shape::LipWide => Channel::LipWide,
            Shape::LipRound => Channel::LipRound,
            Shape::LipClose => Channel::LipClose,
            Shape::LipTuck => Channel::LipTuck,
            Shape::BrowUp => Channel::Emphasis,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Shape::JawOpen => "jaw_open",
            Shape::LipWide => "lip_wide",
            Shape::LipRound => "lip_round",
            Shape::LipClose => "lip_close",
            Shape::LipTuck => "lip_tuck",
            Shape::BrowUp => "brow_up",
        }
    }
}

/// The rig's measures in face coordinates, computed once per rig.
struct Measures {
    right: V3,
    up: V3,
    forward: V3,
    mouth: V3,
    /// Half the mouth's width.
    mw: f32,
    /// Half the lips' thickness.
    lip_t: f32,
    chin_y: f32,
    eye_y: f32,
    eye_x: f32,
    pivot: V3,
    width: f32,
}

impl Measures {
    fn of(rig: &FaceRig) -> Self {
        let l = &rig.landmarks;
        let f = &rig.frame;
        let mouth = l.mouth_centre.pos;
        let mw = 0.5
            * v3::dot(v3::sub(l.mouth_left.pos, l.mouth_right.pos), f.right)
                .abs()
                .max(0.12 * rig.head_width);
        let lip_t = 0.5
            * v3::dot(v3::sub(l.upper_lip.pos, l.lower_lip.pos), f.up)
                .abs()
                .max(0.02 * rig.head_width);
        let eye = v3::scale(v3::add(l.eye_left.pos, l.eye_right.pos), 0.5);
        Self {
            right: f.right,
            up: f.up,
            forward: f.forward,
            mouth,
            mw,
            lip_t,
            chin_y: v3::dot(v3::sub(l.chin.pos, mouth), f.up),
            eye_y: v3::dot(v3::sub(eye, mouth), f.up),
            eye_x: 0.5 * v3::dot(v3::sub(l.eye_left.pos, l.eye_right.pos), f.right).abs(),
            pivot: l.jaw_pivot.pos,
            width: rig.head_width,
        }
    }

    /// `(x, y, z)` of `p` around the mouth centre: right, up, forward.
    fn local(&self, p: V3) -> (f32, f32, f32) {
        let r = v3::sub(p, self.mouth);
        (
            v3::dot(r, self.right),
            v3::dot(r, self.up),
            v3::dot(r, self.forward),
        )
    }

    /// 1 in front of the jaw hinge, 0 behind it: the back of the head never moves.
    fn front(&self, p: V3) -> f32 {
        let f = v3::dot(v3::sub(p, self.pivot), self.forward);
        smoothstep(0.0, 0.25 * self.width, f)
    }
}

/// The falloff `1 - smoothstep(0, r, d)`.
fn bump(d: f32, r: f32) -> f32 {
    1.0 - smoothstep(0.0, r, d)
}

/// The displacement of the bind position `p` under `shape` at full weight.
pub fn displacement(rig: &FaceRig, shape: Shape, p: V3) -> V3 {
    let m = Measures::of(rig);
    displacement_with(&m, rig, shape, p)
}

fn displacement_with(m: &Measures, rig: &FaceRig, shape: Shape, p: V3) -> V3 {
    let (x, y, _z) = m.local(p);
    let front = m.front(p);
    if front <= 0.0 {
        return [0.0; 3];
    }
    let t = &rig.tuning;
    match shape {
        Shape::JawOpen => {
            // Below the lip line (with a band one lip-thickness wide), above the neck, inside
            // the jaw's width.
            let below = smoothstep(0.3 * m.lip_t, -0.8 * m.lip_t, y);
            let neck = smoothstep(m.chin_y - 0.45 * m.width, m.chin_y - 0.08 * m.width, y);
            let lateral = smoothstep(0.62 * m.width, 0.38 * m.width, x.abs());
            let w = below * neck * lateral * front;
            if w <= 0.0 {
                return [0.0; 3];
            }
            let axis = v3::normalize(v3::cross(m.up, m.forward));
            let angle = t.jaw_degrees.to_radians() * w;
            v3::sub(v3::rotate_about(p, m.pivot, axis, angle), p)
        }
        Shape::LipWide => {
            let d = (x / (1.6 * m.mw)).powi(2) + (y / (1.1 * m.mw)).powi(2);
            let w = bump(d.sqrt(), 1.0) * front * t.wide;
            // Stretch outward in proportion to x, a little back and up at the corners.
            let out = 0.5 * x;
            let corner = bump((x.abs() - m.mw).abs(), 0.6 * m.mw);
            v3::scale(
                v3::add(
                    v3::scale(m.right, out),
                    v3::add(
                        v3::scale(m.forward, -0.12 * m.mw * corner),
                        v3::scale(m.up, 0.05 * m.mw * corner),
                    ),
                ),
                w,
            )
        }
        Shape::LipRound => {
            let d = (x / (1.5 * m.mw)).powi(2) + (y / (1.2 * m.mw)).powi(2);
            let w = bump(d.sqrt(), 1.0) * front * t.round;
            // Corners in toward the centre, the lips out along the face's forward.
            v3::scale(
                v3::add(
                    v3::scale(m.right, -0.5 * x),
                    v3::scale(m.forward, 0.35 * m.mw * bump(x.abs(), 1.2 * m.mw)),
                ),
                w,
            )
        }
        Shape::LipClose => {
            let d = (x / (1.3 * m.mw)).powi(2) + (y / (3.0 * m.lip_t)).powi(2);
            let w = bump(d.sqrt(), 1.0) * front * t.close;
            // Both lips toward the line, pressed slightly in.
            v3::scale(
                v3::add(
                    v3::scale(m.up, -0.45 * y),
                    v3::scale(m.forward, -0.25 * m.lip_t),
                ),
                w,
            )
        }
        Shape::LipTuck => {
            let lower = smoothstep(0.2 * m.lip_t, -0.5 * m.lip_t, y);
            let d = (x / (1.2 * m.mw)).powi(2) + ((y + 1.2 * m.lip_t) / (2.5 * m.lip_t)).powi(2);
            let w = bump(d.sqrt(), 1.0) * lower * front * t.tuck;
            v3::scale(
                v3::add(
                    v3::scale(m.up, 0.8 * m.lip_t),
                    v3::scale(m.forward, -0.9 * m.lip_t),
                ),
                w,
            )
        }
        Shape::BrowUp => {
            // A band above each eye.
            let by = m.eye_y + 0.11 * m.width;
            let mut w = 0.0f32;
            for sx in [-m.eye_x, m.eye_x] {
                let d = ((x - sx) / (0.9 * m.eye_x.max(0.05 * m.width))).powi(2)
                    + ((y - by) / (0.09 * m.width)).powi(2);
                w = w.max(bump(d.sqrt(), 1.0));
            }
            v3::scale(m.up, 0.035 * m.width * w * front * t.brow)
        }
    }
}

/// Morph targets baked for one mesh: per shape, the vertices it moves and by how much.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BakedShapes {
    /// `targets[shape as usize]` = `(vertex index, delta)`, only non-zero deltas.
    pub targets: Vec<Vec<(u32, V3)>>,
    pub vertex_count: u32,
}

/// Displacements below this (bind units, ~0.05 mm on a 0.18-wide head) are dropped.
const EPSILON: f32 = 1e-5;

impl BakedShapes {
    /// Bake every shape for `positions` (the mesh's bind positions). `mask` limits the bake to
    /// vertices that may move (the head-bone vertices); `None` takes all.
    pub fn bake(rig: &FaceRig, positions: &[V3], mask: Option<&[f32]>) -> Self {
        let m = Measures::of(rig);
        let targets = Shape::ALL
            .iter()
            .map(|&s| {
                positions
                    .iter()
                    .enumerate()
                    .filter_map(|(i, &p)| {
                        let k = mask.map_or(1.0, |w| w.get(i).copied().unwrap_or(0.0));
                        if k < 0.5 {
                            return None;
                        }
                        let d = displacement_with(&m, rig, s, p);
                        (v3::len(d) > EPSILON).then_some((i as u32, d))
                    })
                    .collect()
            })
            .collect();
        Self {
            targets,
            vertex_count: positions.len() as u32,
        }
    }

    /// Positions with the shapes applied at `weights` (indexed by [`Shape`]).
    pub fn apply(&self, positions: &[V3], weights: &[f32; 6]) -> Vec<V3> {
        let mut out = positions.to_vec();
        for (target, &w) in self.targets.iter().zip(weights) {
            if w == 0.0 {
                continue;
            }
            for &(i, d) in target {
                if let Some(p) = out.get_mut(i as usize) {
                    *p = v3::add(*p, v3::scale(d, w));
                }
            }
        }
        out
    }

    /// Vertices any shape moves.
    pub fn moved_vertices(&self) -> usize {
        let mut seen = std::collections::BTreeSet::new();
        for t in &self.targets {
            for (i, _) in t {
                seen.insert(*i);
            }
        }
        seen.len()
    }
}
