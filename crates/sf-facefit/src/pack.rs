// SPDX-License-Identifier: GPL-3.0-or-later
//! Packing an exported head for the game (FACE-02-17, ours): every primitive decimated to a
//! share of about 5 k vertices with the lip, lid and nostril loops locked ([`decimate`]),
//! textures nobody draws dropped, and the file written as the packed head asset version 2
//! (`sf_face::head_asset::write_glb_packed`: 16-bit position deltas, 8-bit normal deltas).

use sf_core::error::R;
use sf_face::head_asset::{write_glb_packed, HeadAsset, HeadPrimitive, HeadTarget};
use sf_face::v3::{self, V3};

use crate::decimate::decimate;
use crate::export::Exported;
use crate::ict::{Part, LANDMARK_68};

/// The packer's version (part of the manifest's tool tag).
/// 2: finer bounds in the mouth and lid zones and on the gums and tongue (FACE-02-18).
/// 3: textures are never halved (FACE-02-19).
pub const PACK_VERSION: u32 = 3;

/// How far around the lip lines and the eye outlines vertices are locked (ours, in head
/// widths: about one template edge there, so the loop itself and its first ring stay).
pub const LOOP_BAND_HW: f32 = 0.008;
/// The nostrils: vertices within this share of the nose base's width (landmarks 31-35) of
/// its middle are locked (ours: the insert's own nostril reach, `insert.rs`).
pub const NOSTRIL_REACH: f32 = 0.6;
/// Primitives smaller than this are kept whole (ours: sockets, teeth rows, corneas of a few
/// hundred vertices cost little and lose shape fast).
pub const MIN_DECIMATED: usize = 300;
/// Morph deltas smaller than this are dropped (ours, in head widths: 4e-4 hw is about 0.06 mm
/// on a hero head, far under a pixel at any distance the insert is drawn; FACE-02-18 raised it
/// from 1e-4: Rohen 157 k -> 135 k entries).
pub const PRUNE_POSITION_HW: f32 = 4.0e-4;
/// Normal deltas shorter than this are dropped (ours: about two degrees of turn).
pub const PRUNE_NORMAL: f32 = 0.04;
/// The largest surface change a collapse may make, in rest or any weighing shape (ours, in
/// head widths: about 0.3 mm on a hero head, under the fit's own surface error).
pub const MAX_DEVIATION_HW: f32 = 0.002;
/// The teeth's bound (ours: rigid on the jaw, seen only between the lips, far from any skin).
pub const MAX_DEVIATION_TEETH_HW: f32 = 0.005;
/// The bound where the packed head's shading showed it (FACE-02-18, ours: a quarter of
/// [`MAX_DEVIATION_HW`]). Faceted tongue at `jawOpen`, a grey patch on the bald hero's
/// upper-lip skin, a darker closed-lid line.
pub const MAX_DEVIATION_FINE_HW: f32 = 0.0005;
/// Skin within this of the outer lip line (landmarks 48-59) takes the fine bound (ours, head
/// widths: up to the nose base and down to the chin's fold on a hero head).
pub const MOUTH_ZONE_HW: f32 = 0.09;
/// Skin within this of an eye outline (landmarks 36-47) takes the fine bound (ours: the lid
/// up to its crease).
pub const LID_ZONE_HW: f32 = 0.035;
/// The shapes that weigh in the decimation's error: the primitive's this many largest (ours).
pub const ERROR_SHAPES: usize = 8;

/// How to pack.
#[derive(Clone, Debug)]
pub struct PackOptions {
    /// The whole head's vertex budget (ours: FACE-02-02's ~5 k insert).
    pub target_vertices: usize,
    /// Skip the decimation (quantise only).
    pub decimate: bool,
}

impl Default for PackOptions {
    fn default() -> Self {
        PackOptions {
            target_vertices: 5000,
            decimate: true,
        }
    }
}

/// A packed head.
#[derive(Clone, Debug)]
pub struct Packed {
    pub glb: Vec<u8>,
    pub asset: HeadAsset,
    pub notes: String,
}

/// Pack an exported head. Textures keep their size whatever the file's size (owner decision,
/// FACE-02-19: no halving; a head may come out slightly over 3 MB).
pub fn pack(ex: &Exported, options: &PackOptions) -> R<Packed> {
    let (asset, notes) = packed_asset(ex, options);
    let glb = write_glb_packed(&asset)?;
    Ok(Packed { glb, asset, notes })
}

/// The decimated asset with only the textures its primitives draw.
pub fn packed_asset(ex: &Exported, options: &PackOptions) -> (HeadAsset, String) {
    let full = &ex.asset;
    let mut asset = full.clone();
    let mut notes = String::new();
    if options.decimate {
        let sizes: Vec<usize> = full.primitives.iter().map(|p| p.positions.len()).collect();
        let whole = |i: usize| Some(i) == ex.strip || sizes[i] < MIN_DECIMATED;
        let fixed: usize = (0..sizes.len())
            .filter(|i| whole(*i))
            .map(|i| sizes[i])
            .sum();
        let free: usize = (0..sizes.len())
            .filter(|i| !whole(*i))
            .map(|i| sizes[i])
            .sum();
        let ratio = options.target_vertices.saturating_sub(fixed) as f32 / free.max(1) as f32;
        let landmarks = landmark_positions(ex);
        for (i, p) in asset.primitives.iter_mut().enumerate() {
            if whole(i) || ratio >= 1.0 {
                continue;
            }
            let target = ((sizes[i] as f32 * ratio).ceil() as usize).max(MIN_DECIMATED / 2);
            let locked = lock_mask(&p.positions, &landmarks, ex.head_width);
            let before = p.positions.len();
            let sources = ex.sources.get(i).map_or(&[][..], Vec::as_slice);
            let bounds = bound_mask(p, sources, &landmarks, ex.head_width);
            *p = decimated(p, &locked, target, &bounds);
            notes.push_str(&format!(
                "decimate {}: {before} -> {} vertices ({} locked)\n",
                p.part.label(),
                p.positions.len(),
                locked.iter().filter(|l| **l).count()
            ));
        }
    }
    let (before, after) = prune_deltas(&mut asset, PRUNE_POSITION_HW * ex.head_width);
    notes.push_str(&format!("prune: {before} -> {after} morph entries\n"));
    let dropped = drop_unused_textures(&mut asset);
    notes.push_str(&format!(
        "pack: {} -> {} vertices, {} -> {} triangles; {dropped} unused textures dropped\n",
        full.vertex_count(),
        asset.vertex_count(),
        full.triangle_count(),
        asset.triangle_count()
    ));
    (asset, notes)
}

/// The template's 68 landmarks where the export has them (`None` for one it lost).
fn landmark_positions(ex: &Exported) -> Vec<Option<V3>> {
    LANDMARK_68
        .iter()
        .map(|t| {
            ex.sources
                .iter()
                .zip(&ex.asset.primitives)
                .find_map(|(src, p)| {
                    src.iter()
                        .position(|s| s == t)
                        .and_then(|v| p.positions.get(v).copied())
                })
        })
        .collect()
}

fn segment_distance(p: V3, a: V3, b: V3) -> f32 {
    let ab = v3::sub(b, a);
    let l2 = v3::dot(ab, ab);
    let t = if l2 > 0.0 {
        (v3::dot(v3::sub(p, a), ab) / l2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    v3::len(v3::sub(p, v3::add(a, v3::scale(ab, t))))
}

/// Which vertices the decimation keeps (besides open borders): those within
/// [`LOOP_BAND_HW`] of the outer and inner lip lines (landmarks 48-59, 60-67) and the eye
/// outlines (36-41, 42-47), and those within [`NOSTRIL_REACH`] of the nostrils.
pub fn lock_mask(positions: &[V3], landmarks: &[Option<V3>], head_width: f32) -> Vec<bool> {
    let lm = |k: usize| landmarks.get(k).copied().flatten();
    let loops: [(usize, usize); 4] = [(48, 59), (60, 67), (36, 41), (42, 47)];
    let mut segments: Vec<(V3, V3)> = Vec::new();
    for (first, last) in loops {
        for k in first..=last {
            let next = if k == last { first } else { k + 1 };
            if let (Some(a), Some(b)) = (lm(k), lm(next)) {
                segments.push((a, b));
            }
        }
    }
    let nose: Vec<V3> = (31..=35).filter_map(lm).collect();
    let nostrils = (nose.len() == 5).then(|| {
        let mid = v3::scale(nose.iter().fold([0.0; 3], |s, p| v3::add(s, *p)), 0.2);
        let reach = NOSTRIL_REACH * v3::len(v3::sub(nose[0], nose[4])).max(0.02 * head_width);
        (mid, reach)
    });
    let band = LOOP_BAND_HW * head_width;
    positions
        .iter()
        .map(|p| {
            segments
                .iter()
                .any(|(a, b)| segment_distance(*p, *a, *b) <= band)
                || nostrils.is_some_and(|(m, r)| v3::len(v3::sub(*p, m)) <= r)
        })
        .collect()
}

/// Each vertex's decimation bound (model units): [`MAX_DEVIATION_TEETH_HW`] on the teeth,
/// [`MAX_DEVIATION_FINE_HW`] on the gums and tongue (template part, from `sources`) and on skin
/// in the mouth and lid zones, else [`MAX_DEVIATION_HW`].
pub fn bound_mask(
    p: &HeadPrimitive,
    sources: &[u32],
    landmarks: &[Option<V3>],
    head_width: f32,
) -> Vec<f32> {
    use sf_face::head_asset::PartKind;
    let lm = |k: usize| landmarks.get(k).copied().flatten();
    let ring = |first: usize, last: usize| -> Vec<(V3, V3)> {
        (first..=last)
            .filter_map(|k| {
                let next = if k == last { first } else { k + 1 };
                Some((lm(k)?, lm(next)?))
            })
            .collect()
    };
    let lips = ring(48, 59);
    let mut eyes = ring(36, 41);
    eyes.extend(ring(42, 47));
    let near = |q: V3, segments: &[(V3, V3)], reach: f32| {
        segments
            .iter()
            .any(|(a, b)| segment_distance(q, *a, *b) <= reach * head_width)
    };
    let gums_tongue = |v: usize| {
        sources
            .get(v)
            .is_some_and(|s| *s != u32::MAX && Part::of_vertex(*s) == Part::GumsTongue)
    };
    p.positions
        .iter()
        .enumerate()
        .map(|(v, q)| {
            let hw = match p.part {
                PartKind::Teeth => MAX_DEVIATION_TEETH_HW,
                PartKind::Mouth if gums_tongue(v) => MAX_DEVIATION_FINE_HW,
                PartKind::Skin
                    if near(*q, &lips, MOUTH_ZONE_HW) || near(*q, &eyes, LID_ZONE_HW) =>
                {
                    MAX_DEVIATION_FINE_HW
                }
                _ => MAX_DEVIATION_HW,
            };
            hw * head_width
        })
        .collect()
}

/// A primitive decimated to about `target` vertices; its targets carried by index.
/// `max_error` is each vertex's bound ([`bound_mask`]).
pub fn decimated(
    p: &HeadPrimitive,
    locked: &[bool],
    target: usize,
    max_error: &[f32],
) -> HeadPrimitive {
    // Rest plus the largest shapes, posed at weight 1.
    let mut by_motion: Vec<&HeadTarget> = p.targets.iter().collect();
    let motion = |t: &HeadTarget| {
        t.deltas
            .iter()
            .map(|d| v3::len(d.position))
            .fold(0.0f32, f32::max)
    };
    by_motion.sort_by(|a, b| motion(b).total_cmp(&motion(a)).then(a.shape.cmp(&b.shape)));
    let mut poses = vec![p.positions.clone()];
    for t in by_motion.into_iter().take(ERROR_SHAPES) {
        let mut posed = p.positions.clone();
        for d in &t.deltas {
            if let Some(q) = posed.get_mut(d.vertex as usize) {
                *q = v3::add(*q, d.position);
            }
        }
        poses.push(posed);
    }
    let d = decimate(&poses, &p.indices, locked, target, max_error);
    let mut new_of = vec![u32::MAX; p.positions.len()];
    for (new, old) in d.kept.iter().enumerate() {
        new_of[*old as usize] = new as u32;
    }
    let pick = |v: &[V3]| d.kept.iter().map(|k| v[*k as usize]).collect::<Vec<V3>>();
    HeadPrimitive {
        part: p.part,
        positions: pick(&p.positions),
        normals: pick(&p.normals),
        uvs: d.kept.iter().map(|k| p.uvs[*k as usize]).collect(),
        joints: d.kept.iter().map(|k| p.joints[*k as usize]).collect(),
        weights: d.kept.iter().map(|k| p.weights[*k as usize]).collect(),
        indices: d.indices,
        base_colour: p.base_colour,
        normal_map: p.normal_map,
        colour_factor: p.colour_factor,
        targets: p
            .targets
            .iter()
            .map(|t| HeadTarget {
                shape: t.shape,
                deltas: t
                    .deltas
                    .iter()
                    .filter_map(|x| {
                        let v = *new_of.get(x.vertex as usize)?;
                        (v != u32::MAX)
                            .then_some(sf_face::head_asset::TargetDelta { vertex: v, ..*x })
                    })
                    .collect(),
            })
            .filter(|t| !t.deltas.is_empty())
            .collect(),
    }
}

/// Drop morph deltas nobody could see: normals under [`PRUNE_NORMAL`] become zero, entries whose
/// position delta is under `min_position` and whose normal is zero go. Returns the entry
/// counts before and after.
pub fn prune_deltas(asset: &mut HeadAsset, min_position: f32) -> (usize, usize) {
    let mut before = 0;
    let mut after = 0;
    let skins = asset.cut.iter_mut().flat_map(|c| &mut c.skins);
    let lists = asset.primitives.iter_mut().map(|p| &mut p.targets);
    for targets in lists.chain(skins.map(|s| &mut s.targets)) {
        for t in targets.iter_mut() {
            before += t.deltas.len();
            for d in &mut t.deltas {
                if v3::len(d.normal) < PRUNE_NORMAL {
                    d.normal = [0.0; 3];
                }
            }
            t.deltas
                .retain(|d| v3::len(d.position) >= min_position || d.normal != [0.0; 3]);
            after += t.deltas.len();
        }
        targets.retain(|t| !t.deltas.is_empty());
    }
    (before, after)
}

/// Drop the textures no primitive draws and renumber the rest; returns how many went.
fn drop_unused_textures(asset: &mut HeadAsset) -> usize {
    let used: Vec<bool> = (0..asset.textures.len())
        .map(|i| {
            asset
                .primitives
                .iter()
                .any(|p| p.base_colour == Some(i) || p.normal_map == Some(i))
        })
        .collect();
    let mut new_of = vec![None; used.len()];
    let mut next = 0;
    for (i, u) in used.iter().enumerate() {
        if *u {
            new_of[i] = Some(next);
            next += 1;
        }
    }
    let before = asset.textures.len();
    let mut k = 0;
    asset.textures.retain(|_| {
        k += 1;
        used[k - 1]
    });
    for p in &mut asset.primitives {
        p.base_colour = p.base_colour.and_then(|i| new_of.get(i).copied().flatten());
        p.normal_map = p.normal_map.and_then(|i| new_of.get(i).copied().flatten());
    }
    before - asset.textures.len()
}

/// The head's GPU bytes in the game's skinning pass (FACE-02-20's layout, ours as an
/// estimate): 64 bytes per source vertex (position, normal, texture coordinate, joints,
/// weights), 4 per index, 8 per morphed vertex's header and 32 per morph entry (position and
/// normal vec4s); textures counted apart.
pub fn gpu_bytes(asset: &HeadAsset) -> usize {
    let mut total = 0;
    let own = asset.primitives.iter();
    let own = own.map(|p| (p.positions.len(), p.indices.len(), &p.targets));
    let skins = asset.cut.iter().flat_map(|c| &c.skins);
    let skins = skins.map(|s| (s.corners.len(), s.indices.len(), &s.targets));
    for (vertices, indices, targets) in own.chain(skins) {
        total += 64 * vertices + 4 * indices + morph_of(vertices, targets);
    }
    total
}

/// The morph buffer's share of [`gpu_bytes`].
pub fn morph_bytes(asset: &HeadAsset) -> usize {
    let own = asset.primitives.iter();
    let own = own.map(|p| morph_of(p.positions.len(), &p.targets));
    let skins = asset.cut.iter().flat_map(|c| &c.skins);
    own.chain(skins.map(|s| morph_of(s.corners.len(), &s.targets)))
        .sum()
}

fn morph_of(vertices: usize, targets: &[HeadTarget]) -> usize {
    let mut morphed = vec![false; vertices];
    let mut entries = 0;
    for t in targets {
        entries += t.deltas.len();
        for d in &t.deltas {
            if let Some(m) = morphed.get_mut(d.vertex as usize) {
                *m = true;
            }
        }
    }
    32 * entries + 8 * morphed.iter().filter(|m| **m).count()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use sf_face::head_asset::{PartKind, TargetDelta};

    /// A flat skin sheet with a "mouth" loop of landmarks 48-59 in its middle and a target
    /// that moves every vertex.
    fn sheet(n: u32) -> (HeadPrimitive, Vec<Option<V3>>) {
        let mut positions = Vec::new();
        for y in 0..n {
            for x in 0..n {
                positions.push([x as f32 / (n - 1) as f32, y as f32 / (n - 1) as f32, 0.0]);
            }
        }
        let mut indices = Vec::new();
        for y in 0..n - 1 {
            for x in 0..n - 1 {
                let a = y * n + x;
                indices.extend([a, a + 1, a + n + 1, a, a + n + 1, a + n]);
            }
        }
        let count = positions.len();
        let mut landmarks = vec![None; 68];
        for k in 0..12 {
            let a = k as f32 / 12.0 * std::f32::consts::TAU;
            landmarks[48 + k] = Some([0.5 + 0.2 * a.cos(), 0.5 + 0.1 * a.sin(), 0.0]);
        }
        let p = HeadPrimitive {
            part: PartKind::Skin,
            normals: vec![[0.0, 0.0, 1.0]; count],
            uvs: positions.iter().map(|p| [p[0], p[1]]).collect(),
            joints: vec![[0; 4]; count],
            weights: vec![[1.0, 0.0, 0.0, 0.0]; count],
            indices,
            base_colour: Some(0),
            normal_map: None,
            colour_factor: [1.0; 4],
            targets: vec![HeadTarget {
                shape: 3,
                deltas: (0..count as u32)
                    .map(|v| TargetDelta {
                        vertex: v,
                        position: [0.0, 0.0, 0.01 * v as f32],
                        normal: [0.0; 3],
                    })
                    .collect(),
            }],
            positions,
        };
        (p, landmarks)
    }

    #[test]
    fn decimation_keeps_the_locked_lip_loop_and_carries_targets_by_index() {
        let (p, landmarks) = sheet(40);
        let locked = lock_mask(&p.positions, &landmarks, 1.0);
        let n_locked = locked.iter().filter(|l| **l).count();
        assert!(n_locked >= 12, "{n_locked}");
        let d = decimated(&p, &locked, 400, &vec![f32::INFINITY; p.positions.len()]);
        assert!(d.positions.len() < 600, "{}", d.positions.len());
        // Every locked vertex is still there, with its own target delta.
        for (old, l) in locked.iter().enumerate() {
            if !*l {
                continue;
            }
            let new = d
                .positions
                .iter()
                .position(|q| *q == p.positions[old])
                .expect("locked vertex kept");
            let delta = d.targets[0]
                .deltas
                .iter()
                .find(|x| x.vertex as usize == new)
                .unwrap();
            assert_eq!(delta.position, [0.0, 0.0, 0.01 * old as f32]);
        }
        assert!(d.indices.iter().all(|i| (*i as usize) < d.positions.len()));
    }

    #[test]
    fn unused_textures_are_dropped_and_renumbered() {
        let mut a = sf_face::head_asset::synthetic();
        a.textures.insert(0, a.textures[0].clone());
        for p in &mut a.primitives {
            p.base_colour = p.base_colour.map(|i| i + 1);
        }
        assert_eq!(drop_unused_textures(&mut a), 1);
        assert_eq!(a.primitives[0].base_colour, Some(0));
    }
}
