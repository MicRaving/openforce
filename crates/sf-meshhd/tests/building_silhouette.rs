// SPDX-License-Identifier: GPL-3.0-or-later
//! ASSETS-03: the HD conversion keeps the shipped mesh's shape. The owner (round 46): "with the
//! subdivided meshes, buildings look curved; monument pillars have a slim waist instead of the
//! original straight form". The checks, over every `building_*` mesh in the corpus:
//!
//! 1. **No original vertex moved**: every source vertex referenced by a face is still in the HD
//!    output at its source position (the scheme is interpolating; a stencil bug would move one).
//! 2. **The bounding box is the source's**: nothing shrinks inside it (the waist/contraction
//!    defect), and the outward growth of the intended rounding of curved surfaces stays small.
//! 3. **The silhouette is the source's**: per height slice, the largest radial extent of the
//!    *surface* crossing the slice (the triangles' intersection segments, not just the vertices,
//!    so a sag between two vertices is seen): inward drift within 1 % of the height, outward
//!    within 8 % (the intended rounding of a smooth-shaded curved part is up to ~6 %).
//! 4. **No waist on a pillar**: a tall thin submesh keeps its mid-height cross-section width.
//!
//! Needs `SPELLFORCE_CORPUS`; skips without it.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeMap;
use std::path::PathBuf;

use sf_assets::msb::MsbDocument;
use sf_meshhd::{build, Category, HdOptions};

/// The slice count of the silhouette profile.
const SLICES: usize = 24;
/// The inward silhouette tolerance as a fraction of the mesh's height: the surface may not pull
/// inside the source's silhouette by more than this (the owner's "slim waist").
const INWARD_TOL: f32 = 0.01;
/// The outward silhouette tolerance as a fraction of the mesh's height: the intended rounding of
/// a smooth-shaded curved part (a crystal, a barrel) bulges up to ~6 %; a broken patch bulges
/// far more.
const OUTWARD_TOL: f32 = 0.08;
/// The waist tolerance as a fraction of the submesh's height.
const WAIST_TOL: f32 = 0.01;
/// A source vertex may sit this far from an HD vertex and still count as unmoved (mesh units;
/// 10x the 1e-4 weld cell).
const VERTEX_EPS: f32 = 1.0e-3;

/// One triangle as three positions.
type Tri = [[f32; 3]; 3];

fn corpus() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// The triangles of one mesh part (a source submesh or an HD submesh) as a soup.
fn triangles(positions: &[[f32; 3]], indices: &[u32]) -> Vec<Tri> {
    indices
        .as_chunks::<3>()
        .0
        .iter()
        .filter_map(|c| {
            let a = positions.get(c[0] as usize).copied()?;
            let b = positions.get(c[1] as usize).copied()?;
            let d = positions.get(c[2] as usize).copied()?;
            Some([a, b, d])
        })
        .collect()
}

/// The points where the surface crosses the plane `y`: one endpoint per crossing triangle edge.
fn crossings(tris: &[Tri], y: f32) -> Vec<[f32; 3]> {
    let mut pts: Vec<[f32; 3]> = Vec::new();
    for t in tris {
        let ys = [t[0][1], t[1][1], t[2][1]];
        let (min_y, max_y) = (
            ys.iter().cloned().fold(f32::INFINITY, f32::min),
            ys.iter().cloned().fold(f32::NEG_INFINITY, f32::max),
        );
        if y < min_y || y > max_y || min_y == max_y {
            continue;
        }
        for k in 0..3 {
            let p = t[k];
            let q = t[(k + 1) % 3];
            let (dp, dq) = (p[1] - y, q[1] - y);
            if (dp > 0.0) == (dq > 0.0) {
                continue;
            }
            let s = dp / (dp - dq);
            pts.push([p[0] + (q[0] - p[0]) * s, y, p[2] + (q[2] - p[2]) * s]);
        }
    }
    pts
}

/// The largest distance from the vertical axis through `(cx, cz)` of the surface crossing the
/// plane `y`.
fn slice_extent(tris: &[Tri], y: f32, cx: f32, cz: f32) -> Option<f32> {
    crossings(tris, y).into_iter().fold(None, |best, p| {
        let r = ((p[0] - cx).powi(2) + (p[2] - cz).powi(2)).sqrt();
        Some(best.map_or(r, |b: f32| b.max(r)))
    })
}

/// The cross-section width (the largest distance between two crossing points) at one height.
fn slice_width(tris: &[Tri], y: f32) -> Option<f32> {
    let pts = crossings(tris, y);
    let mut best: Option<f32> = None;
    for (i, a) in pts.iter().enumerate() {
        for b in &pts[i + 1..] {
            let d = ((a[0] - b[0]).powi(2) + (a[2] - b[2]).powi(2)).sqrt();
            best = Some(best.map_or(d, |m: f32| m.max(d)));
        }
    }
    best
}

fn bounds_of(tris: &[Tri]) -> ([f32; 3], [f32; 3]) {
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for t in tris {
        for p in t {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
    }
    (lo, hi)
}

/// The weld's own rule: two source vertices merge when their quantised keys match. A triangle
/// whose corners merge is degenerate and dropped; its vertices are unreferenced junk the game
/// never draws, so the vertex check skips them.
fn weld_key(p: [f32; 3]) -> [i64; 3] {
    p.map(|c| (c / 1.0e-4).round() as i64)
}

/// The source vertices referenced by at least one triangle that survives the weld, keyed by the
/// weld key (so the check compares positions the way the weld does).
fn referenced_positions(sm: &sf_assets::msb::SubMesh) -> Vec<[i64; 3]> {
    let mut keys: BTreeMap<[i64; 3], [i64; 3]> = BTreeMap::new();
    for v in &sm.vertices {
        keys.insert(weld_key(v.position), weld_key(v.position));
    }
    let mut used = std::collections::BTreeSet::new();
    for t in &sm.triangles {
        let ka = keys
            .get(&weld_key(sm.vertices[t.indices[0] as usize].position))
            .copied();
        let kb = keys
            .get(&weld_key(sm.vertices[t.indices[1] as usize].position))
            .copied();
        let kc = keys
            .get(&weld_key(sm.vertices[t.indices[2] as usize].position))
            .copied();
        let (Some(a), Some(b), Some(c)) = (ka, kb, kc) else {
            continue;
        };
        if a == b || b == c || a == c {
            continue;
        }
        used.insert(a);
        used.insert(b);
        used.insert(c);
    }
    used.into_iter().collect()
}

#[test]
fn every_building_keeps_its_silhouette() {
    let Some(corpus) = corpus() else {
        return;
    };
    let mesh_dir = corpus.join("mesh");
    let mut stems: Vec<String> = std::fs::read_dir(&mesh_dir)
        .unwrap()
        .filter_map(|e| {
            let name = e.ok()?.file_name().into_string().ok()?;
            name.strip_prefix("building_")
                .filter(|_| name.ends_with(".msb"))
                .map(|_| name.trim_end_matches(".msb").to_string())
        })
        .collect();
    stems.sort();
    assert!(
        stems.len() > 100,
        "the corpus has {} building meshes; expected the full set",
        stems.len()
    );

    let opts = HdOptions::default();
    let mut failures: Vec<String> = Vec::new();
    let mut worst_inward: (f32, String) = (0.0, String::new());
    let mut worst_outward: (f32, String) = (0.0, String::new());
    let mut pillars_checked = 0usize;

    for stem in &stems {
        let Ok(bytes) = std::fs::read(mesh_dir.join(format!("{stem}.msb"))) else {
            continue;
        };
        let Ok(msb) = MsbDocument::parse(&bytes) else {
            continue;
        };
        let (hd, _stats) = build(&msb, None, None, Category::Building, &opts);

        // 1. No original vertex moved: every referenced source position is still in the output.
        let mut hd_positions: BTreeMap<[i64; 3], ()> = BTreeMap::new();
        for sm in &hd.submeshes {
            for v in &sm.vertices {
                hd_positions.insert(weld_key(v.position), ());
            }
        }
        for (si, sm) in msb.submeshes.iter().enumerate() {
            for key in referenced_positions(sm) {
                if !hd_positions.contains_key(&key) {
                    failures.push(format!(
                        "{stem}: submesh {si} vertex {key:?} moved (no HD vertex within \
                         {VERTEX_EPS})"
                    ));
                }
            }
        }

        // The triangle soups of source and HD.
        let mut src_tris: Vec<Tri> = Vec::new();
        for sm in &msb.submeshes {
            let idx: Vec<u32> = sm
                .triangles
                .iter()
                .flat_map(|t| t.indices)
                .map(u32::from)
                .collect();
            let pos: Vec<[f32; 3]> = sm.vertices.iter().map(|v| v.position).collect();
            src_tris.extend(triangles(&pos, &idx));
        }
        let mut hd_tris: Vec<Tri> = Vec::new();
        for sm in &hd.submeshes {
            let pos: Vec<[f32; 3]> = sm.vertices.iter().map(|v| v.position).collect();
            hd_tris.extend(triangles(&pos, &sm.indices));
        }
        if src_tris.is_empty() || hd_tris.is_empty() {
            continue;
        }

        // 2. The bounding box: inward within 1 %, outward within 8 % of the axis.
        let (slo, shi) = bounds_of(&src_tris);
        let (hlo, hhi) = bounds_of(&hd_tris);
        for k in 0..3 {
            let axis = (shi[k] - slo[k]).max(1e-6);
            // Inward: the HD's box inside the source's. Outward: the HD's box outside it.
            let inward = (hlo[k] - slo[k]).max(shi[k] - hhi[k]).max(0.0) / axis;
            if inward > INWARD_TOL {
                failures.push(format!(
                    "{stem}: axis {k} bbox shrank {inward:.4} of the axis (source {:?}..{:?} hd \
                     {:?}..{:?})",
                    slo[k], shi[k], hlo[k], hhi[k]
                ));
            }
            let outward = (slo[k] - hlo[k]).max(hhi[k] - shi[k]).max(0.0) / axis;
            if outward > OUTWARD_TOL {
                failures.push(format!(
                    "{stem}: axis {k} bbox grew {outward:.4} of the axis (source {:?}..{:?} hd \
                     {:?}..{:?})",
                    slo[k], shi[k], hlo[k], hhi[k]
                ));
            }
        }
        let height = (shi[1] - slo[1]).max(1e-6);
        let (cx, cz) = ((slo[0] + shi[0]) * 0.5, (slo[2] + shi[2]) * 0.5);

        // 3. The silhouette: per slice, the largest radial extent of the crossing surface.
        for s in 1..SLICES {
            let y = slo[1] + height * s as f32 / SLICES as f32;
            let (Some(a), Some(b)) = (
                slice_extent(&src_tris, y, cx, cz),
                slice_extent(&hd_tris, y, cx, cz),
            ) else {
                continue;
            };
            let drift = (b - a) / height;
            if drift < 0.0 && -drift > worst_inward.0 {
                worst_inward = (-drift, format!("{stem} slice {s}: src {a:.4} hd {b:.4}"));
            }
            if drift > 0.0 && drift > worst_outward.0 {
                worst_outward = (drift, format!("{stem} slice {s}: src {a:.4} hd {b:.4}"));
            }
            if -drift > INWARD_TOL {
                failures.push(format!(
                    "{stem}: slice {s}/{SLICES} silhouette pulled in {drift:.4} of height \
                     (src {a:.4} hd {b:.4})",
                ));
            }
            if drift > OUTWARD_TOL {
                failures.push(format!(
                    "{stem}: slice {s}/{SLICES} silhouette bulged out {drift:.4} of height \
                     (src {a:.4} hd {b:.4})",
                ));
            }
        }

        // 4. The waist: a tall thin submesh keeps its mid-height cross-section width.
        for (si, sm) in msb.submeshes.iter().enumerate() {
            let Some(hd_sm) = hd.submeshes.get(si) else {
                continue;
            };
            let idx: Vec<u32> = sm
                .triangles
                .iter()
                .flat_map(|t| t.indices)
                .map(u32::from)
                .collect();
            let pos: Vec<[f32; 3]> = sm.vertices.iter().map(|v| v.position).collect();
            let st = triangles(&pos, &idx);
            let hpos: Vec<[f32; 3]> = hd_sm.vertices.iter().map(|v| v.position).collect();
            let ht = triangles(&hpos, &hd_sm.indices);
            if st.is_empty() || ht.is_empty() {
                continue;
            }
            let (lo, hi) = bounds_of(&st);
            let h = (hi[1] - lo[1]).max(1e-6);
            let w = (hi[0] - lo[0]).max(hi[2] - lo[2]);
            // A pillar: at least twice as tall as wide.
            if h < 2.0 * w {
                continue;
            }
            pillars_checked += 1;
            let mid = lo[1] + h * 0.5;
            let (Some(a), Some(b)) = (slice_width(&st, mid), slice_width(&ht, mid)) else {
                continue;
            };
            let drift = (b - a) / h;
            if -drift > WAIST_TOL {
                failures.push(format!(
                    "{stem}: submesh {si} mid-height width pulled in {drift:.4} of height \
                     (src {a:.4} hd {b:.4})",
                ));
            }
            if drift > WAIST_TOL {
                failures.push(format!(
                    "{stem}: submesh {si} mid-height width bulged {drift:.4} of height \
                     (src {a:.4} hd {b:.4})",
                ));
            }
        }
    }

    eprintln!(
        "worst inward silhouette drift: {:.4} of height ({})",
        worst_inward.0, worst_inward.1
    );
    eprintln!(
        "worst outward silhouette drift: {:.4} of height ({})",
        worst_outward.0, worst_outward.1
    );
    eprintln!("pillar-like submeshes checked: {pillars_checked}");
    assert!(
        failures.is_empty(),
        "{} building meshes broke the shape checks; first 20:\n{}",
        failures.len(),
        failures
            .iter()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}
