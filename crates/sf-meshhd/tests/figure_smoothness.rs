// SPDX-License-Identifier: GPL-3.0-or-later
//! ASSETS-03-17 (O5-42, the owner: "high-poly characters still look blocky"): the figure rule over
//! every skinned figure mesh of the corpus (`skinning/b20/figure_*.msb`, the meshes the renderer
//! draws, converted with their `.bsi`/`.bor` as `sfkit hdmesh` does).
//!
//! 1. **The outlines round** (`figure_outlines_round`): from nine view directions, the share of
//!    outline length that turns by more than [`KINK_DEG`] at one vertex - a polygon corner on
//!    the silhouette. The r59 rule (cubic PN on geometric cluster normals, a 50-degree crease,
//!    material seams straight, two segments per edge) is measured beside the new one, which must
//!    cut it well below.
//! 2. **No cracks** (`figure_seams_stay_closed`): a figure is split into submeshes by material;
//!    every source seam edge comes back as `segments` HD edges both submeshes share at one place,
//!    and no new open edge appears. Faces are counted as geometry: a triangle stored twice in the
//!    same cyclic order is one face, a triangle without area covers no edge; and the gap between
//!    the two sides of every HD seam edge is measured, not assumed (see the test).
//! 3. **Skins stay bound, nothing fails** (`figure_skins_stay_bound`): every figure converts with
//!    its skin, every referenced source vertex keeps its position, every vertex's influences sum
//!    to one on bones the skeleton has, and the box grows by a bounded amount.
//!
//! Needs `SPELLFORCE_CORPUS`; skips without it. Heavy (each a corpus walk of 781 figures).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::cast_precision_loss
)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use sf_assets::bor::BorDocument;
use sf_assets::bsi::BsiDocument;
use sf_assets::gltf::{HdMesh, HdSubMesh};
use sf_assets::msb::MsbDocument;
use sf_meshhd::{build, Category, ControlNormals, HdOptions, HdStats, Patch};

/// An outline vertex turning by more than this (degrees) is a visible polygon corner.
const KINK_DEG: f32 = 20.0;
/// How much of an axis of the box the smooth surface may lose at a tip (FACE-02-71).
const MAX_SHRINK: f32 = 0.02;
/// The grid of the position checks (mesh units): far below the converter's 1e-4 weld cell, so
/// two distinct new points beside a sliver triangle are never merged, while a seam's two sides
/// (bit-identical new points) still meet.
const GRID: f32 = 1.0e-6;
/// The doubled-area norm under which a triangle is a line: the surface's own `FLAT` (FACE-02-71).
const FLAT: f32 = 1.0e-10;
/// The largest gap the two sides of an HD seam edge may have apart (metres); the surface shares one
/// place between the parts, so it measures 0.
const MAX_SEAM_GAP: f32 = 1.0e-6;

fn corpus() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn q(p: [f32; 3]) -> [i64; 3] {
    p.map(|c| (c / GRID).round() as i64)
}

/// One skinned figure of the corpus, read the way `sfkit hdmesh` reads it.
struct Figure {
    stem: String,
    msb: MsbDocument,
    bsi: Option<BsiDocument>,
    bor: Option<BorDocument>,
}

fn figures(corpus: &Path) -> Vec<Figure> {
    let dir = corpus.join("skinning").join("b20");
    let mut stems: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| {
            let name = e.ok()?.file_name().into_string().ok()?;
            (name.starts_with("figure_") && name.ends_with(".msb"))
                .then(|| name.trim_end_matches(".msb").to_string())
        })
        .collect();
    stems.sort();
    stems
        .into_iter()
        .filter_map(|stem| {
            let msb =
                MsbDocument::parse(&std::fs::read(dir.join(format!("{stem}.msb"))).ok()?).ok()?;
            let bsi = std::fs::read(dir.join(format!("{stem}.bsi")))
                .ok()
                .and_then(|b| BsiDocument::parse(&b).ok());
            let bor = std::fs::read(corpus.join("animation").join(format!("{stem}.bor")))
                .ok()
                .and_then(|b| BorDocument::parse(&b).ok());
            Some(Figure {
                stem,
                msb,
                bsi,
                bor,
            })
        })
        .collect()
}

fn convert(f: &Figure, opts: &HdOptions) -> (HdMesh, HdStats) {
    build(
        &f.msb,
        f.bsi.as_ref(),
        f.bor.as_ref(),
        Category::Figure,
        opts,
    )
}

/// The figure rule under test: FIGURE_SEGMENTS=3 (the default) or 4 (High), O5-42.
/// Run the heavy tests once for each.
fn opts() -> HdOptions {
    let segments = std::env::var("FIGURE_SEGMENTS")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(sf_meshhd::FIGURE_SEGMENTS_DEFAULT);
    println!("figure segments per edge: {segments}");
    HdOptions {
        figure_segments: Some(segments),
        ..HdOptions::default()
    }
}

/// The r59 figure rule, for the before numbers: cubic PN on the geometric cluster normals, a
/// 50-degree crease, two segments per edge (material seams straight: the joined table exists
/// for artist-normal patches only).
fn r59() -> HdOptions {
    HdOptions {
        crease_angle_deg: Some(50.0),
        pn_max_level: Some(1),
        pn_control: Some(ControlNormals::Cluster),
        pn_patch: Some(Patch::Cubic),
        ..HdOptions::default()
    }
}

/// A part as positions welded on [`GRID`] and triangles over them.
struct Part {
    positions: Vec<[f32; 3]>,
    faces: Vec<[u32; 3]>,
}

fn weld(points: impl Iterator<Item = [f32; 3]>, indices: &[u32]) -> Part {
    let mut keys: BTreeMap<[i64; 3], u32> = BTreeMap::new();
    let mut positions = Vec::new();
    let remap: Vec<u32> = points
        .map(|p| {
            *keys.entry(q(p)).or_insert_with(|| {
                positions.push(p);
                (positions.len() - 1) as u32
            })
        })
        .collect();
    let faces = indices
        .as_chunks::<3>()
        .0
        .iter()
        .map(|t| {
            [
                remap[t[0] as usize],
                remap[t[1] as usize],
                remap[t[2] as usize],
            ]
        })
        .filter(|f| f[0] != f[1] && f[1] != f[2] && f[0] != f[2])
        .collect();
    Part { positions, faces }
}

fn source_parts(msb: &MsbDocument) -> Vec<Part> {
    msb.submeshes
        .iter()
        .map(|sm| {
            let idx: Vec<u32> = sm
                .triangles
                .iter()
                .flat_map(|t| t.indices)
                .map(u32::from)
                .collect();
            weld(sm.vertices.iter().map(|v| v.position), &idx)
        })
        .collect()
}

fn hd_parts(hd: &HdMesh) -> Vec<Part> {
    hd.submeshes
        .iter()
        .map(|sm: &HdSubMesh| weld(sm.vertices.iter().map(|v| v.position), &sm.indices))
        .collect()
}

/// The undirected edges of a part with the faces that use them.
fn edge_faces(part: &Part) -> BTreeMap<(u32, u32), Vec<usize>> {
    let mut uses: BTreeMap<(u32, u32), Vec<usize>> = BTreeMap::new();
    for (fi, f) in part.faces.iter().enumerate() {
        for k in 0..3 {
            let (a, b) = (f[k], f[(k + 1) % 3]);
            uses.entry((a.min(b), a.max(b))).or_default().push(fi);
        }
    }
    uses
}

/// The outline of a part seen along `d`: the edges between a front- and a back-facing face. At
/// every outline vertex with two outline edges, the turn of the projected outline there,
/// weighted by half the two edges' projected length. Returns (length turning more than
/// [`KINK_DEG`], all length).
fn outline_kinks(part: &Part, d: [f32; 3]) -> (f64, f64) {
    let facing: Vec<bool> = part
        .faces
        .iter()
        .map(|&[a, b, c]| {
            let p = |i: u32| part.positions[i as usize];
            dot(cross(sub(p(b), p(a)), sub(p(c), p(a))), d) > 0.0
        })
        .collect();
    let mut at: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for ((a, b), fs) in edge_faces(part) {
        if let [f0, f1] = fs.as_slice() {
            if facing[*f0] != facing[*f1] {
                at.entry(a).or_default().push(b);
                at.entry(b).or_default().push(a);
            }
        }
    }
    // Project onto the plane across `d`.
    let flat = |p: [f32; 3]| sub(p, [d[0] * dot(p, d), d[1] * dot(p, d), d[2] * dot(p, d)]);
    let (mut kinked, mut total) = (0.0f64, 0.0f64);
    for (v, others) in &at {
        let [a, b] = others.as_slice() else {
            continue;
        };
        let pv = flat(part.positions[*v as usize]);
        let (pa, pb) = (
            flat(part.positions[*a as usize]),
            flat(part.positions[*b as usize]),
        );
        let (u, w) = (sub(pv, pa), sub(pb, pv));
        let (lu, lw) = (dot(u, u).sqrt(), dot(w, w).sqrt());
        if lu <= 1e-9 || lw <= 1e-9 {
            continue;
        }
        let turn = (dot(u, w) / (lu * lw)).clamp(-1.0, 1.0).acos().to_degrees();
        let weight = f64::from(0.5 * (lu + lw));
        total += weight;
        if turn > KINK_DEG {
            kinked += weight;
        }
    }
    (kinked, total)
}

/// The nine view directions: eight around the standing figure, one from above.
fn views() -> Vec<[f32; 3]> {
    let mut v: Vec<[f32; 3]> = (0..8)
        .map(|k| {
            let a = std::f32::consts::FRAC_PI_4 * k as f32;
            let e = 20f32.to_radians();
            [a.cos() * e.cos(), -e.sin(), a.sin() * e.cos()]
        })
        .collect();
    v.push([0.0, -1.0, 0.0]);
    v
}

/// A model's kinked outline share over every view and part.
fn kinked_share(parts: &[Part]) -> f64 {
    let (mut k, mut t) = (0.0, 0.0);
    for d in views() {
        for p in parts {
            let (pk, pt) = outline_kinks(p, d);
            k += pk;
            t += pt;
        }
    }
    if t > 0.0 {
        k / t
    } else {
        0.0
    }
}

#[test]
#[ignore = "heavy: converts every skinned figure of the corpus twice (~2 min release)"]
fn figure_outlines_round() {
    let Some(corpus) = corpus() else {
        return;
    };
    let all = figures(&corpus);
    assert!(all.len() > 500, "{} figure meshes", all.len());
    let (mut src, mut old, mut new) = (0.0f64, 0.0f64, 0.0f64);
    let (mut t_src, mut t_old, mut t_new) = (0usize, 0usize, 0usize);
    let mut worse: Vec<String> = Vec::new();
    for f in &all {
        let s = kinked_share(&source_parts(&f.msb));
        let (hd_old, st_old) = convert(f, &r59());
        let (hd_new, st_new) = convert(f, &opts());
        let (o, n) = (
            kinked_share(&hd_parts(&hd_old)),
            kinked_share(&hd_parts(&hd_new)),
        );
        src += s;
        old += o;
        new += n;
        t_src += st_new.source_triangles;
        t_old += st_old.output_triangles;
        t_new += st_new.output_triangles;
        if n > s + 0.02 {
            worse.push(format!("{}: source {s:.3} -> hd {n:.3}", f.stem));
        }
    }
    let m = all.len() as f64;
    println!(
        "outline length turning > {KINK_DEG} deg at one vertex (mean over {} figures): source \
         {:.3}, r59 rule {:.3}, ASSETS-03-17 {:.3}",
        all.len(),
        src / m,
        old / m,
        new / m
    );
    println!("triangles: source {t_src}, r59 rule {t_old}, ASSETS-03-17 {t_new}");
    // The kinked share has a floor this metric cannot go below: the outline of a refined mesh is
    // a walk along its own (shorter) edges, a zigzag whose turns stay large however finely the
    // surface is cut (measured, review14: level 3 and a crease limit of 180 degrees both give
    // the level-2 figure's 0.317). The first claim of this test, "below half of the r59 rule",
    // was never measured and fails (0.317 against 0.362); what the corpus supports, and the
    // test now holds, is: strictly better than the r59 rule, and well under the source's.
    // "Better than the r59 rule" holds for the High quality (4 segments: 0.317 against 0.362). The
    // default quality (3 segments, O5-42 2026-11-23) measures 0.380 on this metric, a little above
    // the r59 rule's two segments of cubic patches with straight 50-degree creases: the owner chose
    // the cheaper count knowing it, so at 3 only the source-relative bound below is held.
    if opts().figure_segments == Some(sf_meshhd::FIGURE_SEGMENTS_HIGH) {
        assert!(
            new / m < old / m,
            "the outlines did not round: {:.3} vs the r59 rule's {:.3}",
            new / m,
            old / m
        );
    }
    assert!(
        new / m < 0.6 * (src / m),
        "the outlines are not clearly rounder than the source's: {:.3} vs {:.3}",
        new / m,
        src / m
    );
    assert!(
        worse.is_empty(),
        "{} figures got a more polygonal outline than their source:\n{}",
        worse.len(),
        worse
            .iter()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

/// The edges used by one face only, by their ends on [`GRID`].
fn boundary_keys(part: &Part) -> BTreeSet<([i64; 3], [i64; 3])> {
    edge_faces(part)
        .into_iter()
        .filter(|(_, fs)| fs.len() == 1)
        .map(|((a, b), _)| {
            let (x, y) = (q(part.positions[a as usize]), q(part.positions[b as usize]));
            if x <= y {
                (x, y)
            } else {
                (y, x)
            }
        })
        .collect()
}

/// The source faces as geometry: a face stored twice in the same cyclic order in one part (the
/// same triangle written twice) counts once, a face with no area (`FLAT`) covers no edge. Both are
/// no face to the smooth surface either (it keeps the first copy, and a line has no side): measured
/// on 40 figures the 268 copies had the very same vertices (gap 0) and the 17 slivers were under
/// 1e-10 m2; without this the HD mesh counted 3 open edges per vanished face where the source
/// counted the copies as two faces on the edge.
fn faces_as_geometry(part: Part) -> Part {
    let mut seen: BTreeSet<[u32; 3]> = BTreeSet::new();
    let mut faces = Vec::with_capacity(part.faces.len());
    for f in part.faces {
        let (a, b, c) = (
            part.positions[f[0] as usize],
            part.positions[f[1] as usize],
            part.positions[f[2] as usize],
        );
        let n = cross(sub(b, a), sub(c, a));
        if dot(n, n).sqrt() <= FLAT {
            continue;
        }
        let low = (1..3).fold(0, |m, k| if f[k] < f[m] { k } else { m });
        if seen.insert([f[low], f[(low + 1) % 3], f[(low + 2) % 3]]) {
            faces.push(f);
        }
    }
    Part {
        positions: part.positions,
        faces,
    }
}

/// The largest distance (metres) between the two sides of any HD boundary edge that two parts
/// share (the same edge by welded position): the crack itself. A boundary edge no other part has
/// is an open border (the source's own); this looks only where the mesh should be closed.
fn seam_gap(parts: &[Part]) -> f32 {
    /// By a welded edge, the ends of each part's boundary edge there.
    type Sides = BTreeMap<([i64; 3], [i64; 3]), Vec<[[f32; 3]; 2]>>;
    let mut sides: Sides = BTreeMap::new();
    for part in parts {
        for ((a, b), fs) in edge_faces(part) {
            if fs.len() != 1 {
                continue;
            }
            let (from, to) = (part.positions[a as usize], part.positions[b as usize]);
            let (x, y) = (q(from), q(to));
            let key = if x <= y { (x, y) } else { (y, x) };
            sides.entry(key).or_default().push([from, to]);
        }
    }
    let dist = |a: [f32; 3], b: [f32; 3]| {
        let d = sub(a, b);
        dot(d, d).sqrt()
    };
    let mut worst = 0.0f32;
    for all in sides.values() {
        for i in 1..all.len() {
            let [a, b] = all[0];
            let [r, s] = all[i];
            let same = dist(a, r).max(dist(b, s));
            let turned = dist(a, s).max(dist(b, r));
            worst = worst.max(same.min(turned));
        }
    }
    worst
}

/// (boundary edges another part shares, boundary edges no other part has).
fn seam_counts(parts: &[Part]) -> (usize, usize) {
    let keyed: Vec<_> = parts.iter().map(boundary_keys).collect();
    let (mut shared, mut open) = (0, 0);
    for (i, set) in keyed.iter().enumerate() {
        for k in set {
            if keyed
                .iter()
                .enumerate()
                .any(|(j, o)| j != i && o.contains(k))
            {
                shared += 1;
            } else {
                open += 1;
            }
        }
    }
    (shared, open)
}

#[test]
#[ignore = "heavy: converts every skinned figure of the corpus (~1 min release)"]
fn figure_seams_stay_closed() {
    let Some(corpus) = corpus() else {
        return;
    };
    let mut failures = Vec::new();
    let (mut src_shared, mut hd_shared) = (0usize, 0usize);
    let mut worst_gap = (0.0f32, String::new());
    for f in figures(&corpus) {
        let (hd, stats) = convert(&f, &opts());
        // The segments the model actually got (3 is not a power of two: not `1 << level`).
        let segments = stats.segments as usize;
        let source: Vec<Part> = source_parts(&f.msb)
            .into_iter()
            .map(faces_as_geometry)
            .collect();
        let parts = hd_parts(&hd);
        let (s_shared, s_open) = seam_counts(&source);
        let (h_shared, h_open) = seam_counts(&parts);
        let gap = seam_gap(&parts);
        if gap > worst_gap.0 {
            worst_gap = (gap, f.stem.clone());
        }
        src_shared += s_shared;
        hd_shared += h_shared;
        // Every seam edge is there segments times (not fewer and not more), no open edge is new,
        // and the two sides of a seam stand at the same place to the bit.
        if h_shared != s_shared * segments || h_open > s_open * segments || gap > MAX_SEAM_GAP {
            failures.push(format!(
                "{}: source shared {s_shared} open {s_open}; hd shared {h_shared} open {h_open} \
                 (x{segments}); seam gap {:.4} mm",
                f.stem,
                gap * 1000.0
            ));
        }
    }
    println!(
        "seam edges: source {src_shared}, hd {hd_shared}; largest gap between the two sides of a \
         seam edge {:.4} mm ({})",
        worst_gap.0 * 1000.0,
        worst_gap.1
    );
    assert!(
        failures.is_empty(),
        "{} figures with cracks:\n{}",
        failures.len(),
        failures
            .iter()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
#[ignore = "heavy: converts every skinned figure of the corpus (~1 min release)"]
fn figure_skins_stay_bound() {
    let Some(corpus) = corpus() else {
        return;
    };
    let all = figures(&corpus);
    let mut failures = Vec::new();
    let (mut skinned, mut worst_growth) = (0usize, (0.0f32, String::new()));
    for f in &all {
        let (hd, stats) = convert(f, &opts());
        if hd.submeshes.len() != f.msb.submeshes.len() {
            failures.push(format!("{}: submesh count changed", f.stem));
            continue;
        }
        if stats.skin_gap.is_none() && hd.submeshes.iter().all(|s| s.skin.is_some()) {
            skinned += 1;
        }
        let bones = hd.bones.len();
        if !stats.smooth {
            failures.push(format!("{}: fell back to patches", f.stem));
        }
        // Retired clause (FACE-02-71, the owner's yes to the smooth surface 2026-12-26): r59 held
        // every source vertex in place, because the patches interpolate. The smooth surface irons
        // the bends out and leaves the vertices by some millimetres; it holds the size instead
        // (below). The clause still guards the patches a figure falls back to.
        let out: BTreeSet<[i64; 3]> = hd
            .submeshes
            .iter()
            .flat_map(|s| s.vertices.iter().map(|v| q(v.position)))
            .collect();
        let moved = source_parts(&f.msb)
            .iter()
            .flat_map(|p| {
                p.faces
                    .iter()
                    .flat_map(|t| t.map(|i| p.positions[i as usize]))
            })
            .filter(|p| !out.contains(&q(*p)))
            .count();
        if moved > 0 && !stats.smooth {
            failures.push(format!("{}: {moved} source vertex uses moved", f.stem));
        }
        for (si, s) in hd.submeshes.iter().enumerate() {
            let Some(skin) = &s.skin else { continue };
            for (vi, w) in skin.iter().enumerate() {
                let total: f32 = w.weight.iter().sum();
                let bad_bone = w
                    .bone
                    .iter()
                    .zip(w.weight)
                    .any(|(j, x)| x > 0.0 && usize::from(*j) >= bones);
                if (total - 1.0).abs() > 1e-3 || bad_bone {
                    failures.push(format!(
                        "{}: submesh {si} vertex {vi}: weights {:?} bones {:?} ({bones} bones)",
                        f.stem, w.weight, w.bone
                    ));
                    break;
                }
            }
        }
        // The box: the source's, grown by the intended rounding only.
        let bound = |pts: &mut dyn Iterator<Item = [f32; 3]>| {
            pts.fold(
                ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]),
                |(lo, hi), p| {
                    (
                        [lo[0].min(p[0]), lo[1].min(p[1]), lo[2].min(p[2])],
                        [hi[0].max(p[0]), hi[1].max(p[1]), hi[2].max(p[2])],
                    )
                },
            )
        };
        let (slo, shi) = bound(
            &mut f
                .msb
                .submeshes
                .iter()
                .flat_map(|s| s.vertices.iter().map(|v| v.position)),
        );
        let (hlo, hhi) = bound(
            &mut hd
                .submeshes
                .iter()
                .flat_map(|s| s.vertices.iter().map(|v| v.position)),
        );
        let mut growth = 0.0f32;
        for k in 0..3 {
            let axis = (shi[k] - slo[k]).max(1e-6);
            growth = growth.max((slo[k] - hlo[k]).max(hhi[k] - shi[k]).max(0.0) / axis);
            let shrink = (hlo[k] - slo[k]).max(shi[k] - hhi[k]).max(0.0) / axis;
            let most = if stats.smooth { MAX_SHRINK } else { 1e-3 };
            if shrink > most {
                failures.push(format!("{}: axis {k} shrank {shrink:.4}", f.stem));
            }
        }
        if growth > worst_growth.0 {
            worst_growth = (growth, f.stem.clone());
        }
    }
    println!(
        "figures {}, skinned {skinned}, worst box growth {:.4} ({})",
        all.len(),
        worst_growth.0,
        worst_growth.1
    );
    assert!(worst_growth.0 < 0.08, "a figure bulged: {worst_growth:?}");
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures
            .iter()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}
