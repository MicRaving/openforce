// SPDX-License-Identifier: GPL-3.0-or-later
//! A picture-free look into the mouth of a cut head (FACE-02-72, check a): at jaw 0.51 and full
//! dial, from the front and at 40 and 60 degrees, inside the polygon of the moved lip rim count
//! the pixels that show the head's skin, the host or anything else instead of the mouth, the
//! teeth or the gums, and compare mouth area and outline with the head before the size cuts.
//! A small software rasterizer over the written asset and its host model, so the check runs in
//! the gate without the renderer.

use std::collections::HashSet;

use sf_assets::gltf::HdMesh;
use sf_face::head_asset::{HeadAsset, Hide, PartKind};
use sf_face::synth::shape_index;

const IMAGE: usize = 360;
/// The rows of the pocket grid (`THROUGH` in `parts.rs`).
const POCKET_ROWS: usize = 17;
const YAW: [f32; 3] = [0.0, 40.0, 60.0];
const JAW: [f32; 2] = [0.51, 1.0];

/// The gate's allowances against the head before the size cuts: pixels showing skin or host
/// inside the opening beyond the reference, mouth area, and silhouette outline.
pub const MOUTH_BAD_TOLERANCE: usize = 2;
pub const MOUTH_AREA_TOLERANCE: f64 = 0.05;
pub const MOUTH_OUTLINE_TOLERANCE: f64 = 0.02;

const BG: u8 = 0;
const HOST: u8 = 1;
const HEAD_SKIN: u8 = 2;
const MOUTH: u8 = 3;
const TEETH: u8 = 4;
const OTHER: u8 = 5;

/// What one view sees inside the moved lip rim's polygon.
#[derive(Clone, Debug, Default)]
pub struct MouthView {
    pub jaw: f32,
    pub yaw: f32,
    /// Pixels whose centre is inside the opened rim's polygon.
    pub opening_px: usize,
    pub mouth_px: usize,
    pub teeth_px: usize,
    pub head_skin_px: usize,
    pub host_px: usize,
    pub other_px: usize,
    pub background_px: usize,
    /// Silhouette pixels of the whole view.
    pub covered_px: usize,
}

impl MouthView {
    /// Pixels showing anything but mouth, teeth or gums inside the opening.
    pub fn bad(&self) -> usize {
        self.head_skin_px + self.host_px + self.other_px + self.background_px
    }

    /// Mouth and teeth (and gums, which the pocket primitive carries) pixels inside the opening.
    pub fn mouth_area(&self) -> usize {
        self.mouth_px + self.teeth_px
    }
}

/// The view the mouth is judged from: centred on the lip rim of `asset`, zoomed so the mouth
/// fills the picture. A candidate and its reference share one camera.
#[derive(Clone, Copy, Debug)]
pub struct MouthCamera {
    pub centre: [f32; 3],
    pub half: f32,
}

/// The camera of a cut head's own lip rim.
pub fn mouth_camera(asset: &HeadAsset) -> Option<MouthCamera> {
    let pocket = asset
        .primitives
        .iter()
        .find(|p| p.part == PartKind::Mouth)?;
    let n = pocket.positions.len() / POCKET_ROWS;
    if n < 2 || pocket.positions.len() != POCKET_ROWS * n {
        return None;
    }
    let mut lo = [f32::MAX; 3];
    let mut hi = [f32::MIN; 3];
    for i in 0..n {
        for p in [
            pocket.positions[i],
            pocket.positions[(POCKET_ROWS - 1) * n + i],
        ] {
            for a in 0..3 {
                lo[a] = lo[a].min(p[a]);
                hi[a] = hi[a].max(p[a]);
            }
        }
    }
    let centre = [0, 1, 2].map(|a| 0.5 * (lo[a] + hi[a]));
    let across = (hi[0] - lo[0]).max(0.02);
    Some(MouthCamera {
        centre,
        half: (across * 1.15).max(0.035),
    })
}

/// All views (`JAW` x `YAW`) for one written cut head and its host model.
pub fn mouth_views(asset: &HeadAsset, mesh: &HdMesh) -> Vec<MouthView> {
    let Some(cam) = mouth_camera(asset) else {
        return Vec::new();
    };
    mouth_views_with(asset, mesh, cam)
}

/// All views from one camera.
pub fn mouth_views_with(asset: &HeadAsset, mesh: &HdMesh, cam: MouthCamera) -> Vec<MouthView> {
    let Some(cut) = &asset.cut else {
        return Vec::new();
    };
    let Some(pocket) = asset.primitives.iter().find(|p| p.part == PartKind::Mouth) else {
        return Vec::new();
    };
    let n = pocket.positions.len() / POCKET_ROWS;
    if n < 2 || pocket.positions.len() != POCKET_ROWS * n {
        return Vec::new();
    }
    let jaw = shape_index("jawOpen").unwrap_or(0);
    let mut hidden: HashSet<(u32, u32)> = HashSet::new();
    if let Hide::Triangles { ranges, .. } = &asset.hide {
        for [sub, first, count] in ranges {
            for t in *first..first.saturating_add(*count) {
                hidden.insert((*sub, t));
            }
        }
    }
    // Host triangles at rest.
    let mut host: Vec<(u8, [[f32; 3]; 3])> = Vec::new();
    for (k, sm) in mesh.submeshes.iter().enumerate() {
        for (t, tri) in sm.indices.as_chunks::<3>().0.iter().enumerate() {
            if hidden.contains(&(k as u32, t as u32))
                || tri.iter().any(|i| (*i as usize) >= sm.vertices.len())
            {
                continue;
            }
            let p = tri.map(|i| sm.vertices[i as usize].position);
            host.push((HOST, p));
        }
    }
    // Cut skin: rest places on the host's triangles, moved by the head's morphs.
    let mut cut_tris: Vec<(u8, [usize; 3])> = Vec::new();
    let mut cut_pos: Vec<[f32; 3]> = Vec::new();
    let mut cut_delta: Vec<[f32; 3]> = Vec::new();
    for s in &cut.skins {
        let Some(sm) = mesh.submeshes.get(s.submesh as usize) else {
            continue;
        };
        let base = cut_pos.len();
        let deltas: Vec<[f32; 3]> = (0..s.corners.len())
            .map(|v| {
                s.targets
                    .iter()
                    .filter(|t| t.shape == jaw)
                    .flat_map(|t| &t.deltas)
                    .find(|d| d.vertex as usize == v)
                    .map_or([0.0; 3], |d| d.position)
            })
            .collect();
        for c in &s.corners {
            let t = c.triangle as usize;
            let Some(tri) = sm.indices.get(t * 3..t * 3 + 3) else {
                cut_pos.push([0.0; 3]);
                continue;
            };
            if tri.iter().any(|i| (*i as usize) >= sm.vertices.len()) {
                cut_pos.push([0.0; 3]);
                continue;
            }
            let w = c.weights();
            let mut p = [0.0f32; 3];
            for k in 0..3 {
                let v = sm.vertices[tri[k] as usize].position;
                for a in 0..3 {
                    p[a] += w[k] * v[a];
                }
            }
            cut_pos.push(p);
        }
        cut_delta.extend(deltas);
        for tri in s.indices.as_chunks::<3>().0 {
            if tri.iter().all(|i| base + (*i as usize) < cut_pos.len()) {
                cut_tris.push((
                    HEAD_SKIN,
                    [
                        base + tri[0] as usize,
                        base + tri[1] as usize,
                        base + tri[2] as usize,
                    ],
                ));
            }
        }
    }
    // Own parts (lids, pocket, gums, teeth): positions are host space already.
    let mut own_pos: Vec<[f32; 3]> = Vec::new();
    let mut own_delta: Vec<[f32; 3]> = Vec::new();
    let mut own_tris: Vec<(u8, [usize; 3])> = Vec::new();
    let mut pocket_base = None;
    for p in &asset.primitives {
        let base = own_pos.len();
        if p.part == PartKind::Mouth && pocket_base.is_none() {
            pocket_base = Some(base);
        }
        let cls = match p.part {
            PartKind::Mouth => MOUTH,
            PartKind::Teeth => TEETH,
            _ => OTHER,
        };
        own_pos.extend_from_slice(&p.positions);
        let deltas: Vec<[f32; 3]> = (0..p.positions.len())
            .map(|v| {
                p.targets
                    .iter()
                    .filter(|t| t.shape == jaw)
                    .flat_map(|t| &t.deltas)
                    .find(|d| d.vertex as usize == v)
                    .map_or([0.0; 3], |d| d.position)
            })
            .collect();
        own_delta.extend(deltas);
        for tri in p.indices.as_chunks::<3>().0 {
            if tri.iter().all(|i| base + (*i as usize) < own_pos.len()) {
                own_tris.push((
                    cls,
                    [
                        base + tri[0] as usize,
                        base + tri[1] as usize,
                        base + tri[2] as usize,
                    ],
                ));
            }
        }
    }
    let Some(pb) = pocket_base else {
        return Vec::new();
    };
    if pb + POCKET_ROWS * n > own_pos.len() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for jaw_w in JAW {
        let mut pos_host: Vec<[f32; 3]> = Vec::with_capacity(host.len() * 3);
        for (_, tri) in &host {
            pos_host.extend_from_slice(tri);
        }
        let mut pos_cut: Vec<[f32; 3]> = Vec::with_capacity(cut_pos.len());
        for i in 0..cut_pos.len() {
            pos_cut.push([
                cut_pos[i][0] + jaw_w * cut_delta[i][0],
                cut_pos[i][1] + jaw_w * cut_delta[i][1],
                cut_pos[i][2] + jaw_w * cut_delta[i][2],
            ]);
        }
        let mut pos_own: Vec<[f32; 3]> = Vec::with_capacity(own_pos.len());
        for i in 0..own_pos.len() {
            pos_own.push([
                own_pos[i][0] + jaw_w * own_delta[i][0],
                own_pos[i][1] + jaw_w * own_delta[i][1],
                own_pos[i][2] + jaw_w * own_delta[i][2],
            ]);
        }
        for yaw_deg in YAW {
            let yaw = f32::to_radians(yaw_deg);
            let (sin, cos) = yaw.sin_cos();
            let project = |p: [f32; 3]| -> (f32, f32, f32) {
                let dx = p[0] - cam.centre[0];
                let dy = p[1] - cam.centre[1];
                let dz = p[2] - cam.centre[2];
                let ahead = -dy;
                let cam_ahead = ahead * cos - dx * sin;
                let cam_right = dx * cos + ahead * sin;
                let sx = (cam_right / cam.half * 0.5 + 0.5) * IMAGE as f32;
                let sy = (0.5 - dz / cam.half * 0.5) * IMAGE as f32;
                (sx, sy, -cam_ahead)
            };
            let mut depth = vec![f32::MAX; IMAGE * IMAGE];
            let mut class = vec![BG; IMAGE * IMAGE];
            let mut raster =
                |cls: u8, a: (f32, f32, f32), b: (f32, f32, f32), c: (f32, f32, f32)| {
                    let area = (b.0 - a.0) * (c.1 - a.1) - (c.0 - a.0) * (b.1 - a.1);
                    if area.abs() < 1e-9 {
                        return;
                    }
                    let side = IMAGE as f32 - 1.0;
                    let xlo = [a.0, b.0, c.0]
                        .into_iter()
                        .fold(f32::MAX, f32::min)
                        .floor()
                        .max(0.0) as i32;
                    let xhi = [a.0, b.0, c.0]
                        .into_iter()
                        .fold(f32::MIN, f32::max)
                        .ceil()
                        .min(side) as i32;
                    let ylo = [a.1, b.1, c.1]
                        .into_iter()
                        .fold(f32::MAX, f32::min)
                        .floor()
                        .max(0.0) as i32;
                    let yhi = [a.1, b.1, c.1]
                        .into_iter()
                        .fold(f32::MIN, f32::max)
                        .ceil()
                        .min(side) as i32;
                    for y in ylo..=yhi {
                        for x in xlo..=xhi {
                            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                            let w0 = ((b.0 - px) * (c.1 - py) - (c.0 - px) * (b.1 - py)) / area;
                            let w1 = ((c.0 - px) * (a.1 - py) - (a.0 - px) * (c.1 - py)) / area;
                            let w2 = 1.0 - w0 - w1;
                            if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                                continue;
                            }
                            let z = w0 * a.2 + w1 * b.2 + w2 * c.2;
                            let o = y as usize * IMAGE + x as usize;
                            if z < depth[o] {
                                depth[o] = z;
                                class[o] = cls;
                            }
                        }
                    }
                };
            let mut idx = 0;
            for (cls, _) in &host {
                let a = project(pos_host[idx]);
                let b = project(pos_host[idx + 1]);
                let c = project(pos_host[idx + 2]);
                raster(*cls, a, b, c);
                idx += 3;
            }
            for (cls, tri) in &cut_tris {
                let a = project(pos_cut[tri[0]]);
                let b = project(pos_cut[tri[1]]);
                let c = project(pos_cut[tri[2]]);
                raster(*cls, a, b, c);
            }
            for (cls, tri) in &own_tris {
                let a = project(pos_own[tri[0]]);
                let b = project(pos_own[tri[1]]);
                let c = project(pos_own[tri[2]]);
                raster(*cls, a, b, c);
            }
            let mut poly: Vec<(f32, f32)> = Vec::with_capacity(2 * n);
            for i in 0..n {
                let (x, y, _) = project(pos_own[pb + i]);
                poly.push((x, y));
            }
            for i in (0..n).rev() {
                let (x, y, _) = project(pos_own[pb + (POCKET_ROWS - 1) * n + i]);
                poly.push((x, y));
            }
            let inside = |px: f32, py: f32| -> bool {
                let mut hit = false;
                let m = poly.len();
                let mut j = m - 1;
                for i in 0..m {
                    let (xi, yi) = poly[i];
                    let (xj, yj) = poly[j];
                    if (yi > py) != (yj > py) {
                        let x = xi + (py - yi) / (yj - yi) * (xj - xi);
                        if px < x {
                            hit = !hit;
                        }
                    }
                    j = i;
                }
                hit
            };
            let mut view = MouthView {
                jaw: jaw_w,
                yaw: yaw_deg,
                ..MouthView::default()
            };
            for o in 0..IMAGE * IMAGE {
                if depth[o] < f32::MAX {
                    view.covered_px += 1;
                }
            }
            for y in 0..IMAGE {
                for x in 0..IMAGE {
                    let px = x as f32 + 0.5;
                    let py = y as f32 + 0.5;
                    if !inside(px, py) {
                        continue;
                    }
                    view.opening_px += 1;
                    match class[y * IMAGE + x] {
                        MOUTH => view.mouth_px += 1,
                        TEETH => view.teeth_px += 1,
                        HEAD_SKIN => view.head_skin_px += 1,
                        HOST => view.host_px += 1,
                        OTHER => view.other_px += 1,
                        _ => view.background_px += 1,
                    }
                }
            }
            out.push(view);
        }
    }
    out
}

/// The mouth gate's result: the candidate's views, the reference's views, and the failed checks.
#[derive(Clone, Debug)]
pub struct MouthCheck {
    pub now: Vec<MouthView>,
    pub reference: Vec<MouthView>,
    pub fails: Vec<&'static str>,
}

/// Compare a head's views with its reference (the same head before the size cuts): a view fails
/// when more than a couple of pixels show skin, host or anything else inside the opening beyond
/// the reference, or when the mouth area or the silhouette outline differs by more than the
/// allowances above.
pub fn mouth_check(asset: &HeadAsset, mesh: &HdMesh, reference: &HeadAsset) -> MouthCheck {
    let Some(cam) = mouth_camera(reference) else {
        return MouthCheck {
            now: Vec::new(),
            reference: Vec::new(),
            fails: vec!["mouth-opening"],
        };
    };
    let now = mouth_views_with(asset, mesh, cam);
    let was = mouth_views_with(reference, mesh, cam);
    let mut fails = Vec::new();
    if now.is_empty() || now.len() != was.len() {
        fails.push("mouth-opening");
    }
    let mut opening = false;
    let mut area = false;
    let mut outline = false;
    for (a, b) in now.iter().zip(&was) {
        if a.bad() > b.bad() + MOUTH_BAD_TOLERANCE {
            opening = true;
        }
        let was_area = b.mouth_area().max(1) as f64;
        if (a.mouth_area() as f64 - b.mouth_area() as f64).abs() / was_area > MOUTH_AREA_TOLERANCE {
            area = true;
        }
        let was_outline = b.covered_px.max(1) as f64;
        if (a.covered_px as f64 - b.covered_px as f64).abs() / was_outline > MOUTH_OUTLINE_TOLERANCE
        {
            outline = true;
        }
    }
    if opening {
        fails.push("mouth-opening");
    }
    if area {
        fails.push("mouth-area");
    }
    if outline {
        fails.push("mouth-outline");
    }
    MouthCheck {
        now,
        reference: was,
        fails,
    }
}
