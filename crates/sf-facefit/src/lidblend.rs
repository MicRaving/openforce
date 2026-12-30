// SPDX-License-Identifier: GPL-3.0-or-later
//! The lid skin blended into the painted face (FACE-02-14). Everything here is **ours**.
//!
//! FACE-02-13 painted the lids one flat tone per eye with a per-texel switch between it and the
//! host's paint: a uniform patch with a ragged outline. The lid skin is now made on the insert's
//! surface itself, per welded template vertex (so it is continuous across the UV seams):
//!
//! - [`Graph::geodesic`]: the distance along the skin from the eye opening's loop - the lid's
//!   mask feathers out with it ([`feather`]), not with a threshold on the paint;
//! - [`Graph::membrane`]: the lid's colour is the host's paint where that paint is skin
//!   ([`trust`]: skin-hued, of skin brightness, off the painted eye) and a smooth membrane fill
//!   from the trusted colours around it where it is not - so it takes the surrounding skin's
//!   local mean and slope at its border and has no outline;
//! - [`DetailField`]: the cheek's fine paint detail (its brightness against a local blur), laid
//!   over the fill in mirrored tiles, so the lid is not a flat colour;
//! - [`lash_line`], [`lash_colour`]: the painted lash line on the upper margin and the darker
//!   edge of the lower lid; [`crease_shade`]: a slight crease shadow above the closed lid.

use crate::v3::{self, V3};
use std::cmp::Reverse;
use std::collections::BinaryHeap;

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Rec. 601 brightness.
pub fn lum(c: [f32; 3]) -> f32 {
    0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2]
}

/// `a` run to `b` by `t` (held to 0..1).
pub fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

/// The skin as a graph over welded vertices: each vertex's neighbours and the edge lengths.
pub struct Graph {
    neighbours: Vec<Vec<(u32, f32)>>,
}

impl Graph {
    /// The graph of `triangles` over `positions` (both in welded indices; out-of-range corners
    /// are skipped).
    pub fn new(positions: &[V3], triangles: &[[u32; 3]]) -> Graph {
        let n = positions.len();
        let mut neighbours: Vec<Vec<(u32, f32)>> = vec![Vec::new(); n];
        for t in triangles {
            for k in 0..3 {
                let (a, b) = (t[k] as usize, t[(k + 1) % 3] as usize);
                if a >= n || b >= n || a == b {
                    continue;
                }
                let d = v3::len(v3::sub(positions[a], positions[b]));
                if !neighbours[a].iter().any(|(x, _)| *x as usize == b) {
                    neighbours[a].push((b as u32, d));
                    neighbours[b].push((a as u32, d));
                }
            }
        }
        Graph { neighbours }
    }

    /// The number of vertices.
    pub fn len(&self) -> usize {
        self.neighbours.len()
    }

    /// Whether the graph has no vertices.
    pub fn is_empty(&self) -> bool {
        self.neighbours.is_empty()
    }

    /// The shortest distance along the edges from any of `seeds` (infinite where unreachable).
    pub fn geodesic(&self, seeds: &[u32]) -> Vec<f32> {
        let mut dist = vec![f32::INFINITY; self.len()];
        // Non-negative f32s order as their bit patterns.
        let mut heap = BinaryHeap::new();
        for s in seeds {
            if let Some(d) = dist.get_mut(*s as usize) {
                *d = 0.0;
                heap.push(Reverse((0u32, *s)));
            }
        }
        while let Some(Reverse((bits, v))) = heap.pop() {
            let d = f32::from_bits(bits);
            if d > dist[v as usize] {
                continue;
            }
            for (w, len) in &self.neighbours[v as usize] {
                let nd = d + len;
                if nd < dist[*w as usize] {
                    dist[*w as usize] = nd;
                    heap.push(Reverse((nd.to_bits(), *w)));
                }
            }
        }
        dist
    }

    /// A weighted membrane over the `free` vertices: each one minimises
    /// `trust * fidelity * |c - data|^2 + sum over its edges of |c - c_neighbour|^2`, the other
    /// vertices hold their `data`. Untrusted vertices take the smooth (harmonic) fill between
    /// the trusted ones and the fixed border; trusted ones stay near their data. Gauss-Seidel
    /// in index order (deterministic), `iterations` sweeps.
    pub fn membrane(
        &self,
        data: &[[f32; 3]],
        trust: &[f32],
        free: &[bool],
        fidelity: f32,
        iterations: usize,
    ) -> Vec<[f32; 3]> {
        let n = self.len();
        let mut c: Vec<[f32; 3]> = (0..n)
            .map(|v| data.get(v).copied().unwrap_or([0.0; 3]))
            .collect();
        let order: Vec<usize> = (0..n)
            .filter(|v| free.get(*v).copied().unwrap_or(false))
            .collect();
        // Start the free vertices from the trusted mean, not their data (a painted iris would
        // otherwise take many sweeps to wash out).
        let (mut mean, mut total) = ([0.0f32; 3], 0.0f32);
        for &v in &order {
            let t = trust.get(v).copied().unwrap_or(0.0).max(0.0);
            for k in 0..3 {
                mean[k] += c[v][k] * t;
            }
            total += t;
        }
        if total > 0.0 {
            for &v in &order {
                c[v] = mean.map(|x| x / total);
            }
        }
        for _ in 0..iterations {
            for &v in &order {
                let t = trust.get(v).copied().unwrap_or(0.0).max(0.0) * fidelity;
                let d = data.get(v).copied().unwrap_or([0.0; 3]);
                let mut sum = d.map(|x| x * t);
                let mut weight = t;
                for (w, _) in &self.neighbours[v] {
                    let cw = c[*w as usize];
                    for k in 0..3 {
                        sum[k] += cw[k];
                    }
                    weight += 1.0;
                }
                if weight > 0.0 {
                    c[v] = sum.map(|x| x / weight);
                }
            }
        }
        c
    }

    /// Averages each listed vertex with its listed neighbours `rounds` times (a light blur of
    /// sampled colours along the surface).
    pub fn smooth(&self, values: &mut [[f32; 3]], active: &[bool], rounds: usize) {
        for _ in 0..rounds {
            let before = values.to_vec();
            for v in 0..values.len().min(self.len()) {
                if !active.get(v).copied().unwrap_or(false) {
                    continue;
                }
                let mut sum = before[v];
                let mut n = 1.0;
                for (w, _) in &self.neighbours[v] {
                    if active.get(*w as usize).copied().unwrap_or(false) {
                        let b = before[*w as usize];
                        for k in 0..3 {
                            sum[k] += b[k];
                        }
                        n += 1.0;
                    }
                }
                values[v] = sum.map(|x| x / n);
            }
        }
    }
}

/// The lid skin's mask by geodesic distance from the opening's loop, in eye-opening widths
/// (ours): whole up to the first, gone from the second. The upper lid out to its crease
/// (measured on ICT's topology: ring 8 lies at 0.36 widths, ring 13 at 0.76), the lower one
/// on its margin and the painted lower lid below it (ring 2 at 0.06, ring 8 at 0.34).
pub const MASK_UPPER: (f32, f32) = (0.36, 0.7);
pub const MASK_LOWER: (f32, f32) = (0.12, 0.5);

/// The lid mask at geodesic distance `d` from the opening: whole to `full`, nothing from
/// `zero`, smooth between.
pub fn feather(d: f32, full: f32, zero: f32) -> f32 {
    1.0 - smoothstep(full, zero, d)
}

/// The lid mask of a vertex: by its geodesic distance `g` (opening widths) between the lower
/// and upper lid's ranges by its upper-lid share `upper`; whole from a third of
/// [`crate::lidpaint::LID_PURE`]'s way where the blink makes it lid skin (`lidness`); and the
/// upper lid's fold, hidden in the crease at rest (`facing`, its normal against the face's
/// forward, under ~55 degrees).
pub fn lid_mask(g: f32, upper: f32, lidness: f32, facing: f32) -> f32 {
    let u = upper.clamp(0.0, 1.0);
    let full = MASK_LOWER.0 + (MASK_UPPER.0 - MASK_LOWER.0) * u;
    let zero = MASK_LOWER.1 + (MASK_UPPER.1 - MASK_LOWER.1) * u;
    let by_distance = feather(g, full, zero);
    let by_blink = smoothstep(0.0, crate::lidpaint::LID_PURE, lidness);
    let fold = if u > 0.5 && lidness > 0.0 {
        1.0 - smoothstep(0.15, 0.55, facing)
    } else {
        0.0
    };
    by_distance.max(by_blink).max(fold)
}

/// Values made per welded vertex, handed to the insert's vertices through `source` (each
/// insert vertex's welded index): the copies of a vertex split by a UV seam take the same
/// value, so a texture baked from them is continuous across the seam. `missing` where the
/// source is out of range.
pub fn per_vertex<T: Copy>(welded: &[T], source: &[u32], missing: T) -> Vec<T> {
    source
        .iter()
        .map(|s| welded.get(*s as usize).copied().unwrap_or(missing))
        .collect()
}

/// How far a host paint `sample` near an eye is skin, 0..1, against the cheek's `reference`:
/// the hue (chromaticity) within about 0.08 of the cheek's, wholly gone from 0.16 (a painted
/// iris, a blue-grey lash or socket stroke, a white), and the brightness from 35-50 % up to
/// 115-130 % of the cheek's (a black lash line or brow, a white). `strict` 0..1 narrows both
/// toward the lower lid's (hue 0.035-0.075, brightness from 60-75 %; its skin varies in brightness, not in hue): a dark socket shading is
/// painted skin above the eye, but under it the painted lower lid and its lash strokes are
/// the eye's (ours).
pub fn trust(sample: [f32; 3], reference: [f32; 3], strict: f32) -> f32 {
    let s = strict.clamp(0.0, 1.0);
    let (ls, lr) = (lum(sample).max(1e-3), lum(reference).max(1e-3));
    let chroma: f32 = (0..3)
        .map(|k| (sample[k] / ls - reference[k] / lr).abs())
        .sum::<f32>()
        / 3.0;
    let hue = 1.0 - smoothstep(0.08 - 0.045 * s, 0.16 - 0.085 * s, chroma);
    let r = ls / lr;
    let bright = smoothstep(0.35 + 0.25 * s, 0.5 + 0.25 * s, r) * (1.0 - smoothstep(1.15, 1.3, r));
    hue * bright
}

/// The least and the most the upper lash line reaches past the lid's margin, opening widths
/// (ours; the most is the lid up to its crease, painted eyeshadow included).
pub const LASH_WIDTH: (f32, f32) = (0.07, 0.25);
/// How far the lower lash line reaches past the lid's margin, opening widths (ours: the lower
/// lashes are thin; at 0.05 the painted colour made a dark crescent of the lid under it).
pub const LOWER_LASH_WIDTH: f32 = 0.03;

/// How much of the lash line lies at the geodesic distance `d` from the opening (in opening
/// widths), 0..1, with `lash` the distance of the lid's visible margin (the template's ring 2)
/// and `upper` 0..1 the upper lid (FACE-02-54): whole from the opening to the margin, then a
/// gaussian of [`LOWER_LASH_WIDTH`] on the lower lid; on the upper one as wide as the line is painted
/// (`thick`, opening widths), within [`LASH_WIDTH`]. Ours.
pub fn lash_line(d: f32, lash: f32, upper: f32, thick: f32) -> f32 {
    let wide = thick.clamp(LASH_WIDTH.0, LASH_WIDTH.1);
    let reach = LOWER_LASH_WIDTH + (wide - LOWER_LASH_WIDTH) * upper.clamp(0.0, 1.0);
    let x = (d - lash).max(0.0) / reach;
    (-x * x).exp()
}

/// The lash line's colour on a lid of `skin`'s colour where the paint's lids end in `painted`
/// (FACE-02-54): the painted line, at three quarters of its strength on the lower lid (it is
/// the darkest paint of each column, and the lower lashes are thin), but at least 30 % darker
/// than the skin on the upper lid and 22 % on the lower one. Ours.
pub fn lash_colour(skin: [f32; 3], painted: Option<[f32; 3]>, upper: f32) -> [f32; 3] {
    let u = upper.clamp(0.0, 1.0);
    let least = skin.map(|c| c * (0.78 - 0.08 * u));
    match painted {
        Some(p) => {
            let p = mix(skin, p, 0.75 + 0.25 * u);
            if lum(p) < lum(least) {
                p
            } else {
                least
            }
        }
        None => least,
    }
}

/// The shadow of the closed lid's crease, `crease` 0..1 how much of it the texel is and `upper`
/// 0..1 the upper lid: 9 %. Ours.
pub fn crease_shade(upper: f32, crease: f32) -> f32 {
    1.0 - 0.09 * upper.clamp(0.0, 1.0) * crease.clamp(0.0, 1.0)
}

/// `x` folded into 0..1 as a mirrored tile of period 2 (continuous everywhere).
pub fn mirror(x: f32) -> f32 {
    let t = x.rem_euclid(2.0);
    if t > 1.0 {
        2.0 - t
    } else {
        t
    }
}

/// The cheek's fine paint detail: on an `n` x `n` grid over a square patch, the brightness of
/// the paint against its local blur, held to 0.8-1.25 (ours). Read in mirrored tiles, so any
/// face-plane position has a detail value and neighbouring positions continuous ones.
pub struct DetailField {
    n: usize,
    ratio: Vec<f32>,
}

impl DetailField {
    /// `sharp` and `blurred` are the paint and its local blur on the grid, row by row (`n * n`
    /// each). Missing samples read as no detail.
    pub fn new(n: usize, sharp: &[Option<[f32; 3]>], blurred: &[Option<[f32; 3]>]) -> Self {
        let ratio = (0..n * n)
            .map(|i| {
                match (
                    sharp.get(i).copied().flatten(),
                    blurred.get(i).copied().flatten(),
                ) {
                    (Some(s), Some(b)) => (lum(s) / lum(b).max(1e-3)).clamp(0.8, 1.25),
                    _ => 1.0,
                }
            })
            .collect();
        DetailField { n: n.max(1), ratio }
    }

    /// The detail at patch coordinates (`u`, `v`) in tiles (bilinear on the mirrored grid).
    pub fn at(&self, u: f32, v: f32) -> f32 {
        let last = (self.n - 1) as f32;
        let (x, y) = (mirror(u) * last, mirror(v) * last);
        let (x0, y0) = (x.floor() as usize, y.floor() as usize);
        let (x1, y1) = ((x0 + 1).min(self.n - 1), (y0 + 1).min(self.n - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let r = |i: usize, j: usize| self.ratio.get(j * self.n + i).copied().unwrap_or(1.0);
        let top = r(x0, y0) + (r(x1, y0) - r(x0, y0)) * fx;
        let bottom = r(x0, y1) + (r(x1, y1) - r(x0, y1)) * fx;
        top + (bottom - top) * fy
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A strip of quads along x, its vertices welded (no seams).
    fn strip(n: usize) -> (Vec<V3>, Vec<[u32; 3]>) {
        let mut p = Vec::new();
        for i in 0..=n {
            p.push([i as f32, 0.0, 0.0]);
            p.push([i as f32, 1.0, 0.0]);
        }
        let mut t = Vec::new();
        for i in 0..n as u32 {
            let (a, b, c, d) = (2 * i, 2 * i + 1, 2 * i + 2, 2 * i + 3);
            t.push([a, c, b]);
            t.push([b, c, d]);
        }
        (p, t)
    }

    #[test]
    fn the_geodesic_runs_along_the_surface() {
        let (p, t) = strip(10);
        let g = Graph::new(&p, &t).geodesic(&[0, 1]);
        for i in 0..=10 {
            assert!((g[2 * i] - i as f32).abs() < 1e-5, "{i}: {}", g[2 * i]);
        }
    }

    #[test]
    fn an_untrusted_hole_is_filled_smoothly_from_its_border_and_trust_is_kept() {
        let (p, t) = strip(20);
        let graph = Graph::new(&p, &t);
        // A ramp from dark to light with a magenta stroke in the middle nobody trusts.
        let mut data: Vec<[f32; 3]> = p.iter().map(|q| [q[0] / 20.0; 3]).collect();
        let mut trust = vec![1.0f32; p.len()];
        for v in 16..26 {
            data[v] = [1.0, 0.0, 1.0];
            trust[v] = 0.0;
        }
        let free: Vec<bool> = (0..p.len()).map(|v| v >= 2 && v < p.len() - 2).collect();
        let c = graph.membrane(&data, &trust, &free, 8.0, 2000);
        for (v, q) in p.iter().enumerate() {
            let want = q[0] / 20.0;
            for k in 0..3 {
                assert!((c[v][k] - want).abs() < 0.03, "{v}: {:?} want {want}", c[v]);
            }
        }
    }

    /// A strip of quads whose middle column is split by a UV seam: the insert has two copies
    /// of each seam vertex (the second half's triangles name the copies), `source` welds them.
    #[test]
    fn the_blend_mask_is_continuous_across_a_uv_seam() {
        let n = 12usize;
        let (welded_pos, welded_tris) = strip(n);
        let seam = n / 2;
        // Insert vertices: all welded ones, then a copy of the seam column's two vertices.
        let mut source: Vec<u32> = (0..welded_pos.len() as u32).collect();
        let copies = [welded_pos.len() as u32, welded_pos.len() as u32 + 1];
        source.push((2 * seam) as u32);
        source.push((2 * seam + 1) as u32);
        let insert_tris: Vec<[u32; 3]> = welded_tris
            .iter()
            .enumerate()
            .map(|(i, t)| {
                if i / 2 >= seam {
                    t.map(|v| {
                        if v as usize == 2 * seam {
                            copies[0]
                        } else if v as usize == 2 * seam + 1 {
                            copies[1]
                        } else {
                            v
                        }
                    })
                } else {
                    *t
                }
            })
            .collect();
        // The mask from the opening at the strip's start, made on the welded graph.
        let graph = Graph::new(&welded_pos, &welded_tris);
        let g: Vec<f32> = graph
            .geodesic(&[0, 1])
            .into_iter()
            .map(|d| d / n as f32)
            .collect();
        let mask: Vec<f32> = g.iter().map(|d| lid_mask(*d, 1.0, 0.0, 1.0)).collect();
        assert!(
            mask.iter().any(|m| *m > 0.0 && *m < 1.0),
            "the seam lies in the feather"
        );
        let per = per_vertex(&mask, &source, 0.0);
        // Both sides of the seam see the same value at each seam vertex.
        for (orig, copy) in [(2 * seam, copies[0]), (2 * seam + 1, copies[1])] {
            assert_eq!(per[orig], per[copy as usize]);
        }
        // And through the seam the mask steps as it does on the unsplit strip: the seam adds
        // no jump.
        let c = copies[0] as usize;
        assert_eq!(
            per[c] - per[2 * seam - 2],
            mask[2 * seam] - mask[2 * seam - 2]
        );
        assert_eq!(
            per[2 * seam + 2] - per[c],
            mask[2 * seam + 2] - mask[2 * seam]
        );
        // Made on the unwelded graph instead, the seam would cut the strip: the far side is
        // unreachable (the defect the welding prevents).
        let unwelded_pos: Vec<V3> = source.iter().map(|s| welded_pos[*s as usize]).collect();
        let split = Graph::new(&unwelded_pos, &insert_tris).geodesic(&[0, 1]);
        assert!(split[2 * seam + 2].is_infinite());
    }

    #[test]
    fn the_feather_is_whole_inside_and_gone_outside() {
        assert_eq!(feather(0.1, 0.2, 0.4), 1.0);
        assert_eq!(feather(0.5, 0.2, 0.4), 0.0);
        let mid = feather(0.3, 0.2, 0.4);
        assert!((mid - 0.5).abs() < 1e-5);
    }

    #[test]
    fn skin_is_trusted_and_eye_paint_is_not() {
        let cheek = [0.62, 0.48, 0.4];
        assert!(trust(cheek.map(|x| x * 0.7), cheek, 0.0) > 0.99); // socket shading
        assert!(trust(cheek.map(|x| x * 0.55), cheek, 1.0) < 0.01); // painted lower lid
        assert!(trust([0.05, 0.5, 0.1], cheek, 0.0) < 0.01); // iris
        assert!(trust([0.03, 0.03, 0.03], cheek, 0.0) < 0.01); // lash line
        assert!(trust([0.9, 0.9, 0.88], cheek, 0.0) < 0.01); // painted white
        assert!(trust([0.42, 0.42, 0.48], cheek, 0.0) < 0.01); // blue-grey stroke
        assert!(trust([1.0, 0.0, 1.0], cheek, 0.0) < 0.01); // magenta
    }

    #[test]
    fn the_lash_line_is_on_the_margin_and_soft() {
        assert_eq!(lash_line(0.0, 0.05, 1.0, 0.0), 1.0);
        assert_eq!(lash_line(0.05, 0.05, 0.0, 0.0), 1.0);
        assert!(lash_line(0.12, 0.05, 1.0, 0.0) > lash_line(0.12, 0.05, 0.0, 0.0));
        assert!(lash_line(0.25, 0.05, 1.0, 0.0) < 0.01);
        // Eyeshadow makes it wider, on the upper lid alone.
        assert!(lash_line(0.25, 0.05, 1.0, 0.2) > 0.3);
        assert_eq!(
            lash_line(0.12, 0.05, 0.0, 0.2),
            lash_line(0.12, 0.05, 0.0, 0.0)
        );
        assert!(crease_shade(1.0, 1.0) < 0.95);
        assert_eq!(crease_shade(0.0, 1.0), 1.0);
    }

    #[test]
    fn the_lash_line_takes_the_painted_colour_where_it_is_dark() {
        let skin = [0.6, 0.45, 0.36];
        let black = [0.05, 0.04, 0.05];
        assert!((lum(lash_colour(skin, Some(black), 1.0)) - lum(black)).abs() < 1e-5);
        let lower = lum(lash_colour(skin, Some(black), 0.0));
        assert!(lower > lum(black) && lower < 0.5 * lum(skin));
        // Lids painted without a line still end in a darker edge.
        for painted in [Some(skin), None] {
            assert!((lum(lash_colour(skin, painted, 1.0)) / lum(skin) - 0.7).abs() < 1e-3);
        }
    }

    #[test]
    fn the_detail_field_tiles_without_a_jump() {
        let n = 8;
        let sharp: Vec<Option<[f32; 3]>> = (0..n * n)
            .map(|i| Some([0.4 + 0.02 * (i % 5) as f32; 3]))
            .collect();
        let blurred = vec![Some([0.44; 3]); n * n];
        let f = DetailField::new(n, &sharp, &blurred);
        for x in [0.0f32, 1.0, 2.0, -1.0] {
            let (a, b) = (f.at(x - 1e-4, 0.3), f.at(x + 1e-4, 0.3));
            assert!((a - b).abs() < 1e-2, "{x}: {a} {b}");
        }
    }
}
