// SPDX-License-Identifier: GPL-3.0-or-later
//! Face head assets in the figure renderer (ours, face2-ingame-r55; `docs/spec/FACE-02.md`
//! FACE-02-20).
//!
//! A head asset is a modelled head with ARKit morph targets that replaces a figure's shipped head
//! up close. The renderer knows nothing of `sf-face`: the app reads the asset and hands over a
//! [`HeadInput`] through a provider ([`set_provider`]) the model loader asks for each recipe mesh.
//!
//! **How it is drawn.** When a [`crate::FigureModel`] loads and a head exists for one of its
//! meshes, the head is **appended to the model** ([`append`]) as two more parts on the host's
//! skeleton, so the host's bone palette skins them in the same compute pass and every pass that
//! draws the figure (main, shadow, reflection, silhouette) draws them:
//!
//! 1. the **hidden host triangles** keep their place in their submeshes but get private copies of
//!    their corners (part `n`), so they can vanish without touching the triangles that stay;
//! 2. the **head** (part `n + 1`): its vertices, one submesh per primitive with its material.
//!
//! Which of the two shows is the skinning pass's part mode (the carried-goods collapse,
//! [`crate::skinning::PART_COLLAPSED`]): the model registers the head as a good that is never
//! carried ([`HEAD_GOOD`]), so every pose the model makes - the CPU's, a portrait's, the GPU's -
//! collapses the head and keeps the shipped face; a face command whose morph names the two parts
//! ([`FaceMorph::head_parts`]) turns it round in the compute pass (head shown, hidden copies
//! collapsed). No buffer, scene or draw list changes when the head comes and goes.

use crate::face_morph::{FaceMorph, MorphEntry};
use crate::math::{Mat4, Vec3};
use crate::scene::{
    Blend, Material, MaterialClass, Mesh, Reflective, Shading, SkinVertex, SubMeshRange,
    TextureData, TexturePixels, Vertex,
};
use std::sync::{Arc, OnceLock};

/// The name prefix of a head's textures: they live in the asset, not in a file, so the scene
/// never drops their pixels ([`crate::scene::TextureData::release_pixels`]).
pub const TEXTURE_PREFIX: &str = "facehead:";

/// What a head primitive is (FACE-02-20's `sf_part`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HeadPartKind {
    Skin,
    Hair,
    Eye,
    Cornea,
    Teeth,
    Mouth,
    Lashes,
    Brows,
}

impl HeadPartKind {
    /// Teeth and mouth: darkened in the shader as the jaw closes.
    pub fn interior(self) -> bool {
        matches!(self, HeadPartKind::Teeth | HeadPartKind::Mouth)
    }
}

/// Which host triangles the head replaces.
#[derive(Clone, Debug, PartialEq)]
pub enum HeadHide {
    /// Every triangle of the host part whose three vertices carry at least this weight of the
    /// skeleton's head bone.
    HeadWeight(f32),
    /// `(submesh of the host part, first triangle, count)`; submeshes counted in the part's own
    /// order from 0; refused when the host part does not have `host_triangles` triangles.
    Triangles {
        ranges: Vec<[u32; 3]>,
        host_triangles: Option<u32>,
    },
}

/// One head primitive, in the host's bind space (or the asset's own, see
/// [`HeadInput::inverse_bind`]).
#[derive(Clone, Debug)]
pub struct HeadPartInput {
    pub kind: HeadPartKind,
    pub vertices: Vec<Vertex>,
    /// Indices into [`HeadInput::joints`] and the weights (at most four).
    pub joints: Vec<[u16; 4]>,
    pub weights: Vec<[f32; 4]>,
    pub indices: Vec<u32>,
    /// Index into [`HeadInput::textures`].
    pub texture: Option<usize>,
    pub colour: [f32; 4],
    /// Per vertex, the morph entries (`shape` < [`HeadInput::targets`]).
    pub morph: Vec<Vec<MorphEntry>>,
}

/// A head asset as the renderer takes it.
#[derive(Clone, Debug)]
pub struct HeadInput {
    /// The host figure mesh stem the head belongs to.
    pub host: String,
    /// Joint names (the host skeleton's bone names, compared case-insensitively).
    pub joints: Vec<String>,
    /// The asset's inverse bind matrices. All identity (or empty): the vertices are already in
    /// the host's bind space. Otherwise each vertex is brought there by
    /// `sum(w * reference(bone) * inverse_bind(joint))`, so an asset exported in another frame
    /// (a y-up export of the same armature) lands where the host stands.
    pub inverse_bind: Vec<Mat4>,
    pub hide: HeadHide,
    pub parts: Vec<HeadPartInput>,
    /// RGBA8 pictures.
    pub textures: Vec<(u32, u32, Vec<u8>)>,
    /// How many morph targets the weights index (`sf_face::synth::N_SHAPES`).
    pub targets: u32,
}

/// A model's appended head: where it lies and how to switch it.
#[derive(Debug)]
pub struct FaceHead {
    pub host: String,
    /// The private copies of the hidden host triangles' corners.
    pub hidden: std::ops::Range<u32>,
    /// The head's own vertices.
    pub first_vertex: u32,
    pub vertex_count: u32,
    /// The morph over the appended vertices (with the interior range).
    pub morph: Arc<FaceMorph>,
    /// How many host triangles it hides.
    pub hidden_triangles: usize,
    /// The asset it was made from (its textures, for a CPU picture such as a dialog bust).
    pub input: Option<Arc<HeadInput>>,
    /// The model's material index of each head part and what the part is, so a CPU picture can
    /// tell the cornea apart from the other parts (FACE-02-20).
    pub part_materials: Vec<(usize, HeadPartKind)>,
    /// How many host hair-piece triangles the head is held under (FACE-02-43); 0 when it comes
    /// through none and is drawn without the treatment.
    pub hair_cover: usize,
}

impl FaceHead {
    /// Whether the model's material `material` is the head's cornea (the eye's clear shell,
    /// which the GPU blends and a CPU picture must not draw opaque).
    pub fn is_cornea(&self, material: usize) -> bool {
        self.part_materials
            .iter()
            .any(|(m, k)| *m == material && *k == HeadPartKind::Cornea)
    }

    /// The head's texture called `name` ([`TEXTURE_PREFIX`]`host:index`), from the asset: a
    /// head texture has no file to read again.
    pub fn texture(&self, name: &str) -> Option<TextureData> {
        let input = self.input.as_ref()?;
        let index: usize = name
            .strip_prefix(TEXTURE_PREFIX)?
            .strip_prefix(input.host.as_str())?
            .strip_prefix(':')?
            .parse()
            .ok()?;
        let (width, height, rgba) = input.textures.get(index)?;
        Some(TextureData {
            name: name.to_string(),
            width: *width,
            height: *height,
            pixels: TexturePixels::rgba(rgba.clone()),
            verdicts: None,
        })
    }
}

type Provider = dyn Fn(&str) -> Option<Arc<HeadInput>> + Send + Sync;

static PROVIDER: OnceLock<Box<Provider>> = OnceLock::new();

/// Install the function the model loader asks for a mesh stem's head (once per process; the app
/// installs it at start). Later calls are ignored.
pub fn set_provider(f: impl Fn(&str) -> Option<Arc<HeadInput>> + Send + Sync + 'static) {
    let _ = PROVIDER.set(Box::new(f));
}

/// When a model load attaches a head (FACE-02-36).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeadLoading {
    /// Every model load asks the provider (the review tools and tests; the default).
    AtModelLoad,
    /// Only a load inside [`with_heads`] asks it: the game's scene build and spawns load every
    /// figure with its shipped face, and the face director loads a headed model for a dialog,
    /// a cutscene or a script's request (the owner's 2026-11-17 decision).
    OnRequest,
}

static ON_REQUEST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

thread_local! {
    static WANTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Set when model loads attach heads (process-wide).
pub fn set_loading(loading: HeadLoading) {
    ON_REQUEST.store(
        loading == HeadLoading::OnRequest,
        std::sync::atomic::Ordering::Relaxed,
    );
}

/// When model loads attach heads now.
pub fn loading() -> HeadLoading {
    if ON_REQUEST.load(std::sync::atomic::Ordering::Relaxed) {
        HeadLoading::OnRequest
    } else {
        HeadLoading::AtModelLoad
    }
}

/// Run `f` (a model load) with heads attached under [`HeadLoading::OnRequest`]: on this thread
/// only, and only for the call.
pub fn with_heads<T>(f: impl FnOnce() -> T) -> T {
    let before = WANTED.with(|w| w.replace(true));
    let out = f();
    WANTED.with(|w| w.set(before));
    out
}

/// Whether a load asks the provider: always at model load, else only inside [`with_heads`].
fn admits(loading: HeadLoading, wanted: bool) -> bool {
    loading == HeadLoading::AtModelLoad || wanted
}

/// The head of `stem`, if a provider is installed, the loading policy admits the load
/// ([`HeadLoading`]) and the provider has one.
pub(crate) fn find(stem: &str) -> Option<Arc<HeadInput>> {
    if !admits(loading(), WANTED.with(std::cell::Cell::get)) {
        return None;
    }
    PROVIDER.get().and_then(|p| p(stem))
}

/// Make the levels (bleed and mip chain) of a headed model's head textures now, on the calling
/// thread - the head's loader thread - so the window's hand-over only writes them, one texture per
/// frame ([`crate::gpu::GpuRenderer::extend_deferring_heads`]). Returns how many were staged.
pub fn stage_textures(model: &crate::FigureModel) -> usize {
    model
        .textures
        .iter()
        .filter(|t| crate::gpu::stage_head_texture(t))
        .count()
}

/// Where one drawing of a live figure lies in the scene: the node, its mesh, the model it is
/// posed from and the silhouette the selection ring reads (FACE-02-36). A figure with a headed
/// drawing swaps between its own and the headed one; both stay in the scene, the one not shown
/// hidden, so a swap changes no buffer and needs no hand-over of its own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Drawing {
    pub node: usize,
    pub mesh: usize,
    pub model: usize,
    pub solid: Option<crate::scene::Solid>,
}

impl Drawing {
    /// The drawing figure `at` of `live` shows now (`None` without a model).
    pub fn of(live: &crate::live::LiveScene, at: usize) -> Option<Drawing> {
        let f = live.figures.get(at)?;
        Some(Drawing {
            node: f.node,
            mesh: f.mesh,
            model: f.model?,
            solid: f.solid,
        })
    }
}

/// Take a model loaded with its head ([`with_heads`]) into the live scene: the model joins
/// [`crate::live::LiveScene::models`] and its template mesh (never drawn by a node) joins the
/// scene. Returns `(model index, template mesh)`. The scene grew: the caller hands it to the
/// renderer as growth (no rebuild).
///
/// `plain` is the model the head was appended to and a scene mesh of it (`(model, mesh)`): the
/// headed model's own materials and textures are the plain one's followed by the head's
/// ([`append`]), so the template reuses the plain model's scene materials and only the head's
/// materials and textures join the scene. Uploading the whole body's textures again cost the
/// window 110-160 ms per headed model (headload-r68, Greyfell). Without `plain`, or when the two
/// do not line up, everything is added.
pub fn adopt_model(
    live: &mut crate::live::LiveScene,
    mut model: crate::FigureModel,
    plain: Option<(usize, usize)>,
) -> (usize, usize) {
    let mut mesh = model.mesh.clone();
    mesh.vertices = model.pose(None, 0.0, 0.0);
    let shared = plain.and_then(|(m, at)| shared_with_plain(live, &model, m, at));
    let template = match shared {
        Some(shared) => {
            let textures = std::mem::take(&mut model.textures);
            let texture_base = live.scene.textures.len();
            let material_base = live.scene.materials.len();
            for (local, sm) in mesh.submeshes.iter_mut().enumerate() {
                sm.material = if local < shared.submeshes {
                    shared.material_base + sm.material
                } else {
                    material_base + sm.material.saturating_sub(shared.materials)
                };
            }
            for mut material in model.materials.iter().skip(shared.materials).cloned() {
                material.promote_translucent_sheet(material.texture.and_then(|t| textures.get(t)));
                material.texture = material
                    .texture
                    .map(|t| texture_base + t.saturating_sub(shared.textures));
                live.scene.materials.push(material);
            }
            live.scene
                .textures
                .extend(textures.into_iter().skip(shared.textures));
            live.scene.meshes.push(mesh.into());
            live.scene.meshes.len() - 1
        }
        None => live.scene.add_model(
            mesh,
            model.materials.clone(),
            std::mem::take(&mut model.textures),
        ),
    };
    live.models.push(model);
    (live.models.len() - 1, template)
}

/// How a headed model lines up with its plain model in the scene.
struct Shared {
    /// The plain model's scene material base.
    material_base: usize,
    /// The plain model's material, texture and submesh counts: the headed model's lists begin
    /// with exactly these.
    materials: usize,
    textures: usize,
    submeshes: usize,
}

/// Whether `headed` begins with plain model `plain`'s materials, textures and submeshes, and the
/// scene mesh `at` (one of the plain model's) gives the scene's material base.
fn shared_with_plain(
    live: &crate::live::LiveScene,
    headed: &crate::FigureModel,
    plain: usize,
    at: usize,
) -> Option<Shared> {
    let model = live.models.get(plain)?;
    let scene_mesh = live.scene.meshes.get(at)?;
    let (materials, textures, submeshes) = (
        model.materials.len(),
        model.texture_files.len(),
        model.mesh.submeshes.len(),
    );
    let lined_up = headed.materials.len() >= materials
        && headed.texture_files.len() >= textures
        && headed.texture_files.get(..textures) == Some(model.texture_files.as_slice())
        && headed.mesh.submeshes.len() >= submeshes
        && scene_mesh.submeshes.len() == submeshes;
    if !lined_up {
        return None;
    }
    let first = model.mesh.submeshes.first()?;
    let material_base = scene_mesh
        .submeshes
        .first()?
        .material
        .checked_sub(first.material)?;
    let same = model
        .mesh
        .submeshes
        .iter()
        .zip(&scene_mesh.submeshes)
        .zip(&headed.mesh.submeshes)
        .all(|((p, s), h)| s.material == material_base + p.material && h.material == p.material);
    // The head's own materials name only the head's own textures.
    let head_textures_only = headed
        .materials
        .iter()
        .skip(materials)
        .all(|m| m.texture.is_none_or(|t| t >= textures));
    let in_scene = material_base + materials <= live.scene.materials.len();
    (same && head_textures_only && in_scene).then_some(Shared {
        material_base,
        materials,
        textures,
        submeshes,
    })
}

/// A new, hidden drawing of adopted model `model` (its `template` mesh copied, as a figure's own
/// instance is): a node that draws nothing until [`show`] gives it a figure. `None` when the
/// template is not in the scene.
pub fn add_drawing(
    live: &mut crate::live::LiveScene,
    model: usize,
    template: usize,
) -> Option<Drawing> {
    let instance = live.scene.meshes.get(template)?.clone();
    let solid = crate::scene::solid_of_mesh(&instance);
    live.scene.meshes.push(instance);
    let mesh = live.scene.meshes.len() - 1;
    let hidden = crate::live::hidden_transform();
    live.scene.push_node(crate::scene::Node {
        mesh,
        transform: hidden,
        kind: crate::scene::NodeKind::Figure,
        label: format!("face head {model}"),
        skinned: true,
    });
    live.base_transforms.push(hidden);
    Some(Drawing {
        node: live.scene.nodes.len() - 1,
        mesh,
        model,
        solid,
    })
}

/// Show `next` for figure `at` instead of the drawing it shows now, which is hidden and handed
/// back. The figure's per-frame transform follows its node, so the new node takes the old one's
/// place from the next frame; the caller re-poses the figure (its new mesh holds no pose yet).
pub fn show(live: &mut crate::live::LiveScene, at: usize, next: Drawing) -> Option<Drawing> {
    let before = Drawing::of(live, at)?;
    if before == next {
        return Some(before);
    }
    let hidden = crate::live::hidden_transform();
    let base = live
        .base_transforms
        .get(before.node)
        .copied()
        .unwrap_or(hidden);
    let placed = live
        .scene
        .nodes
        .get(before.node)
        .map_or(hidden, |n| n.transform);
    if let Some(t) = live.base_transforms.get_mut(next.node) {
        *t = base;
    }
    if let Some(n) = live.scene.nodes.get_mut(next.node) {
        n.transform = placed;
    }
    if let Some(t) = live.base_transforms.get_mut(before.node) {
        *t = hidden;
    }
    if let Some(n) = live.scene.nodes.get_mut(before.node) {
        n.transform = hidden;
    }
    let f = live.figures.get_mut(at)?;
    f.node = next.node;
    f.mesh = next.mesh;
    f.model = Some(next.model);
    f.solid = next.solid;
    Some(before)
}

/// The carried-good byte the head part is registered under in the model (never carried, so the
/// model's own poses always collapse it; only a face command with the head shows it).
pub const HEAD_GOOD: u8 = u8::MAX;

/// The head's width in the model's metres, for the gaps of [`overlay_layers`] (ours: the hero's
/// head is about 0.16 m across; the figure rows scale the models, not this number).
pub const HEAD_WIDTH_M: f32 = 0.16;
/// Between which distances (in head widths) behind a triangle another host triangle facing the
/// same way makes it a **layer** over the surface: hair hanging over the forehead, a flap over
/// the cheek (FACE-02-16's `LAYER_GAP`, `sf-facefit` `Surface::overlay_layers`).
pub const LAYER_GAP: (f32, f32) = (0.003, 0.08);

/// Which of `triangles` (indices into `vertices`) are a layer over more of the same surface:
/// another triangle faces the same way (normals within 60 degrees) between `gap.0` and `gap.1`
/// metres straight behind its centre. Hair that hangs over the face is such a layer; the skin it
/// lies on is not. O3-3 (ours): a head asset replaces the skin under the face but keeps these,
/// so the hair stays while a figure talks (FACE-02-39).
pub fn overlay_layers(vertices: &[Vertex], triangles: &[[u32; 3]], gap: (f32, f32)) -> Vec<bool> {
    fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
        [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
    }
    fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
        a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
    }
    fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    }
    fn unit(a: [f32; 3]) -> [f32; 3] {
        let l = dot(a, a).sqrt();
        if l > 1e-12 {
            [a[0] / l, a[1] / l, a[2] / l]
        } else {
            [0.0; 3]
        }
    }
    let corners = |t: &[u32; 3]| -> Option<[[f32; 3]; 3]> {
        Some([
            vertices.get(t[0] as usize)?.position,
            vertices.get(t[1] as usize)?.position,
            vertices.get(t[2] as usize)?.position,
        ])
    };
    // Per triangle: corners, centre and the face normal turned to agree with the vertex normals.
    type Corners = ([[f32; 3]; 3], [f32; 3], [f32; 3]);
    let info: Vec<Option<Corners>> = triangles
        .iter()
        .map(|t| {
            let p = corners(t)?;
            let n = unit(cross(sub(p[1], p[0]), sub(p[2], p[0])));
            let mut smooth = [0.0f32; 3];
            for v in t {
                let vn = vertices.get(*v as usize)?.normal;
                for (s, n) in smooth.iter_mut().zip(vn) {
                    *s += n;
                }
            }
            let n = if dot(n, smooth) < 0.0 {
                [-n[0], -n[1], -n[2]]
            } else {
                n
            };
            let c = [
                (p[0][0] + p[1][0] + p[2][0]) / 3.0,
                (p[0][1] + p[1][1] + p[2][1]) / 3.0,
                (p[0][2] + p[1][2] + p[2][2]) / 3.0,
            ];
            Some((p, c, n))
        })
        .collect();
    info.iter()
        .enumerate()
        .map(|(i, me)| {
            let Some((_, c, n)) = *me else {
                return false;
            };
            let origin = [
                c[0] - n[0] * gap.0,
                c[1] - n[1] * gap.0,
                c[2] - n[2] * gap.0,
            ];
            let dir = [-n[0], -n[1], -n[2]];
            let reach = gap.1 - gap.0;
            info.iter().enumerate().any(|(j, other)| {
                let Some((p, _, m)) = other else {
                    return false;
                };
                if j == i || dot(*m, n) <= 0.5 {
                    return false;
                }
                // Moller-Trumbore, the segment `origin .. origin + dir * reach`.
                let e1 = sub(p[1], p[0]);
                let e2 = sub(p[2], p[0]);
                let h = cross(dir, e2);
                let det = dot(e1, h);
                if det.abs() < 1e-12 {
                    return false;
                }
                let f = 1.0 / det;
                let s = sub(origin, p[0]);
                let u = f * dot(s, h);
                if !(0.0..=1.0).contains(&u) {
                    return false;
                }
                let q = cross(s, e1);
                let v = f * dot(dir, q);
                if v < 0.0 || u + v > 1.0 {
                    return false;
                }
                let t = f * dot(e2, q);
                t >= 0.0 && t <= reach
            })
        })
        .collect()
}

/// How many rings of neighbouring triangles a layer takes along: its edge, where no surface lies
/// behind it any more, belongs to it (the cut would otherwise leave the flap in shreds).
pub const LAYER_RINGS: u32 = 1;

/// The host triangles a head asset must not hide (O3-3, FACE-02-39): the layers of
/// [`overlay_layers`] and [`LAYER_RINGS`] ring of the triangles that share a corner with them.
pub fn kept_triangles(vertices: &[Vertex], triangles: &[[u32; 3]]) -> Vec<bool> {
    let mut flags = overlay_layers(
        vertices,
        triangles,
        (LAYER_GAP.0 * HEAD_WIDTH_M, LAYER_GAP.1 * HEAD_WIDTH_M),
    );
    for _ in 0..LAYER_RINGS {
        let mut corner = std::collections::HashSet::new();
        for (t, on) in triangles.iter().zip(&flags) {
            if *on {
                corner.extend(t.iter().copied());
            }
        }
        for (t, on) in triangles.iter().zip(flags.iter_mut()) {
            if !*on && t.iter().any(|v| corner.contains(v)) {
                *on = true;
            }
        }
    }
    flags
}

/// The share of a loose piece's triangles that must be [`overlay_layers`] for the piece to be
/// **hair hung over the head** ([`hair_pieces`]; ours, FACE-02-43). Measured on the 64 avatar
/// heads: strands, side sheets, fringes and locks hang over more surface (0.10-1.0 of their
/// triangles are layers); the other loose pieces - neck, underside of the jaw, scalp patches,
/// parts split off only by their texture seams - are the surface itself (0-0.083).
pub const HAIR_LAYER_SHARE: f32 = 0.1;
/// A head vertex more than this far in front of a hair piece comes **through** it, metres (ours;
/// nearer than this is the asset's own copy of the piece, which lies on it).
pub const THROUGH_MIN: f32 = 0.0005;

/// The piece of each of `triangles` (pieces: triangles joined through shared vertex **indices**,
/// so a UV island is a piece), as one of the piece's vertex indices.
fn piece_of(triangles: &[[u32; 3]]) -> Vec<u32> {
    fn root(parent: &mut std::collections::HashMap<u32, u32>, mut v: u32) -> u32 {
        loop {
            let up = *parent.entry(v).or_insert(v);
            if up == v {
                return v;
            }
            let above = parent.get(&up).copied().unwrap_or(up);
            parent.insert(v, above);
            v = above;
        }
    }
    let mut parent = std::collections::HashMap::new();
    for t in triangles {
        let a = root(&mut parent, t[0]);
        for v in [t[1], t[2]] {
            let b = root(&mut parent, v);
            parent.insert(b, a);
        }
    }
    triangles.iter().map(|t| root(&mut parent, t[0])).collect()
}

/// Which of `triangles` are not part of the largest piece of the mesh ([`piece_of`]). On a host
/// head the largest piece is the face and skull.
pub fn loose_pieces(triangles: &[[u32; 3]]) -> Vec<bool> {
    let roots = piece_of(triangles);
    let mut size = std::collections::BTreeMap::<u32, usize>::new();
    for r in &roots {
        *size.entry(*r).or_default() += 1;
    }
    let largest = size.iter().max_by_key(|(_, n)| **n).map(|(r, _)| *r);
    roots.iter().map(|r| Some(*r) != largest).collect()
}

/// Which of `triangles` lie on a **hair piece**: a loose piece ([`loose_pieces`]) of which at
/// least [`HAIR_LAYER_SHARE`] of the triangles are layers over more surface ([`overlay_layers`]).
pub fn hair_pieces(vertices: &[Vertex], triangles: &[[u32; 3]]) -> Vec<bool> {
    let layers = overlay_layers(vertices, triangles, layer_gap());
    let loose = loose_pieces(triangles);
    let roots = piece_of(triangles);
    // Per piece: its triangles and how many of them are layers.
    let mut count = std::collections::BTreeMap::<u32, (usize, usize)>::new();
    for (r, layer) in roots.iter().zip(&layers) {
        let c = count.entry(*r).or_default();
        c.0 += 1;
        c.1 += usize::from(*layer);
    }
    roots
        .iter()
        .zip(loose)
        .map(|(r, loose)| {
            loose
                && count
                    .get(r)
                    .is_some_and(|(n, l)| *l as f32 >= HAIR_LAYER_SHARE * *n as f32)
        })
        .collect()
}

/// [`LAYER_GAP`] in the model's metres.
fn layer_gap() -> (f32, f32) {
    (LAYER_GAP.0 * HEAD_WIDTH_M, LAYER_GAP.1 * HEAD_WIDTH_M)
}

/// The unit normal of triangle `t` on the side its stored normals face, or `None` when the
/// triangle has no area.
fn front_normal(t: &[Vertex; 3]) -> Option<Vec3> {
    let [a, b, c] = t.map(|v| Vec3::from_array(v.position));
    let cross = (b - a).cross(c - a);
    let area = cross.length();
    if area <= 1e-10 {
        return None;
    }
    let n = cross.scale(1.0 / area);
    let smooth = t
        .iter()
        .fold(Vec3::ZERO, |s, v| s + Vec3::from_array(v.normal));
    Some(if n.dot(smooth) < 0.0 {
        n.scale(-1.0)
    } else {
        n
    })
}

/// Whether `p` comes through a triangle of `cover`: straight in front of it, more than
/// [`THROUGH_MIN`] and at most [`TUCK_REACH`] off it.
pub fn comes_through(p: [f32; 3], cover: &[[Vertex; 3]]) -> bool {
    let q = Vec3::from_array(p);
    cover.iter().any(|t| {
        let Some(n) = front_normal(t) else {
            return false;
        };
        let [a, b, c] = t.map(|v| Vec3::from_array(v.position));
        let height = (q - a).dot(n);
        if height <= THROUGH_MIN || height > TUCK_REACH {
            return false;
        }
        let foot = q - n.scale(height);
        (foot - closest_point(foot, a, b, c).0).length() <= 1e-5
    })
}

/// How far under a hair piece the head's surface is held, metres (ours).
pub const TUCK_CLEARANCE: f32 = 0.0015;
/// A head vertex up to this far in front of a hair piece belongs under it, metres (ours: the
/// measured overshoot of the first male head's insert is 4.8 mm).
pub const TUCK_REACH: f32 = 0.009;
/// Where the shipped face lies under that piece (its point nearest the vertex is behind the
/// piece's triangle), a head vertex up to this far in front belongs under it, metres (ours,
/// FACE-02-43: the modelled temples and brows stand 9-30 mm in front of hair that the shipped
/// face stays behind).
pub const TUCK_REACH_UNDER: f32 = 0.03;
/// How far beside a hair triangle's edge a vertex is still taken under it, metres (ours: the
/// insert's own triangles are a few millimetres wide and would else cross the edge).
pub const TUCK_MARGIN: f32 = 0.003;

/// `p` moved back under the hair triangles `cover` (corners, host bind space; the front is the
/// side the stored normals face): where `p` lies less than [`TUCK_CLEARANCE`] behind one or up to
/// [`TUCK_REACH`] in front of it, it goes to [`TUCK_CLEARANCE`] behind it, along that triangle's
/// normal. The reach is [`TUCK_REACH_UNDER`] for a triangle that `under` - the shipped face's
/// point nearest `p` - lies behind. Everywhere else `p` is unchanged.
pub fn tuck_under(p: [f32; 3], under: Option<[f32; 3]>, cover: &[[Vertex; 3]]) -> [f32; 3] {
    let mut q = Vec3::from_array(p);
    // A few rounds: neighbouring triangles of a bent sheet lie in different planes.
    for _ in 0..3 {
        let mut moved = false;
        for t in cover {
            let Some(n) = front_normal(t) else {
                continue;
            };
            let [a, b, c] = t.map(|v| Vec3::from_array(v.position));
            let height = (q - a).dot(n);
            let reach = match under {
                Some(s) if (Vec3::from_array(s) - a).dot(n) <= 0.0 => TUCK_REACH_UNDER,
                _ => TUCK_REACH,
            };
            if height <= 1e-5 - TUCK_CLEARANCE || height > reach {
                continue;
            }
            let foot = q - n.scale(height);
            if (foot - closest_point(foot, a, b, c).0).length() > TUCK_MARGIN {
                continue;
            }
            q = q - n.scale(height + TUCK_CLEARANCE);
            moved = true;
        }
        if !moved {
            break;
        }
    }
    q.to_array()
}

/// Two positions this close are one point of the surface (a texture seam's split corners), metres.
const SEAM: f32 = 0.0001;
/// The most times [`refined_under_hair`] takes one vertex through the sheets (the stepped heads'
/// layered fringes need four).
const UNDER_ROUNDS: u32 = 6;

/// The **HD refinement of a head must not come through hair the shipped head stays under**
/// (FACE-02-44; ours). The refined face is rounded (PN patches) while a hair sheet is a few large
/// flat triangles with its own rounding, so the refined skin bulges up to 11 mm in front of the
/// strands the shipped skin lies under, which the owner saw as the face clipping through the hair.
///
/// `shipped` is the head's own mesh `(vertices, triangles)`, `refined` its HD replacement
/// `(vertices, triangles)`. Every vertex of the refined mesh outside its hair pieces
/// ([`hair_pieces`]) that stands in front of one of those pieces by at most [`TUCK_REACH_UNDER`]
/// while the shipped face (its point nearest the vertex) lies behind that piece's plane goes to
/// [`TUCK_CLEARANCE`] behind it. A vertex welded to a hair piece, and every place where the
/// shipped face itself is in front, stays as it is. Returns the moves as `(vertex, new
/// position)`; normals are not changed.
pub fn refined_under_hair(
    shipped: (&[Vertex], &[[u32; 3]]),
    refined: (&[Vertex], &[[u32; 3]]),
) -> Vec<(u32, [f32; 3])> {
    let (vertices, triangles) = refined;
    let hair = hair_pieces(vertices, triangles);
    if !hair.contains(&true) {
        return Vec::new();
    }
    let corners = |v: &[Vertex], t: &[u32; 3]| -> Option<[Vertex; 3]> {
        let c: Vec<Vertex> = t
            .iter()
            .filter_map(|i| v.get(*i as usize).copied())
            .collect();
        <[Vertex; 3]>::try_from(c).ok()
    };
    let cover: Vec<[Vertex; 3]> = triangles
        .iter()
        .zip(&hair)
        .filter(|(_, h)| **h)
        .filter_map(|(t, _)| corners(vertices, t))
        .collect();
    let face: Vec<[Vertex; 3]> = shipped
        .1
        .iter()
        .zip(hair_pieces(shipped.0, shipped.1))
        .filter(|(_, h)| !*h)
        .filter_map(|(t, _)| corners(shipped.0, t))
        .collect();
    let cell = |p: [f32; 3]| p.map(|c| (c / SEAM).round() as i64);
    let welded: std::collections::HashSet<[i64; 3]> =
        cover.iter().flatten().map(|v| cell(v.position)).collect();
    let skin: std::collections::BTreeSet<u32> = triangles
        .iter()
        .zip(&hair)
        .filter(|(_, h)| !**h)
        .flat_map(|(t, _)| t.iter().copied())
        .collect();
    let mut moves = Vec::new();
    for index in skin {
        let Some(v) = vertices.get(index as usize) else {
            continue;
        };
        if welded.contains(&cell(v.position)) {
            continue;
        }
        let mut q = Vec3::from_array(v.position);
        let mut moved = false;
        // A few rounds: neighbouring triangles of a bent sheet, and sheets layered over each
        // other, lie in different planes.
        for _ in 0..UNDER_ROUNDS {
            // The shipped face where the vertex is now.
            let Some(under) = nearest_on(q.to_array(), &face).map(Vec3::from_array) else {
                break;
            };
            let mut again = false;
            for t in &cover {
                let Some(n) = front_normal(t) else {
                    continue;
                };
                let [a, b, c] = t.map(|x| Vec3::from_array(x.position));
                let height = (q - a).dot(n);
                if height <= 0.0 || height > TUCK_REACH_UNDER || (under - a).dot(n) > THROUGH_MIN {
                    continue;
                }
                let foot = q - n.scale(height);
                if (foot - closest_point(foot, a, b, c).0).length() > TUCK_MARGIN {
                    continue;
                }
                q = q - n.scale(height + TUCK_CLEARANCE);
                again = true;
            }
            moved |= again;
            if !again {
                break;
            }
        }
        if moved {
            moves.push((index, q.to_array()));
        }
    }
    moves
}

/// The triangles that stay drawn beside a head asset. `through` says that the asset comes
/// through one of the host's [`hair_pieces`] (FACE-02-42, FACE-02-43). If not, they are
/// [`kept_triangles`]. If so, they are every hair-piece triangle and, everywhere else, the
/// [`overlay_layers`] alone: their ring is skin lying flush on the face, which showed as shards
/// over the insert.
pub fn hair_triangles(vertices: &[Vertex], triangles: &[[u32; 3]], through: bool) -> Vec<bool> {
    if !through {
        return kept_triangles(vertices, triangles);
    }
    hair_pieces(vertices, triangles)
        .into_iter()
        .zip(overlay_layers(vertices, triangles, layer_gap()))
        .map(|(hair, own)| hair || own)
        .collect()
}

/// A head asset's vertex `v` in the host's bind space: `(position, normal)`. With `rebind`
/// (the asset was exported in another frame, [`HeadInput::inverse_bind`]) the vertex goes
/// through `sum(w * rebind(joint))`.
fn to_host_space(v: &Vertex, j: &[u16; 4], w: &[f32; 4], rebind: Option<&[Mat4]>) -> Vertex {
    let total: f32 = w.iter().filter(|x| **x > 0.0).sum();
    let Some(rebind) = rebind.filter(|_| total > 1e-6) else {
        return *v;
    };
    let mut q = Vec3::ZERO;
    let mut n = Vec3::ZERO;
    for (jj, ww) in j.iter().zip(w) {
        if *ww <= 0.0 {
            continue;
        }
        let m = rebind.get(*jj as usize).copied().unwrap_or(Mat4::IDENTITY);
        q = q + m
            .transform_point(Vec3::from_array(v.position))
            .scale(*ww / total);
        n = n + m
            .transform_vector(Vec3::from_array(v.normal))
            .scale(*ww / total);
    }
    Vertex {
        position: q.to_array(),
        normal: n.normalize_or(Vec3::Y).to_array(),
        uv: v.uv,
    }
}

/// The host's hair pieces ([`hair_pieces`]) as corner triples, when a part of `head` that lies
/// on the face ([`HeadPartKind::takes_shipped_light`]) comes through one of them
/// ([`comes_through`]); else empty, and the head is drawn without the treatment.
fn pieces_come_through(
    head: &HeadInput,
    rebind: Option<&[Mat4]>,
    vertices: &[Vertex],
    triangles: &[[u32; 3]],
) -> Vec<[Vertex; 3]> {
    let cover: Vec<[Vertex; 3]> = triangles
        .iter()
        .zip(hair_pieces(vertices, triangles))
        .filter(|(_, hair)| *hair)
        .filter_map(|(t, _)| {
            let corners: Vec<Vertex> = t
                .iter()
                .filter_map(|v| vertices.get(*v as usize).copied())
                .collect();
            <[Vertex; 3]>::try_from(corners).ok()
        })
        .collect();
    let through = head
        .parts
        .iter()
        .filter(|p| p.kind.takes_shipped_light())
        .any(|p| {
            p.vertices
                .iter()
                .zip(&p.joints)
                .zip(&p.weights)
                .any(|((v, j), w)| comes_through(to_host_space(v, j, w, rebind).position, &cover))
        });
    if through {
        cover
    } else {
        Vec::new()
    }
}

/// The host part a head attaches to, as [`append`] needs it.
pub(crate) struct HostPart<'a> {
    pub range: std::ops::Range<usize>,
    pub skin: &'a [SkinVertex],
    pub bone_names: Vec<String>,
    /// The bones' world reference transforms (`inverse(reference_inverse)`).
    pub reference: Vec<Mat4>,
}

/// Append `head` to a model's mesh, materials and textures. `parts_before` is how many parts
/// the model has: the caller pushes the hidden copies' part and then the head's. Returns the
/// head's placement and the two parts' skin bindings, or why it was refused.
pub(crate) fn append(
    head: &HeadInput,
    host: &HostPart<'_>,
    mesh: &mut Mesh,
    materials: &mut Vec<Material>,
    textures: &mut Vec<TextureData>,
    texture_files: &mut Vec<String>,
    parts_before: usize,
) -> Result<Appended, String> {
    // Joints by name.
    let mut bone_of = Vec::with_capacity(head.joints.len());
    for j in &head.joints {
        let b = host
            .bone_names
            .iter()
            .position(|n| n.eq_ignore_ascii_case(j))
            .ok_or_else(|| format!("joint '{j}' is not a bone of {}", head.host))?;
        bone_of.push(b);
    }
    let identity = head.inverse_bind.iter().all(|m| {
        m.0.iter()
            .flatten()
            .zip(Mat4::IDENTITY.0.iter().flatten())
            .all(|(a, b)| (a - b).abs() < 1e-6)
    });
    let rebind: Vec<Mat4> = head
        .inverse_bind
        .iter()
        .zip(&bone_of)
        .map(|(ibm, b)| host.reference.get(*b).copied().unwrap_or(Mat4::IDENTITY) * *ibm)
        .collect();

    // Hidden host triangles, then each host submesh reordered so they form its tail.
    let head_bones: Vec<bool> = host
        .bone_names
        .iter()
        .map(|n| n.to_ascii_lowercase().ends_with(" head"))
        .collect();
    let head_weight = |v: u32| -> f32 {
        let Some(local) = (v as usize).checked_sub(host.range.start) else {
            return 0.0;
        };
        let Some(sv) = host.skin.get(local) else {
            return 0.0;
        };
        let total = sv.total_weight();
        if !(total.is_finite() && total > 1e-6) {
            return 0.0;
        }
        let on: f32 = sv
            .bone
            .iter()
            .zip(sv.weight)
            .filter(|(b, _)| head_bones.get(**b as usize).copied().unwrap_or(false))
            .map(|(_, w)| w)
            .sum();
        on / total
    };
    let part_submeshes: Vec<usize> = mesh
        .submeshes
        .iter()
        .enumerate()
        .filter(|(_, s)| {
            mesh.indices
                .get(s.first_index)
                .is_some_and(|i| host.range.contains(&(*i as usize)))
        })
        .map(|(k, _)| k)
        .collect();
    // The host face's look (FACE-02-23): the material of the host part's largest submesh. A
    // ghost's is blended (the `.msb` render mode 1 with a material alpha of 0x77 where the living
    // twin has mode 0 and 0xff), and its head parts must be too, or a solid face floats in a
    // translucent figure.
    let look = part_submeshes
        .iter()
        .filter_map(|s| mesh.submeshes.get(*s))
        .max_by_key(|s| s.index_count)
        .and_then(|s| materials.get(s.material))
        .and_then(HostLook::of);
    if let HeadHide::Triangles {
        host_triangles: Some(want),
        ..
    } = &head.hide
    {
        let have: usize = part_submeshes
            .iter()
            .filter_map(|s| mesh.submeshes.get(*s))
            .map(|s| s.index_count / 3)
            .sum();
        if have != *want as usize {
            return Err(format!(
                "the hide list was made for {want} host triangles, this host has {have}"
            ));
        }
    }
    // O3-3 (FACE-02-39, ours): a triangle that is a layer over more of the host surface - the
    // hair that hangs over the forehead and the cheek - is not replaced by the head, which has
    // only skin, eyes and mouth: it stays, so the hair does not vanish while a figure talks.
    let part_triangles: Vec<[u32; 3]> = part_submeshes
        .iter()
        .filter_map(|s| mesh.submeshes.get(*s))
        .filter_map(|sm| {
            mesh.indices
                .get(sm.first_index..sm.first_index + sm.index_count)
        })
        .flat_map(|slice| slice.as_chunks::<3>().0.iter().copied())
        .collect();
    // FACE-02-43: the hair pieces the head is held under (empty when it comes through none).
    let rebound = (!identity).then_some(rebind.as_slice());
    let cover = pieces_come_through(head, rebound, &mesh.vertices, &part_triangles);
    let layers = hair_triangles(&mesh.vertices, &part_triangles, !cover.is_empty());
    let mut layer_at = 0usize;
    // The first index of each hidden triangle.
    let mut hidden_at: Vec<usize> = Vec::new();
    for (local, &s) in part_submeshes.iter().enumerate() {
        let Some(sm) = mesh.submeshes.get(s).copied() else {
            continue;
        };
        let Some(slice) = mesh
            .indices
            .get(sm.first_index..sm.first_index + sm.index_count)
        else {
            continue;
        };
        let triangles: Vec<[u32; 3]> = slice.as_chunks::<3>().0.to_vec();
        let mut hidden: Vec<bool> = match &head.hide {
            HeadHide::HeadWeight(min) => triangles
                .iter()
                .map(|t| t.iter().all(|v| head_weight(*v) >= *min))
                .collect(),
            HeadHide::Triangles { ranges: list, .. } => {
                let mut h = vec![false; triangles.len()];
                for [sub, first, count] in list {
                    if *sub as usize != local {
                        continue;
                    }
                    for t in *first..first.saturating_add(*count) {
                        if let Some(slot) = h.get_mut(t as usize) {
                            *slot = true;
                        }
                    }
                }
                h
            }
        };
        for (t, h) in hidden.iter_mut().enumerate() {
            if *h && layers.get(layer_at + t).copied().unwrap_or(false) {
                *h = false;
            }
        }
        layer_at += hidden.len();
        for (t, h) in hidden.iter().enumerate() {
            if *h {
                hidden_at.push(sm.first_index + t * 3);
            }
        }
    }
    let hidden_triangles = hidden_at.len();
    if hidden_triangles == 0 {
        return Err(format!("the head of {} hides no host triangle", head.host));
    }
    // The hidden triangles get private copies of their corners (one per host vertex), so the
    // skinning pass can collapse them without touching the triangles that stay.
    let hidden_first = mesh.vertices.len();
    if std::env::var_os("OPENFORCE_FACE_DEBUG").is_some() {
        let extent = |vs: &mut dyn Iterator<Item = u32>| {
            let mut lo = [f32::MAX; 3];
            let mut hi = [f32::MIN; 3];
            for v in vs {
                if let Some(p) = mesh.vertices.get(v as usize).map(|x| x.position) {
                    for ((l, h), c) in lo.iter_mut().zip(hi.iter_mut()).zip(p) {
                        *l = l.min(c);
                        *h = h.max(c);
                    }
                }
            }
            (lo, hi)
        };
        let indices = &mesh.indices;
        let hid = extent(
            &mut hidden_at
                .iter()
                .flat_map(|&a| (0..3).filter_map(move |k| indices.get(a + k).copied())),
        );
        let all = extent(&mut (host.range.start as u32..host.range.end as u32));
        eprintln!(
            "face head {}: {hidden_triangles} hidden triangles span {hid:?}; host spans {all:?}",
            head.host
        );
    }
    let mut copy_of: std::collections::BTreeMap<u32, u32> = std::collections::BTreeMap::new();
    let mut hidden_skin = Vec::new();
    for at in &hidden_at {
        for k in 0..3 {
            let Some(v) = mesh.indices.get(at + k).copied() else {
                continue;
            };
            let copy = match copy_of.get(&v) {
                Some(c) => *c,
                None => {
                    let c = mesh.vertices.len() as u32;
                    let vertex = mesh
                        .vertices
                        .get(v as usize)
                        .copied()
                        .ok_or("a host index")?;
                    mesh.vertices.push(vertex);
                    hidden_skin.push(
                        (v as usize)
                            .checked_sub(host.range.start)
                            .and_then(|l| host.skin.get(l))
                            .copied()
                            .unwrap_or(SkinVertex::ZERO),
                    );
                    copy_of.insert(v, c);
                    c
                }
            };
            if let Some(slot) = mesh.indices.get_mut(at + k) {
                *slot = copy;
            }
        }
    }
    let hidden_range = hidden_first as u32..mesh.vertices.len() as u32;
    // The shipped face the head covers, for its normals (FACE-02-37).
    let shipped: Vec<[Vertex; 3]> = hidden_at
        .iter()
        .filter_map(|&a| {
            let t: Vec<Vertex> = (0..3)
                .filter_map(|k| mesh.indices.get(a + k))
                .filter_map(|i| mesh.vertices.get(*i as usize).copied())
                .collect();
            <[Vertex; 3]>::try_from(t).ok()
        })
        .collect();

    // The head's vertices, ordered by part so the interior is one range.
    let mut order: Vec<usize> = (0..head.parts.len()).collect();
    order.sort_by_key(|i| head.parts.get(*i).map(|p| (p.kind.interior(), p.kind)));
    let first_vertex = mesh.vertices.len();
    let mut skin_out = Vec::new();
    let mut per_vertex: Vec<Vec<MorphEntry>> = Vec::new();
    let mut interior: Option<(u32, u32)> = None;
    let mut texture_slot: Vec<Option<usize>> = vec![None; head.textures.len()];
    let mut part_materials: Vec<(usize, HeadPartKind)> = Vec::new();
    let mut debug_gaps: Vec<f32> = Vec::new();
    for &pi in &order {
        let Some(p) = head.parts.get(pi) else {
            continue;
        };
        let n = p.vertices.len();
        if p.joints.len() != n || p.weights.len() != n {
            return Err("a head part's skin does not cover its vertices".into());
        }
        let base = mesh.vertices.len();
        for ((v, j), w) in p.vertices.iter().zip(&p.joints).zip(&p.weights) {
            let mut sv = SkinVertex {
                bone: [0; 4],
                weight: [0.0; 4],
            };
            let total: f32 = w.iter().filter(|x| **x > 0.0).sum();
            let Vertex {
                mut position,
                mut normal,
                ..
            } = to_host_space(v, j, w, rebound);
            if p.kind.takes_shipped_light() {
                if std::env::var_os("OPENFORCE_FACE_DEBUG").is_some() {
                    let q = Vec3::from_array(position);
                    let d = shipped
                        .iter()
                        .map(|t| {
                            let [a, b, c] = t.map(|v| Vec3::from_array(v.position));
                            (q - closest_point(q, a, b, c).0).length()
                        })
                        .fold(f32::INFINITY, f32::min);
                    debug_gaps.push(d);
                }
                normal = shipped_light_normal(position, normal, &shipped);
                if !cover.is_empty() {
                    position = tuck_under(position, nearest_on(position, &shipped), &cover);
                }
            }
            for (k, (jj, ww)) in j.iter().zip(w).enumerate() {
                if *ww > 0.0 && total > 1e-6 {
                    if let (Some(b), Some(x)) = (sv.bone.get_mut(k), sv.weight.get_mut(k)) {
                        *b = bone_of.get(*jj as usize).copied().unwrap_or(0) as u32;
                        *x = *ww / total;
                    }
                }
            }
            mesh.vertices.push(Vertex {
                position,
                normal,
                uv: v.uv,
            });
            skin_out.push(sv);
        }
        for k in 0..n {
            per_vertex.push(p.morph.get(k).cloned().unwrap_or_default());
        }
        if p.kind.interior() {
            let (a, b) = interior.unwrap_or((base as u32, base as u32));
            interior = Some((a.min(base as u32), b.max((base + n) as u32)));
        }
        // The material, with its texture moved into the model.
        let texture = match p.texture {
            Some(t) => {
                if texture_slot.get(t).copied().flatten().is_none() {
                    let Some((w, h, rgba)) = head.textures.get(t) else {
                        return Err("a head part names a missing texture".into());
                    };
                    let name = format!("{TEXTURE_PREFIX}{}:{t}", head.host);
                    textures.push(TextureData {
                        name: name.clone(),
                        width: *w,
                        height: *h,
                        pixels: TexturePixels::rgba(rgba.clone()),
                        verdicts: None,
                    });
                    texture_files.push(name);
                    if let Some(slot) = texture_slot.get_mut(t) {
                        *slot = Some(textures.len() - 1);
                    }
                }
                texture_slot.get(t).copied().flatten()
            }
            None => None,
        };
        let mut material = part_material(p.kind, texture, p.colour, &head.host);
        if let Some(look) = look {
            look.apply(&mut material);
        }
        materials.push(material);
        part_materials.push((materials.len() - 1, p.kind));
        let first_index = mesh.indices.len();
        for i in &p.indices {
            if *i as usize >= n {
                return Err("a head index outside its part".into());
            }
            mesh.indices.push(base as u32 + *i);
        }
        mesh.submeshes.push(SubMeshRange {
            first_index,
            index_count: p.indices.len(),
            material: materials.len() - 1,
        });
    }
    if !debug_gaps.is_empty() {
        debug_gaps.sort_by(f32::total_cmp);
        let at = |f: f32| {
            let i = (debug_gaps.len().saturating_sub(1) as f32 * f) as usize;
            debug_gaps.get(i).copied().unwrap_or(0.0) * 1000.0
        };
        eprintln!(
            "face head {}: skin gap to the shipped face, mm: p10 {:.1} p50 {:.1} p75 {:.1} p90 {:.1} p99 {:.1}",
            head.host,
            at(0.1),
            at(0.5),
            at(0.75),
            at(0.9),
            at(0.99)
        );
    }
    let vertex_count = mesh.vertices.len() - first_vertex;
    let morph = FaceMorph::from_vertices(first_vertex as u32, &per_vertex, head.targets)
        .with_interior(interior)
        .with_head_parts(parts_before as u32 + 1, parts_before as u32);
    Ok(Appended {
        head: FaceHead {
            host: head.host.clone(),
            hidden: hidden_range,
            first_vertex: first_vertex as u32,
            vertex_count: vertex_count as u32,
            morph: Arc::new(morph),
            hidden_triangles,
            input: None,
            part_materials,
            hair_cover: cover.len(),
        },
        hidden_skin,
        head_skin: skin_out,
    })
}

/// A head vertex this close to the shipped face (model units, metres) takes the shipped normal
/// whole (FACE-02-37). Measured skin gaps (`OPENFORCE_FACE_DEBUG`): median 0.1-1.5 mm, 90th
/// percentile 3.2-6.0 mm, 99th 20-24 mm over the bald and two brown hero heads, Rohen and the
/// wulfgar chief.
pub const SHIPPED_LIGHT_NEAR: f32 = 0.008;
/// From this far off the shipped face a head vertex keeps its own normal: the inside of the
/// eye sockets and the lips, which the shipped face has no surface for.
pub const SHIPPED_LIGHT_FAR: f32 = 0.02;

impl HeadPartKind {
    /// The parts that lie on the shipped head's surface and are lit with its normals
    /// (FACE-02-37): skin, hair, brows and lashes. The eyes and the mouth's inside keep their own.
    pub fn takes_shipped_light(self) -> bool {
        matches!(
            self,
            HeadPartKind::Skin | HeadPartKind::Hair | HeadPartKind::Brows | HeadPartKind::Lashes
        )
    }
}

/// The normal a head vertex at `p` (host bind space) is lit with (FACE-02-37): the shipped face's
/// own normal at its nearest point, blended back to the head's `own` normal from
/// [`SHIPPED_LIGHT_NEAR`] to [`SHIPPED_LIGHT_FAR`] away. A surface turned away from the shipped
/// one (a normal more than 90 degrees off it, such as an inner nostril wall) fades back to its own
/// over the next 0.3 of the cosine; anything less turned takes the shipped normal - the sharp
/// sides of the modelled nose and cheekbones are where the double light showed.
///
/// Why: the head's texture is the shipped paint projected onto it, and that paint carries the
/// original's lighting (highlights on the nose and cheekbones, shade under the brows). The
/// shipped head's smooth normals add little to it; the modelled head's detailed normals light the
/// same ridges a second time, and the face read about 1.5x as bright as the neck below it.
pub fn shipped_light_normal(p: [f32; 3], own: [f32; 3], tris: &[[Vertex; 3]]) -> [f32; 3] {
    let p = Vec3::from_array(p);
    let mut best: Option<(f32, Vec3)> = None;
    for t in tris {
        let [a, b, c] = t.map(|v| Vec3::from_array(v.position));
        let (q, w) = closest_point(p, a, b, c);
        let d = (p - q).length();
        if best.is_none_or(|(e, _)| d < e) {
            let n = Vec3::from_array(t[0].normal).scale(w[0])
                + Vec3::from_array(t[1].normal).scale(w[1])
                + Vec3::from_array(t[2].normal).scale(w[2]);
            best = Some((d, n));
        }
    }
    let Some((d, shipped)) = best else {
        return own;
    };
    let own_v = Vec3::from_array(own).normalize_or(Vec3::Y);
    let shipped = shipped.normalize_or(own_v);
    let reach =
        ((SHIPPED_LIGHT_FAR - d) / (SHIPPED_LIGHT_FAR - SHIPPED_LIGHT_NEAR)).clamp(0.0, 1.0);
    let facing = ((shipped.dot(own_v) + 0.3) / 0.3).clamp(0.0, 1.0);
    let t = reach * facing;
    if t.is_nan() || t <= 0.0 {
        return own;
    }
    (own_v.scale(1.0 - t) + shipped.scale(t))
        .normalize_or(own_v)
        .to_array()
}

/// The point of the triangles `tris` nearest `p`.
fn nearest_on(p: [f32; 3], tris: &[[Vertex; 3]]) -> Option<[f32; 3]> {
    let p = Vec3::from_array(p);
    tris.iter()
        .map(|t| {
            let [a, b, c] = t.map(|v| Vec3::from_array(v.position));
            closest_point(p, a, b, c).0
        })
        .min_by(|a, b| (p - *a).length().total_cmp(&(p - *b).length()))
        .map(Vec3::to_array)
}

/// The point of triangle `abc` nearest `p` and its barycentric weights.
fn closest_point(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> (Vec3, [f32; 3]) {
    let ab = b - a;
    let ac = c - a;
    let ap = p - a;
    let d1 = ab.dot(ap);
    let d2 = ac.dot(ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return (a, [1.0, 0.0, 0.0]);
    }
    let bp = p - b;
    let d3 = ab.dot(bp);
    let d4 = ac.dot(bp);
    if d3 >= 0.0 && d4 <= d3 {
        return (b, [0.0, 1.0, 0.0]);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return (a + ab.scale(v), [1.0 - v, v, 0.0]);
    }
    let cp = p - c;
    let d5 = ab.dot(cp);
    let d6 = ac.dot(cp);
    if d6 >= 0.0 && d5 <= d6 {
        return (c, [0.0, 0.0, 1.0]);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return (a + ac.scale(w), [1.0 - w, 0.0, w]);
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return (b + (c - b).scale(w), [0.0, 1.0 - w, w]);
    }
    let denom = 1.0 / (va + vb + vc);
    let v = vb * denom;
    let w = vc * denom;
    (a + ab.scale(v) + ac.scale(w), [1.0 - v - w, v, w])
}

/// What [`append`] adds to a model: the head's placement, and the skin of the two parts the
/// caller pushes, in this order (the hidden host copies at `parts_before`, the head after it).
pub(crate) struct Appended {
    pub head: FaceHead,
    pub hidden_skin: Vec<SkinVertex>,
    pub head_skin: Vec<SkinVertex>,
}

/// A blended host face's look, which every head part takes over (FACE-02-23).
#[derive(Clone, Copy, Debug, PartialEq)]
struct HostLook {
    blend: Blend,
    depth_write: bool,
    alpha: f32,
}

impl HostLook {
    /// The look of a host material, `None` when it is opaque (the head keeps its own).
    fn of(m: &Material) -> Option<Self> {
        (m.blend != Blend::Opaque).then_some(Self {
            blend: m.blend,
            depth_write: m.depth_write,
            alpha: m.base_color[3],
        })
    }

    /// The host's blending and depth writing, the part's alpha scaled by the host's.
    fn apply(self, m: &mut Material) {
        m.blend = self.blend;
        m.depth_write = self.depth_write;
        m.base_color[3] *= self.alpha;
    }
}

/// The eye's highlight (ours): a sharp glass reflection of the sky, weaker than a window's.
const EYE_REFLECTION: f32 = 0.25;
const EYE_ROUGHNESS: f32 = 0.08;

/// A head part's material (FACE-02-20): skin, hair and mouth as the figure's own; the eye and the
/// cornea with a glass highlight; lashes and brows cut out by alpha; the cornea blended.
fn part_material(
    kind: HeadPartKind,
    texture: Option<usize>,
    colour: [f32; 4],
    host: &str,
) -> Material {
    let mut m = Material::flat(Some(format!("facehead {host} {kind:?}")), colour);
    m.texture = texture;
    m.blend = Blend::Opaque;
    m.depth_write = true;
    m.shading = Shading::Standard;
    match kind {
        HeadPartKind::Eye | HeadPartKind::Cornea => {
            m.shading = Shading::Reflective(Reflective {
                class: MaterialClass::Glass,
                strength: EYE_REFLECTION,
                roughness: EYE_ROUGHNESS,
            });
            if kind == HeadPartKind::Cornea {
                m.blend = Blend::Alpha;
                m.depth_write = false;
            }
        }
        _ => {}
    }
    m
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn host_mesh() -> (Mesh, Vec<SkinVertex>) {
        // Two triangles on the head bone (1), one on the neck (0), in one submesh.
        let v = |x: f32, z: f32| Vertex {
            position: [x, 0.0, z],
            normal: [0.0, -1.0, 0.0],
            uv: [0.0; 2],
        };
        let mesh = Mesh {
            name: "host".into(),
            vertices: vec![
                v(0.0, 0.0),
                v(1.0, 0.0),
                v(0.0, 1.0),
                v(1.0, 1.0),
                v(0.0, 2.0),
                v(1.0, 2.0),
            ],
            indices: vec![0, 1, 2, 2, 1, 3, 2, 3, 4, 4, 3, 5],
            submeshes: vec![SubMeshRange {
                first_index: 0,
                index_count: 12,
                material: 0,
            }],
            skin: None,
        };
        let on = |b: u32| SkinVertex {
            bone: [b, 0, 0, 0],
            weight: [1.0, 0.0, 0.0, 0.0],
        };
        let skin = vec![on(0), on(0), on(1), on(1), on(1), on(1)];
        (mesh, skin)
    }

    fn input() -> HeadInput {
        HeadInput {
            host: "host".into(),
            joints: vec!["Bip01 Head".into()],
            inverse_bind: vec![Mat4::IDENTITY],
            hide: HeadHide::HeadWeight(0.5),
            parts: vec![
                HeadPartInput {
                    kind: HeadPartKind::Teeth,
                    vertices: vec![
                        Vertex {
                            position: [0.5, 0.1, 1.5],
                            normal: [0.0, -1.0, 0.0],
                            uv: [0.0; 2]
                        };
                        3
                    ],
                    joints: vec![[0; 4]; 3],
                    weights: vec![[1.0, 0.0, 0.0, 0.0]; 3],
                    indices: vec![0, 1, 2],
                    texture: None,
                    colour: [1.0; 4],
                    morph: vec![vec![MorphEntry {
                        shape: 28,
                        position: [0.0, 0.0, -0.1],
                        normal: [0.0; 3],
                    }]],
                },
                HeadPartInput {
                    kind: HeadPartKind::Skin,
                    vertices: vec![
                        Vertex {
                            position: [0.5, -0.1, 1.5],
                            normal: [0.0, -1.0, 0.0],
                            uv: [0.0; 2]
                        };
                        4
                    ],
                    joints: vec![[0; 4]; 4],
                    weights: vec![[1.0, 0.0, 0.0, 0.0]; 4],
                    indices: vec![0, 1, 2, 0, 2, 3],
                    texture: Some(0),
                    colour: [1.0; 4],
                    morph: Vec::new(),
                },
            ],
            textures: vec![(1, 1, vec![255, 0, 0, 255])],
            targets: 59,
        }
    }

    fn host_part<'a>(skin: &'a [SkinVertex]) -> HostPart<'a> {
        HostPart {
            range: 0..6,
            skin,
            bone_names: vec!["Bip01 Neck".into(), "Bip01 Head".into()],
            reference: vec![Mat4::IDENTITY; 2],
        }
    }

    fn run(i: &HeadInput, mesh: &mut Mesh, skin: &[SkinVertex]) -> Result<Appended, String> {
        append(
            i,
            &host_part(skin),
            mesh,
            &mut Vec::new(),
            &mut Vec::new(),
            &mut Vec::new(),
            1,
        )
    }

    #[test]
    fn hidden_triangles_get_private_corners_and_the_head_its_parts() {
        let (mut mesh, skin) = host_mesh();
        let (mut mats, mut tex, mut files) =
            (vec![Material::flat(None, [1.0; 4])], Vec::new(), Vec::new());
        let a = append(
            &input(),
            &host_part(&skin),
            &mut mesh,
            &mut mats,
            &mut tex,
            &mut files,
            1,
        )
        .unwrap();
        let head = &a.head;
        assert_eq!(
            head.hidden_triangles, 2,
            "the two triangles wholly on the head bone"
        );
        // Triangles 2 and 3 (vertices 2..5) now use copies 6..10; triangles 0 and 1 are as they were.
        assert_eq!(&mesh.indices[..6], &[0, 1, 2, 2, 1, 3]);
        assert!(mesh.indices[6..12].iter().all(|i| (6..10).contains(i)));
        assert_eq!(head.hidden, 6..10);
        assert_eq!(a.hidden_skin.len(), 4);
        assert_eq!(mesh.vertices[6], mesh.vertices[2]);
        assert_eq!(a.head_skin.len(), 7);
        assert_eq!(a.head_skin[0].bone[0], 1, "joint 0 is the host's head bone");
        assert_eq!(head.first_vertex, 10);
        assert_eq!(head.vertex_count, 7);
        // Skin first, the interior (teeth) last.
        assert_eq!(head.morph.interior(), Some((14, 17)));
        assert_eq!(head.morph.head_parts(), Some((2, 1)));
        assert_eq!(tex.len(), 1);
        assert_eq!(files, vec!["facehead:host:0".to_string()]);
        assert_eq!(mesh.submeshes.len(), 3, "the host's and one per head part");
        assert_eq!(mats.len(), 3);
    }

    /// FACE-02-42: the pieces apart from the largest one are the loose ones.
    #[test]
    fn the_pieces_beside_the_largest_are_loose() {
        let triangles = [[7, 8, 9], [0, 1, 2], [2, 1, 3], [3, 4, 2], [9, 8, 10]];
        assert_eq!(
            loose_pieces(&triangles),
            vec![true, false, false, false, true]
        );
    }

    /// FACE-02-43: a loose piece that hangs over more surface is a hair piece; a loose patch with
    /// nothing behind it (a piece split off by its texture seam) and the largest piece are not.
    #[test]
    fn only_a_loose_piece_over_more_surface_is_a_hair_piece() {
        let v = |x: f32, y: f32, z: f32| Vertex {
            position: [x, y, z],
            normal: [0.0, -1.0, 0.0],
            uv: [0.0; 2],
        };
        // The front is -y. The face's piece: two triangles at y = 0. A strand 5 mm in front of
        // them, and a patch beside everything.
        let vertices = [
            v(0.0, 0.0, 0.0),
            v(0.1, 0.0, 0.0),
            v(0.0, 0.0, 0.1),
            v(0.1, 0.0, 0.1),
            v(0.02, -0.005, 0.02),
            v(0.05, -0.005, 0.02),
            v(0.02, -0.005, 0.05),
            v(0.5, 0.0, 0.0),
            v(0.6, 0.0, 0.0),
            v(0.5, 0.0, 0.1),
        ];
        let triangles = [[0, 1, 2], [2, 1, 3], [4, 5, 6], [7, 8, 9]];
        assert_eq!(
            hair_pieces(&vertices, &triangles),
            vec![false, false, true, false]
        );
    }

    /// FACE-02-43: only a vertex straight in front of a sheet, past the sheet's own thickness
    /// and within reach, comes through it.
    #[test]
    fn a_vertex_comes_through_only_straight_in_front_within_reach() {
        let corner = |x: f32, z: f32| Vertex {
            position: [x, 0.0, z],
            normal: [0.0, -1.0, 0.0],
            uv: [0.0; 2],
        };
        let sheet = [[corner(0.0, 0.0), corner(0.05, 0.0), corner(0.0, 0.05)]];
        assert!(comes_through([0.01, -0.004, 0.01], &sheet));
        for no in [
            [0.01, -0.0002, 0.01],
            [0.01, -0.02, 0.01],
            [0.01, 0.004, 0.01],
            [0.06, -0.004, 0.01],
        ] {
            assert!(!comes_through(no, &sheet), "{no:?}");
        }
    }

    /// FACE-02-43: a vertex far in front of a sheet goes under it only where the shipped face is
    /// under the sheet there.
    #[test]
    fn a_far_vertex_is_tucked_only_where_the_shipped_face_is_under_the_sheet() {
        let corner = |x: f32, z: f32| Vertex {
            position: [x, 0.0, z],
            normal: [0.0, -1.0, 0.0],
            uv: [0.0; 2],
        };
        let sheet = [[corner(0.0, 0.0), corner(0.05, 0.0), corner(0.0, 0.05)]];
        let far = [0.01, -0.02, 0.01];
        let tucked = tuck_under(far, Some([0.01, 0.004, 0.01]), &sheet);
        assert!((tucked[1] - TUCK_CLEARANCE).abs() < 1e-6, "{tucked:?}");
        assert_eq!(tuck_under(far, Some([0.01, -0.004, 0.01]), &sheet), far);
        let too_far = [0.01, -0.04, 0.01];
        assert_eq!(
            tuck_under(too_far, Some([0.01, 0.004, 0.01]), &sheet),
            too_far
        );
    }

    /// FACE-02-42: a vertex that pokes through a hair sheet goes under it; one far in front, one
    /// well behind and one beside it stay.
    #[test]
    fn a_vertex_through_a_hair_sheet_is_tucked_under_it() {
        let corner = |x: f32, z: f32| Vertex {
            position: [x, 0.0, z],
            normal: [0.0, -1.0, 0.0],
            uv: [0.0; 2],
        };
        // The front of the sheet is -y.
        let sheet = [[corner(0.0, 0.0), corner(0.05, 0.0), corner(0.0, 0.05)]];
        let through = tuck_under([0.01, -0.004, 0.01], None, &sheet);
        assert!((through[1] - TUCK_CLEARANCE).abs() < 1e-6, "{through:?}");
        assert_eq!((through[0], through[2]), (0.01, 0.01));
        for stays in [
            [0.01, -0.02, 0.01],
            [0.01, 0.005, 0.01],
            [0.06, -0.004, 0.01],
        ] {
            assert_eq!(tuck_under(stays, None, &sheet), stays);
        }
    }

    /// FACE-02-44: a refined face vertex bulging through a strand the shipped face lies under
    /// goes under it; where the shipped face is in front itself, or the vertex is welded to the
    /// strand, it stays.
    #[test]
    fn a_refined_face_stays_under_the_hair_the_shipped_face_is_under() {
        let v = |x: f32, y: f32, z: f32| Vertex {
            position: [x, y, z],
            normal: [0.0, -1.0, 0.0],
            uv: [0.0; 2],
        };
        // The front is -y. The shipped face: a flat quad at y = 0 (its largest piece); the
        // strand: a sheet 5 mm in front of it, hanging over it (so it is a hair piece).
        let shipped = [
            v(0.0, 0.0, 0.0),
            v(0.1, 0.0, 0.0),
            v(0.0, 0.0, 0.1),
            v(0.1, 0.0, 0.1),
            v(0.02, -0.005, 0.02),
            v(0.05, -0.005, 0.02),
            v(0.02, -0.005, 0.05),
        ];
        let shipped_tris = [[0, 1, 2], [2, 1, 3], [4, 5, 6]];
        // The refined face: a middle vertex bulged 4 mm in front of the strand (9 mm off the
        // shipped face), and one welded to the strand's corner.
        let mut refined = shipped.to_vec();
        // 7: bulged through the strand (clear of the strand's middle, where the layer test
        // looks for surface behind it). 8: welded to the strand's corner.
        refined.push(v(0.025, -0.009, 0.022));
        refined.push(v(0.02, -0.005, 0.02));
        let refined_tris = [[0, 1, 2], [2, 1, 3], [0, 7, 1], [0, 8, 1], [4, 5, 6]];
        let moves = refined_under_hair((&shipped, &shipped_tris), (&refined, &refined_tris));
        assert_eq!(moves.len(), 1, "{moves:?}");
        assert_eq!(moves[0].0, 7);
        assert!(
            (moves[0].1[1] - (-0.005 + TUCK_CLEARANCE)).abs() < 1e-6,
            "{moves:?}"
        );
        // A shipped face that is in front of the strand itself: nothing moves.
        let mut front = shipped;
        for p in &mut front[0..4] {
            p.position[1] = -0.012;
        }
        assert!(refined_under_hair((&front, &shipped_tris), (&refined, &refined_tris)).is_empty());
    }

    /// FACE-02-23: a ghost's head parts are blended as its face is; a living host's stay opaque.
    #[test]
    fn a_ghost_head_takes_the_hosts_blending_and_opacity() {
        for (blend, alpha) in [(Blend::Additive, 0x77 as f32 / 255.0), (Blend::Opaque, 1.0)] {
            let (mut mesh, skin) = host_mesh();
            let mut host = Material::flat(None, [1.0, 1.0, 1.0, alpha]);
            host.blend = blend;
            host.depth_write = blend == Blend::Opaque;
            let (mut mats, mut tex, mut files) = (vec![host], Vec::new(), Vec::new());
            let a = append(
                &input(),
                &host_part(&skin),
                &mut mesh,
                &mut mats,
                &mut tex,
                &mut files,
                1,
            )
            .unwrap();
            assert_eq!(a.head.part_materials.len(), 2);
            for (m, kind) in &a.head.part_materials {
                let m = &mats[*m];
                assert_eq!(m.blend, blend, "{kind:?}");
                assert_eq!(m.depth_write, blend == Blend::Opaque, "{kind:?}");
                assert!((m.base_color[3] - alpha).abs() < 1e-6, "{kind:?}");
            }
        }
    }

    #[test]
    fn the_cornea_is_found_by_its_material_and_nothing_else() {
        let (mut mesh, skin) = host_mesh();
        let mut i = input();
        let mut cornea = i.parts[1].clone();
        cornea.kind = HeadPartKind::Cornea;
        i.parts.push(cornea);
        let (mut mats, mut tex, mut files) =
            (vec![Material::flat(None, [1.0; 4])], Vec::new(), Vec::new());
        let a = append(
            &i,
            &host_part(&skin),
            &mut mesh,
            &mut mats,
            &mut tex,
            &mut files,
            1,
        )
        .unwrap();
        let corneas: Vec<usize> = a
            .head
            .part_materials
            .iter()
            .filter(|(_, k)| *k == HeadPartKind::Cornea)
            .map(|(m, _)| *m)
            .collect();
        assert_eq!(corneas.len(), 1, "one cornea part, one material");
        assert!(a.head.is_cornea(corneas[0]));
        // The host's material, and the other head parts, are not the cornea.
        assert!(!a.head.is_cornea(0));
        assert_eq!(a.head.part_materials.len(), 3, "skin, cornea and teeth");
        assert!(a
            .head
            .part_materials
            .iter()
            .filter(|(m, _)| *m != corneas[0])
            .all(|(m, _)| !a.head.is_cornea(*m)));
    }

    /// FACE-02-37: a head vertex on the shipped face is lit with the shipped normal; off it, or
    /// turned away from it, it keeps its own; in between the two blend.
    #[test]
    fn the_head_on_the_shipped_face_takes_its_normal() {
        let up = [0.0, 0.0, 1.0];
        let corner = |x: f32, y: f32| Vertex {
            position: [x, y, 0.0],
            normal: up,
            uv: [0.0; 2],
        };
        let tris = [[corner(0.0, 0.0), corner(1.0, 0.0), corner(0.0, 1.0)]];
        let tilted = [0.6, 0.0, 0.8];
        let near = shipped_light_normal([0.2, 0.2, 0.002], tilted, &tris);
        assert!(
            near.iter().zip(up).all(|(a, b)| (a - b).abs() < 1e-6),
            "{near:?}"
        );
        let far = shipped_light_normal([0.2, 0.2, 0.03], tilted, &tris);
        assert_eq!(far, tilted);
        let away = shipped_light_normal([0.2, 0.2, 0.0], [0.0, 0.0, -1.0], &tris);
        assert_eq!(away, [0.0, 0.0, -1.0]);
        // Steeply off but not turned away (the side of a sharp nose): the shipped normal.
        let side = shipped_light_normal([0.2, 0.2, 0.0], [1.0, 0.0, 0.05], &tris);
        assert!((side[2] - 1.0).abs() < 1e-6, "{side:?}");
        let mid = shipped_light_normal([0.2, 0.2, 0.014], tilted, &tris);
        assert!(mid[0] > 0.0 && mid[0] < 0.6 && mid[2] > 0.8, "{mid:?}");
        assert_eq!(shipped_light_normal([0.0; 3], tilted, &[]), tilted);
        // The parts that lie on the shipped surface, and those that do not.
        assert!(HeadPartKind::Skin.takes_shipped_light());
        assert!(!HeadPartKind::Eye.takes_shipped_light());
        assert!(!HeadPartKind::Mouth.takes_shipped_light());
    }

    #[test]
    fn explicit_lists_and_bad_joints() {
        let (mesh, skin) = host_mesh();
        let mut i = input();
        i.hide = HeadHide::Triangles {
            ranges: vec![[0, 3, 1]],
            host_triangles: Some(5),
        };
        assert!(
            run(&i, &mut mesh.clone(), &skin).is_err(),
            "made for another host mesh"
        );
        i.hide = HeadHide::Triangles {
            ranges: vec![[0, 3, 1]],
            host_triangles: Some(4),
        };
        let a = run(&i, &mut mesh.clone(), &skin).unwrap();
        assert_eq!(a.head.hidden_triangles, 1);
        assert_eq!(a.head.hidden, 6..9);
        i.joints = vec!["Bip01 Jaw".into()];
        assert!(run(&i, &mut mesh.clone(), &skin).is_err());
    }

    #[test]
    fn a_non_identity_bind_is_brought_into_the_host_frame() {
        let (mut mesh, skin) = host_mesh();
        let mut i = input();
        // The asset's armature stands 2 units higher: its inverse bind lowers by 2, the host's
        // reference is the identity, so the head moves down by 2.
        i.inverse_bind = vec![Mat4::from_translation(Vec3::new(0.0, 0.0, -2.0))];
        let a = run(&i, &mut mesh, &skin).unwrap();
        let v = mesh.vertices[a.head.first_vertex as usize];
        assert!((v.position[2] + 0.5).abs() < 1e-6, "{v:?}");
    }

    /// FACE-02-36: on request, a load attaches a head only inside `with_heads`, and only on the
    /// thread that asked, for the one call.
    #[test]
    fn on_request_a_load_takes_a_head_only_inside_with_heads() {
        assert!(admits(HeadLoading::AtModelLoad, false));
        assert!(admits(HeadLoading::AtModelLoad, true));
        assert!(!admits(HeadLoading::OnRequest, false));
        assert!(admits(HeadLoading::OnRequest, true));
        fn outside() -> bool {
            WANTED.with(std::cell::Cell::get)
        }
        assert!(!outside());
        let (inner, nested) = with_heads(|| (outside(), with_heads(outside)));
        assert!(inner && nested);
        assert!(!outside(), "the flag ends with the call");
        let other = std::thread::spawn(|| with_heads(|| std::thread::spawn(outside).join()));
        assert_eq!(other.join().ok().and_then(Result::ok), Some(false));
    }
}
