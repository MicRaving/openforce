// SPDX-License-Identifier: GPL-3.0-or-later
//! The converted model's face cut open along its painted lips and lids, and how it moves
//! (FACE-02-70): the jaw, lip and brow shapes are looked up in the fitted face so that lip line
//! meets lip line, the jaw turns as one bone.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use sf_assets::gltf::HdMesh;
use sf_core::error::{Error, ErrorKind, R};
use sf_face::head_asset::{
    CutHead, CutSkin, HeadAsset, HeadPrimitive, HeadTarget, HeadTexture, Hide, HostCorner,
    PartKind, TargetDelta, SHARE_ONE,
};
use sf_face::synth::{shape_index, SHAPES};

use super::front::{Front, Sheet};
use super::lines::Spec;
use super::maths::{
    add, len, mix, parabola, scale, smooth, steps, sub, unit, Line, Near, Warp, MM, P,
};
use super::parts;
use super::skin::{connected, Skin};
use crate::export::Exported;
use crate::host::Image;
use crate::ict::Part;

/// The paint of a submesh, and whether its material cuts out what the alpha leaves clear.
#[derive(Clone, Copy)]
pub struct Picture<'a> {
    pub image: &'a Image,
    pub cuts_out: bool,
}

pub(super) fn fail(msg: impl Into<String>) -> Error {
    Error::new(ErrorKind::Schema).context(format!("cut head: {}", msg.into()))
}

/// The host's space (across, back, up) as the head's axes: ahead, up, across.
pub(super) fn inward(p: [f32; 3]) -> P {
    [-f64::from(p[1]), f64::from(p[2]), f64::from(p[0])]
}

/// The head's axes as the host's space.
pub(super) fn outward(p: P) -> [f32; 3] {
    [p[2] as f32, -p[0] as f32, p[1] as f32]
}

/// A painted eye.
pub(super) struct Eye {
    pub up: Line,
    pub low: Line,
    pub left: bool,
    /// The upper and lower corners along the cut upper lid line.
    pub rim: [Vec<u32>; 2],
}

/// The opened surface.
pub(super) struct Face<'a> {
    pub spec: &'a Spec,
    pub skin: Skin,
    pub lips: Line,
    /// The middle of the lip line and half its width.
    pub mid: P,
    pub wide: f64,
    pub front: Front,
    /// The cut's upper and lower corners.
    pub rim: [Vec<u32>; 2],
    pub eyes: Vec<Eye>,
    pictures: &'a [Option<Picture<'a>>],
    /// The model's triangles, submesh by submesh.
    model: Vec<Vec<[u32; 3]>>,
    /// The painted corners at the front, by (up, across), and every corner's submesh.
    seen: Near<2>,
    seen_corner: Vec<u32>,
    sheet: Vec<u32>,
    /// Per original place, whether it belongs to the outer face sheet.
    orig_face: Vec<bool>,
}

fn model_skin(mesh: &HdMesh) -> R<Skin> {
    let mut s = Skin::default();
    for (k, sm) in mesh.submeshes.iter().enumerate() {
        let base = s.place.len() as u32;
        for v in &sm.vertices {
            s.on.push([(s.place.len() as u32, 1.0), (0, 0.0), (0, 0.0)]);
            s.place.push(inward(v.position));
            s.normal.push(unit(inward(v.normal)));
            s.uv.push(v.uv.map(f64::from));
            s.lower.push(false);
        }
        for (t, tri) in sm.indices.as_chunks::<3>().0.iter().enumerate() {
            if tri.iter().any(|i| *i as usize >= sm.vertices.len()) {
                return Err(fail("a model index past its vertices"));
            }
            s.tris.push(tri.map(|i| i + base));
            s.sub.push(k as u32);
            s.parent.push(t as u32);
        }
    }
    s.weld();
    Ok(s)
}

impl<'a> Face<'a> {
    pub fn new(
        spec: &'a Spec,
        mesh: &HdMesh,
        pictures: &'a [Option<Picture<'a>>],
        options: CutOptions,
    ) -> R<Face<'a>> {
        let mut skin = model_skin(mesh)?;
        let mut model: Vec<Vec<[u32; 3]>> = vec![Vec::new(); mesh.submeshes.len()];
        for (t, k) in skin.tris.iter().zip(&skin.sub) {
            model[*k as usize].push(*t);
        }
        let lips = Line::new(&spec.lips, spec.zigzag);
        let mid = [0.0, lips.at(lips.middle()), lips.middle()];
        let wide = (lips.to - lips.from) / 2.0;
        let mut eyes: Vec<Eye> = spec
            .eyes
            .iter()
            .map(|e| Eye {
                up: Line::new(&e.up, false),
                low: Line::new(&e.low, false),
                left: e.left,
                rim: Default::default(),
            })
            .collect();
        let area = [mid[2] - 0.12, mid[2] + 0.12, mid[1] - 0.12, mid[1] + 0.24];
        let (front, face_place) = front_of(&skin, pictures, area, &lips, &eyes);
        let old_place = skin.place.len();

        refine(
            &mut skin,
            spec,
            &front,
            &lips,
            &eyes,
            mid,
            wide,
            options.refine,
        );
        let near = |line: &Line, reach: f64, p: P| {
            p[2] > line.from - 3.0 * MM
                && p[2] < line.to + 3.0 * MM
                && (p[1] - line.at(p[2])).abs() < reach
                && front.behind(p).abs() < 5.0 * MM
        };
        // A second sheet right behind the mouth would fill the opening. Only triangles hidden
        // at rest behind the outer face sheet from every view of the face go: the old box also
        // took skin under the nose and below the lip, which is seen at rest and when the jaw
        // opens. It goes before the lip line is cut, so none of its border points can stand on
        // the rim and draw a strand across the open mouth (the five hollow heads: the bosses).
        if let Some(hollow) = spec.hollow {
            let [back, high, from] = hollow.map(|x| x * MM);
            let sets = skin.sheets(|_| true);
            let max_set = sets.iter().copied().max().unwrap_or(0) as usize + 1;
            let mut face_set = vec![false; max_set];
            for i in 0..old_place.min(skin.point.len()) {
                if face_place.get(i).copied().unwrap_or(false) {
                    let p = skin.point[i] as usize;
                    face_set[sets[p] as usize] = true;
                }
            }
            let on_face: Vec<bool> = (0..skin.tris.len())
                .map(|t| {
                    let p = skin.point[skin.tris[t][0] as usize] as usize;
                    face_set[sets[p] as usize]
                })
                .collect();
            let candidates: Vec<usize> = (0..skin.tris.len())
                .filter(|t| {
                    let m = skin.middle(skin.tris[*t]);
                    let deep = front.behind(m);
                    lips.spans(m[2])
                        && (m[1] - lips.at(m[2])).abs() < high
                        && deep > from
                        && deep < back
                })
                .collect();
            let blocked = hidden_at_rest(&skin, &on_face, &candidates);
            skin.remove_tris(&blocked);
        }
        let rim = skin.open(&lips, |p| near(&lips, spec.tall * MM, p), 0.3 * MM);
        if rim[0].len() < 8 {
            return Err(fail("the painted lips do not lie on the model"));
        }
        for e in &mut eyes {
            let up = &e.up;
            e.rim = skin.open(up, |p| near(up, 6.0 * MM, p), 0.2 * MM);
            if e.rim[0].len() < 4 {
                return Err(fail("a painted eye does not lie on the model"));
            }
        }

        let mut sheet = vec![u32::MAX; skin.place.len()];
        for (t, s) in skin.tris.iter().zip(&skin.sub) {
            for i in t {
                sheet[*i as usize] = *s;
            }
        }
        let seen_corner: Vec<u32> = (0..skin.place.len() as u32)
            .filter(|i| {
                let i = *i as usize;
                front.behind(skin.place[i]).abs() < 2.0 * MM
                    && pictures.get(sheet[i] as usize).is_some_and(Option::is_some)
            })
            .collect();
        let at = |i: &u32| {
            let p = skin.place[*i as usize];
            [p[1], p[2]]
        };
        let seen = Near::new(seen_corner.iter().map(at).collect());
        Ok(Face {
            spec,
            lips,
            mid,
            wide,
            front,
            rim,
            eyes,
            pictures,
            model,
            seen,
            seen_corner,
            sheet,
            orig_face: face_place,
            skin,
        })
    }

    /// The corner of the painted front nearest to (across, up).
    pub fn corner(&self, z: f64, y: f64) -> Option<usize> {
        let (_, k) = self.seen.one([y, z])?;
        Some(self.seen_corner[k] as usize)
    }

    /// The skin's own colour (0..255) at a place of the front.
    pub fn paint(&self, z: f64, y: f64) -> P {
        let colour = self.corner(z, y).and_then(|i| {
            let picture = self.pictures.get(self.sheet[i] as usize)?.as_ref()?;
            let uv = self.skin.uv[i];
            Some(picture.image.sample(uv[0] as f32, uv[1] as f32))
        });
        colour.map_or([128.0; 3], |c| c.map(|x| f64::from(x) * 255.0))
    }

    /// Whether any painted front corner within `reach` of (across `z`, up `y`) is bright
    /// near-white eye paint.
    pub fn bright_paint_within(&self, z: f64, y: f64, reach: f64) -> bool {
        for k in self.seen.within([y, z], reach) {
            let Some(&i) = self.seen_corner.get(k) else {
                continue;
            };
            let i = i as usize;
            let picture = self.sheet.get(i).copied().unwrap_or(u32::MAX);
            let Some(picture) = self.pictures.get(picture as usize).and_then(|p| p.as_ref()) else {
                continue;
            };
            let uv = self.skin.uv.get(i).copied().unwrap_or([0.0; 2]);
            let c = picture.image.sample(uv[0] as f32, uv[1] as f32);
            let mn = c[0].min(c[1]).min(c[2]);
            let mx = c[0].max(c[1]).max(c[2]);
            if mn >= 0.78 && mx - mn <= 0.14 {
                return true;
            }
        }
        false
    }

    /// Whether `p` lies below the cut.
    fn below(&self, p: P) -> bool {
        p[1] < self.lips.at(p[2])
    }
}

/// The front of the sheets that carry the painted mouth and eyes: a strand of hair or a jewel
/// hanging before them is not the face.
fn front_of(
    s: &Skin,
    pictures: &[Option<Picture<'_>>],
    area: [f64; 4],
    lips: &Line,
    eyes: &[Eye],
) -> (Front, Vec<bool>) {
    let sheets_of = |keep: &dyn Fn(usize) -> bool| -> Vec<Sheet<'_>> {
        let mut out: Vec<Sheet<'_>> = Vec::new();
        for (k, picture) in pictures.iter().enumerate() {
            let tris = (0..s.tris.len()).filter(|t| s.sub[*t] as usize == k && keep(*t));
            let cut = picture.as_ref().filter(|p| p.cuts_out).map(|p| p.image);
            out.push((tris.map(|t| s.tris[t]).collect(), cut));
        }
        out
    };
    let every = Front::new(&s.place, &s.uv, &sheets_of(&|_| true), area);
    let sheet = s.sheets(|_| true);
    let near = Near::new((0..s.points()).map(|i| s.spot(i)).collect());
    let mut keep = vec![false; s.points()];
    let groups = std::iter::once(vec![lips]).chain(eyes.iter().map(|e| vec![&e.up, &e.low]));
    for lines in groups {
        let mut votes = std::collections::BTreeMap::new();
        for line in &lines {
            for z in &steps(line.from, line.to, 15)[1..14] {
                let y = line.at(*z);
                if let Some((_, i)) = near.one([every.at(*z, y), y, *z]) {
                    *votes.entry(sheet[i]).or_insert(0usize) += 1;
                }
            }
        }
        for (id, n) in votes {
            if n as f64 > 0.34 * 13.0 * lines.len() as f64 {
                keep[id as usize] = true;
            }
        }
    }
    let of_face = |t: usize| {
        let point = s.point[s.tris[t][0] as usize];
        keep[sheet[point as usize] as usize]
    };
    let face_place: Vec<bool> = (0..s.place.len())
        .map(|i| keep[sheet[s.point[i] as usize] as usize])
        .collect();
    (
        Front::new(&s.place, &s.uv, &sheets_of(&of_face), area),
        face_place,
    )
}

/// Which triangles of the hollow box are hidden at rest behind the outer face sheet from every
/// view of the face: front, 25, 45 and 90 degrees to either side, and from below (30 degrees).
/// The outer sheet's triangles are the occluders; a triangle is hidden only when every sampled
/// point of it is behind an occluder by at least 0.2 mm in every view.
fn hidden_at_rest(skin: &Skin, on_face: &[bool], candidates: &[usize]) -> Vec<bool> {
    const RES: usize = 512;
    const PITCH: f64 = 30.0;
    let mut gone = vec![false; skin.tris.len()];
    if candidates.is_empty() {
        return gone;
    }
    let occluders: Vec<usize> = (0..skin.tris.len())
        .filter(|t| on_face.get(*t).copied().unwrap_or(false))
        .collect();
    if occluders.is_empty() {
        return gone;
    }
    let mut dirs: Vec<P> = Vec::new();
    for yaw in [-90.0f64, -45.0, -25.0, 0.0, 25.0, 45.0, 90.0] {
        let a = yaw.to_radians();
        dirs.push([a.cos(), 0.0, a.sin()]);
    }
    for yaw in [-25.0f64, 0.0, 25.0] {
        let a = yaw.to_radians();
        let p = PITCH.to_radians();
        dirs.push([a.cos() * p.cos(), -p.sin(), a.sin() * p.cos()]);
    }
    let dot = |a: P, b: P| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let cross = |a: P, b: P| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let samples: Vec<[f64; 3]> = {
        let n = 3;
        let mut out = Vec::new();
        for i in 0..=n {
            for j in 0..=(n - i) {
                let k = n - i - j;
                out.push([
                    i as f64 / n as f64,
                    j as f64 / n as f64,
                    k as f64 / n as f64,
                ]);
            }
        }
        out
    };
    let eps = 0.2 * MM;
    let mut seen_any = vec![false; skin.tris.len()];
    for d in dirs {
        let w = [0.0, 1.0, 0.0];
        let mut right = cross(w, d);
        let l = len(right);
        if l < 1e-9 {
            continue;
        }
        right = scale(right, 1.0 / l);
        let up = scale(cross(d, right), 1.0);
        let project = |p: P| [dot(p, right), dot(p, up), dot(p, d)];
        // Bounds of the outer sheet in this view, with a small margin.
        let mut lo = [f64::MAX; 2];
        let mut hi = [f64::MIN; 2];
        for &t in &occluders {
            for i in skin.tris[t] {
                let q = project(skin.place[i as usize]);
                lo[0] = lo[0].min(q[0]);
                lo[1] = lo[1].min(q[1]);
                hi[0] = hi[0].max(q[0]);
                hi[1] = hi[1].max(q[1]);
            }
        }
        let span = [(hi[0] - lo[0]).max(1e-5), (hi[1] - lo[1]).max(1e-5)];
        lo[0] -= 0.02 * span[0];
        lo[1] -= 0.02 * span[1];
        let span = [span[0] * 1.04, span[1] * 1.04];
        let mut depth = vec![f64::NEG_INFINITY; RES * RES];
        let mut who = vec![u32::MAX; RES * RES];
        for &t in &occluders {
            let tri = skin.tris[t];
            let q = tri.map(|i| {
                let s = project(skin.place[i as usize]);
                [
                    (s[0] - lo[0]) / span[0] * RES as f64,
                    (s[1] - lo[1]) / span[1] * RES as f64,
                    s[2],
                ]
            });
            let area = (q[1][0] - q[0][0]) * (q[2][1] - q[0][1])
                - (q[2][0] - q[0][0]) * (q[1][1] - q[0][1]);
            if area.abs() < 1e-12 {
                continue;
            }
            let xlo = q
                .iter()
                .map(|x| x[0])
                .fold(f64::MAX, f64::min)
                .floor()
                .max(0.0) as i32;
            let xhi = q
                .iter()
                .map(|x| x[0])
                .fold(f64::MIN, f64::max)
                .ceil()
                .min((RES - 1) as f64) as i32;
            let ylo = q
                .iter()
                .map(|x| x[1])
                .fold(f64::MAX, f64::min)
                .floor()
                .max(0.0) as i32;
            let yhi = q
                .iter()
                .map(|x| x[1])
                .fold(f64::MIN, f64::max)
                .ceil()
                .min((RES - 1) as f64) as i32;
            for y in ylo..=yhi {
                for x in xlo..=xhi {
                    let (px, py) = (x as f64 + 0.5, y as f64 + 0.5);
                    let w0 =
                        ((q[1][0] - px) * (q[2][1] - py) - (q[2][0] - px) * (q[1][1] - py)) / area;
                    let w1 =
                        ((q[2][0] - px) * (q[0][1] - py) - (q[0][0] - px) * (q[2][1] - py)) / area;
                    let w2 = 1.0 - w0 - w1;
                    if w0 < -1e-7 || w1 < -1e-7 || w2 < -1e-7 {
                        continue;
                    }
                    let z = w0 * q[0][2] + w1 * q[1][2] + w2 * q[2][2];
                    let o = y as usize * RES + x as usize;
                    if z > depth[o] {
                        depth[o] = z;
                        who[o] = t as u32;
                    }
                }
            }
        }
        for &t in candidates {
            if seen_any[t] {
                continue;
            }
            let tri = skin.tris[t];
            let p = tri.map(|i| skin.place[i as usize]);
            let mut seen = false;
            'samples: for w in &samples {
                let point = [
                    w[0] * p[0][0] + w[1] * p[1][0] + w[2] * p[2][0],
                    w[0] * p[0][1] + w[1] * p[1][1] + w[2] * p[2][1],
                    w[0] * p[0][2] + w[1] * p[1][2] + w[2] * p[2][2],
                ];
                let q = project(point);
                let gx = (q[0] - lo[0]) / span[0] * RES as f64;
                let gy = (q[1] - lo[1]) / span[1] * RES as f64;
                if gx < 0.0 || gy < 0.0 || gx >= RES as f64 || gy >= RES as f64 {
                    seen = true;
                    break 'samples;
                }
                let o =
                    (gy.floor() as usize).min(RES - 1) * RES + (gx.floor() as usize).min(RES - 1);
                if who[o] == u32::MAX || who[o] == t as u32 || depth[o] <= q[2] + eps {
                    seen = true;
                    break 'samples;
                }
            }
            if seen {
                seen_any[t] = true;
            }
        }
    }
    for &t in candidates {
        if !seen_any[t] {
            gone[t] = true;
        }
    }
    gone
}

#[allow(clippy::too_many_arguments)]
fn refine(
    skin: &mut Skin,
    spec: &Spec,
    front: &Front,
    lips: &Line,
    eyes: &[Eye],
    mid: P,
    wide: f64,
    mode: RefineMode,
) {
    let ahead = front.at(mid[2], mid[1]);
    let from = |p: P, y: f64, z: f64| len([(p[0] - ahead) * 0.4, p[1] - y, p[2] - z]);
    let middles: Vec<[f64; 2]> = eyes
        .iter()
        .map(|e| [e.up.at(e.up.middle()), e.up.middle()])
        .collect();
    let old = mode == RefineMode::Old;
    let mouth_zone = mode == RefineMode::MouthZone;
    skin.refine(|p| {
        let mut out: f64 = 1.0;
        let m = from(p, mid[1], mid[2]);
        if old && m < 0.14 {
            out = 6.0 * MM;
        }
        // The old 3.5 mm density stays inside the lips' and jaw's zone (lips, chin and cheeks as
        // far as the jaw moves them); the split density is cut only outside it.
        if (old || mouth_zone) && m < wide * 1.7 {
            out = out.min(3.5 * MM);
        }
        let line = (p[1] - lips.at(p[2])).abs()
            + 2.0 * ((p[2] - mid[2]).abs() - wide).max(0.0)
            + 0.4 * (p[0] - ahead).abs();
        if line < 5.0 * MM {
            out = out.min(spec.fine * MM);
        }
        for [y, z] in &middles {
            let e = from(p, *y, *z);
            if e < 26.0 * MM {
                out = out.min(1.3 * MM);
            } else if old && e < 40.0 * MM {
                out = out.min(3.0 * MM);
            }
        }
        out
    });
}

/// The fitted face: its skin with every shape's motion.
pub(super) struct Fitted {
    rest: Vec<P>,
    /// Per shape ([`SHAPES`] index), the way of every point.
    ways: Vec<(usize, Vec<P>)>,
    /// Whether a point goes with the lower lip.
    low: Vec<bool>,
    /// Where its lips meet, from one end to the other.
    pub line: Vec<P>,
}

/// A primitive's motion under every shape it has.
pub(super) fn ways(p: &HeadPrimitive) -> Vec<(usize, Vec<P>)> {
    let dense = |t: &HeadTarget| {
        let mut way = vec![[0.0; 3]; p.positions.len()];
        for d in &t.deltas {
            if let Some(w) = way.get_mut(d.vertex as usize) {
                *w = inward(d.position);
            }
        }
        (t.shape, way)
    };
    p.targets.iter().map(dense).collect()
}

pub(super) fn jaw() -> usize {
    shape_index("jawOpen").unwrap_or(0)
}

/// The primitive of `fit` made of the template's part `part`, and its points' template names.
pub(super) fn template_part(fit: &Exported, part: Part) -> Option<(&HeadPrimitive, &[u32])> {
    fit.asset
        .primitives
        .iter()
        .zip(&fit.sources)
        .find(|(_, s)| {
            s.first()
                .is_some_and(|v| *v != u32::MAX && Part::of_vertex(*v) == part)
        })
        .map(|(p, s)| (p, s.as_slice()))
}

/// The last element with the largest value (`None` of none).
fn most<T: Copy>(of: impl Iterator<Item = (f64, T)>) -> Option<T> {
    of.max_by(|a, b| a.0.total_cmp(&b.0)).map(|x| x.1)
}

impl Fitted {
    fn new(face: &Face<'_>, fit: &Exported) -> R<Fitted> {
        let (skin, source) =
            template_part(fit, Part::Skin).ok_or_else(|| fail("the fitted face has no skin"))?;
        let rest: Vec<P> = skin.positions.iter().map(|p| inward(*p)).collect();
        let ways = ways(skin);
        let open = ways
            .iter()
            .find(|w| w.0 == jaw())
            .map(|w| w.1.clone())
            .ok_or_else(|| fail("the fitted face opens no jaw"))?;
        let mid = face.mid;
        let drop: Vec<f64> = open.iter().map(|d| len(*d)).collect();
        let middle = |i: &usize| (rest[*i][2] - mid[2]).abs() < 12.0 * MM;
        let chin = most((0..rest.len()).filter(middle).map(|i| (drop[i], i)));
        let nose = most(
            (0..rest.len())
                .filter(|i| middle(i) && rest[*i][1] > mid[1])
                .map(|i| (rest[i][0], i)),
        );
        let (Some(chin), Some(nose)) = (chin, nose) else {
            return Err(fail("the fitted face has no middle"));
        };
        // What goes with the chin more than with the nose is the lower lip's side.
        let tris = skin.indices.as_chunks::<3>().0;
        let far = |from: usize| spread(source, tris, &open, from);
        let (a, b) = (far(chin), far(nose));
        let low: Vec<bool> = a.iter().zip(&b).map(|(a, b)| a < b).collect();
        let deepest = drop.iter().copied().fold(0.0, f64::max);
        let line = lip_line(face, &rest, &open, &low, deepest);
        Ok(Fitted {
            rest,
            ways,
            low,
            line,
        })
    }

    /// How wide its lips are.
    pub fn width(&self) -> f64 {
        let z = |f: fn(f64, f64) -> f64, or| self.line.iter().map(|p| p[2]).fold(or, f);
        z(f64::max, f64::MIN) - z(f64::min, f64::MAX)
    }
}

/// The way from point `from` to every point, measured in how much the edges stretch as the jaw
/// opens; copies of a template point are one.
fn spread(source: &[u32], tris: &[[u32; 3]], open: &[P], from: usize) -> Vec<f64> {
    let mut ids: Vec<u32> = source.to_vec();
    ids.sort_unstable();
    ids.dedup();
    let id = |i: usize| ids.binary_search(&source[i]).unwrap_or(0);
    let mut edges: Vec<Vec<(usize, f64)>> = vec![Vec::new(); ids.len()];
    for t in tris {
        for k in 0..3 {
            let (a, b) = (t[k] as usize, t[(k + 1) % 3] as usize);
            let w = len(sub(open[a], open[b])) + 1e-7;
            edges[id(a)].push((id(b), w));
            edges[id(b)].push((id(a), w));
        }
    }
    let mut far = vec![f64::INFINITY; ids.len()];
    far[id(from)] = 0.0;
    // Distances are not negative, so their bits sort as they do.
    let mut open_ends = BinaryHeap::from([Reverse((0u64, id(from)))]);
    while let Some(Reverse((d, i))) = open_ends.pop() {
        let d = f64::from_bits(d);
        if d > far[i] {
            continue;
        }
        for (j, w) in &edges[i] {
            if d + w < far[*j] {
                far[*j] = d + w;
                open_ends.push(Reverse(((d + w).to_bits(), *j)));
            }
        }
    }
    (0..source.len()).map(|i| far[id(i)]).collect()
}

/// Where the fitted lips meet: the foremost touching pairs of an upper and a lower point. Lips
/// that do not touch (bared teeth) take the ends the lines give, or the painted ones.
fn lip_line(face: &Face<'_>, rest: &[P], open: &[P], low: &[bool], deepest: f64) -> Vec<P> {
    let mid = face.mid;
    let lower: Vec<usize> = (0..rest.len()).filter(|i| low[*i]).collect();
    let near = Near::new(lower.iter().map(|i| rest[*i]).collect());
    let mut line: std::collections::BTreeMap<i64, P> = std::collections::BTreeMap::new();
    for i in (0..rest.len()).filter(|i| !low[*i]) {
        let Some((d, k)) = near.one(rest[i]) else {
            break;
        };
        let j = lower[k];
        let a = mix(rest[i], rest[j], 0.5);
        // Other places that touch (a nostril, the hair) are not its lips.
        if d < 2.5 * MM
            && len(sub(open[i], open[j])) > 0.04 * deepest
            && (a[1] - mid[1]).abs() < 16.0 * MM
            && (a[2] - mid[2]).abs() < 1.6 * face.wide
        {
            let bin = line.entry((a[2] / (3.0 * MM)).round() as i64).or_insert(a);
            if a[0] > bin[0] {
                *bin = a;
            }
        }
    }
    let line: Vec<P> = line.into_values().collect();
    if face.spec.fitted.is_none() && line.len() >= 5 {
        return line;
    }
    let [a, b, y] = match face.spec.fitted {
        Some(f) => f.map(|x| x * MM),
        None => [face.lips.from, face.lips.to, mid[1]],
    };
    let ahead = line.iter().map(|p| p[0]).reduce(f64::max);
    let ahead = ahead.unwrap_or_else(|| face.front.at(mid[2], mid[1]));
    steps(a, b, 15).iter().map(|z| [ahead, y, *z]).collect()
}

/// How every point of the opened skin moves.
pub(super) struct Motion {
    pub shapes: Vec<usize>,
    /// Point by point, every shape's way.
    way: Vec<P>,
}

impl Motion {
    pub fn index(&self, name: &str) -> Option<usize> {
        let shape = shape_index(name)?;
        self.shapes.iter().position(|s| *s == shape)
    }

    /// The ways of a point, in the order of [`Motion::shapes`].
    pub fn of(&self, point: usize) -> &[P] {
        let n = self.shapes.len();
        &self.way[point * n..(point + 1) * n]
    }

    fn at(&mut self, point: usize) -> &mut [P] {
        let n = self.shapes.len();
        &mut self.way[point * n..(point + 1) * n]
    }
}

/// The jaw's turn (ours, by the lines' `hinge`): where a place goes with the jaw fully open.
pub(super) fn jaw_turn(hinge: [f64; 3], p: P) -> P {
    let (s, c) = hinge[2].to_radians().sin_cos();
    let (a, b) = (p[0] - hinge[0] * MM, p[1] - hinge[1] * MM);
    [a * (c - 1.0) + b * s, -a * s + b * (c - 1.0), 0.0]
}

fn is_eye(shape: usize) -> bool {
    let name = SHAPES.get(shape).copied().unwrap_or("");
    ["eyeBlink", "eyeLook", "eyeSquint", "eyeWide"]
        .iter()
        .any(|e| name.starts_with(e))
}

/// A bell-weighted mean of the nearest points' ways under every shape.
fn looked_up(ways: &[(usize, Vec<P>)], near: &[(f64, usize)], ids: &[usize]) -> Vec<P> {
    let nearest = near.first().map_or(0.0, |n| n.0);
    let bell = 2.0 * (nearest * 0.7).max(2.2 * MM).powi(2);
    let w: Vec<f64> = near.iter().map(|n| (-n.0 * n.0 / bell).exp()).collect();
    let total: f64 = w.iter().sum();
    ways.iter()
        .map(|(_, way)| {
            near.iter().zip(&w).fold([0.0; 3], |sum, ((_, k), w)| {
                add(sum, scale(way[ids[*k]], w / total))
            })
        })
        .collect()
}

fn motion(face: &Face<'_>, fitted: &Fitted) -> Motion {
    let (s, spec) = (&face.skin, face.spec);
    let (mid, wide) = (face.mid, face.wide);
    let calm = spec.calm.as_ref().map(|c| Line::new(c, false));
    let calm = calm.as_ref().unwrap_or(&face.lips);
    let rest = &fitted.rest;

    // A smooth way from the painted lip line to the fitted one that ends round the mouth.
    let f = parabola(&fitted.line.iter().map(|p| [p[2], p[1]]).collect::<Vec<_>>());
    let mine = steps(calm.from, calm.to, 9)
        .into_iter()
        .map(|z| [z, calm.at(z)]);
    let first = fitted.line.iter().map(|p| p[2]).fold(f64::MAX, f64::min);
    let his: Vec<[f64; 2]> = steps(first, first + fitted.width(), 9)
        .into_iter()
        .map(|z| [z, f[0] + f[1] * z + f[2] * z * z])
        .collect();
    let ring: Vec<[f64; 2]> = (0..16)
        .map(|k| {
            let (s, c) = (f64::from(k) / 16.0 * std::f64::consts::TAU).sin_cos();
            [mid[2] + c * 1.9 * wide, mid[1] + s * 1.35 * wide]
        })
        .collect();
    let to: Vec<[f64; 2]> = his.iter().chain(&ring).copied().collect();
    let warp = Warp::new(mine.chain(ring.iter().copied()).collect(), &to);

    // The fitted lips' inner side is no guide for the outer skin.
    let flat: Near<2> = Near::new(rest.iter().map(|p| [p[2], p[1]]).collect());
    let centre = [0, 1].map(|c| his.iter().map(|h| h[c]).sum::<f64>() / his.len() as f64);
    let good: Vec<bool> = rest
        .iter()
        .map(|p| {
            let by = ((p[2] - centre[0]) / 1.5).hypot((p[1] - centre[1]) / 0.9) < wide;
            let before = || {
                let near = flat.some([p[2], p[1]], 24);
                near.iter().any(|(_, k)| rest[*k][0] - p[0] > 5.0 * MM)
            };
            !(by && before())
        })
        .collect();
    let squeezed = |p: P| [p[0] * 0.5, p[1], p[2]];
    let sides = [false, true].map(|low| {
        let ids: Vec<usize> = (0..rest.len())
            .filter(|i| good[*i] && fitted.low[*i] == low)
            .collect();
        (
            Near::new(ids.iter().map(|i| squeezed(rest[*i])).collect::<Vec<P>>()),
            ids,
        )
    });
    let chin = rest
        .iter()
        .filter(|p| p[2].abs() < 0.02)
        .min_by(|a, b| a[1].total_cmp(&b[1]))
        .copied()
        .unwrap_or(mid);

    let mut on_rim = vec![None; s.points()];
    for (side, low) in face.rim.iter().zip([false, true]) {
        for i in side {
            on_rim[s.point[*i as usize] as usize] = Some(low);
        }
    }
    let mut shapes: Vec<usize> = fitted.ways.iter().map(|w| w.0).collect();
    let fitted_shapes = shapes.len();
    shapes
        .extend((0..SHAPES.len()).filter(|i| is_eye(*i) && !fitted.ways.iter().any(|w| w.0 == *i)));
    let open = shapes.iter().position(|x| *x == jaw());
    let n = shapes.len();
    let mut out = Motion {
        way: vec![[0.0; 3]; s.points() * n],
        shapes,
    };
    let mut lower_side = vec![false; s.points()];
    for i in 0..s.points() {
        let p = s.spot(i);
        let under = on_rim[i].unwrap_or_else(|| face.below(p));
        let across = (p[2] - mid[2]).abs();
        let mut q = p;
        if ((p[2] - mid[2]) / 1.9).hypot((p[1] - mid[1]) / 1.35) < wide {
            let [z, y] = warp.way([p[2], p[1]]);
            q = [p[0], p[1] + y, p[2] + z];
        }
        // Painted fangs: each rides with the lip it stands on.
        if let Some([y0, y1]) = spec.teeth_from.map(|t| t.map(|y| y * MM)) {
            if across < wide && p[1] > y0 && p[1] < y1 {
                let y = if under { y0 - 2.0 * MM } else { y1 + 2.0 * MM };
                q[1] = y + his[4][1] - mid[1];
            }
        }
        let q = squeezed(q);
        let near = [&sides[0], &sides[1]].map(|(near, _)| near.some(q, 10));
        let [Some(up_far), Some(low_far)] = [0, 1].map(|k| near[k].first().map(|x| x.0)) else {
            continue;
        };
        let hang = spec.beard && p[1] < mid[1] && p[0] > chin[0] - 45.0 * MM;
        let dist = up_far.min(low_far);
        let fade = if hang {
            1.0 - smooth((dist - 0.03) / 0.40)
        } else {
            1.0 - smooth((dist - 8.0 * MM) / (spec.reach * MM))
        };
        if fade <= 0.0 {
            continue;
        }
        // On the cut itself its side decides, elsewhere the height does; behind a zigzag cut
        // what hangs above it is the upper lip. Beside the mouth both sides run together.
        let height = (p[1] - mid[1]).abs();
        let lower = match on_rim[i] {
            Some(low) => low,
            None if spec.calm.is_some() && across < wide && height < 30.0 * MM => under,
            None => p[1] < calm.at(p[2]),
        };
        lower_side[i] = lower;
        let in_mouth = across < wide;
        let apart = in_mouth && (p[1] - calm.at(p[2])).abs() < spec.tall * 2.0 * MM;
        let share = match (apart, lower) {
            (true, low) => f64::from(u8::from(!low)),
            _ => smooth((low_far - up_far) / (8.0 * MM) + 0.5),
        };
        let get = |k: usize| looked_up(&fitted.ways, &near[k], &sides[k].1);
        let (up, low) = (get(0), get(1));
        let own = out.at(i);
        for (o, (u, l)) in own.iter_mut().zip(up.iter().zip(&low)) {
            *o = scale(mix(*l, *u, share), fade);
        }
        // The jaw is one bone: it turns, the skin only says how much of it.
        if let Some(open) = open {
            // A beard hangs from the chin: it goes where the chin goes and does not swing on.
            let on = if hang {
                p[1].max(chin[1] + 15.0 * MM)
            } else {
                p[1]
            };
            let bone = jaw_turn(spec.hinge, [p[0], on, p[2]]);
            let mut much = smooth(len(own[open]) / len(bone).max(MM) / 0.8);
            // A small painted mouth opens round, not only in its middle.
            if let (Some(corner), true) = (spec.corner, lower && in_mouth) {
                let u = (1.0 - across / wide).clamp(0.0, 1.0);
                let under = (-(calm.at(p[2]) - p[1]).max(0.0) / (14.0 * MM)).exp();
                much = much.max(corner * (u / 0.5).clamp(0.0, 1.0).sqrt() * under);
            }
            own[open] = scale(bone, much);
        }
    }
    even_out(face, &mut out, &lower_side);
    let over = spec.over.map(|k| sheet_over(face, k)).unwrap_or_default();
    for i in 0..s.points() {
        // A moustache of its own hangs before the mouth: it stays with the upper lip.
        let still = over.get(i).copied().unwrap_or(false);
        for k in 0..n {
            if still || k >= fitted_shapes || is_eye(out.shapes[k]) {
                out.at(i)[k] = [0.0; 3];
            }
        }
    }
    eyes_turn(face, &mut out);
    out
}

/// Even out what the lookup leaves uneven; the cut keeps the two lips apart.
fn even_out(face: &Face<'_>, m: &mut Motion, lower_side: &[bool]) {
    let s = &face.skin;
    let n = m.shapes.len();
    let around = s.neighbours();
    let mut moving: Vec<bool> = (0..s.points())
        .map(|i| m.of(i).iter().any(|w| *w != [0.0; 3]))
        .collect();
    for _ in 0..24 {
        let old = m.way.clone();
        let was = moving.clone();
        for (i, near) in around.iter().enumerate() {
            if near.is_empty() || !(was[i] || near.iter().any(|j| was[*j as usize])) {
                continue;
            }
            moving[i] = true;
            let share = 0.6 / near.len() as f64;
            for k in 0..n {
                let sum = near
                    .iter()
                    .fold([0.0; 3], |sum, j| add(sum, old[*j as usize * n + k]));
                m.way[i * n + k] = add(scale(old[i * n + k], 0.4), scale(sum, share));
            }
        }
    }
    // Sheets of the shipped mesh that only touch (a beard's edge on the cheek) go together: along
    // their open edges the motion depends on the place alone.
    let mut edge = s.border();
    let cuts = face.rim.iter().chain(face.eyes.iter().flat_map(|e| &e.rim));
    for i in cuts.flatten() {
        edge[s.point[*i as usize] as usize] = false;
    }
    let centre = [
        face.front.at(face.mid[2], face.mid[1]),
        face.mid[1],
        face.mid[2],
    ];
    let edge: Vec<usize> = (0..s.points())
        .filter(|i| edge[*i] && len(sub(s.spot(*i), centre)) < 0.25)
        .collect();
    // Only points on the same side of the lip line: the hollow sheet's border leaves open edges
    // on both sides of the cut, and averaging across it made the lower lip's strands move as the
    // upper lip does (boss_rohen, boss_raith, Rohan on the saurian).
    for flag in [false, true] {
        let group: Vec<usize> = edge
            .iter()
            .copied()
            .filter(|i| lower_side.get(*i).copied().unwrap_or(false) == flag)
            .collect();
        if group.is_empty() {
            continue;
        }
        let near = Near::new(group.iter().map(|i| s.spot(*i)).collect::<Vec<P>>());
        let k = group.len().min(12);
        let mixes: Vec<Vec<(usize, f64)>> = group
            .iter()
            .map(|i| {
                let found = near.some(s.spot(*i), k);
                let w = |d: f64| (-(d / (5.0 * MM)).powi(2)).exp();
                let total: f64 = found.iter().map(|f| w(f.0)).sum();
                found
                    .iter()
                    .map(|(d, j)| (group[*j], w(*d) / total.max(1e-12)))
                    .collect()
            })
            .collect();
        for _ in 0..3 {
            let old = m.way.clone();
            for (i, mix) in group.iter().zip(&mixes) {
                for shape in 0..n {
                    m.way[i * n + shape] = mix.iter().fold([0.0; 3], |sum, (j, w)| {
                        add(sum, scale(old[j * n + shape], *w))
                    });
                }
            }
        }
    }
}

/// The points of the sheet of submesh `over` that hangs before the middle of the mouth.
fn sheet_over(face: &Face<'_>, over: u32) -> Vec<bool> {
    let s = &face.skin;
    let own = |t: usize| s.sub[t] == over;
    let label = s.sheets(own);
    let mut used = vec![false; s.points()];
    for t in (0..s.tris.len()).filter(|t| own(*t)) {
        for i in s.at_points(s.tris[t]) {
            used[i] = true;
        }
    }
    let off = |i: usize| {
        let p = s.spot(i);
        (p[1] - face.mid[1]).hypot(p[2] - face.mid[2]) - p[0] * 0.5
    };
    let first = (0..used.len())
        .filter(|i| used[*i])
        .min_by(|a, b| off(*a).total_cmp(&off(*b)));
    let Some(first) = first else {
        return Vec::new();
    };
    (0..used.len())
        .map(|i| used[i] && label[i] == label[first])
        .collect()
}

/// The painted eye itself turns: its paint slides inside the opening, the rim holds.
fn eyes_turn(face: &Face<'_>, m: &mut Motion) {
    if !face.spec.blink {
        return; // light in an empty socket: nothing to turn
    }
    for e in &face.eyes {
        let side = if e.left { "L" } else { "R" };
        let half = (e.up.to - e.up.from) / 2.0;
        let out = if e.up.middle() > 0.0 { 1.0 } else { -1.0 };
        let blink = m.index(&format!("eyeBlink_{side}"));
        let looks = [
            ("Out", out, 0.0),
            ("In", -out, 0.0),
            ("Up", 0.0, 1.0),
            ("Down", 0.0, -1.0),
        ]
        .map(|(to, z, y)| (m.index(&format!("eyeLook{to}_{side}")), z, y));
        for i in 0..face.skin.points() {
            let [x, y, z] = face.skin.spot(i);
            if !e.up.spans(z) || face.front.behind([x, y, z]).abs() >= 3.0 * MM {
                continue;
            }
            let (up, low) = (e.up.at(z), e.low.at(z));
            if y > up + 1e-6 || y < low {
                continue;
            }
            let gap = (up - low).max(0.0);
            let u = (z - e.up.middle()) / half;
            let v = (y - (up + low) / 2.0) / (gap / 2.0).max(0.5 * MM);
            let ball = (1.0 - u * u - v * v).clamp(0.0, 1.0);
            let own = m.at(i);
            if let Some(k) = blink {
                own[k][0] -= 0.22 * gap * ball;
            }
            for (k, dz, dy) in looks {
                if let Some(k) = k {
                    own[k][2] += dz * 0.34 * half * ball;
                    own[k][1] += dy * 0.30 * gap * ball;
                }
            }
        }
    }
}

/// Where a corner left over by the cut stands for the lip's edge, the one the lip really ends in
/// takes its place: it moves as its neighbours do.
fn mend_rim(face: &mut Face<'_>, m: &Motion) {
    let Some(open) = m.index("jawOpen") else {
        return;
    };
    let s = &face.skin;
    let way = |i: u32| m.of(s.point[i as usize] as usize)[open];
    let near = Near::new(s.place.clone());
    // A rim point stands for a point (place ids that weld to one point alias): a corner no
    // triangle uses any more only stands for the lip; one whose point a triangle still uses is a
    // real lip corner.
    let used_point: Vec<bool> = {
        let mut u = vec![false; s.points()];
        for t in &s.tris {
            for p in s.at_points(*t) {
                if let Some(slot) = u.get_mut(p) {
                    *slot = true;
                }
            }
        }
        u
    };
    let used_at = |j: u32| {
        s.point
            .get(j as usize)
            .and_then(|p| used_point.get(*p as usize))
            .copied()
            .unwrap_or(false)
    };
    let mut keep = vec![true; face.rim[0].len()];
    // A corner left over by the cut that no triangle uses any more only stands for the lip:
    // drop its column on both rims (the pocket spans to the next real lip point); replacing it
    // would draw a chord across the lip.
    for side in &face.rim {
        for (i, j) in side.iter().enumerate() {
            if let Some(slot) = keep.get_mut(i) {
                if !used_at(*j) {
                    *slot = false;
                }
            }
        }
    }
    for side in &mut face.rim {
        let n = side.len();
        for i in 3..n.saturating_sub(3) {
            if !keep.get(i).copied().unwrap_or(false) {
                continue;
            }
            let here = side[i];
            let want: P = std::array::from_fn(|c| {
                let mut row: Vec<f64> = side[i - 3..i + 4].iter().map(|j| way(*j)[c]).collect();
                row.sort_by(f64::total_cmp);
                row[3]
            });
            let off = |j: u32| len(sub(way(j), want));
            if off(here) <= 1.5 * MM {
                continue;
            }
            // A point already on the rim beside it would make a zero-length strip.
            let same: Vec<u32> = near
                .within(s.place[here as usize], 0.4 * MM)
                .into_iter()
                .map(|j| j as u32)
                .filter(|j| used_at(*j) && *j != side[i - 1] && (i + 1 >= n || *j != side[i + 1]))
                .collect();
            let best = same
                .iter()
                .copied()
                .min_by(|a, b| off(*a).total_cmp(&off(*b)));
            if let Some(best) = best {
                side[i] = best;
            }
            if let Some(slot) = keep.get_mut(i) {
                *slot = best.is_some() && off(side[i]) < 3.0 * MM;
            }
        }
    }
    for side in &mut face.rim {
        let mut of = keep.iter().copied();
        side.retain(|_| of.next().unwrap_or(true));
    }
    // A column whose points on both rims repeat the column before it is a zero-length strip.
    let mut i = 1;
    while i < face.rim[0].len() && i < face.rim[1].len() {
        if face.rim[0][i] == face.rim[0][i - 1] && face.rim[1][i] == face.rim[1][i - 1] {
            face.rim[0].remove(i);
            face.rim[1].remove(i);
        } else {
            i += 1;
        }
    }
}

/// How a cut head is refined (FACE-02-72): the old density everywhere, the old density inside
/// the lips' and jaw's zone with the density cut outside it (the final heads), or only the lip
/// line and eyes (the first sparse size cut).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefineMode {
    Old,
    MouthZone,
    Sparse,
}

/// Which size cuts a cut head carries (FACE-02-72): the final heads, or the head before the
/// size cuts (the mouth check's reference and the bisection steps).
#[derive(Clone, Copy, Debug)]
pub struct CutOptions {
    pub refine: RefineMode,
    /// The smallest way a head keeps, in millimetres; `None`: the old host-width pruning.
    pub prune_mm: Option<f64>,
    /// Drop every entry under the way, normal-only entries included.
    pub drop_normal_only: bool,
}

impl CutOptions {
    pub fn final_cuts() -> Self {
        CutOptions {
            refine: RefineMode::MouthZone,
            prune_mm: Some(CUT_PRUNE_MM),
            drop_normal_only: true,
        }
    }

    /// The head before the size cuts: the old density and old pruning.
    pub fn before_cuts() -> Self {
        CutOptions {
            refine: RefineMode::Old,
            prune_mm: None,
            drop_normal_only: false,
        }
    }
}

impl Default for CutOptions {
    fn default() -> Self {
        CutOptions::final_cuts()
    }
}

/// The smallest way a cut head keeps, in millimetres at full dial (FACE-02-72 size cut; ours).
pub const CUT_PRUNE_MM: f64 = 0.05;

/// The head of `stem`: the model's skin opened and moved like the fitted face, with lids, teeth
/// and the mouth's inside of its own.
pub fn make(
    stem: &str,
    spec: &Spec,
    mesh: &HdMesh,
    pictures: &[Option<Picture<'_>>],
    fit: &Exported,
) -> R<HeadAsset> {
    make_with(stem, spec, mesh, pictures, fit, CutOptions::final_cuts())
}

/// [`make`] with the chosen size cuts.
pub fn make_with(
    stem: &str,
    spec: &Spec,
    mesh: &HdMesh,
    pictures: &[Option<Picture<'_>>],
    fit: &Exported,
    options: CutOptions,
) -> R<HeadAsset> {
    if pictures.len() != mesh.submeshes.len() {
        return Err(fail("not a picture for every submesh"));
    }
    if mesh.submeshes.iter().any(|s| s.skin.is_none()) {
        return Err(fail("a model without bones"));
    }
    let mut face = Face::new(spec, mesh, pictures, options)?;
    let fitted = Fitted::new(&face, fit)?;
    let moves = motion(&face, &fitted);
    mend_rim(&mut face, &moves);
    if face.rim[0].len() < 8 {
        return Err(fail("the lips' edge falls apart"));
    }
    let least = options.prune_mm.map_or_else(
        || f64::from(crate::pack::PRUNE_POSITION_HW * fit.head_width),
        |x| x * MM,
    );
    let (skins, hidden, stays) = skins(&face, &moves, least);
    let mut asset = HeadAsset {
        host: stem.to_string(),
        hide: hidden_list(&hidden, mesh),
        joints: mesh.bones.iter().map(|b| b.name.clone()).collect(),
        inverse_bind: vec![IDENTITY; mesh.bones.len()],
        primitives: Vec::new(),
        cut: Some(CutHead {
            host_hash: sf_assets::gltf::topology_hash(
                mesh.submeshes.iter().map(|s| s.indices.as_slice()),
            ),
            skins,
        }),
        textures: Vec::new(),
        ignored_targets: Vec::new(),
    };
    parts::add_all(&face, &fitted, &moves, fit, mesh, &mut asset)?;
    // Inner mouth parts sit behind the outer face sheet. The fitted gums and teeth can stand
    // a little ahead of a concave host cheek or under the upper lip corner, and then show
    // through the closed or opening skin (a dark dot at rest, red/ivory patches at jaw 0.51:
    // hero_male_head_darkhair, moustache). Keep every vertex of them at least INNER_BACK behind
    // the face's front height, both at rest and where the skin has moved to at jaw 0.51 (the
    // mouth corners recede behind the teeth as the jaw opens). The pocket is clamped below.
    const INNER_BACK: f64 = 2.0 * MM;
    const JAW_CHECK: f64 = 0.51;
    let jaw_step = moves
        .shapes
        .iter()
        .position(|s| *s == jaw())
        .map_or(0.0, |_| JAW_CHECK);
    let jaw_way = |point: usize| -> P {
        moves
            .shapes
            .iter()
            .position(|s| *s == jaw())
            .map_or([0.0; 3], |j| moves.of(point)[j])
    };
    let on_face: Vec<bool> = face
        .skin
        .on
        .iter()
        .map(|o| {
            o.iter()
                .any(|(v, w)| *w > 0.0 && face.orig_face.get(*v as usize).copied().unwrap_or(false))
        })
        .collect();
    let moved: Vec<P> = (0..face.skin.place.len())
        .map(|i| {
            let p = face.skin.place[i];
            let point = face.skin.point[i] as usize;
            let d = if stays.get(point).copied().unwrap_or(false) {
                [0.0; 3]
            } else {
                jaw_way(point)
            };
            [
                p[0] + d[0] * jaw_step,
                p[1] + d[1] * jaw_step,
                p[2] + d[2] * jaw_step,
            ]
        })
        .collect();
    let area = [
        face.mid[2] - 0.12,
        face.mid[2] + 0.12,
        face.mid[1] - 0.12,
        face.mid[1] + 0.24,
    ];
    let jaw_sheets: Vec<Sheet<'_>> = pictures
        .iter()
        .enumerate()
        .map(|(k, picture)| {
            let tris = face
                .skin
                .tris
                .iter()
                .enumerate()
                .filter(|(t, tri)| {
                    face.skin.sub[*t] as usize == k
                        && tri
                            .iter()
                            .all(|i| on_face.get(*i as usize).copied().unwrap_or(false))
                        && tri
                            .iter()
                            .map(|i| face.skin.normal[*i as usize][0])
                            .sum::<f64>()
                            > 0.0
                })
                .map(|(_, t)| *t)
                .collect();
            let cut = picture.as_ref().filter(|p| p.cuts_out).map(|p| p.image);
            (tris, cut)
        })
        .collect();
    let front_jaw = Front::new(&moved, &face.skin.uv, &jaw_sheets, area);
    for p in asset.primitives.iter_mut() {
        let is_pocket = p.part == PartKind::Mouth && {
            let n = p.positions.len();
            n >= 34 && n % 17 == 0 && p.indices.len() / 6 == 16 * (n / 17 - 1)
        };
        let pocket_moves = p.targets.iter().any(|t| t.shape == jaw());
        if p.part == PartKind::Mouth && is_pocket && !pocket_moves {
            // A pocket that does not follow the jaw at all stays as the pocket step placed it.
            continue;
        }
        if p.part == PartKind::Mouth && is_pocket {
            // The pocket is clamped behind the face at rest and at jaw 0.51, its edge rows
            // included: near the mouth corners the lip skin curves back over the rim, and the
            // pocket showed through it (the dot under the moustache tip at jaw 0.51).
            // Both edge rows of a column take one shared shift so the shut lips stay together.
            let open_way: Vec<P> = (0..p.positions.len())
                .map(|v| {
                    p.targets
                        .iter()
                        .find(|t| t.shape == jaw())
                        .and_then(|t| t.deltas.iter().find(|d| d.vertex as usize == v))
                        .map_or([0.0; 3], |d| inward(d.position))
                })
                .collect();
            let excess = |v: usize, pos: [f32; 3]| -> f64 {
                let q = inward(pos);
                let mut out = (q[0] - (face.front.at(q[2], q[1]) - INNER_BACK)).max(0.0);
                if jaw_step > 0.0 {
                    let d = open_way[v];
                    let qj = [
                        q[0] + d[0] * jaw_step,
                        q[1] + d[1] * jaw_step,
                        q[2] + d[2] * jaw_step,
                    ];
                    let jaw_x = front_jaw.at(qj[2], qj[1]);
                    if jaw_x > 0.0 {
                        out = out.max((qj[0] - (jaw_x - INNER_BACK)).max(0.0));
                    }
                }
                out
            };
            let n = p.positions.len() / 17;
            for i in 0..n {
                let pair = [i, 16 * n + i];
                let shift = pair
                    .iter()
                    .map(|v| excess(*v, p.positions[*v]))
                    .fold(0.0, f64::max);
                for v in pair {
                    if shift > 0.0 {
                        let mut q = inward(p.positions[v]);
                        q[0] -= shift;
                        p.positions[v] = outward(q);
                    }
                }
            }
            for v in n..16 * n {
                let shift = excess(v, p.positions[v]);
                if shift > 0.0 {
                    let mut q = inward(p.positions[v]);
                    q[0] -= shift;
                    p.positions[v] = outward(q);
                }
            }
            continue;
        }
        if !matches!(p.part, PartKind::Mouth | PartKind::Teeth) {
            continue;
        }
        let open_way: Vec<P> = (0..p.positions.len())
            .map(|v| {
                p.targets
                    .iter()
                    .find(|t| t.shape == jaw())
                    .and_then(|t| t.deltas.iter().find(|d| d.vertex as usize == v))
                    .map_or([0.0; 3], |d| inward(d.position))
            })
            .collect();
        // Shift the whole part back together: moving single vertices would stretch its
        // triangles across the cheek. The shift is the deepest excess in front of the limit.
        // On-disk part positions are the host's space, so go through inward/outward.
        let mut shift = 0.0f64;
        for (v, pos) in p.positions.iter().enumerate() {
            let q = inward(*pos);
            let front_x = face.front.at(q[2], q[1]);
            let rest_ex = q[0] - (front_x - INNER_BACK);
            shift = shift.max(rest_ex);
            if jaw_step > 0.0 {
                let d = open_way[v];
                let qj = [
                    q[0] + d[0] * jaw_step,
                    q[1] + d[1] * jaw_step,
                    q[2] + d[2] * jaw_step,
                ];
                let jaw_x = front_jaw.at(qj[2], qj[1]);
                if jaw_x > 0.0 {
                    let ex = qj[0] - (jaw_x - INNER_BACK);
                    shift = shift.max(ex);
                }
            }
        }
        if shift > 0.0 {
            for pos in &mut p.positions {
                let mut q = inward(*pos);
                q[0] -= shift;
                *pos = outward(q);
            }
        }
    }
    crate::pack::prune_deltas(&mut asset, least as f32);
    if options.drop_normal_only {
        prune_below(&mut asset, least as f32);
    }
    Ok(asset)
}

/// Drop every entry whose place moves less than `min_position` at full dial, normal-only ones
/// included: the step nobody can see (FACE-02-72 size cut). Way is a point's, so both sides of an
/// edge drop together.
fn prune_below(asset: &mut HeadAsset, min_position: f32) {
    let own = asset.primitives.iter_mut().map(|p| &mut p.targets);
    let skins = asset.cut.iter_mut().flat_map(|c| &mut c.skins);
    for targets in own.chain(skins.map(|s| &mut s.targets)) {
        for t in targets.iter_mut() {
            t.deltas
                .retain(|d| sf_face::v3::len(d.position) >= min_position);
        }
        targets.retain(|t| !t.deltas.is_empty());
    }
}

const IDENTITY: [f32; 16] = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
];

/// The runs of hidden triangles, submesh by submesh.
fn hidden_list(hidden: &[Vec<bool>], mesh: &HdMesh) -> Hide {
    let mut ranges: Vec<[u32; 3]> = Vec::new();
    for (s, list) in hidden.iter().enumerate() {
        for t in (0..list.len()).filter(|t| list[*t]) {
            match ranges.last_mut() {
                Some([sub, first, n]) if *sub == s as u32 && *first + *n == t as u32 => *n += 1,
                _ => ranges.push([s as u32, t as u32, 1]),
            }
        }
    }
    let total: usize = mesh.submeshes.iter().map(|s| s.indices.len() / 3).sum();
    Hide::Triangles {
        ranges,
        host_triangles: Some(total as u32),
    }
}

/// The skin of the asset, submesh by submesh, and which of the model's triangles it replaces:
/// every refined piece, every cut triangle and whatever moves. Two triangles sharing an edge share its cuts, and
/// a point that a staying triangle uses keeps its place and its light under every shape, so between
/// what stays and what is replaced neither a gap nor an edge of light can open.
fn skins(face: &Face<'_>, m: &Motion, least: f64) -> (Vec<CutSkin>, Vec<Vec<bool>>, Vec<bool>) {
    let s = &face.skin;
    let moved: Vec<bool> = (0..s.points())
        .map(|i| m.of(i).iter().any(|w| len(*w) >= least))
        .collect();
    let of_model = |k: &Vec<[u32; 3]>| vec![Vec::new(); k.len()];
    let mut pieces: Vec<Vec<Vec<usize>>> = face.model.iter().map(of_model).collect();
    for t in 0..s.tris.len() {
        pieces[s.sub[t] as usize][s.parent[t] as usize].push(t);
    }
    let whole = |i: u32| s.on[i as usize].iter().any(|(_, w)| *w == 1.0);
    // A host triangle with several pieces is replaced by the head. Leaving a refined but unmoved
    // host triangle to the model was tried as a size cut and failed check a on every hollow boss
    // (the model's skin showed in front of the pocket through the open mouth): the model draws
    // the whole refined patch, the head replaces it.
    let hidden: Vec<Vec<bool>> = pieces
        .iter()
        .map(|of| {
            of.iter()
                .map(|list| {
                    let moved_here = list
                        .iter()
                        .any(|t| s.at_points(s.tris[*t]).iter().any(|i| moved[*i]));
                    match list.as_slice() {
                        [t] => {
                            let t = s.tris[*t];
                            let own = |i: &u32| whole(*i) && !s.lower[*i as usize];
                            !t.iter().all(own) || moved_here
                        }
                        _ => true,
                    }
                })
                .collect()
        })
        .collect();

    let mut stays = vec![false; s.points()];
    for (of, hidden) in pieces.iter().zip(&hidden) {
        for t in of.iter().zip(hidden).filter(|x| !x.1).flat_map(|x| x.0) {
            for i in s.at_points(s.tris[*t]) {
                stays[i] = true;
            }
        }
    }

    // How a shape turns the light: as it turns the surface.
    let flat = s.facing(|i| s.spot(i));
    let agree: f64 = (0..s.place.len())
        .map(|i| dot(s.normal[i], flat[s.point[i] as usize]).signum())
        .sum();
    let turned: Vec<Vec<P>> = (0..m.shapes.len())
        .map(|k| {
            let now = s.facing(|i| add(s.spot(i), m.of(i)[k]));
            now.iter()
                .zip(&flat)
                .map(|(a, b)| scale(sub(*a, *b), agree.signum()))
                .collect()
        })
        .collect();

    let mut out = Vec::new();
    for (k, of) in pieces.iter().enumerate() {
        let mut local: Vec<u32> = vec![u32::MAX; s.place.len()];
        let mut corners: Vec<HostCorner> = Vec::new();
        let mut names: Vec<usize> = Vec::new();
        let mut indices = Vec::new();
        for (parent, list) in of.iter().enumerate().filter(|(p, _)| hidden[k][*p]) {
            for t in list {
                for i in s.tris[*t] {
                    let i = i as usize;
                    if local[i] == u32::MAX {
                        local[i] = corners.len() as u32;
                        corners.push(host_corner(face, k, parent, i));
                        names.push(i);
                    }
                    indices.push(local[i]);
                }
            }
        }
        if indices.is_empty() {
            continue;
        }
        let mut targets = Vec::new();
        for (j, shape) in m.shapes.iter().enumerate() {
            let deltas: Vec<TargetDelta> = names
                .iter()
                .enumerate()
                .filter_map(|(v, i)| {
                    let point = s.point[*i] as usize;
                    if stays[point] {
                        return None;
                    }
                    // Decided per point: its corners in two sheets never part.
                    let way = m.of(point)[j];
                    let way = if len(way) < least { [0.0; 3] } else { way };
                    let turn = turned[j][point];
                    if way == [0.0; 3] && turn == [0.0; 3] {
                        return None;
                    }
                    let n = unit(s.normal[*i]);
                    Some(TargetDelta {
                        vertex: v as u32,
                        position: outward(way),
                        normal: outward(sub(unit(add(n, turn)), n)),
                    })
                })
                .collect();
            if !deltas.is_empty() {
                targets.push(HeadTarget {
                    shape: *shape,
                    deltas,
                });
            }
        }
        targets.sort_by_key(|t| t.shape);
        out.push(CutSkin {
            submesh: k as u32,
            corners,
            indices,
            targets,
        });
    }
    (out, hidden, stays)
}

pub(super) fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Corner `i` as a place on triangle `parent` of submesh `k`.
fn host_corner(face: &Face<'_>, k: usize, parent: usize, i: usize) -> HostCorner {
    let own = face.model[k].get(parent).copied().unwrap_or([0; 3]);
    let share = |v: u32| -> f64 {
        let on = face.skin.on[i].iter();
        on.filter(|o| o.0 == v && o.1 > 0.0).map(|o| o.1).sum()
    };
    let one = f64::from(SHARE_ONE);
    let b = (share(own[1]) * one).round().clamp(0.0, one);
    let c = (share(own[2]) * one).round().clamp(0.0, one - b);
    HostCorner {
        triangle: parent as u32,
        shares: [b as u16, c as u16],
    }
}

/// The head with its skin as primitives of its own in the model's paint, for a picture of it.
pub fn as_primitives(
    head: &HeadAsset,
    mesh: &HdMesh,
    pictures: &[Option<Picture<'_>>],
) -> HeadAsset {
    let mut out = head.clone();
    for skin in out.cut.take().into_iter().flat_map(|c| c.skins) {
        let Some(sub) = mesh.submeshes.get(skin.submesh as usize) else {
            continue;
        };
        let tris = sub.indices.as_chunks::<3>().0;
        let mix = |c: &HostCorner| -> ([f32; 3], [f32; 2]) {
            let (mut p, mut uv) = ([0.0; 3], [0.0; 2]);
            for (i, w) in tris[c.triangle as usize].iter().zip(c.weights()) {
                let v = &sub.vertices[*i as usize];
                p = [0, 1, 2].map(|k| p[k] + w * v.position[k]);
                uv = [0, 1].map(|k| uv[k] + w * v.uv[k]);
            }
            (p, uv)
        };
        if skin
            .corners
            .iter()
            .any(|c| c.triangle as usize >= tris.len())
        {
            continue;
        }
        let n = skin.corners.len();
        let (positions, uvs) = skin.corners.iter().map(mix).unzip();
        let picture = pictures.get(skin.submesh as usize).copied().flatten();
        let base_colour = picture.map(|p| {
            out.textures.push(HeadTexture {
                width: p.image.width,
                height: p.image.height,
                rgba: p.image.rgba.clone(),
            });
            out.textures.len() - 1
        });
        out.primitives.push(HeadPrimitive {
            part: PartKind::Skin,
            positions,
            normals: vec![[0.0, -1.0, 0.0]; n],
            uvs,
            joints: vec![[0; 4]; n],
            weights: vec![[1.0, 0.0, 0.0, 0.0]; n],
            indices: skin.indices,
            base_colour,
            normal_map: None,
            colour_factor: [1.0; 4],
            targets: skin.targets,
        });
    }
    out
}

/// Names the groups of `n` template points that triangles hold together.
pub(super) fn groups(source: &[u32], tris: &[[u32; 3]]) -> Vec<u32> {
    let mut first = std::collections::BTreeMap::new();
    let twins: Vec<(usize, usize)> = source
        .iter()
        .enumerate()
        .map(|(i, s)| (*first.entry(*s).or_insert(i), i))
        .collect();
    let edges = tris.iter().flat_map(|t| {
        let [a, b, c] = t.map(|i| i as usize);
        [(a, b), (b, c)]
    });
    connected(source.len(), twins.into_iter().chain(edges))
}
