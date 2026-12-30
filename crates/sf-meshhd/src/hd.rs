// SPDX-License-Identifier: GPL-3.0-or-later
//! The one-time conversion: an `.msb` (plus its `.bor`/`.bsi`) → a subdivided [`HdMesh`]
//! (`docs/spec/ASSETS-03-HDMESH.md`).
//!
//! This is the orchestration the pipeline and the `sfkit assets.hdmesh` command share: it welds
//! each submesh (`topology`), subdivides it (`loop_`), regenerates its normals (`normals`), and
//! packs the result into the glTF vertex layout the reader expects (`sf_assets::gltf`). Nothing
//! here touches the filesystem or the GPU.

use std::collections::BTreeMap;

use sf_assets::bor::BorDocument;
use sf_assets::bsi::BsiDocument;
use sf_assets::gltf::{HdBone, HdMesh, HdSkin, HdSubMesh, HdVertex};
use sf_assets::msb::MsbDocument;

use crate::loop_::{subdivide, SubdivOptions};
use crate::normals::{corner_normals, DEFAULT_SPLIT_ANGLE_DEG};
use crate::pn::{ControlNormals, JoinedEdge, JoinedEdges, Patch};
use crate::topology::{CornerMesh, Skin4, DEFAULT_WELD_EPSILON};

/// The highest level a PN figure gets (2^level segments per source edge).
pub const PN_MAX_LEVEL: u32 = 1;

/// What kind of model a mesh is, which selects its crease angle (`ASSETS-03-3`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    /// Buildings, world items, equipment: crisp 30-degree creases keep walls straight.
    Building,
    /// Nature: 30-degree creases keep rock/leaf faces while trunks round.
    Nature,
    /// Figures: one smooth surface through all submeshes ([`crate::smooth`], FACE-02-71). Where that
    /// has no answer, Phong patches on the artist's normals, joined across material seams, with a
    /// 95-degree fold limit (ASSETS-03-17).
    Figure,
    /// Trees (`nature_tree*`): a 95-degree crease, so a trunk or branch of four or more sides
    /// (90 degrees between neighbouring facets at four) rounds into a tube wherever the artist
    /// shaded it smooth; the open leaf cards (boundary edges) stay flat cards.
    Tree,
}

/// The crease angle of [`Category::Tree`] (degrees).
pub const TREE_CREASE_DEG: f32 = 95.0;

/// The highest PN level a tree gets (4 segments per source edge).
pub const TREE_PN_MAX_LEVEL: u32 = 2;

/// The fold limit of [`Category::Figure`] (degrees): an edge the artist shaded smooth bends up to
/// this dihedral (a four-sided limb, 90 degrees between facets, rounds); a sharper fold stays
/// straight (ASSETS-03-17).
pub const FIGURE_CREASE_DEG: f32 = 95.0;

/// The highest PN level a figure gets (4 segments per source edge, ASSETS-03-17).
pub const FIGURE_PN_MAX_LEVEL: u32 = 2;

/// Segments per source edge of a figure at the default quality (O5-42, the owner 2026-11-23).
pub const FIGURE_SEGMENTS_DEFAULT: u32 = 3;
/// Segments per source edge of a figure on the "High" quality.
pub const FIGURE_SEGMENTS_HIGH: u32 = 4;

/// The largest segment count at or below `wanted` (and the High count) whose output
/// (`segments^2` triangles per source triangle) stays within `budget`; at least 1.
pub fn figure_segments_within(wanted: u32, base_triangles: usize, budget: usize) -> u32 {
    let mut n = wanted.clamp(1, FIGURE_SEGMENTS_HIGH);
    while n > 1 && base_triangles.saturating_mul((n * n) as usize) > budget {
        n -= 1;
    }
    n
}

/// Which refinement a model gets (`ASSETS-03-3`, `ASSETS-03-3b`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scheme {
    /// Loop subdivision with crease rules: approximating (rounds strongly, contracts curved
    /// surfaces a little); sharp geometry exact.
    Loop,
    /// PN triangles on the source normals: interpolating (every source vertex stays, nothing
    /// contracts); hard edges straight.
    Pn,
}

impl Category {
    /// The crease angle (degrees) this category uses.
    pub fn crease_angle_deg(self) -> f32 {
        match self {
            Category::Building | Category::Nature => 30.0,
            Category::Figure => FIGURE_CREASE_DEG,
            Category::Tree => TREE_CREASE_DEG,
        }
    }

    /// The highest PN level of this category: a tree's thin trunks and branches have only four to
    /// six sides, and two segments per edge leave a visibly polygonal silhouette, so trees get
    /// four ([`TREE_PN_MAX_LEVEL`]); everything else stays at [`PN_MAX_LEVEL`].
    pub fn pn_max_level(self) -> u32 {
        match self {
            Category::Tree => TREE_PN_MAX_LEVEL,
            Category::Figure => FIGURE_PN_MAX_LEVEL,
            _ => PN_MAX_LEVEL,
        }
    }

    /// Which normals place the PN control points (ASSETS-03-17): a figure's patches follow the
    /// artist's smooth normals, every other family the geometric clusters (ASSETS-03-3d).
    pub fn pn_control(self) -> ControlNormals {
        match self {
            Category::Figure => ControlNormals::Artist,
            _ => ControlNormals::Cluster,
        }
    }

    /// The patch a refined triangle follows (ASSETS-03-17): Phong for figures, cubic PN for the
    /// rest (unchanged).
    pub fn pn_patch(self) -> Patch {
        match self {
            Category::Figure => Patch::Phong,
            _ => Patch::Cubic,
        }
    }

    /// The broad family: a tree is nature (the CLI's `nature` filter takes it).
    pub fn family(self) -> Category {
        match self {
            Category::Tree => Category::Nature,
            other => other,
        }
    }

    /// The scheme this category uses by default: PN triangles for every category. PN is
    /// interpolating, so no source vertex moves: figures cannot get slimmer and keep the vertices
    /// FACE-01 F5 bakes the face rig onto, and the layered shingles of a roof or a stack of leaf
    /// cards cannot be pulled through each other, which Loop smoothing did (the textured capture
    /// of the Greyfell house, ASSETS-03-3c). Loop stays selectable through [`HdOptions::scheme`].
    pub fn scheme(self) -> Scheme {
        let _ = self;
        Scheme::Pn
    }

    /// Classify a mesh stem by its name, the same way the owner's pipeline did
    /// (`game_data/mwe_enhanced.py` `classify`).
    pub fn of_name(name: &str) -> Category {
        let base = name.to_ascii_lowercase();
        if base.starts_with("figure_") {
            Category::Figure
        } else if base.starts_with("nature_tree") {
            Category::Tree
        } else if base.starts_with("nature_")
            || base.starts_with("worlditem_")
            || base.starts_with("landscape_")
        {
            Category::Nature
        } else {
            Category::Building
        }
    }
}

/// How to subdivide a model.
#[derive(Clone, Copy, Debug)]
pub struct HdOptions {
    /// The highest Loop level to consider.
    pub max_levels: u32,
    /// The per-model output triangle budget (ours, `ASSETS-03-7`).
    pub triangle_budget: usize,
    /// The crease angle (degrees); [`Category::crease_angle_deg`] when `None`.
    pub crease_angle_deg: Option<f32>,
    /// The smoothing strength (`loop_::SubdivOptions::smooth`).
    pub smooth: f32,
    /// The normal split angle (degrees).
    pub split_angle_deg: f32,
    /// The weld distance in mesh units.
    pub weld_epsilon: f32,
    /// The scheme; [`Category::scheme`] when `None`.
    pub scheme: Option<Scheme>,
    /// The PN patch; [`Category::pn_patch`] when `None`.
    pub pn_patch: Option<Patch>,
    /// The PN control normals; [`Category::pn_control`] when `None`.
    pub pn_control: Option<ControlNormals>,
    /// The highest PN level; [`Category::pn_max_level`] when `None`.
    pub pn_max_level: Option<u32>,
    /// Segments per source edge of a figure's patch (the figure quality setting, O5-42):
    /// [`FIGURE_SEGMENTS_DEFAULT`] when `None`, [`FIGURE_SEGMENTS_HIGH`] on "High". Read only
    /// for a figure while `pn_max_level` is `None`.
    pub figure_segments: Option<u32>,
}

impl Default for HdOptions {
    fn default() -> Self {
        HdOptions {
            scheme: None,
            pn_max_level: None,
            figure_segments: None,
            pn_control: None,
            pn_patch: None,
            max_levels: 2,
            triangle_budget: 250_000,
            crease_angle_deg: None,
            smooth: 1.0,
            split_angle_deg: DEFAULT_SPLIT_ANGLE_DEG,
            weld_epsilon: DEFAULT_WELD_EPSILON,
        }
    }
}

/// What a conversion did, for the manifest and the report.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct HdStats {
    /// Triangles in the source mesh.
    pub source_triangles: usize,
    /// Triangles in the HD mesh.
    pub output_triangles: usize,
    /// Vertices in the HD mesh.
    pub output_vertices: usize,
    /// Submeshes carried through.
    pub submeshes: usize,
    /// The Loop level actually used.
    pub level: u32,
    /// The PN segments per source edge actually used (`0` for a Loop model).
    pub segments: u32,
    /// `output bbox diagonal / source bbox diagonal` — how much the silhouette contracted.
    /// `1.0` means no contraction (linear subdivision or an all-sharp mesh); below 1 is the
    /// shrink the pipeline reports instead of hiding behind a global rescale (`ASSETS-03-1(2)`).
    pub bbox_ratio: f32,
    /// The scheme used.
    pub scheme: Option<Scheme>,
    /// Why a skinned source was written static (a `.bsi` id the `.bor` does not have, a
    /// submesh count the `.bsi` does not describe); `None` when the skin carried through.
    pub skin_gap: Option<String>,
    /// Whether a figure got the smooth surface (FACE-02-71); `false` for one that fell back to
    /// patches and for everything else.
    pub smooth: bool,
}

/// The `.bsi` palettes of every submesh as **skeleton indices** (the `.bor` file order the
/// glTF `joints` list and the renderer's `Skeleton` use), resolved through each bone's `Id`
/// the way the renderer resolves the shipped mesh (`sf_render::scene::SkinBinding`).
fn palettes(
    msb: &MsbDocument,
    bsi: Option<&BsiDocument>,
    bor: Option<&BorDocument>,
) -> (Vec<Option<Vec<u32>>>, Option<String>) {
    let none = vec![None; msb.submeshes.len()];
    let (Some(bsi), Some(bor)) = (bsi, bor) else {
        return (none, None);
    };
    if bsi.submesh_count() != msb.submeshes.len() {
        return (
            none,
            Some(format!(
                "the .bsi describes {} submeshes but the mesh has {}",
                bsi.submesh_count(),
                msb.submeshes.len()
            )),
        );
    }
    let index_of: BTreeMap<u32, u32> = bor
        .bones()
        .iter()
        .enumerate()
        .filter_map(|(i, b)| Some((b.id?, u32::try_from(i).ok()?)))
        .collect();
    let mut out = Vec::with_capacity(msb.submeshes.len());
    for i in 0..msb.submeshes.len() {
        let Some(ids) = bsi.map(i) else {
            return (
                none,
                Some(format!("the .bsi has no palette for submesh {i}")),
            );
        };
        let mut palette = Vec::with_capacity(ids.len());
        for id in ids {
            match index_of.get(id) {
                Some(index) => palette.push(*index),
                None => {
                    return (
                        none,
                        Some(format!("bone id {id} of submesh {i} is not in the .bor")),
                    )
                }
            }
        }
        out.push(Some(palette));
    }
    (out, None)
}

/// The skin entries of an **animated object** (OBJECT-01-02/03): a mesh without a `.bsi` whose
/// vertices carry skinned-vertex numbers at `+0x24`, bound by the same-stem `.bor`'s
/// `[V<k>] { I, W }` records. Entry `I` takes its four heaviest bones (skeleton file order),
/// normalised - the runtime's rule (`sf_render::figure_model`). `None` unless the `.bor` binds
/// exactly the mesh's numbers `0..=max` and every one of them: the engine refuses any other mesh
/// (VCA_Skin::SetMesh 0x00AD7EC0), so such a mesh is no animated object and stays static.
fn object_table(msb: &MsbDocument, bor: &BorDocument) -> Option<Vec<Skin4>> {
    let bones = bor.bones();
    let total: usize = bones.iter().map(|b| b.bindings.len()).sum();
    let mut lists: Vec<Vec<(u32, f32)>> = Vec::new();
    for (index, bone) in bones.iter().enumerate() {
        for binding in &bone.bindings {
            let number = binding.index as usize;
            if number >= total || !(binding.weight.is_finite() && binding.weight > 0.0) {
                continue;
            }
            if lists.len() <= number {
                lists.resize(number + 1, Vec::new());
            }
            if let Some(list) = lists.get_mut(number) {
                list.push((u32::try_from(index).ok()?, binding.weight));
            }
        }
    }
    let mut highest: Option<usize> = None;
    for v in msb.submeshes.iter().flat_map(|sm| sm.vertices.iter()) {
        let number = u32::from_le_bytes(v.bone_indices) as usize;
        if lists.get(number).is_none_or(Vec::is_empty) {
            return None;
        }
        highest = Some(highest.map_or(number, |h| h.max(number)));
    }
    if highest.map(|h| h + 1) != Some(lists.len()) {
        return None;
    }
    Some(
        lists
            .into_iter()
            .map(|mut list| {
                list.sort_by(|a, b| b.1.total_cmp(&a.1));
                list.truncate(4);
                let mut out = Skin4::ZERO;
                for (slot, (bone, weight)) in list.into_iter().enumerate() {
                    if let (Some(b), Some(w)) = (out.bone.get_mut(slot), out.weight.get_mut(slot)) {
                        *b = bone;
                        *w = weight;
                    }
                }
                out.normalised()
            })
            .collect(),
    )
}

/// Subdivide one mesh. `bsi` resolves the skin's local bone indices to `.bor` bone ids and `bor`
/// names the bones; both are `None` for a static mesh.
pub fn build(
    msb: &MsbDocument,
    bsi: Option<&BsiDocument>,
    bor: Option<&BorDocument>,
    category: Category,
    opts: &HdOptions,
) -> (HdMesh, HdStats) {
    let crease_angle = opts.crease_angle_deg.unwrap_or(category.crease_angle_deg());
    let scheme = opts.scheme.unwrap_or(category.scheme());
    let (palettes, skin_gap) = palettes(msb, bsi, bor);
    // An object skinned by numbers (no `.bsi`): its skin entries from the `.bor`.
    let numbered = match (bsi, bor) {
        (None, Some(bor)) => object_table(msb, bor),
        _ => None,
    };

    // Weld every submesh first, so the level can be chosen from the real face counts.
    let welded: Vec<CornerMesh> = msb
        .submeshes
        .iter()
        .zip(&palettes)
        .map(|(sm, palette)| match &numbered {
            Some(table) => CornerMesh::from_submesh_numbered(sm, table, opts.weld_epsilon),
            None => CornerMesh::from_submesh(sm, palette.as_deref(), opts.weld_epsilon),
        })
        .collect();

    let source_triangles: usize = welded.iter().map(CornerMesh::triangle_count).sum();
    let level = choose_level(&welded, opts);
    // PN triangles round a surface from its normals, which two segments per edge already do
    // well; four add triangles the eye cannot tell apart (ASSETS-03-3c).
    let level = if scheme == Scheme::Pn {
        level.min(opts.pn_max_level.unwrap_or(category.pn_max_level()))
    } else {
        level
    };

    // Segments per source edge of a PN patch: a power of two from the level, except a figure,
    // whose count is the quality setting (3 or 4, ASSETS-03-17 / O5-42), cut down only by the
    // triangle budget. A figure with an explicit `pn_max_level` keeps the level's power of two.
    let base_triangles: usize = welded.iter().map(CornerMesh::triangle_count).sum();
    let segments =
        if scheme == Scheme::Pn && category == Category::Figure && opts.pn_max_level.is_none() {
            figure_segments_within(
                opts.figure_segments.unwrap_or(FIGURE_SEGMENTS_DEFAULT),
                base_triangles,
                opts.triangle_budget,
            )
        } else {
            1u32 << level.min(8)
        };

    let subdiv = SubdivOptions {
        levels: level,
        crease_angle_deg: crease_angle,
        smooth: opts.smooth,
    };
    // The normals split where the geometry creases, so a creased edge is also shaded hard.
    let split_angle = match scheme {
        Scheme::Loop => crease_angle,
        Scheme::Pn => opts.split_angle_deg,
    };

    let source_box = welded_box(&welded);
    // A figure is one smooth surface, unless a caller asks for patches of a certain kind.
    let plain = opts.pn_max_level.is_none() && opts.pn_patch.is_none() && opts.pn_control.is_none();
    let smooth = (category == Category::Figure
        && scheme == Scheme::Pn
        && plain
        && numbered.is_none())
    .then(|| crate::smooth::refine(&msb.submeshes, &palettes, segments, &Default::default()))
    .flatten();
    if let Some(submeshes) = smooth {
        let stats = HdStats {
            source_triangles,
            output_triangles: submeshes.iter().map(|sm| sm.indices.len() / 3).sum(),
            output_vertices: submeshes.iter().map(|sm| sm.vertices.len()).sum(),
            submeshes: submeshes.len(),
            level,
            segments,
            bbox_ratio: box_ratio(source_box, submesh_box(&submeshes)),
            scheme: Some(scheme),
            skin_gap,
            smooth: true,
        };
        let bones = bones_of(bor, submeshes.iter().any(|sm| sm.skin.is_some()));
        let bounds = msb.bounding_box;
        return (
            HdMesh {
                submeshes,
                bones,
                bounds,
            },
            stats,
        );
    }
    let mut submeshes: Vec<HdSubMesh> = Vec::with_capacity(msb.submeshes.len());
    let mut output_triangles = 0usize;
    let mut output_vertices = 0usize;
    let mut any_skin = false;

    // A figure's submeshes are decided together at their shared edges (ASSETS-03-17).
    let control = opts.pn_control.unwrap_or(category.pn_control());
    let joined: Vec<JoinedEdges> = if scheme == Scheme::Pn && control == ControlNormals::Artist {
        joined_edges(&welded, crease_angle, opts.weld_epsilon)
    } else {
        Vec::new()
    };
    let no_joins = JoinedEdges::new();
    for (i, welded_mesh) in welded.iter().enumerate() {
        let refined = match scheme {
            Scheme::Loop => subdivide(welded_mesh, &subdiv),
            Scheme::Pn => crate::pn::refine_joined(
                welded_mesh,
                segments,
                crease_angle,
                control,
                opts.pn_patch.unwrap_or(category.pn_patch()),
                joined.get(i).unwrap_or(&no_joins),
            ),
        };
        // Loop output shades with the source's own normals, interpolated per face corner
        // (ASSETS-03-3c): a smoothed normal never bleeds across an edge the artist left hard, and
        // a flat face keeps its flat shading. They are stored in the game's left-handed
        // convention already, while `pack` flips the geometric ones, so flip them here.
        let normals = match source_normals(&refined, scheme) {
            Some(n) => n,
            None => corner_normals(&refined, split_angle),
        };
        let texture = msb
            .submeshes
            .get(i)
            .and_then(|sm| sm.material_texture_name());
        let (vertices, indices, skin) = pack(&refined, &normals);
        output_triangles = output_triangles.saturating_add(indices.len() / 3);
        output_vertices = output_vertices.saturating_add(vertices.len());
        if skin.is_some() {
            any_skin = true;
        }
        submeshes.push(HdSubMesh {
            vertices,
            indices,
            texture,
            skin,
            file: None,
        });
    }

    let bones = bones_of(bor, any_skin);

    let output_box = submesh_box(&submeshes);
    let bounds = msb.bounding_box;

    let stats = HdStats {
        source_triangles,
        output_triangles,
        output_vertices,
        submeshes: submeshes.len(),
        level,
        segments: if scheme == Scheme::Pn { segments } else { 0 },
        bbox_ratio: box_ratio(source_box, output_box),
        scheme: Some(scheme),
        skin_gap,
        smooth: false,
    };

    (
        HdMesh {
            submeshes,
            bones,
            bounds,
        },
        stats,
    )
}

/// The skeleton's bones in file order, for a mesh that is skinned.
fn bones_of(bor: Option<&BorDocument>, skinned: bool) -> Vec<HdBone> {
    bor.filter(|_| skinned)
        .map(|b| {
            b.bones()
                .into_iter()
                .map(|bone| HdBone { name: bone.name })
                .collect()
        })
        .unwrap_or_default()
}

/// The model-level decision for every submesh's boundary edges (ASSETS-03-17). A figure is split
/// into submeshes by material and each is welded alone, so where skin meets cloth both submeshes
/// see an open edge. The edges are matched across submeshes by their quantised end positions:
///
/// * two uses in two submeshes (a material seam): it bends when the artist shaded it smooth on both
///   sides (bit-identical normals at both ends) and its dihedral is below `crease_deg`, with the
///   same control normals and in the same direction on both sides;
/// * one use (a true open edge: a hem, a neck ring): it bends along its one face's artist normals -
///   no other face shares it, so no crack can open;
/// * three or more uses: straight.
///
/// Every matched edge is split on every side, so the points agree.
fn joined_edges(welded: &[CornerMesh], crease_deg: f32, weld_eps: f32) -> Vec<JoinedEdges> {
    type Key = ([i64; 3], [i64; 3]);
    /// One submesh's use of a boundary edge: submesh, local key, the local low end's quantised
    /// position, the artist normals at the local (low, high) ends, the face's geometric normal.
    struct Use {
        sub: usize,
        local: (u32, u32),
        lo_at: [i64; 3],
        at: ([f32; 3], [f32; 3]),
        ends: Option<([f32; 3], [f32; 3])>,
        face: [f32; 3],
    }
    let eps = if weld_eps > 0.0 {
        weld_eps
    } else {
        DEFAULT_WELD_EPSILON
    };
    let quant = |p: [f32; 3]| p.map(|c| (f64::from(c) / f64::from(eps)).round() as i64);
    let mut groups: BTreeMap<Key, Vec<Use>> = BTreeMap::new();
    for (sub, mesh) in welded.iter().enumerate() {
        let mut uses: BTreeMap<(u32, u32), Vec<(usize, usize)>> = BTreeMap::new();
        for (fi, &[a, b, c]) in mesh.faces.iter().enumerate() {
            for (k, (x, y)) in [(a, b), (b, c), (c, a)].into_iter().enumerate() {
                uses.entry((x.min(y), x.max(y))).or_default().push((fi, k));
            }
        }
        for ((lo, hi), u) in uses {
            let [(fi, k)] = u.as_slice() else {
                continue;
            };
            let (Some(&plo), Some(&phi)) = (
                mesh.positions.get(lo as usize),
                mesh.positions.get(hi as usize),
            ) else {
                continue;
            };
            let face = mesh
                .faces
                .get(*fi)
                .map(|&[a, b, c]| {
                    let p = |i: u32| mesh.positions.get(i as usize).copied().unwrap_or([0.0; 3]);
                    cross3(sub3(p(b), p(a)), sub3(p(c), p(a)))
                })
                .unwrap_or([0.0; 3]);
            // The corner of this face at the local low end, then the next one.
            let starts_low = mesh
                .faces
                .get(*fi)
                .and_then(|f| f.get(*k))
                .is_some_and(|&v| v == lo);
            let (c_lo, c_hi) = if starts_low {
                (*k, (*k + 1) % 3)
            } else {
                ((*k + 1) % 3, *k)
            };
            let ends = mesh
                .source_normal(*fi, c_lo)
                .zip(mesh.source_normal(*fi, c_hi));
            let (qlo, qhi) = (quant(plo), quant(phi));
            let key = if qlo <= qhi { (qlo, qhi) } else { (qhi, qlo) };
            groups.entry(key).or_default().push(Use {
                sub,
                local: (lo, hi),
                lo_at: qlo,
                at: (plo, phi),
                ends,
                face,
            });
        }
    }

    let unit3 = |v: [f32; 3]| {
        let l = dot3(v, v).sqrt();
        (l > 1e-12).then(|| v.map(|c| c / l))
    };
    let cos_crease = crease_deg.to_radians().cos();
    let mut out: Vec<JoinedEdges> = vec![JoinedEdges::new(); welded.len()];
    for (key, uses) in &groups {
        // The canonical direction runs from the key's first end; a use whose local low end is
        // the key's second end evaluates from its high end.
        let from_high = |u: &Use| u.lo_at != key.0;
        let control = |u: &Use| u.ends.and_then(|(a, b)| unit3(a).zip(unit3(b)));
        let decided: Vec<(usize, (u32, u32), JoinedEdge)> = match uses.as_slice() {
            [one] => vec![(
                one.sub,
                one.local,
                JoinedEdge {
                    curve: control(one),
                    from_high: from_high(one),
                    seam: false,
                    at: None,
                },
            )],
            [a, b] if a.sub != b.sub => {
                // The two sides name the ends in their own local order; bring b's into a's.
                let b_ends = b.ends.map(|(x, y)| {
                    if from_high(a) == from_high(b) {
                        (x, y)
                    } else {
                        (y, x)
                    }
                });
                let same = match (a.ends, b_ends) {
                    (Some((a0, a1)), Some((b0, b1))) => {
                        a0.map(f32::to_bits) == b0.map(f32::to_bits)
                            && a1.map(f32::to_bits) == b1.map(f32::to_bits)
                    }
                    _ => false,
                };
                let (la, lb) = (dot3(a.face, a.face).sqrt(), dot3(b.face, b.face).sqrt());
                // The faces of a seam may be wound alike or opposite (the sign-free dihedral).
                let smooth_dihedral = la > 1e-12
                    && lb > 1e-12
                    && dot3(a.face, b.face).abs() / (la * lb) >= cos_crease;
                let bend = same && smooth_dihedral;
                // One pair of positions for both sides (a's), in each side's local order.
                let at_for = |u: &Use| {
                    if from_high(u) == from_high(a) {
                        a.at
                    } else {
                        (a.at.1, a.at.0)
                    }
                };
                [a, b]
                    .into_iter()
                    .map(|u| {
                        (
                            u.sub,
                            u.local,
                            JoinedEdge {
                                curve: if bend { control(u) } else { None },
                                from_high: from_high(u),
                                seam: true,
                                at: Some(at_for(u)),
                            },
                        )
                    })
                    .collect()
            }
            more => more
                .iter()
                .map(|u| {
                    (
                        u.sub,
                        u.local,
                        JoinedEdge {
                            curve: None,
                            from_high: from_high(u),
                            seam: more.len() > 1,
                            at: None,
                        },
                    )
                })
                .collect(),
        };
        for (sub, local, edge) in decided {
            if let Some(table) = out.get_mut(sub) {
                table.insert(local, edge);
            }
        }
    }
    out
}

fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// The refined mesh's per-corner source normals as `pack` expects them (the geometric
/// convention, so negated), when the scheme carries them and every corner has one.
fn source_normals(mesh: &CornerMesh, scheme: Scheme) -> Option<Vec<[f32; 3]>> {
    let _ = scheme;
    if mesh.normals.len() != mesh.faces.len().saturating_mul(3) {
        return None;
    }
    if mesh.normals.iter().any(|n| n.iter().all(|c| *c == 0.0)) {
        return None;
    }
    Some(mesh.normals.iter().map(|n| [-n[0], -n[1], -n[2]]).collect())
}

/// The largest level at or below `max_levels` whose estimated output stays within the budget.
fn choose_level(welded: &[CornerMesh], opts: &HdOptions) -> u32 {
    let base: usize = welded.iter().map(CornerMesh::triangle_count).sum();
    if base == 0 {
        return 0;
    }
    let mut level = 0;
    let mut estimate = base;
    while level < opts.max_levels {
        let next = estimate.saturating_mul(4);
        if next > opts.triangle_budget {
            break;
        }
        estimate = next;
        level += 1;
    }
    level
}

/// Pack a subdivided corner mesh into glTF vertices (deduplicated by position, UV and normal) and
/// `u32` indices. Skin rides the position, so it needs no key of its own.
fn pack(mesh: &CornerMesh, normals: &[[f32; 3]]) -> (Vec<HdVertex>, Vec<u32>, Option<Vec<HdSkin>>) {
    let mut lookup: BTreeMap<(u32, [u32; 2], [u32; 3]), u32> = BTreeMap::new();
    let mut vertices: Vec<HdVertex> = Vec::new();
    let mut skin: Vec<HdSkin> = Vec::new();
    let mut indices: Vec<u32> = Vec::with_capacity(mesh.faces.len().saturating_mul(3));

    for (fi, f) in mesh.faces.iter().enumerate() {
        for (corner, &vi) in f.iter().enumerate() {
            let Some(position) = mesh.positions.get(vi as usize).copied() else {
                continue;
            };
            let uv = mesh.corner_uv(fi, corner);
            let normal = normals
                .get(fi.saturating_mul(3).saturating_add(corner))
                .copied()
                .unwrap_or([0.0, 0.0, 1.0]);
            // The game stores LEFT-handed normals (opposite the geometric cross product,
            // `docs/FORMATS.md` §8); the HD mesh keeps that convention so it lights like the
            // shipped one.
            let normal = [-normal[0], -normal[1], -normal[2]];
            let key = (vi, uv.map(f32::to_bits), normal.map(f32::to_bits));
            let index = match lookup.get(&key).copied() {
                Some(existing) => existing,
                None => {
                    let index = u32::try_from(vertices.len()).unwrap_or(u32::MAX);
                    lookup.insert(key, index);
                    vertices.push(HdVertex {
                        position,
                        normal,
                        uv,
                    });
                    skin.push(to_hd_skin(
                        mesh.skin.get(vi as usize).copied().unwrap_or(Skin4::ZERO),
                    ));
                    index
                }
            };
            indices.push(index);
        }
    }

    let skin = if mesh.has_skin && !skin.is_empty() {
        Some(skin)
    } else {
        None
    };
    (vertices, indices, skin)
}

pub(crate) fn to_hd_skin(skin: Skin4) -> HdSkin {
    HdSkin {
        bone: skin.bone.map(|b| u8::try_from(b).unwrap_or(u8::MAX)),
        weight: skin.weight,
    }
}

fn welded_box(meshes: &[CornerMesh]) -> ([f32; 3], [f32; 3]) {
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for mesh in meshes {
        for p in &mesh.positions {
            for (&c, (l, h)) in p.iter().zip(lo.iter_mut().zip(hi.iter_mut())) {
                if c < *l {
                    *l = c;
                }
                if c > *h {
                    *h = c;
                }
            }
        }
    }
    if !lo[0].is_finite() {
        return ([0.0; 3], [0.0; 3]);
    }
    (lo, hi)
}

fn submesh_box(submeshes: &[HdSubMesh]) -> ([f32; 3], [f32; 3]) {
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for sm in submeshes {
        for v in &sm.vertices {
            for (&c, (l, h)) in v.position.iter().zip(lo.iter_mut().zip(hi.iter_mut())) {
                if c < *l {
                    *l = c;
                }
                if c > *h {
                    *h = c;
                }
            }
        }
    }
    if !lo[0].is_finite() {
        return ([0.0; 3], [0.0; 3]);
    }
    (lo, hi)
}

fn box_ratio(source: ([f32; 3], [f32; 3]), output: ([f32; 3], [f32; 3])) -> f32 {
    let diag = |(lo, hi): ([f32; 3], [f32; 3])| {
        let d = [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]];
        (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
    };
    let s = diag(source);
    if s <= 1e-9 {
        return 1.0;
    }
    diag(output) / s
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::indexing_slicing,
        clippy::expect_used,
        clippy::unwrap_used,
        clippy::panic
    )]

    use super::*;
    use sf_assets::gltf::{read_glb, write_glb};
    use sf_assets::msb::{MeshTriangle, MeshVertex, SubMesh};

    fn box_msb() -> MsbDocument {
        let corners = [
            [0.0, 0.0, 0.0],
            [10.0, 0.0, 0.0],
            [10.0, 10.0, 0.0],
            [0.0, 10.0, 0.0],
            [0.0, 0.0, 10.0],
            [10.0, 0.0, 10.0],
            [10.0, 10.0, 10.0],
            [0.0, 10.0, 10.0],
        ];
        let quads = [
            [0, 3, 2, 1],
            [4, 5, 6, 7],
            [0, 1, 5, 4],
            [2, 3, 7, 6],
            [1, 2, 6, 5],
            [0, 4, 7, 3],
        ];
        let mut vertices: Vec<MeshVertex> = Vec::new();
        let mut triangles: Vec<MeshTriangle> = Vec::new();
        for q in quads {
            let [a, b, c, d] = q;
            for &i in &[a, b, c, d] {
                vertices.push(vertex(corners[i]));
            }
            let base = (vertices.len() - 4) as u16;
            triangles.push(MeshTriangle {
                indices: [base, base + 1, base + 2],
                control: 0,
            });
            triangles.push(MeshTriangle {
                indices: [base, base + 2, base + 3],
                control: 0,
            });
        }
        MsbDocument {
            submeshes: vec![SubMesh {
                vertices,
                triangles,
                material_raw: vec![0u8; 206],
            }],
            bounding_box: ([0.0; 3], [10.0; 3]),
        }
    }

    fn vertex(p: [f32; 3]) -> MeshVertex {
        MeshVertex {
            position: p,
            normal: [0.0, 0.0, 1.0],
            weights: [0xff, 0xff, 0xff, 0xff],
            uv: [p[0] / 10.0, p[2] / 10.0],
            bone_indices: [0xff, 0xff, 0xff, 0xff],
        }
    }

    #[test]
    fn a_box_converts_to_a_straight_hd_mesh() {
        let msb = box_msb();
        let opts = HdOptions::default();
        let (hd, stats) = build(&msb, None, None, Category::Building, &opts);
        assert!(
            stats.level >= 1,
            "a small box may be subdivided (level {})",
            stats.level
        );
        // A box is flat walls and hard corners: adaptive refinement leaves it as it is.
        assert_eq!(stats.output_triangles, stats.source_triangles);
        assert!(
            (stats.bbox_ratio - 1.0).abs() < 1e-3,
            "box bbox {:?}",
            stats.bbox_ratio
        );
        // Every HD vertex is still on the box.
        for sm in &hd.submeshes {
            for v in &sm.vertices {
                for c in v.position {
                    assert!((-1e-3..=10.0 + 1e-3).contains(&c), "{:?}", v.position);
                }
            }
        }
        // And it survives the container.
        let bytes = write_glb(&hd);
        let back = read_glb(&bytes).expect("read back");
        assert_eq!(back.submeshes.len(), 1);
        assert_eq!(
            back.submeshes.first().map(|s| s.indices.len()).unwrap_or(0),
            stats.output_triangles * 3
        );
    }

    /// ASSETS-03-17: a figure split into two submeshes (by material) along a smooth seam. The model
    /// decides the seam once: both sides bend it alike (the same points, so no crack) and it
    /// rounds like the rest of the surface instead of staying a polygon.
    #[test]
    fn a_smooth_material_seam_bends_alike_on_both_sides() {
        let mut sphere = crate::testmesh::sphere(6, 8);
        sphere.normals = sphere
            .faces
            .iter()
            .flat_map(|f| f.map(|i| sphere.positions[i as usize].map(|c| -c)))
            .collect();
        // The two halves keep the whole position list (shared, bit-identical) and their faces.
        let half = |north: bool| {
            let keep: Vec<usize> = (0..sphere.faces.len())
                .filter(|&f| {
                    let y: f32 = sphere.faces[f]
                        .iter()
                        .map(|&v| sphere.positions[v as usize][1])
                        .sum();
                    (y > 0.0) == north
                })
                .collect();
            let mut m = sphere.clone();
            m.faces = keep.iter().map(|&f| sphere.faces[f]).collect();
            m.normals = keep
                .iter()
                .flat_map(|&f| (0..3).map(move |k| f * 3 + k))
                .map(|i| sphere.normals[i])
                .collect();
            m.uv = vec![[0.0, 0.0]; m.faces.len() * 3];
            m
        };
        let parts = [half(true), half(false)];
        let joined = joined_edges(&parts, 50.0, DEFAULT_WELD_EPSILON);
        for side in &joined {
            assert_eq!(
                side.values()
                    .filter(|j| j.seam && j.curve.is_some())
                    .count(),
                8,
                "the equator's eight edges bend on both sides"
            );
        }
        let out: Vec<CornerMesh> = parts
            .iter()
            .zip(&joined)
            .map(|(m, j)| {
                crate::pn::refine_joined(m, 4, 50.0, ControlNormals::Artist, Patch::Phong, j)
            })
            .collect();
        // The new points of the seam, from each side, bit for bit: the vertices of each side's
        // boundary edges beyond the source's own.
        let seam = |m: &CornerMesh| {
            let mut uses: BTreeMap<(u32, u32), u32> = BTreeMap::new();
            for f in &m.faces {
                for k in 0..3 {
                    let (a, b) = (f[k], f[(k + 1) % 3]);
                    *uses.entry((a.min(b), a.max(b))).or_default() += 1;
                }
            }
            let mut pts: Vec<[u32; 3]> = uses
                .iter()
                .filter(|(_, n)| **n == 1)
                .flat_map(|((a, b), _)| [*a, *b])
                .filter(|&v| v as usize >= sphere.positions.len())
                .map(|v| m.positions[v as usize].map(f32::to_bits))
                .collect();
            pts.sort_unstable();
            pts.dedup();
            pts
        };
        let (north, south) = (seam(&out[0]), seam(&out[1]));
        assert_eq!(north.len(), 8 * 3, "three new points on each seam edge");
        assert_eq!(north, south, "the two sides disagree on the seam: a crack");
        // Bent: the middle points come out of the straight chords toward the unit sphere.
        let chord_mid = (std::f32::consts::PI / 8.0).cos();
        let widest = north
            .iter()
            .map(|p| {
                let p = p.map(f32::from_bits);
                (p[0] * p[0] + p[2] * p[2]).sqrt()
            })
            .fold(0.0f32, f32::max);
        assert!(
            widest > chord_mid + 0.02,
            "the seam stayed straight (widest {widest}, chord midpoint {chord_mid})"
        );
    }

    #[test]
    fn trees_have_their_own_rule_and_nothing_else_does() {
        assert_eq!(Category::of_name("nature_tree_beech_large"), Category::Tree);
        assert_eq!(Category::of_name("Nature_Tree_Conifer1"), Category::Tree);
        assert_eq!(
            Category::of_name("nature_crushable_rock1"),
            Category::Nature
        );
        assert_eq!(Category::of_name("nature_bush_tropic1"), Category::Nature);
        assert_eq!(
            Category::of_name("building_human_wall_long"),
            Category::Building
        );
        assert_eq!(Category::of_name("figure_hero_male"), Category::Figure);
        // A tree rounds a four-sided tube (90 degrees); buildings and rocks keep their creases and
        // their two segments per edge.
        assert!(Category::Tree.crease_angle_deg() > 90.0);
        assert_eq!(Category::Tree.family(), Category::Nature);
        for c in [Category::Building, Category::Nature] {
            assert!(c.crease_angle_deg() <= 30.0);
            assert_eq!(c.pn_max_level(), PN_MAX_LEVEL);
            assert_eq!(c.pn_patch(), Patch::Cubic);
            assert_eq!(c.pn_control(), ControlNormals::Cluster);
        }
        assert!(Category::Tree.pn_max_level() > PN_MAX_LEVEL);
        // Retired clause (O5-42, ASSETS-03-17): r59 held figures at a 50-degree crease and two
        // segments per edge, which kept every low-poly limb faceted (the owner's "high-poly
        // characters still look blocky"). Figures now round like trees, on their own patch.
        assert!(Category::Figure.crease_angle_deg() > 90.0);
        assert!(Category::Figure.pn_max_level() > PN_MAX_LEVEL);
        assert_eq!(Category::Figure.pn_patch(), Patch::Phong);
        assert_eq!(Category::Figure.pn_control(), ControlNormals::Artist);
    }

    #[test]
    fn the_triangle_budget_bounds_the_level() {
        let msb = box_msb();
        let opts = HdOptions {
            triangle_budget: 20,
            ..HdOptions::default()
        };
        let (_hd, stats) = build(&msb, None, None, Category::Building, &opts);
        // 12 source triangles: level 0 (12) fits, level 1 (48) does not.
        assert_eq!(stats.level, 0);
        assert_eq!(stats.output_triangles, stats.source_triangles);
    }

    /// O5-42 (the owner 2026-11-23): a figure gets 3 segments per source edge by default, 4 on the
    /// High quality; the triangle budget cuts either down, and a building does not read the
    /// setting. (The triangle count per segment count is `pn::tests`; the box's flat faces stay
    /// unrefined here.)
    #[test]
    fn a_figure_gets_three_segments_by_default_and_four_on_high() {
        let msb = box_msb();
        let tris = |category, segments, budget| {
            let opts = HdOptions {
                figure_segments: segments,
                triangle_budget: budget,
                ..HdOptions::default()
            };
            let (_, stats) = build(&msb, None, None, category, &opts);
            stats.segments
        };
        assert_eq!(
            tris(Category::Figure, None, 250_000),
            FIGURE_SEGMENTS_DEFAULT
        );
        assert_eq!(
            tris(Category::Figure, Some(FIGURE_SEGMENTS_HIGH), 250_000),
            4
        );
        // 12 source triangles: 4 segments (192) do not fit 150, 3 (108) do; 100 leaves 2 (48).
        assert_eq!(tris(Category::Figure, Some(4), 150), 3);
        assert_eq!(tris(Category::Figure, Some(4), 100), 2);
        // A building keeps the level rule whatever the setting says.
        assert_eq!(tris(Category::Building, Some(4), 250_000), 2);
        assert_eq!(
            figure_segments_within(9, 1, usize::MAX),
            4,
            "never past High"
        );
        assert_eq!(figure_segments_within(0, 1, usize::MAX), 1);
    }
}
