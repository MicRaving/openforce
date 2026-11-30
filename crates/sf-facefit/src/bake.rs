// SPDX-License-Identifier: GPL-3.0-or-later
//! The texture bake (`FACE-02-02` steps 10-11): the host's paint carried into the template's UV
//! layout.
//!
//! Every texel of a target triangle (in its own UV tile; ICT uses UDIM-style tiles, the narrow
//! face is tile 0 and each eyeball has its own tile-0 layout) is mapped to its 3D point on the
//! fitted insert; the closest point of the host's smooth surface gives a host texture
//! coordinate, and the host texture is sampled there. Texels the host never showed (the inner
//! lip, the back of an eyeball) take a fill colour; uncovered texels next to covered ones are
//! padded so filtering never reads the background.
//!
//! The picture rows run with V as stored (row = v * height), the same convention the host
//! texture is sampled with, so bake and preview agree.

use sf_face::v3::{self, V3};

use crate::host::Image;
use crate::surface::{Hit, Surface, TriGrid};

/// How far from a triangle (texels) an empty texel is still baked from it (FACE-02-16, ours:
/// half a texel's diagonal).
pub const CONSERVATIVE: f32 = 0.71;

/// One baked picture and how it was made.
#[derive(Clone, Debug, Default)]
pub struct Bake {
    pub image: Image,
    /// Texels covered by a target triangle (each counted once).
    pub covered: usize,
    /// Of those, texels sampled from the host.
    pub projected: usize,
    /// Of those, texels that took the fill colour.
    pub filled: usize,
    /// Of those, texels filled from their neighbours ([`Decision::Reject`]).
    pub rejected: usize,
}

/// What a texel sees, for the fill decision.
#[derive(Clone, Copy, Debug)]
pub struct Texel {
    pub point: V3,
    pub normal: V3,
    pub hit: Option<Hit>,
    /// The host's smooth normal at the hit.
    pub host_normal: V3,
}

/// What to do with a texel.
pub enum Decision {
    /// Sample the host texture at the hit.
    Project,
    /// Sample the host texture and darken it by this factor (a cavity the host never showed).
    Shade(f32),
    /// Use this colour.
    Fill([f32; 3]),
    /// The host's paint read at another place on the host (FACE-02-31: the lip map), counted
    /// and used as projected paint.
    Moved([f32; 3]),
    /// The host's paint here is not this surface's (FACE-02-30: a host nostril hole or a lip
    /// shell's edge under open skin): the texel is filled from its painted neighbours in the
    /// picture (a harmonic fill), starting from the colour (kept where no neighbour is
    /// painted), then multiplied by the factor (a cavity's shadow).
    Reject([f32; 3], f32),
}

/// Gauss-Seidel sweeps of the rejected texels' fill and its over-relaxation (ours: a hole
/// some 40 texels across settles within a few hundred sweeps at 1.8).
pub const REJECT_SWEEPS: usize = 400;
pub const REJECT_RELAX: f32 = 1.8;

/// Where the paint comes from: the host's surface, its closest-point grid and its texture.
pub struct Source<'a> {
    pub surface: &'a Surface,
    pub grid: &'a TriGrid,
    pub image: &'a Image,
}

/// A target mesh in its UV layout: per-vertex positions, UVs and normals (UV seams split).
pub struct Target<'a> {
    pub positions: &'a [V3],
    pub uvs: &'a [[f32; 2]],
    pub normals: &'a [V3],
    pub triangles: &'a [[u32; 3]],
}

/// Bake `host_image` (sampled on `host` through `grid`) into a `size` x `size` picture over the
/// target's UV tile 0 (each triangle is moved into tile 0 by its lowest corner's tile).
///
/// Along a `direction`, the paint is the first host surface met coming in from `outside` in
/// front of the texel (FACE-02-30; 0: the nearest surface on the line, either side). The
/// nearest one flipped between a host layer and the surface under it (the dryad's lip shell,
/// a nostril hole's wall just behind the insert's skin): a ragged edge.
#[allow(clippy::too_many_arguments)]
pub fn bake(
    target: &Target<'_>,
    source: &Source<'_>,
    size: u32,
    max_distance: f32,
    outside: f32,
    direction: impl Fn(V3, V3) -> Option<V3>,
    decide: impl Fn(&Texel) -> Decision,
) -> Bake {
    let (host, grid, host_image) = (source.surface, source.grid, source.image);
    let n = (size as usize) * (size as usize);
    let mut rgba = vec![0u8; n * 4];
    let mut done = vec![false; n];
    let mut rejected: Vec<(usize, [f32; 3], f32)> = Vec::new();
    // The texels a rejected one fills from: those that took the host's paint as it is (a
    // shaded or filled neighbour - a nostril's shadow - would spread its dark into the fill).
    let mut painted = vec![false; n];
    let mut out = Bake::default();
    let s = size as f32;
    // Two passes (FACE-02-16): texel centres inside a triangle first; then every texel still
    // empty whose centre lies within `CONSERVATIVE` texels of one, at the triangle's nearest
    // point. A UV strip thinner than a texel (the lips' inner edge) had no texel centre inside
    // it and was padded from the next island (the skin above the lip: a light line).
    for (pass, t) in [0u8, 1]
        .into_iter()
        .flat_map(|p| target.triangles.iter().map(move |t| (p, t)))
    {
        let (Some(&ua), Some(&ub), Some(&uc)) = (
            target.uvs.get(t[0] as usize),
            target.uvs.get(t[1] as usize),
            target.uvs.get(t[2] as usize),
        ) else {
            continue;
        };
        let tile = [
            ua[0].min(ub[0]).min(uc[0]).floor(),
            ua[1].min(ub[1]).min(uc[1]).floor(),
        ];
        let px = |u: [f32; 2]| [(u[0] - tile[0]) * s, (u[1] - tile[1]) * s];
        let (a, b, c) = (px(ua), px(ub), px(uc));
        let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        if area.abs() < 1e-12 {
            continue;
        }
        let x0 = a[0].min(b[0]).min(c[0]).floor().max(0.0) as i32;
        let x1 = a[0].max(b[0]).max(c[0]).ceil().min(s - 1.0) as i32;
        let y0 = a[1].min(b[1]).min(c[1]).floor().max(0.0) as i32;
        let y1 = a[1].max(b[1]).max(c[1]).ceil().min(s - 1.0) as i32;
        let pos = |k: usize| {
            target
                .positions
                .get(t[k] as usize)
                .copied()
                .unwrap_or([0.0; 3])
        };
        let nor = |k: usize| {
            target
                .normals
                .get(t[k] as usize)
                .copied()
                .unwrap_or([0.0; 3])
        };
        for y in y0..=y1 {
            for x in x0..=x1 {
                let i = (y as usize) * (size as usize) + x as usize;
                if done[i] {
                    continue;
                }
                let (qx, qy) = (x as f32 + 0.5, y as f32 + 0.5);
                let w0 = ((b[0] - qx) * (c[1] - qy) - (b[1] - qy) * (c[0] - qx)) / area;
                let w1 = ((c[0] - qx) * (a[1] - qy) - (c[1] - qy) * (a[0] - qx)) / area;
                let w2 = 1.0 - w0 - w1;
                // A hair outside counts: neighbouring triangles share the edge texels.
                let inside = w0 >= -1e-3 && w1 >= -1e-3 && w2 >= -1e-3;
                let w = if inside {
                    [w0, w1, w2]
                } else if pass == 1 {
                    // A barycentric coordinate is the distance to its edge over the height on
                    // it; texels within `CONSERVATIVE` of every edge take the nearest point.
                    let len = |p: [f32; 2], q: [f32; 2]| (p[0] - q[0]).hypot(p[1] - q[1]);
                    let reach =
                        [len(b, c), len(c, a), len(a, b)].map(|l| CONSERVATIVE * l / area.abs());
                    if w0 < -reach[0] || w1 < -reach[1] || w2 < -reach[2] {
                        continue;
                    }
                    let w = [w0.max(0.0), w1.max(0.0), w2.max(0.0)];
                    let sum = (w[0] + w[1] + w[2]).max(1e-6);
                    w.map(|x| x / sum)
                } else {
                    continue;
                };
                let mut point = [0.0f32; 3];
                let mut normal = [0.0f32; 3];
                for k in 0..3 {
                    point = v3::add(point, v3::scale(pos(k), w[k]));
                    normal = v3::add(normal, v3::scale(nor(k), w[k]));
                }
                let normal = v3::normalize(normal);
                let hit = match direction(point, normal) {
                    Some(d) if outside > 0.0 => {
                        let d = v3::normalize(d);
                        grid.ray_ahead(
                            v3::add(point, v3::scale(d, outside)),
                            v3::scale(d, -1.0),
                            outside + max_distance,
                        )
                        .map(|mut h| {
                            h.distance = v3::len(v3::sub(h.point, point));
                            h
                        })
                        .or_else(|| grid.ray(point, d, max_distance))
                        .or_else(|| grid.nearest(point, max_distance))
                    }
                    Some(d) => grid
                        .ray(point, d, max_distance)
                        .or_else(|| grid.nearest(point, max_distance)),
                    None => grid.nearest(point, max_distance),
                };
                let host_normal = hit
                    .map(|h| host.normal_at(h.triangle, h.bary))
                    .unwrap_or([0.0; 3]);
                let texel = Texel {
                    point,
                    normal,
                    hit,
                    host_normal,
                };
                let colour = match (decide(&texel), hit) {
                    (Decision::Project, Some(h)) => {
                        out.projected += 1;
                        painted[i] = true;
                        let uv = host.uv_at(h.triangle, h.bary);
                        host_image.sample_bilinear(uv[0], uv[1])
                    }
                    (Decision::Shade(k), Some(h)) => {
                        out.projected += 1;
                        let uv = host.uv_at(h.triangle, h.bary);
                        host_image.sample_bilinear(uv[0], uv[1]).map(|c| c * k)
                    }
                    (Decision::Moved(c), _) => {
                        out.projected += 1;
                        painted[i] = true;
                        c
                    }
                    (Decision::Fill(c), _) => {
                        out.filled += 1;
                        c
                    }
                    (Decision::Reject(c, shade), _) => {
                        out.rejected += 1;
                        rejected.push((i, c, shade));
                        c
                    }
                    (Decision::Project | Decision::Shade(_), None) => {
                        out.filled += 1;
                        [0.5, 0.5, 0.5]
                    }
                };
                done[i] = true;
                out.covered += 1;
                rgba[i * 4..i * 4 + 4].copy_from_slice(&[
                    (colour[0].clamp(0.0, 1.0) * 255.0).round() as u8,
                    (colour[1].clamp(0.0, 1.0) * 255.0).round() as u8,
                    (colour[2].clamp(0.0, 1.0) * 255.0).round() as u8,
                    255,
                ]);
            }
        }
    }
    for (i, _, _) in &rejected {
        painted[*i] = true;
    }
    fill_rejected(&mut rgba, size, &painted, &rejected);
    pad(&mut rgba, size, 4);
    out.image = Image {
        width: size,
        height: size,
        rgba,
    };
    out
}

/// The rejected texels take the harmonic fill of their 4-neighbours among `done` (the painted
/// and the rejected texels; Gauss-Seidel, over-relaxed): rejected neighbours count with their
/// current value, the others not at all.
fn fill_rejected(rgba: &mut [u8], size: u32, done: &[bool], rejected: &[(usize, [f32; 3], f32)]) {
    if rejected.is_empty() {
        return;
    }
    let s = size as usize;
    let mut value: Vec<[f32; 3]> = (0..s * s)
        .map(|i| [0, 1, 2].map(|k| f32::from(rgba[i * 4 + k]) / 255.0))
        .collect();
    for &(i, c, _) in rejected {
        value[i] = c;
    }
    for _ in 0..REJECT_SWEEPS {
        for &(i, _, _) in rejected {
            let (x, y) = (i % s, i / s);
            let mut sum = [0.0f32; 3];
            let mut n = 0.0f32;
            let mut add = |j: usize| {
                if done[j] {
                    for k in 0..3 {
                        sum[k] += value[j][k];
                    }
                    n += 1.0;
                }
            };
            if x > 0 {
                add(i - 1);
            }
            if x + 1 < s {
                add(i + 1);
            }
            if y > 0 {
                add(i - s);
            }
            if y + 1 < s {
                add(i + s);
            }
            if n > 0.0 {
                let old = value[i];
                value[i] = [0, 1, 2].map(|k| old[k] + REJECT_RELAX * (sum[k] / n - old[k]));
            }
        }
    }
    for &(i, _, shade) in rejected {
        for k in 0..3 {
            rgba[i * 4 + k] = ((value[i][k] * shade).clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }
}

/// Grow the covered texels (alpha 255) into the empty ones `rounds` times.
fn pad(rgba: &mut [u8], size: u32, rounds: u32) {
    let s = size as i32;
    for _ in 0..rounds {
        let before = rgba.to_vec();
        for y in 0..s {
            for x in 0..s {
                let i = ((y * s + x) * 4) as usize;
                if before[i + 3] != 0 {
                    continue;
                }
                let mut sum = [0u32; 3];
                let mut n = 0u32;
                for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                    let (nx, ny) = (x + dx, y + dy);
                    if nx < 0 || ny < 0 || nx >= s || ny >= s {
                        continue;
                    }
                    let j = ((ny * s + nx) * 4) as usize;
                    if before[j + 3] != 0 {
                        for c in 0..3 {
                            sum[c] += u32::from(before[j + c]);
                        }
                        n += 1;
                    }
                }
                if let Some(r) = sum[0].checked_div(n) {
                    rgba[i] = r as u8;
                    rgba[i + 1] = (sum[1] / n) as u8;
                    rgba[i + 2] = (sum[2] / n) as u8;
                    rgba[i + 3] = 128; // padded, not covered
                }
            }
        }
    }
}

/// A debug texture for checking a bake: a checker of `cells` x `cells` in two greys, with a
/// coloured dot of radius `r` (in UV) at each of `dots`.
pub fn checker(width: u32, height: u32, cells: u32, dots: &[([f32; 2], [u8; 3])], r: f32) -> Image {
    let mut rgba = vec![0u8; (width as usize) * (height as usize) * 4];
    for y in 0..height {
        for x in 0..width {
            let u = (x as f32 + 0.5) / width as f32;
            let v = (y as f32 + 0.5) / height as f32;
            let cx = (u * cells as f32) as u32;
            let cy = (v * cells as f32) as u32;
            let mut c = if (cx + cy).is_multiple_of(2) {
                [235u8, 235, 235]
            } else {
                [60, 60, 60]
            };
            for (p, col) in dots {
                if (u - p[0]).hypot(v - p[1]) < r {
                    c = *col;
                }
            }
            let i = ((y as usize) * (width as usize) + x as usize) * 4;
            rgba[i..i + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
        }
    }
    Image {
        width,
        height,
        rgba,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used, clippy::unwrap_used)]
    use super::*;

    /// The host: a unit square in the z = 0 plane, UV = (x, y). The target: the same square
    /// 0.01 in front, with its UV layout mirrored in u and placed in tile 1 (u + 1). A texel of
    /// the target at UV (u, v) is the 3D point (1 - u, v), so it must read the host's checker at
    /// (1 - u, v).
    #[test]
    fn a_checker_bake_maps_known_points() {
        let hp = vec![
            [0.0f32, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
        ];
        let huv = [[0.0f32, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        let host = Surface::weld(&hp, &huv, &[[0, 1, 2], [0, 2, 3]], 1e-6);
        let grid = TriGrid::new(&host.positions, &host.triangles);
        let dot = ([0.25f32, 0.75], [255u8, 0, 0]);
        let img = checker(64, 64, 4, &[dot], 0.05);
        let tp: Vec<V3> = hp.iter().map(|p| [p[0], p[1], 0.01]).collect();
        let tuv: Vec<[f32; 2]> = huv.iter().map(|u| [2.0 - u[0], u[1]]).collect();
        let tn = vec![[0.0f32, 0.0, 1.0]; 4];
        let tris = [[0u32, 1, 2], [0, 2, 3]];
        let target = Target {
            positions: &tp,
            uvs: &tuv,
            normals: &tn,
            triangles: &tris,
        };
        let b = bake(
            &target,
            &Source {
                surface: &host,
                grid: &grid,
                image: &img,
            },
            32,
            0.1,
            0.0,
            |_, _| None,
            |_| Decision::Project,
        );
        // Along the normal: the same points.
        let r = bake(
            &target,
            &Source {
                surface: &host,
                grid: &grid,
                image: &img,
            },
            32,
            0.1,
            0.0,
            |_, n| Some(n),
            |_| Decision::Project,
        );
        assert_eq!(r.image.rgba, b.image.rgba);
        assert_eq!(b.covered, 32 * 32, "every texel once");
        assert_eq!(b.projected, b.covered);
        let at = |u: f32, v: f32| {
            let x = (u * 32.0) as usize;
            let y = (v * 32.0) as usize;
            let i = (y * 32 + x) * 4;
            [b.image.rgba[i], b.image.rgba[i + 1], b.image.rgba[i + 2]]
        };
        // The red dot at host (0.25, 0.75) is target UV (0.75, 0.75).
        assert_eq!(at(0.75, 0.75), [255, 0, 0]);
        assert_ne!(at(0.25, 0.75), [255, 0, 0]);
        // Checker cells: host cell (0, 0) is light, (1, 0) is dark; target u mirrors them.
        assert!(at(0.95, 0.05)[0] > 200);
        assert!(at(0.70, 0.05)[0] < 100);
    }

    /// FACE-02-30: rejected texels take their painted neighbours' colour (not a filled or a
    /// shaded neighbour's), times their shade.
    #[test]
    fn rejected_texels_fill_from_painted_neighbours() {
        let hp = vec![
            [0.0f32, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
        ];
        let huv = [[0.0f32, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        let host = Surface::weld(&hp, &huv, &[[0, 1, 2], [0, 2, 3]], 1e-6);
        let grid = TriGrid::new(&host.positions, &host.triangles);
        // A plain grey host (one checker cell).
        let img = checker(8, 8, 1, &[], 0.0);
        let tn = vec![[0.0f32, 0.0, 1.0]; 4];
        let tris = [[0u32, 1, 2], [0, 2, 3]];
        let target = Target {
            positions: &hp,
            uvs: &huv,
            normals: &tn,
            triangles: &tris,
        };
        let b = bake(
            &target,
            &Source {
                surface: &host,
                grid: &grid,
                image: &img,
            },
            32,
            0.1,
            0.05,
            |_, n| Some(n),
            |t| {
                let r = (t.point[0] - 0.5).hypot(t.point[1] - 0.5);
                if r < 0.2 {
                    Decision::Reject([1.0, 0.0, 0.0], 0.5)
                } else if t.point[0] < 0.1 {
                    Decision::Fill([0.0, 0.0, 1.0])
                } else {
                    Decision::Project
                }
            },
        );
        assert!(b.rejected > 0);
        let at = |x: usize, y: usize| {
            let i = (y * 32 + x) * 4;
            [b.image.rgba[i], b.image.rgba[i + 1], b.image.rgba[i + 2]]
        };
        // The host's light grey (235) at half: no red start colour left, no blue.
        let c = at(16, 16);
        assert!((c[0] as i32 - 118).abs() <= 3, "{c:?}");
        assert_eq!(c[0], c[1]);
        assert_eq!(c[1], c[2]);
    }

    #[test]
    fn a_fill_decision_wins_over_the_host() {
        let hp = vec![[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let huv = [[0.0f32, 0.0], [1.0, 0.0], [0.0, 1.0]];
        let host = Surface::weld(&hp, &huv, &[[0, 1, 2]], 1e-6);
        let grid = TriGrid::new(&host.positions, &host.triangles);
        let img = checker(8, 8, 2, &[], 0.0);
        let tn = vec![[0.0f32, 0.0, 1.0]; 3];
        let tris = [[0u32, 1, 2]];
        let target = Target {
            positions: &hp,
            uvs: &huv,
            normals: &tn,
            triangles: &tris,
        };
        let b = bake(
            &target,
            &Source {
                surface: &host,
                grid: &grid,
                image: &img,
            },
            16,
            0.1,
            0.0,
            |_, _| None,
            |_| Decision::Fill([0.0, 1.0, 0.0]),
        );
        assert_eq!(b.filled, b.covered);
        assert_eq!(&b.image.rgba[4..8], &[0, 255, 0, 255]);
    }
}
