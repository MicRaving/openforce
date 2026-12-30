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

mod crease;
pub mod cut;
use crease::{Corner, Creases};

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
    /// A closing eyelid, folded flat on the upper lid line at rest (FACE-02-72).
    Lid,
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
    /// The skin of a head cut out of the host's own model (contract version 3): then `parts` are
    /// only what the host does not have, and nothing of the fit below runs ([`cut::append`]).
    pub cut: Option<cut::HeadCut>,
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
    /// The corners of the host triangles that stay drawn because the head leaves a gap there
    /// (FACE-02-61): the head's own shipped face, not hidden.
    pub stand_ins: Vec<[u32; 3]>,
    /// The asset it was made from (its textures, for a CPU picture such as a dialog bust).
    pub input: Option<Arc<HeadInput>>,
    /// The model's material index of each head part and what the part is, so a CPU picture can
    /// tell the cornea apart from the other parts (FACE-02-20).
    pub part_materials: Vec<(usize, HeadPartKind)>,
    /// How many host hair-piece triangles the head is held under (FACE-02-43); 0 when it comes
    /// through none and is drawn without the treatment.
    pub hair_cover: usize,
    /// The head textures repainted at load from the shipped face's paint (heroface81,
    /// [`repaint_from_shipped`]): `(asset texture index, RGBA8)`. A CPU picture and a texture
    /// reload read these, not the asset's own bake.
    pub repainted: Vec<(usize, Arc<Vec<u8>>)>,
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
        let pixels = match self.repainted.iter().find(|(i, _)| *i == index) {
            Some((_, own)) => TexturePixels::Rgba8(own.clone()),
            None => TexturePixels::rgba(rgba.clone()),
        };
        Some(TextureData {
            name: name.to_string(),
            width: *width,
            height: *height,
            pixels,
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
            for sm in &mut mesh.submeshes {
                // A cut head's skin wears a material of the plain model.
                sm.material = if sm.material < shared.materials {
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
    /// The plain model's material and texture counts: the headed model's lists begin with
    /// exactly these.
    materials: usize,
    textures: usize,
}

/// Whether `headed` begins with plain model `plain`'s materials and textures and has its submeshes
/// in their order (a cut head's stand right after the one they lie on), and the scene mesh `at` (one of the plain model's) gives the scene's material base.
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
    let mut of_headed = headed.mesh.submeshes.iter();
    let same = model
        .mesh
        .submeshes
        .iter()
        .zip(&scene_mesh.submeshes)
        .all(|(p, s)| {
            s.material == material_base + p.material && of_headed.any(|h| h.material == p.material)
        });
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

/// A uniform spatial grid over triangles (facepolish79, ours): every query returns a
/// superset of the triangles the exact predicate can accept, and the predicate itself is
/// unchanged, so results are identical to scanning every triangle - only the rescans are
/// gone. A triangle is filed under every cell its bounding box overlaps; one spanning more
/// than `BIG_CELLS` cells is kept in `big` and checked by every query. The cell size is the
/// median triangle extent (clamped against the whole extent), so a dense head and a mostly
/// empty body plan get like-sized neighbourhoods.
struct TriGrid {
    tris: Vec<[Vec3; 3]>,
    origin: [f32; 3],
    cell: f32,
    map: std::collections::HashMap<[i64; 3], Vec<u32>>,
    big: Vec<u32>,
    /// The outermost cells holding a filed triangle (for the nearest search's stop).
    cell_lo: [i64; 3],
    cell_hi: [i64; 3],
}

/// Cells a triangle may span before it is filed as `big` instead (ours).
const BIG_CELLS: i64 = 512;
/// A box query spanning more cells than this falls back to every triangle (ours: the exact
/// predicates still filter; such a box is the whole neighbourhood anyway).
const BOX_CELLS: i64 = 500_000;

impl Default for TriGrid {
    fn default() -> Self {
        Self {
            tris: Vec::new(),
            origin: [0.0; 3],
            cell: 1.0,
            map: std::collections::HashMap::new(),
            big: Vec::new(),
            cell_lo: [0; 3],
            cell_hi: [0; 3],
        }
    }
}

impl TriGrid {
    fn new(tris: &[[Vec3; 3]]) -> Self {
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        let mut extents: Vec<f32> = Vec::with_capacity(tris.len());
        for t in tris {
            let mut mn = [f32::INFINITY; 3];
            let mut mx = [f32::NEG_INFINITY; 3];
            for c in t {
                for (a, (b, v)) in mn.iter_mut().zip(mx.iter_mut().zip(c.to_array())) {
                    *a = a.min(v);
                    *b = b.max(v);
                }
            }
            let [lx, ly, lz] = lo;
            let [hx, hy, hz] = hi;
            let [mnx, mny, mnz] = mn;
            let [mxx, mxy, mxz] = mx;
            lo = [lx.min(mnx), ly.min(mny), lz.min(mnz)];
            hi = [hx.max(mxx), hy.max(mxy), hz.max(mxz)];
            extents.push((mxx - mnx).max(mxy - mny).max(mxz - mnz));
        }
        if tris.is_empty() {
            return Self::default();
        }
        let [lx, ly, lz] = lo;
        let [hx, hy, hz] = hi;
        let extent = (hx - lx).max(hy - ly).max(hz - lz).max(1e-6);
        extents.sort_by(f32::total_cmp);
        let median = extents.get(extents.len() / 2).copied().unwrap_or(0.0);
        let cell = median.clamp(extent / 256.0, extent / 8.0).max(1e-9);
        let [ox, oy, oz] = lo;
        let mut map: std::collections::HashMap<[i64; 3], Vec<u32>> =
            std::collections::HashMap::new();
        let mut big = Vec::new();
        let mut cell_lo = [i64::MAX; 3];
        let mut cell_hi = [i64::MIN; 3];
        for (i, t) in tris.iter().enumerate() {
            let mut mn = [f32::INFINITY; 3];
            let mut mx = [f32::NEG_INFINITY; 3];
            for c in t {
                for (a, (b, v)) in mn.iter_mut().zip(mx.iter_mut().zip(c.to_array())) {
                    *a = a.min(v);
                    *b = b.max(v);
                }
            }
            let [mnx, mny, mnz] = mn;
            let [mxx, mxy, mxz] = mx;
            let a = [
                ((mnx - ox) / cell).floor() as i64,
                ((mny - oy) / cell).floor() as i64,
                ((mnz - oz) / cell).floor() as i64,
            ];
            let b = [
                ((mxx - ox) / cell).floor() as i64,
                ((mxy - oy) / cell).floor() as i64,
                ((mxz - oz) / cell).floor() as i64,
            ];
            let volume = a
                .iter()
                .zip(&b)
                .map(|(x, y)| (y - x + 1).max(0))
                .fold(1i64, |v, n| v.saturating_mul(n));
            if volume > BIG_CELLS {
                big.push(i as u32);
                continue;
            }
            {
                let [clx, cly, clz] = cell_lo;
                let [chx, chy, chz] = cell_hi;
                let [ax, ay, az] = a;
                let [bx, by, bz] = b;
                cell_lo = [clx.min(ax), cly.min(ay), clz.min(az)];
                cell_hi = [chx.max(bx), chy.max(by), chz.max(bz)];
            }
            let [ax, ay, az] = a;
            let [bx, by, bz] = b;
            for ix in ax..=bx {
                for iy in ay..=by {
                    for iz in az..=bz {
                        map.entry([ix, iy, iz]).or_default().push(i as u32);
                    }
                }
            }
        }
        if big.len() == tris.len() {
            cell_lo = [0; 3];
            cell_hi = [0; 3];
        }
        Self {
            tris: tris.to_vec(),
            origin: lo,
            cell,
            map,
            big,
            cell_lo,
            cell_hi,
        }
    }

    fn from_vertices(tris: &[[Vertex; 3]]) -> Self {
        Self::new(
            &tris
                .iter()
                .map(|t| t.map(|v| Vec3::from_array(v.position)))
                .collect::<Vec<_>>(),
        )
    }

    fn cell_of(&self, p: Vec3) -> [i64; 3] {
        let [px, py, pz] = p.to_array();
        let [ox, oy, oz] = self.origin;
        let c = self.cell;
        [
            ((px - ox) / c).floor() as i64,
            ((py - oy) / c).floor() as i64,
            ((pz - oz) / c).floor() as i64,
        ]
    }

    /// Every triangle whose bounding box meets the box `lo..hi`, ascending, deduplicated
    /// (the `big` ones included). A superset of the triangles meeting the box itself.
    fn candidates_box(&self, lo: [f32; 3], hi: [f32; 3]) -> Vec<u32> {
        let a = self.cell_of(Vec3::from_array(lo));
        let b = self.cell_of(Vec3::from_array(hi));
        let volume = a
            .iter()
            .zip(&b)
            .map(|(x, y)| (y - x + 1).max(0))
            .fold(1i64, |v, n| v.saturating_mul(n));
        if volume > BOX_CELLS {
            return (0..self.tris.len() as u32).collect();
        }
        let [ax, ay, az] = a;
        let [bx, by, bz] = b;
        let mut out: Vec<u32> = self.big.clone();
        for ix in ax..=bx {
            for iy in ay..=by {
                for iz in az..=bz {
                    if let Some(v) = self.map.get(&[ix, iy, iz]) {
                        out.extend(v.iter().copied());
                    }
                }
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// The triangle nearest `p`: its index, the closest point on it and the barycentric
    /// weights there. Exact (the whole grid is searched until nothing unexplored can tie
    /// or beat the best found); ties go to the lowest triangle index, as a linear scan
    /// keeping the first minimum does.
    fn nearest(&self, p: Vec3) -> Option<(usize, Vec3, [f32; 3])> {
        if self.tris.is_empty() {
            return None;
        }
        let c0 = self.cell_of(p);
        let [c0x, c0y, c0z] = c0;
        let cover = c0
            .iter()
            .zip(&self.cell_lo)
            .zip(&self.cell_hi)
            .map(|((c, l), h)| (c - l).max(h - c))
            .max()
            .unwrap_or(0);
        let mut cand: Vec<u32> = self.big.clone();
        let mut best = f32::INFINITY;
        for &i in &cand {
            if let Some(t) = self.tris.get(i as usize) {
                let [a, b, c] = *t;
                best = best.min((p - closest_point(p, a, b, c).0).length());
            }
        }
        let mut k: i64 = 0;
        loop {
            // The shell of cells at Chebyshev distance k from p's cell.
            for ix in c0x - k..=c0x + k {
                for iy in c0y - k..=c0y + k {
                    for iz in c0z - k..=c0z + k {
                        if (ix - c0x).abs().max((iy - c0y).abs()).max((iz - c0z).abs()) != k {
                            continue;
                        }
                        if let Some(v) = self.map.get(&[ix, iy, iz]) {
                            for &i in v {
                                cand.push(i);
                                if let Some(t) = self.tris.get(i as usize) {
                                    let [a, b, c] = *t;
                                    best = best.min((p - closest_point(p, a, b, c).0).length());
                                }
                            }
                        }
                    }
                }
            }
            if k >= cover {
                break;
            }
            // Distance from p to outside the searched cube: past it, no triangle can tie.
            let [px, py, pz] = p.to_array();
            let [ox, oy, oz] = self.origin;
            let dout = (px - (ox + (c0x - k) as f32 * self.cell))
                .min(ox + (c0x + k + 1) as f32 * self.cell - px)
                .min(py - (oy + (c0y - k) as f32 * self.cell))
                .min(oy + (c0y + k + 1) as f32 * self.cell - py)
                .min(pz - (oz + (c0z - k) as f32 * self.cell))
                .min(oz + (c0z + k + 1) as f32 * self.cell - pz);
            if dout > best {
                break;
            }
            k += 1;
        }
        cand.sort_unstable();
        cand.dedup();
        let mut found: Option<(usize, Vec3, [f32; 3], f32)> = None;
        for i in cand {
            let Some(t) = self.tris.get(i as usize) else {
                continue;
            };
            let [a, b, c] = *t;
            let (q, w) = closest_point(p, a, b, c);
            let d = (p - q).length();
            if found.as_ref().is_none_or(|(_, _, _, e)| d < *e) {
                found = Some((i as usize, q, w, d));
            }
        }
        found.map(|(i, q, w, _)| (i, q, w))
    }
}

/// A uniform spatial grid over points (facepolish79, ours), for the rim and feature
/// distances of [`rest_offsets`]: the same exact-expansion nearest search as [`TriGrid`],
/// over points.
struct PointGrid {
    pts: Vec<Vec3>,
    origin: [f32; 3],
    cell: f32,
    map: std::collections::HashMap<[i64; 3], Vec<u32>>,
    cell_lo: [i64; 3],
    cell_hi: [i64; 3],
}

impl PointGrid {
    /// `min_cell` bounds the cell from below (facepolish79): the nearest search expands
    /// shell by shell, so cells far smaller than the distances being asked about (the
    /// rims are clustered within millimetres, the queries come from the whole face)
    /// would enumerate hundreds of empty shells per query. Callers pass the radius
    /// they ask about (the rim band, the rim reach).
    fn new(pts: &[Vec3], min_cell: f32) -> Self {
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        for p in pts {
            for (l, (h, v)) in lo.iter_mut().zip(hi.iter_mut().zip(p.to_array())) {
                *l = l.min(v);
                *h = h.max(v);
            }
        }
        if pts.is_empty() {
            return Self {
                pts: Vec::new(),
                origin: [0.0; 3],
                cell: 1.0,
                map: std::collections::HashMap::new(),
                cell_lo: [0; 3],
                cell_hi: [0; 3],
            };
        }
        let [lx, ly, lz] = lo;
        let [hx, hy, hz] = hi;
        let extent = (hx - lx).max(hy - ly).max(hz - lz).max(1e-6);
        let cell = (extent / 48.0).max(min_cell).max(1e-9);
        let mut map: std::collections::HashMap<[i64; 3], Vec<u32>> =
            std::collections::HashMap::new();
        let mut cell_lo = [i64::MAX; 3];
        let mut cell_hi = [i64::MIN; 3];
        for (i, p) in pts.iter().enumerate() {
            let [px, py, pz] = p.to_array();
            let c = [
                ((px - lx) / cell).floor() as i64,
                ((py - ly) / cell).floor() as i64,
                ((pz - lz) / cell).floor() as i64,
            ];
            {
                let [clx, cly, clz] = cell_lo;
                let [chx, chy, chz] = cell_hi;
                let [cx, cy, cz] = c;
                cell_lo = [clx.min(cx), cly.min(cy), clz.min(cz)];
                cell_hi = [chx.max(cx), chy.max(cy), chz.max(cz)];
            }
            map.entry(c).or_default().push(i as u32);
        }
        Self {
            pts: pts.to_vec(),
            origin: lo,
            cell,
            map,
            cell_lo,
            cell_hi,
        }
    }

    fn cell_of(&self, p: Vec3) -> [i64; 3] {
        let [px, py, pz] = p.to_array();
        let [ox, oy, oz] = self.origin;
        let c = self.cell;
        [
            ((px - ox) / c).floor() as i64,
            ((py - oy) / c).floor() as i64,
            ((pz - oz) / c).floor() as i64,
        ]
    }

    /// Whether any point lies within `r` of `p` (inclusive, as a linear scan counts).
    fn any_within(&self, p: Vec3, r: f32) -> bool {
        if self.pts.is_empty() {
            return false;
        }
        let [px, py, pz] = p.to_array();
        let a = self.cell_of(Vec3::new(px - r, py - r, pz - r));
        let b = self.cell_of(Vec3::new(px + r, py + r, pz + r));
        let [ax, ay, az] = a;
        let [bx, by, bz] = b;
        for ix in ax..=bx {
            for iy in ay..=by {
                for iz in az..=bz {
                    if let Some(v) = self.map.get(&[ix, iy, iz]) {
                        for &i in v {
                            if let Some(q) = self.pts.get(i as usize) {
                                if (*q - p).length() <= r {
                                    return true;
                                }
                            }
                        }
                    }
                }
            }
        }
        false
    }

    /// The distance to the nearest point (`INFINITY` when there is none).
    fn nearest_dist(&self, p: Vec3) -> f32 {
        self.nearest(p).map_or(f32::INFINITY, |n| n.0)
    }

    /// The nearest point's distance and number (`None` when there is none).
    fn nearest(&self, p: Vec3) -> Option<(f32, usize)> {
        if self.pts.is_empty() {
            return None;
        }
        let c0 = self.cell_of(p);
        let [c0x, c0y, c0z] = c0;
        let cover = c0
            .iter()
            .zip(&self.cell_lo)
            .zip(&self.cell_hi)
            .map(|((c, l), h)| (c - l).max(h - c))
            .max()
            .unwrap_or(0);
        let mut best = f32::INFINITY;
        let mut at = 0;
        let mut k: i64 = 0;
        loop {
            for ix in c0x - k..=c0x + k {
                for iy in c0y - k..=c0y + k {
                    for iz in c0z - k..=c0z + k {
                        if (ix - c0x).abs().max((iy - c0y).abs()).max((iz - c0z).abs()) != k {
                            continue;
                        }
                        if let Some(v) = self.map.get(&[ix, iy, iz]) {
                            for &i in v {
                                if let Some(q) = self.pts.get(i as usize) {
                                    let d = (*q - p).length();
                                    if d < best {
                                        (best, at) = (d, i as usize);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if k >= cover {
                break;
            }
            let [px, py, pz] = p.to_array();
            let [ox, oy, oz] = self.origin;
            let dout = (px - (ox + (c0x - k) as f32 * self.cell))
                .min(ox + (c0x + k + 1) as f32 * self.cell - px)
                .min(py - (oy + (c0y - k) as f32 * self.cell))
                .min(oy + (c0y + k + 1) as f32 * self.cell - py)
                .min(pz - (oz + (c0z - k) as f32 * self.cell))
                .min(oz + (c0z + k + 1) as f32 * self.cell - pz);
            if dout > best {
                break;
            }
            k += 1;
        }
        best.is_finite().then_some((best, at))
    }
}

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
    // Facepolish79: the same test over the grid's candidates (a triangle meeting the
    // segment meets its bounding box, so the candidate set is a superset of the hits and
    // the answer is identical, at near-linear cost instead of a rescan per triangle).
    let mut grid_tris: Vec<[Vec3; 3]> = Vec::new();
    let mut grid_orig: Vec<usize> = Vec::new();
    for (i, me) in info.iter().enumerate() {
        if let Some((p, _, _)) = me {
            grid_tris.push(p.map(Vec3::from_array));
            grid_orig.push(i);
        }
    }
    let grid = TriGrid::new(&grid_tris);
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
            let end = [
                origin[0] + dir[0] * reach,
                origin[1] + dir[1] * reach,
                origin[2] + dir[2] * reach,
            ];
            let blo = [
                origin[0].min(end[0]),
                origin[1].min(end[1]),
                origin[2].min(end[2]),
            ];
            let bhi = [
                origin[0].max(end[0]),
                origin[1].max(end[1]),
                origin[2].max(end[2]),
            ];
            grid.candidates_box(blo, bhi).into_iter().any(|gj| {
                let Some(&j) = grid_orig.get(gj as usize) else {
                    return false;
                };
                let Some((p, _, m)) = info.get(j).and_then(Option::as_ref) else {
                    return false;
                };
                let m = *m;
                if j == i || dot(m, n) <= 0.5 {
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
    comes_through_at(Vec3::from_array(p), cover, &TriGrid::from_vertices(cover))
}

/// [`comes_through`] over a prepared grid (facepolish79): a triangle it can pass lies
/// within `TUCK_REACH` of `q` (its foot is on the triangle), so the box of that radius
/// (plus the tuck margin) holds every candidate; the predicate is the same.
fn comes_through_at(q: Vec3, cover: &[[Vertex; 3]], grid: &TriGrid) -> bool {
    let r = TUCK_REACH + TUCK_MARGIN;
    let pa = q.to_array();
    let cand = grid.candidates_box(
        [pa[0] - r, pa[1] - r, pa[2] - r],
        [pa[0] + r, pa[1] + r, pa[2] + r],
    );
    cand.into_iter().any(|j| {
        let Some(t) = cover.get(j as usize) else {
            return false;
        };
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
    tuck_under_at(p, under, cover, &TriGrid::from_vertices(cover))
}

/// [`tuck_under`] over a prepared grid (facepolish79). The pass still walks the cover in
/// order and moves `q` exactly as the scan did: the candidates are refreshed around `q`
/// after every move (a triangle that can take `q` lies within `TUCK_REACH_UNDER` plus the
/// margin of it), and triangles already passed this round are not revisited, so the
/// sequence of moves - and the result - is the scan's.
fn tuck_under_at(
    p: [f32; 3],
    under: Option<[f32; 3]>,
    cover: &[[Vertex; 3]],
    grid: &TriGrid,
) -> [f32; 3] {
    let r = TUCK_REACH_UNDER + TUCK_MARGIN;
    let box_at = |q: Vec3| {
        let pa = q.to_array();
        grid.candidates_box(
            [pa[0] - r, pa[1] - r, pa[2] - r],
            [pa[0] + r, pa[1] + r, pa[2] + r],
        )
    };
    let mut q = Vec3::from_array(p);
    // A few rounds: neighbouring triangles of a bent sheet lie in different planes.
    for _ in 0..3 {
        let mut moved = false;
        let mut cand = box_at(q);
        let mut ci = 0usize;
        while ci < cand.len() {
            let Some(&j) = cand.get(ci) else {
                break;
            };
            ci += 1;
            let Some(t) = cover.get(j as usize) else {
                continue;
            };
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
            cand = box_at(q);
            cand.retain(|&x| x > j);
            ci = 0;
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
    // Facepolish79: the shipped face and the cover, gridded once (the nearest point and
    // the cover candidates are exact, as the scans they replace were).
    let face_grid = TriGrid::from_vertices(&face);
    let cover_grid = TriGrid::from_vertices(&cover);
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
            let Some((_, under, _)) = face_grid.nearest(q) else {
                break;
            };
            let mut again = false;
            // The cover in order, refreshed around q after every move (as in
            // `tuck_under_at`): the same moves in the same order as the scan.
            let r = TUCK_REACH_UNDER + TUCK_MARGIN;
            let box_at = |q: Vec3| {
                let pa = q.to_array();
                cover_grid.candidates_box(
                    [pa[0] - r, pa[1] - r, pa[2] - r],
                    [pa[0] + r, pa[1] + r, pa[2] + r],
                )
            };
            let mut cand = box_at(q);
            let mut ci = 0usize;
            while ci < cand.len() {
                let Some(&j) = cand.get(ci) else {
                    break;
                };
                ci += 1;
                let Some(t) = cover.get(j as usize) else {
                    continue;
                };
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
                cand = box_at(q);
                cand.retain(|&x| x > j);
                ci = 0;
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

/// Where the nose is on a modelled head (ours, lane face166): between the eyes' line and the
/// mouth's, no further from the middle than [`NOSE_HALF`] of the distance between the eyes.
///
/// The shipped nose's wings stand over its own nostril walls and its tip over the septum, so
/// [`overlay_layers`] finds "hair" there; those triangles stayed drawn, the skin went onto the
/// walls behind them and the two surfaces cut each other in dark specks round the nostrils on
/// nearly every head. No hair hangs from the face's own piece over the nose, so nothing there is
/// kept (a nose guard is a piece of its own and stays, [`loose_pieces`]).
struct Nose {
    /// The middle between the eyes.
    root: Vec3,
    /// Unit, from the first eye to the second.
    across: Vec3,
    /// Unit, from the eyes to the mouth.
    down: Vec3,
    /// How far down the mouth is.
    drop: f32,
    half: f32,
}

/// Half the width of the nose for [`Nose`], as a share of the distance between the eyes: the
/// wings reach a quarter, the eyes' inner corners begin over a third.
const NOSE_HALF: f32 = 0.3;

impl Nose {
    fn of(head: &HeadInput, rebind: Option<&[Mat4]>) -> Option<Self> {
        let middles = |kind: HeadPartKind| -> Vec<Vec3> {
            head.parts
                .iter()
                .filter(|p| p.kind == kind && !p.vertices.is_empty())
                .map(|p| {
                    p.vertices
                        .iter()
                        .zip(&p.joints)
                        .zip(&p.weights)
                        .map(|((v, j), w)| {
                            Vec3::from_array(to_host_space(v, j, w, rebind).position)
                        })
                        .fold(Vec3::ZERO, |a, b| a + b)
                        .scale(1.0 / p.vertices.len() as f32)
                })
                .collect()
        };
        let eyes = middles(HeadPartKind::Eye);
        let [a, b] = eyes.as_slice() else {
            return None;
        };
        let mouth = *middles(HeadPartKind::Teeth).first()?;
        let apart = (*b - *a).length();
        if apart < 1e-3 {
            return None;
        }
        let across = (*b - *a).scale(1.0 / apart);
        let root = (*a + *b).scale(0.5);
        // The teeth lie about as deep as the eyes: without its part across, the way is down.
        let way = mouth - root;
        let way = way - across.scale(way.dot(across));
        let drop = way.length();
        (drop > 1e-3).then(|| Self {
            root,
            across,
            down: way.scale(1.0 / drop),
            drop,
            half: NOSE_HALF * apart,
        })
    }

    fn holds(&self, p: Vec3) -> bool {
        let d = p - self.root;
        d.dot(self.across).abs() <= self.half && (0.0..=self.drop).contains(&d.dot(self.down))
    }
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
    let cover_grid = TriGrid::from_vertices(&cover);
    let through = head
        .parts
        .iter()
        .filter(|p| p.kind.takes_shipped_light())
        .any(|p| {
            p.vertices
                .iter()
                .zip(&p.joints)
                .zip(&p.weights)
                .any(|((v, j), w)| {
                    comes_through_at(
                        Vec3::from_array(to_host_space(v, j, w, rebind).position),
                        &cover,
                        &cover_grid,
                    )
                })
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
    /// Per bone, its parent.
    pub parents: Vec<Option<usize>>,
    /// Where the converted model's file has the part's vertices, when a head was cut out of it:
    /// the drawn ones may have been held under the hair ([`refined_under_hair`]).
    pub unmoved: Option<Vec<[f32; 3]>>,
}

/// The host's bone of each of the head's joints, by name.
fn joints_of(head: &HeadInput, host: &HostPart<'_>) -> Result<Vec<usize>, String> {
    head.joints
        .iter()
        .map(|j| {
            host.bone_names
                .iter()
                .position(|n| n.eq_ignore_ascii_case(j))
                .ok_or_else(|| format!("joint '{j}' is not a bone of {}", head.host))
        })
        .collect()
}

/// Whether the head's vertices are in the host's bind space already.
fn in_host_space(head: &HeadInput) -> bool {
    head.inverse_bind.iter().all(|m| {
        m.0.iter()
            .flatten()
            .zip(Mat4::IDENTITY.0.iter().flatten())
            .all(|(a, b)| (a - b).abs() < 1e-6)
    })
}

/// The model's submeshes that belong to the host part, in the part's own order.
fn submeshes_of(mesh: &Mesh, host: &HostPart<'_>) -> Vec<usize> {
    mesh.submeshes
        .iter()
        .enumerate()
        .filter(|(_, s)| {
            mesh.indices
                .get(s.first_index)
                .is_some_and(|i| host.range.contains(&(*i as usize)))
        })
        .map(|(k, _)| k)
        .collect()
}

/// Give the triangles whose first indices are `hidden_at` corners of their own (one per host
/// vertex), so the skinning pass can collapse them without touching the triangles that stay.
/// Returns the new vertices' skin.
fn private_corners(
    mesh: &mut Mesh,
    host: &HostPart<'_>,
    hidden_at: &[usize],
) -> Result<Vec<SkinVertex>, String> {
    let mut copy_of: std::collections::BTreeMap<u32, u32> = std::collections::BTreeMap::new();
    let mut hidden_skin = Vec::new();
    for at in hidden_at {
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
    Ok(hidden_skin)
}

/// The head's texture `t` as one of the model's, added the first time it is asked for. `own`
/// replaces the asset's pixels.
fn texture_of(
    head: &HeadInput,
    t: usize,
    own: Option<Arc<Vec<u8>>>,
    textures: &mut Vec<TextureData>,
    texture_files: &mut Vec<String>,
) -> Result<usize, String> {
    let name = format!("{TEXTURE_PREFIX}{}:{t}", head.host);
    if let Some(at) = textures.iter().rposition(|x| x.name == name) {
        return Ok(at);
    }
    let Some((w, h, rgba)) = head.textures.get(t) else {
        return Err("a head part names a missing texture".into());
    };
    textures.push(TextureData {
        name: name.clone(),
        width: *w,
        height: *h,
        pixels: own.map_or_else(|| TexturePixels::rgba(rgba.clone()), TexturePixels::Rgba8),
        verdicts: None,
    });
    texture_files.push(name);
    Ok(textures.len() - 1)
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
    if let Some(skin) = &head.cut {
        let model = cut::Model {
            mesh,
            materials,
            textures,
            texture_files,
        };
        return cut::append(head, skin, host, model, parts_before);
    }
    let bone_of = joints_of(head, host)?;
    let identity = in_host_space(head);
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
    let part_submeshes = submeshes_of(mesh, host);
    let look = HostLook::of_part(mesh, &part_submeshes, materials);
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
    let mut layers = hair_triangles(&mesh.vertices, &part_triangles, !cover.is_empty());
    // Lane face166: the nose's own folds are no hair ([`Nose`]).
    let nose = Nose::of(head, rebound);
    if let Some(nose) = &nose {
        for ((on, loose), t) in layers
            .iter_mut()
            .zip(loose_pieces(&part_triangles))
            .zip(&part_triangles)
        {
            if *on && !loose {
                *on = !t
                    .iter()
                    .filter_map(|i| mesh.vertices.get(*i as usize))
                    .any(|v| nose.holds(Vec3::from_array(v.position)));
            }
        }
    }
    // Lane face166: nothing of the shipped eyes stays drawn on the modelled ones ([`EYE_KEEP`]).
    let eyeballs: Vec<Vec3> = head
        .parts
        .iter()
        .filter(|p| p.kind == HeadPartKind::Eye)
        .flat_map(|p| p.vertices.iter().zip(&p.joints).zip(&p.weights))
        .map(|((v, j), w)| Vec3::from_array(to_host_space(v, j, w, rebound).position))
        .collect();
    let eyeballs = PointGrid::new(&eyeballs, EYE_LIDS);
    let hair = hair_pieces(&mesh.vertices, &part_triangles);
    let on_eye: std::collections::HashSet<[u32; 3]> = part_triangles
        .iter()
        .zip(&hair)
        .filter(|(t, hair)| {
            let [a, b, c] = t.map(|i| mesh.vertices.get(i as usize));
            !**hair
                && a.zip(b).zip(c).is_some_and(|((a, b), c)| {
                    is_of_the_eye([a, b, c].map(|v| Vec3::from_array(v.position)), &eyeballs)
                })
        })
        .map(|(t, _)| *t)
        .collect();
    for (on, t) in layers.iter_mut().zip(&part_triangles) {
        *on = *on && !on_eye.contains(t);
    }
    let mut layer_at = 0usize;
    // The first index of each hidden triangle.
    let mut hidden_at: Vec<usize> = Vec::new();
    // Every triangle the hide list names, before the layer exclusion (facepolish79: the
    // rider pass below considers the shown ones too - a layer triangle on the chin is
    // kept drawn by the layer rule and left behind by the open jaw all the same).
    let mut listed: Vec<(usize, usize)> = Vec::new();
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
        for (t, h) in hidden.iter().enumerate() {
            if *h {
                listed.push((sm.first_index + t * 3, layer_at + t));
            }
        }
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
    // facelock63: the head at rest takes the shipped face's shape ([`rest_fit`]), and a hidden
    // triangle the reshaped head does not lie on - hair hung over the face that the layer test
    // missed - stays drawn ([`RestFit::leaves_shown`]).
    let corners_at = |at: usize| -> Option<[Vertex; 3]> {
        let t: Vec<Vertex> = (0..3)
            .filter_map(|k| mesh.indices.get(at + k))
            .filter_map(|i| mesh.vertices.get(*i as usize).copied())
            .collect();
        <[Vertex; 3]>::try_from(t).ok()
    };
    let replaced_at: Vec<usize> = hidden_at
        .iter()
        .copied()
        .filter(|a| corners_at(*a).is_some())
        .collect();
    let replaced: Vec<[Vertex; 3]> = replaced_at.iter().filter_map(|a| corners_at(*a)).collect();
    let replaced_grid = TriGrid::from_vertices(&replaced);
    let behind = |from: Vec3, to: Vec3| shipped_between(&replaced, &replaced_grid, from, to);
    let first = rest_fit(head, rebound, &replaced, &replaced);
    let before = hidden_at.len();
    // Which replaced triangles stay drawn, and the second fit's targets (avatarface80,
    // border-aware; supersedes facepolish79's clause gate): every triangle
    // [`RestFit::leaves_shown`] leaves drawn - a strand in front of still skin, wherever
    // it lies - is no target for the skin's interior (the skin goes onto what it
    // replaces, under the strand, not onto the strand itself, or skin patches bulge
    // through the hairline where the strand is hidden or gappy). The skin's *border*
    // vertices keep the targets they had under facepolish79 (every triangle the
    // classic rule does not leave shown): a neck triangle leaving their targets moved
    // the seam's rim band off the visible host (the seam test's 2 mm bound failed at
    // 4.97 mm with the whole replaced set, avatarface80's first attempt), and the
    // border stands as fitted before.
    let mut still_hidden: Vec<usize> = Vec::new();
    let mut fit_targets: Vec<usize> = Vec::new();
    let mut border_targets: Vec<usize> = Vec::new();
    for a in &hidden_at {
        let Some(t) = corners_at(*a) else {
            still_hidden.push(*a);
            fit_targets.push(*a);
            border_targets.push(*a);
            continue;
        };
        let centre = t
            .iter()
            .map(|v| Vec3::from_array(v.position))
            .fold(Vec3::ZERO, |x, y| x + y)
            .scale(1.0 / 3.0);
        let classic = first
            .skin_at(centre)
            .is_some_and(|(d, _, _, _)| first.leaves_shown_classic(&t, d));
        if !classic {
            border_targets.push(*a);
        }
        // Lane face166: nothing of the shipped nose stays drawn on the modelled one.
        let on_nose = nose
            .as_ref()
            .is_some_and(|n| t.iter().any(|v| n.holds(Vec3::from_array(v.position))));
        let on_eye = mesh
            .indices
            .get(*a..)
            .and_then(|i| i.first_chunk::<3>())
            .is_some_and(|i| on_eye.contains(i));
        if !on_nose && !on_eye && first.leaves_shown(&t, &behind) {
            // stays drawn (not in still_hidden, and no interior fit target)
        } else {
            still_hidden.push(*a);
            fit_targets.push(*a);
        }
    }
    hidden_at = still_hidden;
    // Avatarface80: riders under the first fit as well. The border-aware second fit
    // no longer snaps interior skin onto a shown triangle, so a chin triangle that
    // lay on the first fit's skin (and was hidden again for it) can sit a few mm off
    // the second fit's skin and escape the rider test below, only to be left behind
    // by the open jaw (Rohen's floater count 9 -> 10 with the border-aware fit
    // alone). A triangle on moving skin under either fit is a rider.
    let first_riders: std::collections::HashSet<usize> = {
        let hidden_set: std::collections::HashSet<usize> = hidden_at.iter().copied().collect();
        listed
            .iter()
            .copied()
            .filter(|(pos, _)| !hidden_set.contains(pos))
            .map(|(pos, _)| pos)
            .filter(|a| corners_at(*a).is_some_and(|t| first.rides_moving_skin(&t)))
            .collect()
    };
    let rest = if fit_targets.len() == before {
        first
    } else {
        let under: Vec<[Vertex; 3]> = fit_targets.iter().filter_map(|a| corners_at(*a)).collect();
        let border_set: Vec<[Vertex; 3]> = border_targets
            .iter()
            .filter_map(|a| corners_at(*a))
            .collect();
        rest_fit(head, rebound, &under, &border_set)
    };
    // Facepolish79: a hide-listed triangle that lies on the reshaped skin at rest over
    // skin that moves with the shapes (`RestFit::rides_moving_skin`) is hidden - drawn,
    // it is left behind when the jaw opens (the dark shards at Rohen's chin). That covers
    // the triangles `leaves_shown` kept and the layer triangles the layer rule kept, but
    // never a hair piece (hair stays, FACE-02-43) and never a triangle off the hide list,
    // so the jawline the insert does not cover is untouched. No refit for the riders:
    // they lie within RIDER_DIST of the fitted skin, and refitting onto them moves the
    // rim band off the host (the seam test's 2 mm bound).
    let hidden_now: std::collections::HashSet<usize> = hidden_at.iter().copied().collect();
    let shown_listed: Vec<(usize, usize)> = listed
        .iter()
        .copied()
        .filter(|(pos, _)| !hidden_now.contains(pos))
        .collect();
    let riders: std::collections::HashSet<usize> = shown_listed
        .iter()
        .copied()
        .filter(|(_, idx)| !hair.get(*idx).copied().unwrap_or(false))
        .map(|(pos, _)| pos)
        .filter(|a| {
            corners_at(*a).is_some_and(|t| {
                if !rest.rides_moving_skin(&t) && !first_riders.contains(a) {
                    return false;
                }
                // Not at the border: the skin's border must stay on the visible host
                // (the seam, FACE-02-19); a rider triangle under a border vertex is the
                // surface the border sits on, however much the skin there moves. The
                // whole triangle counts (the HD host's triangles are centimetres wide,
                // their centres far from the border verts they carry).
                let [a, b, c] = t.map(|v| Vec3::from_array(v.position));
                rest.borders
                    .iter()
                    .all(|bv| (*bv - closest_point(*bv, a, b, c).0).length() > RIM_KEEP)
            })
        })
        .collect();
    if !riders.is_empty() {
        let mut final_hidden: std::collections::HashSet<usize> =
            hidden_at.iter().copied().collect();
        final_hidden.extend(riders.iter().copied());
        hidden_at = listed
            .iter()
            .copied()
            .map(|(pos, _)| pos)
            .filter(|pos| final_hidden.contains(pos))
            .collect();
        // No refit for the riders: they lie within RIDER_DIST of the skin the second
        // fit already produced, and refitting onto them moves the rim band off the
        // host (the seam test's 2 mm bound). The skin stands as fitted.
        if std::env::var_os("OPENFORCE_FACE_DEBUG").is_some() {
            eprintln!(
                "face head {}: {} kept triangles lie on moving skin and are hidden again (jaw riders)",
                head.host,
                riders.len()
            );
        }
    }
    // Which of the head's triangles are not drawn (FACE-02-57/-58), and the shipped triangles
    // that then stay drawn because nothing of the head lies there (FACE-02-61).
    let inside: Vec<Vec3> = head
        .parts
        .iter()
        .filter(|p| p.kind != HeadPartKind::Skin)
        .flat_map(|p| p.vertices.iter().zip(&p.joints).zip(&p.weights))
        .map(|((v, j), w)| Vec3::from_array(to_host_space(v, j, w, rebound).position))
        .collect();
    let inside = PointGrid::new(&inside, RIM_SNAP);
    // Where a shipped triangle can stand in for the head's: off its openings (they show an eyeball
    // or the mouth, not a gap), off the nose, and on skin the shapes do not move.
    // A head none of whose skin lies on the shipped face covers nothing one could measure.
    let shipped_can = |at: &[Vec3; 3]| {
        !rest.skin.is_empty()
            && !at.iter().any(|p| inside.any_within(*p, RIM_SNAP))
            && !nose
                .as_ref()
                .is_some_and(|n| at.iter().any(|p| n.holds(*p)))
            && !rest.moves(at)
    };
    let left_out = left_out(
        head,
        rebound,
        &rest,
        &shipped_can,
        (&cover, &TriGrid::from_vertices(&cover)),
        (&replaced, &replaced_grid),
    );
    let gaps = {
        let hidden: std::collections::HashSet<usize> = hidden_at.iter().copied().collect();
        // The head's drawn skin and what of the host stays drawn: what covers.
        let mut covers = drawn_skin(head, rebound, &rest, &left_out);
        covers.extend(
            part_submeshes
                .iter()
                .filter_map(|s| mesh.submeshes.get(*s))
                .flat_map(|sm| (0..sm.index_count / 3).map(|t| sm.first_index + t * 3))
                .filter(|at| !hidden.contains(at))
                .filter_map(corners_at),
        );
        let grid = TriGrid::from_vertices(&covers);
        hidden_at
            .iter()
            .copied()
            .filter(|a| {
                corners_at(*a).is_some_and(|t| {
                    let at = t.map(|v| Vec3::from_array(v.position));
                    shipped_can(&at) && leaves_gap(&t, &covers, &grid)
                })
            })
            .collect::<std::collections::HashSet<usize>>()
    };
    // FACE-02-65: what lights the head is the shipped surface it lies on, hidden or not - where
    // the head's edge runs over triangles that stay, the nearest hidden one was across a crease
    // or centimetres off. A layer of hair and a strand in front of the face are not that surface.
    // Its light runs over the creases between two replaced triangles.
    let lights: Vec<[Vertex; 3]> = {
        let of_the_list: std::collections::HashSet<usize> =
            listed.iter().map(|(pos, _)| *pos).collect();
        let around = part_submeshes
            .iter()
            .filter_map(|s| mesh.submeshes.get(*s))
            .flat_map(|sm| (0..sm.index_count / 3).map(|t| sm.first_index + t * 3))
            .zip(&layers)
            .filter(|(at, layer)| !**layer && !of_the_list.contains(at))
            .map(|(at, _)| (at, true));
        let lights: Vec<([Vertex; 3], bool)> = hidden_at
            .iter()
            .map(|at| (*at, gaps.contains(at)))
            .chain(around)
            .filter_map(|(at, stays)| Some((corners_at(at)?, stays)))
            .collect();
        crease::rounded(&lights)
    };
    let stand_ins: Vec<[u32; 3]> = hidden_at
        .iter()
        .filter(|a| gaps.contains(a))
        .filter_map(|a| mesh.indices.get(*a..)?.first_chunk::<3>().copied())
        .collect();
    if !gaps.is_empty() {
        hidden_at.retain(|a| !gaps.contains(a));
        if std::env::var_os("OPENFORCE_FACE_DEBUG").is_some() {
            eprintln!(
                "face head {}: {} shipped triangles stay drawn where the head leaves a gap",
                head.host,
                gaps.len()
            );
        }
    }
    if std::env::var_os("OPENFORCE_FACE_DEBUG").is_some() {
        eprintln!(
            "face head {}: {} of {before} hidden triangles stay drawn (not under the head at rest)",
            head.host,
            before.saturating_sub(hidden_at.len())
        );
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
    let hidden_skin = private_corners(mesh, host, &hidden_at)?;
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
    // Facepolish79: the shipped face and the hair cover gridded once for the vertex loop
    // (the nearest points and tucks are the scans', at near-linear cost).
    let shipped_grid = TriGrid::from_vertices(&shipped);
    let cover_grid = TriGrid::from_vertices(&cover);
    let light_grid = TriGrid::from_vertices(&lights);
    let creases = Creases::of(&lights, &light_grid);
    let mut creased = 0usize;
    // Heroface81: the face skin that lies on the shipped face at rest wears the shipped
    // face's own paint there ([`repaint_from_shipped`]), read from every replaced triangle
    // (a strand kept drawn over the skin's border included: the border lies on it).
    let repainted = {
        let started = std::time::Instant::now();
        let uv_scale_of = |t: usize| {
            materials
                .iter()
                .find(|m| m.texture == Some(t))
                .map_or([1.0, 1.0], |m| m.uv_scale)
        };
        let mut paints: Vec<ShippedPaint> = Vec::new();
        let mut paint_of: std::collections::HashMap<usize, Option<usize>> = Default::default();
        let replaced_paint: Vec<Option<usize>> = replaced_at
            .iter()
            .map(|a| {
                let t = mesh
                    .submeshes
                    .iter()
                    .find(|s| (s.first_index..s.first_index + s.index_count).contains(a))
                    .and_then(|s| materials.get(s.material))
                    .and_then(|m| m.texture)?;
                *paint_of.entry(t).or_insert_with(|| {
                    let data = textures.get(t)?;
                    let texels = data.texels().ok()?.into_owned();
                    (texels.len() >= (data.width as usize) * (data.height as usize) * 4
                        && data.width > 0
                        && data.height > 0)
                        .then(|| {
                            paints.push(ShippedPaint {
                                width: data.width,
                                height: data.height,
                                texels,
                                uv_scale: uv_scale_of(t),
                            });
                            paints.len() - 1
                        })
                })
            })
            .collect();
        let out = repaint_from_shipped(
            head,
            rebound,
            &rest,
            &replaced,
            &replaced_paint,
            &paints,
            &replaced_grid,
        );
        if std::env::var_os("OPENFORCE_FACE_DEBUG").is_some() {
            eprintln!(
                "face head {}: {} skin textures repainted from {} shipped textures in {:.0} ms",
                head.host,
                out.len(),
                paints.len(),
                started.elapsed().as_secs_f64() * 1000.0
            );
        }
        out
    };

    // The head's vertices, ordered by part so the interior is one range.
    let mut order: Vec<usize> = (0..head.parts.len()).collect();
    order.sort_by_key(|i| head.parts.get(*i).map(|p| (p.kind.interior(), p.kind)));
    let first_vertex = mesh.vertices.len();
    let mut skin_out = Vec::new();
    let mut per_vertex: Vec<Vec<MorphEntry>> = Vec::new();
    let mut interior: Option<(u32, u32)> = None;
    let mut part_materials: Vec<(usize, HeadPartKind)> = Vec::new();
    let mut debug_gaps: Vec<f32> = Vec::new();
    for &pi in &order {
        let Some(p) = head.parts.get(pi) else {
            continue;
        };
        if !p.kind.drawn() {
            continue;
        }
        let n = p.vertices.len();
        if p.joints.len() != n || p.weights.len() != n {
            return Err("a head part's skin does not cover its vertices".into());
        }
        let offsets = rest.offsets.get(pi).map(Vec::as_slice).unwrap_or(&[]);
        let base = mesh.vertices.len();
        let mut corners: Vec<Corner> = Vec::with_capacity(n);
        for (k, ((v, j), w)) in p.vertices.iter().zip(&p.joints).zip(&p.weights).enumerate() {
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
            if let Some(d) = offsets.get(k) {
                position = (Vec3::from_array(position) + Vec3::from_array(*d)).to_array();
            }
            let (at, modelled) = (Vec3::from_array(position), normal);
            let whole = rest.snap.get(pi).and_then(|s| s.get(k)) == Some(&1.0);
            if p.kind.takes_shipped_light() {
                if std::env::var_os("OPENFORCE_FACE_DEBUG").is_some() {
                    let q = Vec3::from_array(position);
                    let d = shipped_grid
                        .nearest(q)
                        .map_or(f32::INFINITY, |(_, n, _)| (q - n).length());
                    debug_gaps.push(d);
                }
                // Lane face166: skin that went whole onto the shipped face is that face, whichever
                // way it was modelled: a nostril's walls, lit by their own normals, stood on the
                // nose's wings as dark specks.
                let own = if whole {
                    light_grid
                        .nearest(Vec3::from_array(position))
                        .and_then(|(i, _, w)| {
                            let [a, b, c] = lights.get(i)?.map(|v| Vec3::from_array(v.normal));
                            Some((a.scale(w[0]) + b.scale(w[1]) + c.scale(w[2])).to_array())
                        })
                } else {
                    None
                };
                normal = shipped_light_at(position, own.unwrap_or(normal), &lights, &light_grid);
                if !cover.is_empty() {
                    let under = shipped_grid
                        .nearest(Vec3::from_array(position))
                        .map(|(_, n, _)| n.to_array());
                    position = tuck_under_at(position, under, &cover, &cover_grid);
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
            corners.push(Corner {
                at,
                own: modelled,
                whole,
                vertex: Vertex {
                    position,
                    normal,
                    uv: v.uv,
                },
                skin: sv,
                morph: p.morph.get(k).cloned().unwrap_or_default(),
            });
        }
        let out = left_out.get(pi).map(Vec::as_slice).unwrap_or(&[]);
        let mut triangles: Vec<[u32; 3]> = Vec::with_capacity(p.indices.len() / 3);
        for (k, t) in p.indices.as_chunks::<3>().0.iter().enumerate() {
            if t.iter().any(|i| *i as usize >= n) {
                return Err("a head index outside its part".into());
            }
            if !out.get(k).copied().unwrap_or(false) {
                triangles.push(*t);
            }
        }
        // FACE-02-65: the shipped light's creases run on over the head (a brow or a lash is a
        // few hairs on it).
        if matches!(p.kind, HeadPartKind::Skin | HeadPartKind::Hair) {
            creased += creases.apply(&mut corners, &mut triangles);
        }
        for c in corners {
            mesh.vertices.push(c.vertex);
            skin_out.push(c.skin);
            per_vertex.push(c.morph);
        }
        if p.kind.interior() {
            let (a, b) = interior.unwrap_or((base as u32, base as u32));
            interior = Some((a.min(base as u32), b.max((base + n) as u32)));
        }
        // The material, with its texture moved into the model.
        let texture = p
            .texture
            .map(|t| {
                let own = repainted
                    .iter()
                    .find(|(i, _)| *i == t)
                    .map(|(_, x)| x.clone());
                texture_of(head, t, own, textures, texture_files)
            })
            .transpose()?;
        let mut material = part_material(p.kind, texture, p.colour, &head.host);
        if let Some(look) = look {
            look.apply(&mut material);
        }
        materials.push(material);
        part_materials.push((materials.len() - 1, p.kind));
        let first_index = mesh.indices.len();
        mesh.indices
            .extend(triangles.iter().flatten().map(|i| base as u32 + *i));
        mesh.submeshes.push(SubMeshRange {
            first_index,
            index_count: mesh.indices.len() - first_index,
            material: materials.len() - 1,
        });
    }
    if std::env::var_os("OPENFORCE_FACE_DEBUG").is_some() {
        eprintln!(
            "face head {}: {creased} triangles more where the shipped light's creases cross",
            head.host
        );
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
        .with_bared_teeth(teeth_bared(head, rebound, &rest))
        .with_head_parts(parts_before as u32 + 1, parts_before as u32);
    Ok(Appended {
        head: FaceHead {
            host: head.host.clone(),
            hidden: hidden_range,
            first_vertex: first_vertex as u32,
            vertex_count: vertex_count as u32,
            morph: Arc::new(morph),
            hidden_triangles,
            stand_ins,
            input: None,
            part_materials,
            hair_cover: cover.len(),
            repainted,
        },
        hidden_skin,
        head_skin: skin_out,
    })
}

/// A fin's corners lie this near the shipped face, and its middle at least this far off it
/// (metres; ours, lane face166).
const FIN_ON: f32 = 0.0005;
const FIN_OFF: f32 = 0.001;
/// The most a fin's own normal agrees with the shipped face's under it (the cosine: over 60
/// degrees apart; the skin over a fold of the shipped face stays under 45).
const FIN_FACING: f32 = 0.5;
/// A stitch triangle with an edge over this bridges no seam (metres; ours, lane face166: the
/// longest edge of a well-formed stitch is 14-38 mm on the 174 speakers' heads, a loop closed
/// across a cut lock of hair has 60-220 mm).
const STITCH_LONG: f32 = 0.04;

/// A triangle wears paint this far off the shipped face's (UV of the host's
/// texture; ours, lane face166: 10 mm of `redblack`'s face).
const PAINT_OFF: f32 = 0.02;

/// Where a triangle is looked at: its middle and the middles of its edges.
const SAMPLES: [[f32; 3]; 4] = [
    [1.0 / 3.0, 1.0 / 3.0, 1.0 / 3.0],
    [0.5, 0.5, 0.0],
    [0.0, 0.5, 0.5],
    [0.5, 0.0, 0.5],
];

/// The point of a triangle at the barycentric weights `w`.
fn blend(t: &[Vec3; 3], w: [f32; 3]) -> Vec3 {
    t[0].scale(w[0]) + t[1].scale(w[1]) + t[2].scale(w[2])
}

/// Whether `t`, painted from the host's texture, wears at its middle or half way along an edge
/// another part of it than the shipped face there. The asset's patch and stitch are simplified and joined across the seams of
/// the host's UVs; a triangle with corners on two islands wears everything between them: pale
/// stripes across the dark hairline of `figure_hero_female_head_redblack`. Where the shipped
/// triangle can stand in ([`leaves_gap`]) such a one is not drawn.
fn off_paint(t: &[Vertex; 3], shipped: &[[Vertex; 3]], grid: &TriGrid) -> bool {
    let at = t.map(|v| Vec3::from_array(v.position));
    SAMPLES.iter().any(|w| {
        let own = mix_uv(t.map(|v| v.uv), *w);
        grid.nearest(blend(&at, *w))
            .and_then(|(i, _, w)| Some(mix_uv(shipped.get(i)?.map(|v| v.uv), w)))
            .is_some_and(|uv| (uv[0] - own[0]).hypot(uv[1] - own[1]) > PAINT_OFF)
    })
}

/// Whether triangle `t` of a head's stitch (at rest) is a **fin** (FACE-02-58; ours, lane face166):
/// its corners lie on the shipped face, its middle stands off it, and it stands on edge to it.
/// Many shipped heads are open along their middle line under the chin (a slit about a
/// millimetre wide). The insert's cut ran up the slit and its stitch closed the loop with
/// triangles upright in the head's middle plane: a ragged blade from the chin to the neck,
/// painted from both, that moved with the jaw.
///
/// So is a **web**: a triangle longer than any seam ([`STITCH_LONG`]) that leaves the shipped
/// face: where the cut runs through a lock of hair, the stitch closed its loop with a fan from one
/// far corner, which stood as a skin-coloured strip in front of an eye
/// (`figure_hero_male_head_old_white`) or through the hair
/// (`figure_hero_female_head_redblack`). What a web closed, [`leaves_gap`] leaves to the shipped
/// head.
fn is_fin(t: &[Vertex; 3], shipped: &[[Vertex; 3]], grid: &TriGrid) -> bool {
    let at = t.map(|v| Vec3::from_array(v.position));
    let off = |p: Vec3| grid.nearest(p).map(|(i, q, _)| (i, (p - q).length()));
    let [a, b, c] = at;
    let middle = (a + b + c).scale(1.0 / 3.0);
    let Some((under, d)) = off(middle) else {
        return false;
    };
    let longest = (b - a).length().max((c - b).length()).max((a - c).length());
    if longest > STITCH_LONG {
        // Its middle may touch the face by chance: the middles of its edges speak too.
        return d > FIN_OFF
            || [a + b, b + c, c + a]
                .iter()
                .any(|p| off(p.scale(0.5)).is_some_and(|(_, d)| d > FIN_OFF));
    }
    let n = (b - a).cross(c - a).normalize_or(Vec3::ZERO);
    d > FIN_OFF
        && shipped
            .get(under)
            .and_then(front_normal)
            .is_some_and(|s| s.dot(n).abs() < FIN_FACING)
        && at.iter().all(|p| off(*p).is_some_and(|(_, d)| d <= FIN_ON))
}

/// How near a hair sheet, and how near its UV there, a head vertex lies to be a copy of it (ours:
/// the asset's patch splits the host's own triangles flatly, so its copies lie on them to float
/// noise and carry their UVs).
const COPY_NEAR: f32 = 0.0003;
const COPY_UV: f32 = 0.002;

/// Whether head vertex `v` (host space, before any move) is the asset's copy of a point of the
/// hair sheets `cover` (FACE-02-57; ours, lane face166). The insert carries the host triangles
/// round its border split finer, hair among them; on a head whose hair sheets stay drawn
/// (FACE-02-43) the copies were tucked behind the sheets with the skin and showed beside them as
/// dark slivers on the cheeks and at the parting.
fn copies_hair(v: &Vertex, cover: &[[Vertex; 3]], grid: &TriGrid) -> bool {
    let p = Vec3::from_array(v.position);
    let Some((i, q, w)) = grid.nearest(p) else {
        return false;
    };
    let Some([a, b, c]) = cover.get(i) else {
        return false;
    };
    let uv = mix_uv([a.uv, b.uv, c.uv], w);
    (p - q).length() <= COPY_NEAR
        && (uv[0] - v.uv[0]).abs() <= COPY_UV
        && (uv[1] - v.uv[1]).abs() <= COPY_UV
}

/// The position a head vertex has at rest: its host-space vertex moved by [`rest_fit`]'s offset.
fn at_rest_vertices(
    head: &HeadInput,
    rebind: Option<&[Mat4]>,
    rest: &RestFit,
    pi: usize,
) -> Vec<Vertex> {
    let Some(p) = head.parts.get(pi) else {
        return Vec::new();
    };
    let offsets = rest.offsets.get(pi).map(Vec::as_slice).unwrap_or(&[]);
    p.vertices
        .iter()
        .zip(&p.joints)
        .zip(&p.weights)
        .enumerate()
        .map(|(k, ((v, j), w))| {
            let mut v = to_host_space(v, j, w, rebind);
            if let Some(d) = offsets.get(k) {
                v.position = (Vec3::from_array(v.position) + Vec3::from_array(*d)).to_array();
            }
            v
        })
        .collect()
}

/// Per part, per triangle, whether it is left out of the drawing: the asset's own copy of a hair
/// sheet the host goes on drawing ([`copies_hair`], `cover` gridded), the fins and webs of its
/// stitch ([`is_fin`], against the `replaced` shipped face), and what wears another place's paint
/// ([`off_paint`]) where the shipped triangle can stand in (`shipped_can`).
fn left_out(
    head: &HeadInput,
    rebind: Option<&[Mat4]>,
    rest: &RestFit,
    shipped_can: &dyn Fn(&[Vec3; 3]) -> bool,
    (cover, cover_grid): (&[[Vertex; 3]], &TriGrid),
    (replaced, replaced_grid): (&[[Vertex; 3]], &TriGrid),
) -> Vec<Vec<bool>> {
    let mut out = Vec::with_capacity(head.parts.len());
    for (pi, p) in head.parts.iter().enumerate() {
        if p.kind != HeadPartKind::Skin {
            out.push(Vec::new());
            continue;
        }
        let copies: Vec<bool> = if cover.is_empty() {
            Vec::new()
        } else {
            p.vertices
                .iter()
                .zip(&p.joints)
                .zip(&p.weights)
                .map(|((v, j), w)| copies_hair(&to_host_space(v, j, w, rebind), cover, cover_grid))
                .collect()
        };
        // The asset's stitch is the one part whose every triangle has its own corners.
        let stitch = p.vertices.len() == p.indices.len();
        let at = at_rest_vertices(head, rebind, rest, pi);
        let corners = |t: &[u32; 3]| -> Option<[Vertex; 3]> {
            match t.map(|i| at.get(i as usize).copied()) {
                [Some(a), Some(b), Some(c)] => Some([a, b, c]),
                _ => None,
            }
        };
        let triangles = p.indices.as_chunks::<3>().0;
        // Whether the part wears the host's texture (the stitch and the patch of host skin round
        // it, not the bake): then most of its triangles wear the shipped face's paint.
        let foreign: Vec<bool> = triangles
            .iter()
            .map(|t| corners(t).is_none_or(|t| off_paint(&t, replaced, replaced_grid)))
            .collect();
        let hosts = foreign.iter().filter(|f| !**f).count() * 2 >= foreign.len();
        let (mut copied, mut fins, mut wrong) = (0usize, 0usize, 0usize);
        let gone: Vec<bool> = triangles
            .iter()
            .zip(&foreign)
            .map(|(t, foreign)| {
                if t.iter()
                    .all(|i| copies.get(*i as usize).copied().unwrap_or(false))
                {
                    copied += 1;
                    return true;
                }
                let Some(t) = corners(t) else {
                    return false;
                };
                if stitch && is_fin(&t, replaced, replaced_grid) {
                    fins += 1;
                    return true;
                }
                let at = t.map(|v| Vec3::from_array(v.position));
                // The shipped triangles under it take its place: they are asked as well, each of
                // them may reach onto skin that moves.
                let gone = hosts
                    && *foreign
                    && shipped_can(&at)
                    && SAMPLES.iter().all(|w| {
                        replaced_grid
                            .nearest(blend(&at, *w))
                            .and_then(|(i, ..)| replaced.get(i))
                            .is_some_and(|s| shipped_can(&s.map(|v| Vec3::from_array(v.position))))
                    });
                wrong += usize::from(gone);
                gone
            })
            .collect();
        if copied + fins + wrong > 0 && std::env::var_os("OPENFORCE_FACE_DEBUG").is_some() {
            eprintln!(
                "face head {}: of {} triangles of part {pi} {copied} copy a drawn hair sheet, \
                 {fins} stand off the face as fins or webs, {wrong} wear another place's paint",
                head.host,
                gone.len()
            );
        }
        out.push(gone);
    }
    out
}

/// The head's skin triangles at rest that are drawn (`left_out` of [`left_out`]).
fn drawn_skin(
    head: &HeadInput,
    rebind: Option<&[Mat4]>,
    rest: &RestFit,
    left_out: &[Vec<bool>],
) -> Vec<[Vertex; 3]> {
    let mut out = Vec::new();
    for (pi, p) in head.parts.iter().enumerate() {
        if p.kind != HeadPartKind::Skin {
            continue;
        }
        let at = at_rest_vertices(head, rebind, rest, pi);
        let gone = left_out.get(pi).map(Vec::as_slice).unwrap_or(&[]);
        for (k, t) in p.indices.as_chunks::<3>().0.iter().enumerate() {
            if gone.get(k).copied().unwrap_or(false) {
                continue;
            }
            if let [Some(a), Some(b), Some(c)] = t.map(|i| at.get(i as usize).copied()) {
                out.push([a, b, c]);
            }
        }
    }
    out
}

/// A shipped triangle this near a modelled eyeball, and no hair, is the shipped eye's (metres;
/// ours, FACE-02-61, lane face166). Raith's, Rohen's and the undead Rohan's shipped heads have
/// lids and eyes of their own, in layers the hair rule took for hair: 50 to 120 triangles of them
/// were drawn over the modelled eye. Five more heads had one or two at an eye's corner.
const EYE_KEEP: f32 = 0.004;
/// ... and one that lies this near as a whole is its lid's.
const EYE_LIDS: f32 = 0.012;

/// Whether a shipped triangle is the shipped eye's ([`EYE_KEEP`]); `eyeballs` are the modelled ones.
fn is_of_the_eye(t: [Vec3; 3], eyeballs: &PointGrid) -> bool {
    let middle = (t[0] + t[1] + t[2]).scale(1.0 / 3.0);
    t.iter()
        .chain([&middle])
        .any(|p| eyeballs.any_within(*p, EYE_KEEP))
        || t.iter().all(|p| eyeballs.any_within(*p, EYE_LIDS))
}

/// A shipped triangle is looked at in points this far apart, and at most in this many a side
/// (metres; ours, lane face166).
const GAP_STEP: f32 = 0.001;
const GAP_STEPS: usize = 24;
/// The head covers a point of the shipped face when a triangle of it crosses the way this far
/// before and behind it (metres; ours, lane face166: the skin at rest lies on the shipped face to
/// float noise away from its openings, tucked under a sheet up to 2 mm behind it).
const GAP_REACH: f32 = 0.003;
/// This large a bare patch is a gap (square metres; ours, lane face166: one square millimetre, half a screen
/// pixel in the closest dialogue view).
const GAP_AREA: f32 = 1.0e-6;

/// Whether the hidden shipped triangle `t` leaves a **gap** (FACE-02-61; ours, lane face166): some
/// of it lies under nothing that is drawn (`covers`, gridded). At the hairline the insert's edge
/// and the cut in the shipped head do not always meet - the stitch closed its loop elsewhere, or
/// with a web that is not drawn - and one looked into the empty head: a dark bar on the forehead
/// (`figure_hero_female_head_blacklonghair2`, `mediumhair_brown`). The shipped triangle has the
/// right shape and paint there and simply stays.
fn leaves_gap(t: &[Vertex; 3], covers: &[[Vertex; 3]], grid: &TriGrid) -> bool {
    let [a, b, c] = t.map(|v| Vec3::from_array(v.position));
    let across = (b - a).cross(c - a);
    let n = across.normalize_or(Vec3::ZERO);
    let longest = (b - a).length().max((c - b).length()).max((a - c).length());
    let steps = ((longest / GAP_STEP).ceil() as usize).clamp(1, GAP_STEPS);
    let share = across.length() * 0.5 / (steps * steps) as f32;
    let mut bare = 0.0f32;
    // The middles of the `steps` x `steps` equal triangles it splits into.
    for i in 0..steps {
        for j in 0..(2 * (steps - i) - 1) {
            let up = j % 2 == 0;
            let (u, v) = (
                (i as f32 + if up { 1.0 / 3.0 } else { 2.0 / 3.0 }) / steps as f32,
                ((j / 2) as f32 + if up { 1.0 / 3.0 } else { 2.0 / 3.0 }) / steps as f32,
            );
            let p = a + (b - a).scale(v) + (c - a).scale(u);
            let (from, to) = (p + n.scale(GAP_REACH), p - n.scale(GAP_REACH));
            if !shipped_between(covers, grid, from, to) {
                bare += share;
                if bare > GAP_AREA {
                    return true;
                }
            }
        }
    }
    false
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
    /// Whether the part is drawn (ours, facelock63). The cornea is not: it is the eye's clear
    /// shell, a white texel at alpha 0.12 over the iris, and the figure shader lights its diffuse
    /// like any surface - under the sun that white, blended over the iris in linear light, turned
    /// a brown iris blue-grey (the default avatar's (8, 8, 12) eyes read (75, 75, 95) with the
    /// head shown, (12, 10, 14) without the cornea). The eye part carries the glass highlight
    /// itself ([`EYE_REFLECTION`]); a CPU picture already leaves the cornea out.
    pub fn drawn(self) -> bool {
        self != HeadPartKind::Cornea
    }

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
    shipped_light_at(p, own, tris, &TriGrid::from_vertices(tris))
}

/// [`shipped_light_normal`] over a prepared grid (facepolish79): the grid's nearest
/// triangle is the scan's (first minimum on ties), so the normal is the same.
fn shipped_light_at(p: [f32; 3], own: [f32; 3], tris: &[[Vertex; 3]], grid: &TriGrid) -> [f32; 3] {
    let p = Vec3::from_array(p);
    let Some((idx, q, w)) = grid.nearest(p) else {
        return own;
    };
    let Some(t) = tris.get(idx) else {
        return own;
    };
    shipped_light_from(p, own, t, q, w)
}

/// [`shipped_light_normal`] from the shipped triangle `t`, whose point nearest `p` is `q` at the
/// weights `w`.
fn shipped_light_from(p: Vec3, own: [f32; 3], t: &[Vertex; 3], q: Vec3, w: [f32; 3]) -> [f32; 3] {
    let d = (p - q).length();
    let shipped = Vec3::from_array(t[0].normal).scale(w[0])
        + Vec3::from_array(t[1].normal).scale(w[1])
        + Vec3::from_array(t[2].normal).scale(w[2]);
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

/// A shipped face texture the repaint reads ([`repaint_from_shipped`]): its RGBA8 texels and
/// the material's UV scale.
struct ShippedPaint {
    width: u32,
    height: u32,
    texels: Vec<u8>,
    uv_scale: [f32; 2],
}

impl ShippedPaint {
    /// The bilinear colour at `uv` (wrapped), RGB 0-1.
    fn sample(&self, uv: [f32; 2]) -> [f32; 3] {
        let (w, h) = (self.width as i64, self.height as i64);
        let fx = (uv[0] * self.uv_scale[0]).rem_euclid(1.0) * w as f32 - 0.5;
        let fy = (uv[1] * self.uv_scale[1]).rem_euclid(1.0) * h as f32 - 0.5;
        let (x0, y0) = (fx.floor() as i64, fy.floor() as i64);
        let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
        let mut out = [0.0f32; 3];
        for (dx, dy, k) in [
            (0, 0, (1.0 - tx) * (1.0 - ty)),
            (1, 0, tx * (1.0 - ty)),
            (0, 1, (1.0 - tx) * ty),
            (1, 1, tx * ty),
        ] {
            let x = (x0 + dx).rem_euclid(w) as usize;
            let y = (y0 + dy).rem_euclid(h) as usize;
            let i = (y * self.width as usize + x) * 4;
            if let Some(px) = self.texels.get(i..i + 3) {
                for (o, c) in out.iter_mut().zip(px) {
                    *o += f32::from(*c) / 255.0 * k;
                }
            }
        }
        out
    }
}

/// The repaint reaches only skin lying on the shipped face (metres; ours, heroface81): wholly
/// within the first, not at all past the second. The snapped skin lies on it to float noise; the
/// hair treatment's tucked vertices stand up to 2 mm behind a hair piece (FACE-02-43).
pub const REPAINT_ON: f32 = 0.0025;
pub const REPAINT_OFF: f32 = 0.005;

/// The asset textures of the head's face skin, repainted from the shipped face's own paint
/// wherever the skin lies on it at rest (ours, heroface81; owner 2026-12-14: the modelled face at
/// rest must be indistinguishable from the original's).
///
/// The asset's skin texture is an offline bake of the shipped paint (FACE-02-30), cleaned of
/// stray paint and filled round the openings; away from the openings [`rest_fit`] lays the skin
/// onto the shipped surface, so there the right colour of each texel is simply the shipped
/// paint at its nearest shipped point. The bake differed there: it is a little darker overall
/// (FACE-02-45's open "baked skin brightness") and, at the default male avatar's hairline, the
/// clean-up had painted skin where the shipped forehead is painted with hair - the fringe looked
/// torn and skin showed through it (lead's comparison, 2026-12-14). Each texel of an on-face
/// skin part takes the shipped paint by [`repaint_share`] of its vertices' share of the way onto
/// the face ([`RestFit::snap`]: whole from about 14 mm off the openings' rims, none within about
/// 10 mm, so the lids, the lips and the painted eye's corners keep the bake's fills), and only
/// within [`REPAINT_ON`]..[`REPAINT_OFF`] of the shipped face. The paint is read from every
/// replaced shipped triangle (a strand left drawn over the skin's border too: the border lies on
/// it). A part whose own UVs are the shipped ones (the host patch and strip, a copy of the
/// shipped texture) is left alone. Texels a triangle does not cover keep the bake (their bleed),
/// so the island edges stay as they were. Returns the changed textures by asset index.
fn repaint_from_shipped(
    head: &HeadInput,
    rebind: Option<&[Mat4]>,
    rest: &RestFit,
    shipped: &[[Vertex; 3]],
    shipped_paint: &[Option<usize>],
    paints: &[ShippedPaint],
    grid: &TriGrid,
) -> Vec<(usize, Arc<Vec<u8>>)> {
    let mut out: Vec<(usize, Vec<u8>)> = Vec::new();
    if shipped.is_empty() || paints.is_empty() {
        return Vec::new();
    }
    // Where a point lies on the shipped face: its distance, the paint and the UV there.
    let on_shipped = |p: Vec3| -> Option<(f32, usize, [f32; 2])> {
        let (idx, q, bary) = grid.nearest(p)?;
        let st = shipped.get(idx)?;
        let paint = (*shipped_paint.get(idx)?)?;
        let uv = mix_uv([st[0].uv, st[1].uv, st[2].uv], bary);
        Some(((p - q).length(), paint, uv))
    };
    for (pi, part) in head.parts.iter().enumerate() {
        if part.kind != HeadPartKind::Skin || !rest.on_face(pi) {
            continue;
        }
        let (Some(t), Some(snap), Some(offsets)) =
            (part.texture, rest.snap.get(pi), rest.offsets.get(pi))
        else {
            continue;
        };
        let Some((width, height, bake)) = head.textures.get(t) else {
            continue;
        };
        let (w, h) = (*width as usize, *height as usize);
        if w == 0 || h == 0 || bake.len() < w * h * 4 {
            continue;
        }
        // Per vertex: the rest position, the share of the shipped paint it takes and where it
        // lies on the shipped face.
        let rest_at: Vec<Vec3> = part
            .vertices
            .iter()
            .zip(&part.joints)
            .zip(&part.weights)
            .zip(offsets)
            .map(|(((v, j), wt), d)| {
                Vec3::from_array(to_host_space(v, j, wt, rebind).position) + Vec3::from_array(*d)
            })
            .collect();
        let share: Vec<f32> = snap.iter().map(|s| repaint_share(*s)).collect();
        if share.iter().all(|s| *s <= 0.0) {
            continue;
        }
        let place: Vec<Option<(f32, usize, [f32; 2])>> = rest_at
            .iter()
            .zip(&share)
            .map(|(p, s)| if *s > 0.0 { on_shipped(*p) } else { None })
            .collect();
        // A part already painted with the shipped UVs (the stitched host patch and strip carry a
        // copy of the shipped texture; measured 70-92 % of their vertices on the shipped UVs at
        // their nearest point, the rest on a layer or across a seam, against 0 % for the bake)
        // is left as it is. Heroface81, second follow-up: repainting it by the nearest replaced
        // triangle was tried for the default male's two skin flecks left of the parting (they
        // are this patch's copy showing skin where a strand is drawn over the shipped face): it
        // removed the larger fleck but painted strand texels onto the scalp under the hair
        // (forehead-band pixels 71 -> 394 in `face_head_rest`).
        let placed = place
            .iter()
            .zip(&part.vertices)
            .filter(|(p, _)| p.is_some())
            .count();
        let same = place
            .iter()
            .zip(&part.vertices)
            .filter(|(p, v)| {
                p.is_some_and(|(_, _, uv)| {
                    (uv[0] - v.uv[0]).abs() < 1e-3 && (uv[1] - v.uv[1]).abs() < 1e-3
                })
            })
            .count();
        if std::env::var_os("OPENFORCE_FACE_DEBUG").is_some() {
            eprintln!(
                "face head {}: {same} of {placed} vertices of part {pi} on the shipped UVs",
                head.host
            );
        }
        if placed > 0 && same * COPY_SHARE >= placed {
            continue;
        }
        let at = match out.iter().position(|(i, _)| *i == t) {
            Some(at) => at,
            None => {
                out.push((t, bake.clone()));
                out.len() - 1
            }
        };
        let Some((_, texels)) = out.get_mut(at) else {
            continue;
        };
        for tri in part.indices.as_chunks::<3>().0 {
            let corner = |k: usize| -> Option<RepaintCorner> {
                let v = *tri.get(k)? as usize;
                Some((
                    *rest_at.get(v)?,
                    part.vertices.get(v)?.uv,
                    *share.get(v)?,
                    *place.get(v)?,
                ))
            };
            let (Some(a), Some(b), Some(c)) = (corner(0), corner(1), corner(2)) else {
                continue;
            };
            if a.2 <= 0.0 && b.2 <= 0.0 && c.2 <= 0.0 {
                continue;
            }
            let px = |uv: [f32; 2]| (uv[0] * w as f32, uv[1] * h as f32);
            let (pa, pb, pc) = (px(a.1), px(b.1), px(c.1));
            let area = (pb.0 - pa.0) * (pc.1 - pa.1) - (pc.0 - pa.0) * (pb.1 - pa.1);
            if !area.is_finite() || area.abs() < 1e-6 {
                continue;
            }
            // The shipped UV is interpolated from the corners where all three lie on one painted
            // surface of the shipped face; across a UV seam of the shipped paint each texel
            // finds its own nearest point.
            let coherent = one_paint([&a, &b, &c], &on_shipped);
            let lo_x = pa.0.min(pb.0).min(pc.0).floor().max(0.0) as usize;
            let hi_x = (pa.0.max(pb.0).max(pc.0).ceil() as usize).min(w - 1);
            let lo_y = pa.1.min(pb.1).min(pc.1).floor().max(0.0) as usize;
            let hi_y = (pa.1.max(pb.1).max(pc.1).ceil() as usize).min(h - 1);
            if hi_x.saturating_sub(lo_x) > w / 2 || hi_y.saturating_sub(lo_y) > h / 2 {
                continue;
            }
            for y in lo_y..=hi_y {
                for x in lo_x..=hi_x {
                    let (qx, qy) = (x as f32 + 0.5, y as f32 + 0.5);
                    let wa = ((pb.0 - qx) * (pc.1 - qy) - (pc.0 - qx) * (pb.1 - qy)) / area;
                    let wb = ((pc.0 - qx) * (pa.1 - qy) - (pa.0 - qx) * (pc.1 - qy)) / area;
                    let wc = 1.0 - wa - wb;
                    if wa < 0.0 || wb < 0.0 || wc < 0.0 {
                        continue;
                    }
                    let s = wa * a.2 + wb * b.2 + wc * c.2;
                    if s <= 0.0 {
                        continue;
                    }
                    let found = match (coherent, a.3, b.3, c.3) {
                        (true, Some(x), Some(y), Some(z)) => Some((
                            wa * x.0 + wb * y.0 + wc * z.0,
                            x.1,
                            mix_uv([x.2, y.2, z.2], [wa, wb, wc]),
                        )),
                        _ => on_shipped(a.0.scale(wa) + b.0.scale(wb) + c.0.scale(wc)),
                    };
                    let Some((d, paint, uv)) = found else {
                        continue;
                    };
                    let s = (s * (1.0 - smoothstep(REPAINT_ON, REPAINT_OFF, d))).clamp(0.0, 1.0);
                    let Some(paint) = paints.get(paint).filter(|_| s > 0.0) else {
                        continue;
                    };
                    let colour = paint.sample(uv);
                    let i = (y * w + x) * 4;
                    if let Some(px) = texels.get_mut(i..i + 3) {
                        for (o, c) in px.iter_mut().zip(colour) {
                            let have = f32::from(*o);
                            *o = (have + (c * 255.0 - have) * s).round().clamp(0.0, 255.0) as u8;
                        }
                    }
                }
            }
        }
    }
    out.into_iter().map(|(i, t)| (i, Arc::new(t))).collect()
}

/// Whether the three corners lie on one painted surface of the shipped face: the same texture,
/// the corners within a texel span of each other in its UVs as in space, and the paint half way
/// along each edge half way between its ends'. The shipped face's paint spans about 1 UV per
/// head height and more; a seam jumps a large part of the texture over a few millimetres. A jump
/// short enough to pass the span is caught at the edges' middles (lane face166: shards of eye
/// paint on `figure_boss_rohan_undead`'s brow and temple).
fn one_paint(
    [a, b, c]: [&RepaintCorner; 3],
    on_shipped: &dyn Fn(Vec3) -> Option<(f32, usize, [f32; 2])>,
) -> bool {
    let (Some(x), Some(y), Some(z)) = (a.3, b.3, c.3) else {
        return false;
    };
    if x.1 != y.1 || y.1 != z.1 {
        return false;
    }
    let span = |p: [f32; 2], q: [f32; 2]| (p[0] - q[0]).hypot(p[1] - q[1]);
    let edges = [(a, b, x.2, y.2), (b, c, y.2, z.2), (c, a, z.2, x.2)];
    let uv_span = edges.iter().map(|e| span(e.2, e.3)).fold(0.0, f32::max);
    let space = edges
        .iter()
        .map(|e| (e.0 .0 - e.1 .0).length())
        .fold(0.0, f32::max);
    uv_span <= (space * REPAINT_UV_PER_M).max(0.02)
        && edges.iter().all(|(p, q, u, v)| {
            on_shipped((p.0 + q.0).scale(0.5)).is_some_and(|(_, paint, uv)| {
                paint == x.1
                    && span(uv, [0.5 * (u[0] + v[0]), 0.5 * (u[1] + v[1])]) <= PAINT_BETWEEN
            })
        })
}

/// How much of the shipped paint a skin vertex takes for its share of the way onto the shipped
/// face (ours, heroface81): none below [`REPAINT_SNAP`]`.0`, all from `.1`. The snap share
/// ([`RestFit::snap`]) rises from `RIM_KEEP` to `RIM_SNAP` off the openings' rims; the painted
/// eye is wider than the modelled opening on most heads (its white and its corner shadow lie
/// beside the modelled lids), so the shipped paint comes in only where the skin is most of
/// the way onto the face - about 10 mm off the rims - and the bake's lid fill keeps the rest.
pub const REPAINT_SNAP: (f32, f32) = (0.5, 0.95);

/// A part with one vertex in this many on the shipped UVs wears a copy of the shipped texture
/// (ours, lane face166): half of them was asked for, and the patches of `redblack`, `old_white`
/// and `headband_short_black`, much of them copies of hair sheets over the face, passed for a
/// bake: the copy was painted over from the nearest layer, pale stripes on the hairline.
const COPY_SHARE: usize = 10;

/// How far the shipped paint at the middle of an edge may lie from half way between the edge's
/// ends (UV; ours, lane face166: one texel of the 256 px face textures).
const PAINT_BETWEEN: f32 = 0.004;

/// The most shipped UV a metre of skin may span and still be one painted surface (ours,
/// heroface81): the shipped head texture covers the head, about 0.25 m, with its 0..1 UVs, so
/// a surface without a seam spans about 4 UV per metre; a seam jumps further.
pub const REPAINT_UV_PER_M: f32 = 12.0;

fn repaint_share(snap: f32) -> f32 {
    smoothstep(REPAINT_SNAP.0, REPAINT_SNAP.1, snap)
}

/// A skin corner in [`repaint_from_shipped`]: its rest position, its UV, its share of the
/// shipped paint and where it lies on the shipped face (distance, paint, UV).
type RepaintCorner = (Vec3, [f32; 2], f32, Option<(f32, usize, [f32; 2])>);

/// The UV at barycentric weights `w` of three corners' `uv`.
fn mix_uv(uv: [[f32; 2]; 3], w: [f32; 3]) -> [f32; 2] {
    let [[a0, a1], [b0, b1], [c0, c1]] = uv;
    let [wa, wb, wc] = w;
    [a0 * wa + b0 * wb + c0 * wc, a1 * wa + b1 * wb + c1 * wc]
}

/// Hermite smoothstep of `x` from `a` to `b`.
fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A head skin part whose median distance to the shipped face is at most this lies **on** the
/// face (metres; ours, facelock63): its rest shape is the shipped face's. Measured on the default
/// avatar (`figure_hero_male_head_beard_brown`): the face skin's median 2.9 mm (max 15 mm), the
/// stitched host skin 0, the eye sockets' inner skin 9.7 mm (it lies behind the face, in the
/// socket, and stays where it is).
pub const ON_FACE_MEDIAN: f32 = 0.005;
/// A border vertex of the face skin this close to a part that is not on the face (an eye, the
/// mouth's inside, the teeth, a socket) is the rim of an opening - a lid edge, a lip edge - not
/// the skin's outer border (metres; ours, facelock63).
pub const RIM_NEAR: f32 = 0.004;
/// Within this of an opening's rim the face skin keeps its modelled shape (metres; ours,
/// facelock63): the lids round the eyeballs, the lips round the teeth.
pub const RIM_KEEP: f32 = 0.004;
/// From this far off an opening's rim the face skin takes the shipped face's shape whole
/// (metres; ours, facelock63); between [`RIM_KEEP`] and this it is blended (smoothstep).
pub const RIM_SNAP: f32 = 0.016;

/// Per head part, per vertex, the offset (host bind space) that gives the head at rest the
/// shipped face's shape (ours, facelock63; owner 2026-12-12: "the facial animations substantially
/// change the face ... including facial proportions"). The modelled head is fitted to the shipped
/// one only within millimetres: its face skin stood 0.4-15 mm (median 2.9 mm, mostly in front)
/// off the shipped surface, so it covered the hair hanging beside the face and the face read
/// wider and different the moment the head swapped in, before any shape moved.
///
/// - A skin part that lies on the shipped face (median distance at most [`ON_FACE_MEDIAN`]) goes
///   onto it: each vertex towards the nearest point of `shipped`, wholly from [`RIM_SNAP`] off
///   the rims of the openings (eyes, mouth) and not at all within [`RIM_KEEP`] of them. The
///   shipped face has no lids and no lips to open - its eyes and mouth are paint - so snapping
///   the rims as well laid the lids flat behind the eyeballs (a staring eye) and parted the lips
///   over the teeth.
/// - Every other part (eyes, the mouth's inside, teeth, the sockets' inner skin) stays: the rims
///   round it do not move.
///
/// The morph targets are deltas and are left as they are: the shapes move the face from the new
/// rest as they moved it from the fitted one. No shipped face, or no part on it: every offset is
/// zero.
fn rest_fit(
    head: &HeadInput,
    rebind: Option<&[Mat4]>,
    shipped: &[[Vertex; 3]],
    shipped_border: &[[Vertex; 3]],
) -> RestFit {
    let mut fit = RestFit::default();
    fit.offsets = rest_offsets(
        head,
        rebind,
        shipped,
        shipped_border,
        &mut fit.rims,
        &mut fit.borders,
        &mut fit.outer_borders,
        &mut fit.on_face,
        &mut fit.snap,
    );
    // The reshaped face skin, for what it lies on: positions, normals and how far each
    // vertex moves under any shape (facepolish79: leaves_shown and the rider rule read
    // the signed height and the movement at the nearest skin point).
    for (pi, part) in head.parts.iter().enumerate() {
        if !fit.on_face(pi) {
            continue;
        }
        let at = |v: u32| -> Option<(Vec3, Vec3, f32)> {
            let vertex = part.vertices.get(v as usize)?;
            let j = part.joints.get(v as usize)?;
            let w = part.weights.get(v as usize)?;
            let d = fit.offsets.get(pi)?.get(v as usize)?;
            let host = to_host_space(vertex, j, w, rebind);
            let mv = part
                .morph
                .get(v as usize)
                .into_iter()
                .flatten()
                .map(|e| Vec3::from_array(e.position).length())
                .fold(0.0f32, f32::max);
            Some((
                Vec3::from_array(host.position) + Vec3::from_array(*d),
                Vec3::from_array(host.normal),
                mv,
            ))
        };
        for t in part.indices.as_chunks::<3>().0 {
            if let (Some((a, na, ma)), Some((b, nb, mb)), Some((c, nc, mc))) =
                (at(t[0]), at(t[1]), at(t[2]))
            {
                fit.skin.push([a, b, c]);
                fit.skin_normals.push([na, nb, nc]);
                fit.skin_move.push([ma, mb, mc]);
            }
        }
    }
    fit.grid = TriGrid::new(&fit.skin);
    fit
}

/// The head at rest against the shipped face (ours, facelock63): [`rest_offsets`], the rims of
/// its openings and its reshaped face skin.
#[derive(Default)]
struct RestFit {
    /// Per part, per vertex, the offset onto the shipped face's shape.
    offsets: Vec<Vec<[f32; 3]>>,
    /// The face skin's border vertices round the eyes and the mouth (host bind space).
    rims: Vec<Vec3>,
    /// Every border vertex of the on-face skin parts (host bind space; facepolish79:
    /// the rider pass does not hide a triangle within `RIM_KEEP` of one, or the
    /// seam's border loses the host surface under it).
    borders: Vec<Vec3>,
    /// The border vertices that are not an opening's rim (host bind space;
    /// avatarface80): the outer border and the joins between the head's parts. A
    /// strand in front of still skin stays drawn even within `RIM_SNAP` of a lid or
    /// lip rim, but not within `RIM_SNAP` of one of these: showing it there makes
    /// the neighbouring border vertex a seam-rim vertex whose skinning diverges
    /// from the shown triangle's by more than the seam bound (4.97 mm measured at
    /// the back of the bald hero's head, where such a strand is hair over the
    /// outer border, not a brow strand over the forehead).
    outer_borders: Vec<Vec3>,
    /// The face skin's triangles at rest, reshaped.
    skin: Vec<[Vec3; 3]>,
    /// Their vertex normals (host bind space), parallel to `skin`.
    skin_normals: Vec<[Vec3; 3]>,
    /// Per corner of `skin`, how far that vertex moves under any morph shape, metres
    /// (facepolish79): the chin moves centimetres with the jaw, the forehead stands still.
    skin_move: Vec<[f32; 3]>,
    /// `skin` gridded (facepolish79): the exact nearest skin point per query.
    grid: TriGrid,
    /// Per part, whether it lies on the shipped face (and took its shape).
    on_face: Vec<bool>,
    /// Per part, per vertex, how much of the way onto the shipped face the vertex went (0 on
    /// an opening's rim and off the face, 1 from `RIM_SNAP` off the rims; heroface81: the
    /// share of the shipped paint the repaint gives it).
    snap: Vec<Vec<f32>>,
}

/// A replaced shipped triangle this far off the reshaped face skin is not under the head
/// (metres; ours, facelock63). The reshaped skin lies on the shipped surface to float noise; the
/// hair hung over the face is millimetres to centimetres in front of it.
pub const NOT_UNDER: f32 = 0.001;
/// A replaced triangle in front of the reshaped skin by more than [`NOT_UNDER`] stays
/// drawn even inside the rim band when the skin under it stands still (metres of morph
/// travel; ours, facepolish79): hair strands over the forehead and brows are in front of
/// near-static skin (measured 1-9 mm of morph travel at the brow strands of the default
/// avatar), while the shipped paint at the mouth and chin lies over skin that moves
/// centimetres with the jaw (20-47 mm measured) - that paint must go, or it floats when
/// the jaw opens. Paint inside the eye and mouth openings lies behind the modelled
/// lids and lips (signed height negative), so it never passes this test.
pub const FRONT_STATIC_MOVE: f32 = 0.01;
/// A replaced triangle kept drawn that lies on the reshaped skin at rest (within this
/// distance of it, either side) over skin moving more than [`RIDER_MOVE`] is hidden
/// instead (ours, facepolish79): left drawn it rides nothing - the host mesh does not
/// follow the head's morphs - and the open jaw uncovers it as dark shards at the chin
/// (Rohen). Triangles never on the hide list are not touched, so the jawline and neck
/// the insert does not cover stay drawn.
pub const RIDER_DIST: f32 = 0.003;
pub const RIDER_MOVE: f32 = 0.003;
/// ... but only up to this far in front of the skin, unless the skin moves jaw-scale
/// amounts ([`FRONT_STATIC_MOVE`]'s complement): a strand lying 1-2 mm in front of brow
/// skin that moves a few millimetres with the brows stays drawn (it is visible hair over
/// the brow, and the brow moving under it is the hair's own slack), while a chin triangle
/// in front of skin that drops centimetres with the jaw is left behind as shards.
pub const RIDER_FRONT: f32 = 0.0005;
/// A kept triangle this close to the reshaped skin is the surface the skin already shows (metres;
/// ours, lane face166): the snapped skin lies on the shipped face to float noise.
pub const FLUSH: f32 = 0.0003;
/// A corner of the shipped face this far out of the reshaped skin is a ridge the skin is to
/// reach (metres; ours, lane face166): well under what shows, over the skin's chord error on
/// the smooth face.
pub const RIDGE_MIN: f32 = 0.0004;
/// The shipped face stands out of the reshaped skin by at most this (metres; ours, lane face166):
/// the snapped skin's 2-3 mm triangles cut a ridge of the shipped face short.
pub const RIDGE_MAX: f32 = 0.006;
/// The mouth's lining takes the skin's way whole this close to the skin, and not at all from
/// [`LINING_FAR`] on (metres; ours, lane face166): the lining runs 3-8 mm behind the cheeks, the
/// tongue and the teeth's roots 15 mm and more.
pub const LINING_NEAR: f32 = 0.010;
pub const LINING_FAR: f32 = 0.025;
/// How much further than the nearest skin vertex the skin still counts for a lining vertex
/// (metres; ours, lane face166): one lining triangle.
pub const LINING_BESIDE: f32 = 0.005;

impl RestFit {
    /// Whether part `pi` lies on the shipped face and took its shape.
    fn on_face(&self, pi: usize) -> bool {
        self.on_face.get(pi).copied().unwrap_or(false)
    }

    /// At `centre`: its distance to the reshaped skin, its signed height over it (positive
    /// in front, along the skin's normal there), how far the skin there moves under any
    /// shape, and the nearest skin point itself (facepolish79). `None` without reshaped skin.
    fn skin_at(&self, centre: Vec3) -> Option<(f32, f32, f32, Vec3)> {
        let (idx, q, w) = self.grid.nearest(centre)?;
        let d = (centre - q).length();
        let normals = self.skin_normals.get(idx).copied().unwrap_or([Vec3::Y; 3]);
        let n = (normals[0].scale(w[0]) + normals[1].scale(w[1]) + normals[2].scale(w[2]))
            .normalize_or(Vec3::Y);
        let signed = (centre - q).dot(n);
        let moves = self.skin_move.get(idx).copied().unwrap_or([0.0; 3]);
        let mv = moves[0] * w[0] + moves[1] * w[1] + moves[2] * w[2];
        Some((d, signed, mv, q))
    }

    /// The reshaped skin's normal at its point nearest `centre` (heroface81).
    fn skin_normal(&self, centre: Vec3) -> Option<Vec3> {
        let (idx, _, w) = self.grid.nearest(centre)?;
        let normals = self.skin_normals.get(idx)?;
        Some(
            (normals[0].scale(w[0]) + normals[1].scale(w[1]) + normals[2].scale(w[2]))
                .normalize_or(Vec3::Y),
        )
    }

    /// Whether the replaced shipped triangle `t` stays drawn: it lies more than [`NOT_UNDER`] off
    /// the reshaped face skin, and wholly at least [`RIM_SNAP`] from the rims (where the skin has
    /// the shipped face's shape; at the eyes and the mouth the modelled lids and lips stand off
    /// the shipped paint, and the paint must go), or in front of still skin (below). No
    /// reshaped skin: nothing stays.
    ///
    /// Facepolish79: a triangle in front of the skin by more than [`NOT_UNDER`] over skin
    /// that stands still ([`FRONT_STATIC_MOVE`]) stays drawn even inside the rim band -
    /// hair strands over the forehead and brows were hidden there, and the modelled skin
    /// showed through the torn hairline.
    ///
    /// Heroface81: the clause is for a layer - a strand over the face - so it needs the shipped
    /// face itself behind the triangle (`behind(from, to)`: another replaced triangle met on
    /// the way from the triangle to the skin under it). A triangle with nothing shipped behind
    /// it *is* the shipped face, standing off a modelled opening's recess (the default
    /// avatars' inner eye corners, where the modelled socket lies 2-6 mm behind the painted
    /// one): drawn, it showed its painted eye corner - iris, white and lash fragments - beside
    /// the modelled eye.
    fn leaves_shown(&self, t: &[Vertex; 3], behind: &dyn Fn(Vec3, Vec3) -> bool) -> bool {
        if self.skin.is_empty() {
            return false;
        }
        let [a, b, c] = t.map(|v| Vec3::from_array(v.position));
        let centre = (a + b + c).scale(1.0 / 3.0);
        let Some((d, signed, mv, q)) = self.skin_at(centre) else {
            return false;
        };
        // Border-aware (avatarface80): the second fit snaps interior vertices only
        // to triangles that stay hidden and border vertices to their previous
        // targets, so showing a strand cannot move the seam's rim band by fit. What
        // remains is membership: a strand shown within `RIM_SNAP` of an *outer*
        // border vertex makes that vertex a seam-rim vertex (within 5 mm of visible
        // host at rest) whose skinning diverges from the strand's by more than the
        // seam bound - so outer-border nearness still gates the clause, while a lid
        // or lip rim (an opening's border, far from the seam) does not: brow strands
        // within `RIM_SNAP` of the lid border stay drawn, as they must.
        let outer_d = self
            .outer_borders
            .iter()
            .map(|bv| (*bv - closest_point(*bv, a, b, c).0).length())
            .fold(f32::INFINITY, f32::min);
        if signed > NOT_UNDER {
            // Straight behind it along the skin's normal, down past the skin's height.
            let n = self
                .skin_normal(centre)
                .unwrap_or_else(|| (centre - q).normalize_or(Vec3::Y));
            let over_face = behind(centre, centre - n.scale(signed + BEHIND_SLACK));
            if over_face && mv <= FRONT_STATIC_MOVE && outer_d > RIM_SNAP {
                return true;
            }
            // Lane face166: straight in front of the skin with no shipped face behind it, it is
            // the shipped face - a brow's ridge, a cheekbone's edge the snapped skin cuts
            // short by a millimetre or two - and no hair. Beside the skin's edge it stays.
            let beside = (centre - q - n.scale(signed)).length();
            if !over_face && signed <= RIDGE_MAX && beside < 0.5 * signed && outer_d > RIM_KEEP {
                return false;
            }
        }
        self.leaves_shown_classic(t, d)
    }

    /// [`Self::leaves_shown`]'s classic rule alone (facelock63): more than [`NOT_UNDER`] off
    /// the reshaped skin and wholly at least [`RIM_SNAP`] from the rims.
    fn leaves_shown_classic(&self, t: &[Vertex; 3], d: f32) -> bool {
        if d <= NOT_UNDER {
            return false;
        }
        let [a, b, c] = t.map(|v| Vec3::from_array(v.position));
        let centre = (a + b + c).scale(1.0 / 3.0);
        let near_rim = [a, b, c, centre]
            .iter()
            .any(|p| self.rims.iter().any(|r| (*r - *p).length() < RIM_SNAP));
        !near_rim
    }

    /// Whether the face skin nearest any corner of `t` moves with the shapes ([`RIDER_MOVE`]).
    fn moves(&self, t: &[Vec3; 3]) -> bool {
        t.iter().any(|p| {
            self.skin_at(*p)
                .is_some_and(|(_, _, mv, _)| mv > RIDER_MOVE)
        })
    }

    /// Whether the replaced shipped triangle `t`, though kept drawn, lies on the reshaped
    /// skin at rest over skin that moves (facepolish79): drawn, it would be left behind
    /// when the jaw opens - the dark shards at Rohen's chin. Hiding it changes nothing at
    /// rest (the skin covers it there, or the bake's paint stands in for it).
    fn rides_moving_skin(&self, t: &[Vertex; 3]) -> bool {
        if self.skin.is_empty() {
            return false;
        }
        let [a, b, c] = t.map(|v| Vec3::from_array(v.position));
        let centre = (a + b + c).scale(1.0 / 3.0);
        self.skin_at(centre).is_some_and(|(d, signed, mv, _)| {
            // Lane face166: flush on the skin it is the same surface twice, in the same paint
            // ([`repaint_from_shipped`]); drawn, it stays behind when the skin moves at all.
            d <= FLUSH
                || (d <= RIDER_DIST
                    && mv > RIDER_MOVE
                    && (signed <= RIDER_FRONT || mv > FRONT_STATIC_MOVE))
        })
    }
}

/// [`rest_fit`]'s offsets (FACE-02-45); `rims` gets the openings' rims and `on_face` which parts
/// lie on the shipped face.
#[allow(clippy::too_many_arguments)]
fn rest_offsets(
    head: &HeadInput,
    rebind: Option<&[Mat4]>,
    shipped: &[[Vertex; 3]],
    shipped_border: &[[Vertex; 3]],
    rims: &mut Vec<Vec3>,
    borders: &mut Vec<Vec3>,
    outer_borders: &mut Vec<Vec3>,
    on_face: &mut Vec<bool>,
    snap: &mut Vec<Vec<f32>>,
) -> Vec<Vec<[f32; 3]>> {
    let host_positions: Vec<Vec<Vec3>> = head
        .parts
        .iter()
        .map(|p| {
            p.vertices
                .iter()
                .zip(&p.joints)
                .zip(&p.weights)
                .map(|((v, j), w)| Vec3::from_array(to_host_space(v, j, w, rebind).position))
                .collect()
        })
        .collect();
    let mut offsets: Vec<Vec<[f32; 3]>> = host_positions
        .iter()
        .map(|ps| vec![[0.0; 3]; ps.len()])
        .collect();
    *snap = host_positions
        .iter()
        .map(|ps| vec![0.0; ps.len()])
        .collect();
    if shipped.is_empty() && shipped_border.is_empty() {
        return offsets;
    }
    // Facepolish79: the shipped face gridded once; each vertex's nearest point is the
    // scan's (first minimum on ties). Avatarface80: two grids - the interior fit
    // targets (`shipped`, the triangles that stay hidden) and the border fit targets
    // (`shipped_border`, the whole replaced set). A part's on-face verdict and its
    // border vertices read the border set (the first fit's targets), so the seam
    // band is exactly as fitted before; interior vertices read the interior set.
    let normals: Vec<Vec<Vec3>> = head
        .parts
        .iter()
        .map(|p| {
            p.vertices
                .iter()
                .zip(&p.joints)
                .zip(&p.weights)
                .map(|((v, j), w)| {
                    Vec3::from_array(to_host_space(v, j, w, rebind).normal).normalize_or(Vec3::Y)
                })
                .collect()
        })
        .collect();
    let shipped_grid = TriGrid::from_vertices(shipped);
    let border_grid = if shipped_border.is_empty() {
        TriGrid::from_vertices(shipped)
    } else {
        TriGrid::from_vertices(shipped_border)
    };
    let way_on = |grid: &TriGrid, ps: &[Vec3]| -> Vec<Vec3> {
        ps.iter()
            .map(|p| grid.nearest(*p).map_or(Vec3::ZERO, |(_, q, _)| q - *p))
            .collect()
    };
    // Which skin parts lie on the face, and each vertex's way onto it (border set,
    // interior set).
    let mut moves: Vec<Option<(Vec<Vec3>, Vec<Vec3>)>> = vec![None; head.parts.len()];
    for (pi, part) in head.parts.iter().enumerate() {
        if part.kind != HeadPartKind::Skin {
            continue;
        }
        let Some(ps) = host_positions.get(pi) else {
            continue;
        };
        let way = way_on(&border_grid, ps);
        let mut lengths: Vec<f32> = way.iter().map(|d| d.length()).collect();
        lengths.sort_by(f32::total_cmp);
        let median = lengths
            .get(lengths.len() / 2)
            .copied()
            .unwrap_or(f32::INFINITY);
        if median <= ON_FACE_MEDIAN {
            let inner = if shipped.is_empty() {
                vec![Vec3::ZERO; ps.len()]
            } else {
                way_on(&shipped_grid, ps)
            };
            if let Some(slot) = moves.get_mut(pi) {
                *slot = Some((way, inner));
            }
        }
    }
    *on_face = moves.iter().map(Option::is_some).collect();
    // The other parts' vertices, and the face skin's border vertices next to them: the rims.
    let features: Vec<Vec3> = host_positions
        .iter()
        .zip(&moves)
        .filter(|(_, m)| m.is_none())
        .flat_map(|(ps, _)| ps.iter().copied())
        .collect();
    let feature_grid = PointGrid::new(&features, RIM_NEAR);
    let mut border_sets: Vec<std::collections::HashSet<u32>> =
        vec![std::collections::HashSet::new(); head.parts.len()];
    for (pi, part) in head.parts.iter().enumerate() {
        if moves.get(pi).is_none_or(Option::is_none) {
            continue;
        }
        let Some(ps) = host_positions.get(pi) else {
            continue;
        };
        for v in border_vertices(&part.indices) {
            let Some(p) = ps.get(v as usize) else {
                continue;
            };
            borders.push(*p);
            if let Some(set) = border_sets.get_mut(pi) {
                set.insert(v);
            }
            if feature_grid.any_within(*p, RIM_NEAR) {
                rims.push(*p);
            }
        }
    }
    // Avatarface80: the outer border for the clause gate - border vertices away from
    // the true openings (eyes, teeth, mouth interior). The socket shells are skin
    // parts off the face and sit in `features` above, which would misclassify the
    // joins near them as opening rims; the seam's rim is the head's outer perimeter.
    {
        let open_feats: Vec<Vec3> = host_positions
            .iter()
            .zip(&head.parts)
            .filter(|(_, p)| {
                matches!(
                    p.kind,
                    HeadPartKind::Eye | HeadPartKind::Teeth | HeadPartKind::Mouth
                )
            })
            .flat_map(|(ps, _)| ps.iter().copied())
            .collect();
        let open_grid = PointGrid::new(&open_feats, RIM_NEAR);
        outer_borders.extend(
            borders
                .iter()
                .filter(|p| !open_grid.any_within(**p, RIM_NEAR))
                .copied(),
        );
    }
    let rim_grid = PointGrid::new(rims, RIM_SNAP);
    for (pi, ways) in moves.iter().enumerate() {
        let (Some((way_all, way_in)), Some(ps), Some(out)) =
            (ways, host_positions.get(pi), offsets.get_mut(pi))
        else {
            continue;
        };
        let border_set = border_sets.get(pi);
        let mut snap_part = snap.get_mut(pi);
        for (vi, ((o, d_all), (d_in, p))) in out
            .iter_mut()
            .zip(way_all)
            .zip(way_in.iter().zip(ps))
            .enumerate()
        {
            let on_border = border_set.is_some_and(|s| s.contains(&(vi as u32)));
            let d = if on_border { *d_all } else { *d_in };
            let to_rim = rim_grid.nearest_dist(*p);
            let t = ((to_rim - RIM_KEEP) / (RIM_SNAP - RIM_KEEP)).clamp(0.0, 1.0);
            let share = t * t * (3.0 - 2.0 * t);
            *o = d.scale(share).to_array();
            if let Some(slot) = snap_part.as_mut().and_then(|s| s.get_mut(vi)) {
                *slot = share;
            }
        }
        if std::env::var_os("OPENFORCE_FACE_DEBUG").is_some() {
            eprintln!(
                "face head {}: part {pi} ({} vertices) takes the shipped face's rest shape; {} rim vertices",
                head.host,
                ps.len(),
                rims.len()
            );
        }
    }
    eyeballs_stay_covered(head, &host_positions, &mut offsets);
    ridges_are_reached(head, &host_positions, shipped, snap, &mut offsets);
    lining_follows(head, &host_positions, &normals, &moves, &mut offsets);
    offsets
}

/// The skin reaches the shipped face's ridges (ours, lane face166). Each vertex goes onto the
/// nearest point of the shipped face, which never is a sharp corner of it: the nose's tip and
/// bridge, the brows' ridge stood out of the skin by a millimetre or two. Of the corners that
/// stand out by more than [`RIDGE_MIN`] each skin vertex takes the highest one that has it as
/// its nearest, whole; the others stay on the shipped face as they are.
fn ridges_are_reached(
    head: &HeadInput,
    at: &[Vec<Vec3>],
    shipped: &[[Vertex; 3]],
    snap: &[Vec<f32>],
    offsets: &mut [Vec<[f32; 3]>],
) {
    let key = |p: Vec3| p.to_array().map(f32::to_bits);
    // The snapped skin, and per triangle its corners' places before the snap (the copies of a
    // vertex at a texture seam share it, and move together).
    let (mut skin, mut from) = (Vec::new(), Vec::new());
    // The places that may move: wholly snapped, as their neighbours are, and on no border.
    let mut free = std::collections::HashSet::new();
    let mut held = std::collections::HashSet::new();
    for (((part, ps), ss), os) in head.parts.iter().zip(at).zip(snap).zip(offsets.iter()) {
        if part.kind != HeadPartKind::Skin || !ss.iter().any(|s| *s > 0.0) {
            continue;
        }
        for (p, s) in ps.iter().zip(ss) {
            if *s >= 1.0 {
                free.insert(key(*p));
            }
        }
        // Skin next to an opening's blended band stands still too: a corner taken there and not
        // next to it is a notch (`figure_boss_rohen`'s mouth corner).
        for t in part.indices.as_chunks::<3>().0 {
            let blended = |i: &u32| ss.get(*i as usize).is_some_and(|s| *s < 1.0);
            if t.iter().any(blended) {
                held.extend(
                    t.iter()
                        .filter_map(|i| ps.get(*i as usize))
                        .map(|p| key(*p)),
                );
            }
        }
        for v in border_vertices(&part.indices) {
            if let Some(p) = ps.get(v as usize) {
                held.insert(key(*p));
            }
        }
        for t in part.indices.as_chunks::<3>().0 {
            let [a, b, c] = t.map(|i| {
                let (p, o) = (ps.get(i as usize)?, os.get(i as usize)?);
                Some((*p, *p + Vec3::from_array(*o)))
            });
            if let (Some(a), Some(b), Some(c)) = (a, b, c) {
                skin.push([a.1, b.1, c.1]);
                from.push([a.0, b.0, c.0]);
            }
        }
    }
    if skin.is_empty() {
        return;
    }
    let grid = TriGrid::new(&skin);
    let mut seen = std::collections::HashSet::new();
    // Per place, the highest corner over it.
    let mut taken = std::collections::HashMap::<[u32; 3], (f32, Vec3)>::new();
    for v in shipped.iter().flatten() {
        let corner = Vec3::from_array(v.position);
        if !seen.insert(key(corner)) {
            continue;
        }
        let Some((i, q, _)) = grid.nearest(corner) else {
            continue;
        };
        let height = (corner - q).dot(Vec3::from_array(v.normal));
        if !(RIDGE_MIN..=RIDGE_MAX).contains(&height) {
            continue;
        }
        let (Some(tri), Some(before)) = (skin.get(i), from.get(i)) else {
            continue;
        };
        let nearest = tri.iter().zip(before).min_by(|a, b| {
            (*a.0 - corner)
                .length()
                .total_cmp(&(*b.0 - corner).length())
        });
        let Some((at, place)) = nearest else {
            continue;
        };
        let place = key(*place);
        if (*at - corner).length() > RIDGE_MAX || !free.contains(&place) || held.contains(&place) {
            continue;
        }
        let slot = taken.entry(place).or_insert((height, corner));
        if height > slot.0 {
            *slot = (height, corner);
        }
    }
    for ((part, ps), os) in head.parts.iter().zip(at).zip(offsets.iter_mut()) {
        if part.kind != HeadPartKind::Skin {
            continue;
        }
        for (p, o) in ps.iter().zip(os.iter_mut()) {
            if let Some((_, corner)) = taken.get(&key(*p)) {
                *o = (*corner - *p).to_array();
            }
        }
    }
}

/// The skin over an eyeball stays over it (ours, lane face166). The modelled eyeball is a whole
/// ball in its socket; where the shipped face is flatter than it - under the brow, beside the
/// outer corner - the way onto the shipped face took the lid's skin back through the ball, and
/// a piece of iris or white showed on the brow or the cheek beside the eye. A skin vertex that
/// was in front of the ball keeps [`EYE_COVER`] of its height over it, or its own height where
/// that was less.
fn eyeballs_stay_covered(head: &HeadInput, at: &[Vec<Vec3>], offsets: &mut [Vec<[f32; 3]>]) {
    for (ball, points) in head.parts.iter().zip(at) {
        if ball.kind != HeadPartKind::Eye || points.is_empty() {
            continue;
        }
        let centre = points
            .iter()
            .fold(Vec3::ZERO, |a, b| a + *b)
            .scale(1.0 / points.len() as f32);
        let tris: Vec<[Vec3; 3]> = ball
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .filter_map(|t| {
                let [a, b, c] = t.map(|i| points.get(i as usize).copied());
                Some([a?, b?, c?])
            })
            .collect();
        let grid = TriGrid::new(&tris);
        let reach = points
            .iter()
            .map(|p| (*p - centre).length())
            .fold(0.0f32, f32::max)
            + 2.0 * EYE_COVER;
        // A point's height over the ball, along the way out from its middle.
        let height = |p: Vec3| -> Option<(f32, Vec3)> {
            let out = (p - centre).normalize_or(Vec3::ZERO);
            let (_, q, _) = grid.nearest(p)?;
            Some(((p - centre).length() - (q - centre).length(), out))
        };
        for ((part, ps), os) in head.parts.iter().zip(at).zip(offsets.iter_mut()) {
            if part.kind != HeadPartKind::Skin {
                continue;
            }
            for (p, o) in ps.iter().zip(os.iter_mut()) {
                let q = *p + Vec3::from_array(*o);
                if *o == [0.0; 3] || (q - centre).length() > reach {
                    continue;
                }
                let (Some((before, _)), Some((now, out))) = (height(*p), height(q)) else {
                    continue;
                };
                let keep = before.min(EYE_COVER);
                if keep > 0.0 && now < keep {
                    *o = (q + out.scale(keep - now) - *p).to_array();
                }
            }
        }
    }
}

/// How far over an eyeball the skin stays (metres; ours, lane face166): the chord error of the
/// skin's 2-3 mm triangles over a ball of 12 mm radius is under 0.1 mm, the snapped neighbours'
/// up to 1 mm.
pub const EYE_COVER: f32 = 0.0012;

/// The share of the teeth's front that shows between the resting lips from which they count as
/// bared, and from which wholly (ours, lane face166): over the speaking heads closed lips leave
/// at most 0.005, the orcs' snarls 0.018, 0.068 and 0.33.
pub const TEETH_BARED: (f32, f32) = (0.008, 0.05);

/// Whether the head bares its teeth at rest, 0 to 1 (ours, lane face166). The teeth and the
/// mouth lie in shadow with the jaw shut ([`crate::face_morph::INTERIOR_SHUT`]), which is right
/// behind closed lips; an orc's snarl and a dwarf's gritted teeth are painted bright on the
/// shipped face and show at rest. Seen from the front on a raster over the teeth: the share of
/// their cells no skin lies before.
fn teeth_bared(head: &HeadInput, rebind: Option<&[Mat4]>, rest: &RestFit) -> f32 {
    const CELLS: (usize, usize) = (192, 64);
    let Some(nose) = Nose::of(head, rebind) else {
        return 0.0;
    };
    let ahead = nose.across.cross(nose.down);
    let mut corners: Vec<(bool, Vec<Vec3>, &[u32])> = Vec::new();
    let mut facing = Vec3::ZERO;
    for (pi, part) in head.parts.iter().enumerate() {
        let teeth = part.kind == HeadPartKind::Teeth;
        if !teeth && part.kind != HeadPartKind::Skin {
            continue;
        }
        let offsets = rest.offsets.get(pi);
        let at = part
            .vertices
            .iter()
            .zip(&part.joints)
            .zip(&part.weights)
            .enumerate()
            .map(|(vi, ((v, j), w))| {
                let h = to_host_space(v, j, w, rebind);
                if !teeth {
                    facing = facing + Vec3::from_array(h.normal);
                }
                let o = offsets.and_then(|o| o.get(vi)).copied().unwrap_or([0.0; 3]);
                let d = Vec3::from_array(h.position) + Vec3::from_array(o) - nose.root;
                Vec3::new(d.dot(nose.across), d.dot(nose.down), d.dot(ahead))
            })
            .collect();
        corners.push((teeth, at, &part.indices));
    }
    // The skin faces ahead on the whole, whichever eye came first.
    let way = if facing.dot(ahead) < 0.0 { -1.0 } else { 1.0 };
    let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
    for (_, at, _) in corners.iter().filter(|c| c.0) {
        for p in at {
            lo = [lo[0].min(p.x), lo[1].min(p.y)];
            hi = [hi[0].max(p.x), hi[1].max(p.y)];
        }
    }
    let size = [hi[0] - lo[0], hi[1] - lo[1]];
    if size.iter().any(|s| *s <= 1e-5) {
        return 0.0;
    }
    // Per cell: how far ahead the front tooth lies there, and the front skin.
    let mut cells = vec![[f32::MIN; 2]; CELLS.0 * CELLS.1];
    let step = [size[0] / CELLS.0 as f32, size[1] / CELLS.1 as f32];
    for (teeth, at, indices) in &corners {
        for t in indices.as_chunks::<3>().0 {
            let [Some(a), Some(b), Some(c)] = t.map(|i| at.get(i as usize).copied()) else {
                continue;
            };
            let area = (b.x - a.x) * (c.y - a.y) - (c.x - a.x) * (b.y - a.y);
            if area.abs() < 1e-14 {
                continue;
            }
            let xs = [a.x, b.x, c.x].map(|v| ((v - lo[0]) / step[0]).clamp(0.0, CELLS.0 as f32));
            let ys = [a.y, b.y, c.y].map(|v| ((v - lo[1]) / step[1]).clamp(0.0, CELLS.1 as f32));
            let span = |v: [f32; 3]| {
                (
                    v.iter().copied().fold(f32::MAX, f32::min).floor() as usize,
                    v.iter().copied().fold(0.0f32, f32::max).ceil() as usize,
                )
            };
            let ((x0, x1), (y0, y1)) = (span(xs), span(ys));
            for y in y0..y1 {
                for x in x0..x1 {
                    let px = lo[0] + (x as f32 + 0.5) * step[0];
                    let py = lo[1] + (y as f32 + 0.5) * step[1];
                    let u = ((b.x - px) * (c.y - py) - (c.x - px) * (b.y - py)) / area;
                    let v = ((c.x - px) * (a.y - py) - (a.x - px) * (c.y - py)) / area;
                    let w = 1.0 - u - v;
                    if u < 0.0 || v < 0.0 || w < 0.0 {
                        continue;
                    }
                    let z = way * (u * a.z + v * b.z + w * c.z);
                    if let Some(cell) = cells
                        .get_mut(y * CELLS.0 + x)
                        .and_then(|c| c.get_mut(usize::from(!*teeth)))
                    {
                        *cell = cell.max(z);
                    }
                }
            }
        }
    }
    let teeth = cells.iter().filter(|c| c[0] > f32::MIN).count();
    let shown = cells.iter().filter(|c| c[0] > c[1]).count();
    let share = shown as f32 / teeth.max(1) as f32;
    if std::env::var_os("OPENFORCE_FACE_DEBUG").is_some() {
        eprintln!("face head {}: teeth shown at rest {share:.4}", head.host);
    }
    smoothstep(TEETH_BARED.0, TEETH_BARED.1, share)
}

/// The mouth's lining goes back with the skin in front of it (ours, lane face166). The fit places
/// the lining behind the *modelled* skin; where the shipped face lies behind that skin (hollow
/// cheeks beside the nose), [`rest_offsets`] takes the skin back onto it, and the lining came
/// through beside the mouth as the jaw opened. A lining vertex goes in as far as the skin beside
/// it did, straight against the skin's normal there, fading from [`LINING_NEAR`] to
/// [`LINING_FAR`]; on the lips the skin does not move, so the lining stays joined to them.
fn lining_follows(
    head: &HeadInput,
    at: &[Vec<Vec3>],
    normals: &[Vec<Vec3>],
    moves: &[Option<(Vec<Vec3>, Vec<Vec3>)>],
    offsets: &mut [Vec<[f32; 3]>],
) {
    // The snapped skin's vertices with their normals, and the way each went.
    let (skin, ways): (Vec<(Vec3, Vec3)>, Vec<Vec3>) = at
        .iter()
        .zip(normals)
        .zip(moves)
        .zip(offsets.iter())
        .filter(|((_, m), _)| m.is_some())
        .flat_map(|(((ps, ns), _), o)| {
            ps.iter()
                .copied()
                .zip(ns.iter().copied())
                .zip(o.iter().map(|d| Vec3::from_array(*d)))
        })
        .unzip();
    if skin.is_empty() {
        return;
    }
    for ((part, ps), out) in head.parts.iter().zip(at).zip(offsets.iter_mut()) {
        if part.kind != HeadPartKind::Mouth {
            continue;
        }
        for (p, o) in ps.iter().zip(out.iter_mut()) {
            let near = skin
                .iter()
                .map(|(q, _)| (*p - *q).length())
                .fold(f32::INFINITY, f32::min);
            if near >= LINING_FAR {
                continue;
            }
            let beside = || {
                skin.iter()
                    .zip(&ways)
                    .filter(move |((q, _), _)| (*p - *q).length() <= near + LINING_BESIDE)
            };
            // Out of the head here: the skin's normal beside it.
            let out = beside()
                .fold(Vec3::ZERO, |s, ((_, n), _)| s + *n)
                .normalize_or(Vec3::ZERO);
            // The deepest way in beside it, not the nearest vertex's alone: the lining's
            // triangles are wider than the skin's. At the lips every way beside is 0. A
            // nostril's wall faces another way and does not count.
            let deepest = beside()
                .filter(|((_, n), _)| n.dot(out) > 0.5)
                .map(|(_, way)| -way.dot(out))
                .fold(0.0f32, f32::max);
            let share = 1.0 - smoothstep(LINING_NEAR, LINING_FAR, near);
            *o = out.scale(-deepest * share).to_array();
        }
    }
}

/// The vertices on a border of the triangle list `indices`: those of an edge only one triangle
/// uses, ascending.
fn border_vertices(indices: &[u32]) -> Vec<u32> {
    let mut edges: std::collections::BTreeMap<(u32, u32), u32> = std::collections::BTreeMap::new();
    for t in indices.as_chunks::<3>().0 {
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            *edges.entry((a.min(b), a.max(b))).or_insert(0) += 1;
        }
    }
    let mut out: Vec<u32> = edges
        .into_iter()
        .filter(|(_, n)| *n == 1)
        .flat_map(|((a, b), _)| [a, b])
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// How far past the skin under a replaced triangle the way from it is searched for shipped
/// surface behind it (metres; ours, heroface81): the skin lies on the shipped face to float
/// noise, a tucked vertex up to 2 mm off it.
pub const BEHIND_SLACK: f32 = 0.0025;

/// Whether the segment `from..to` meets one of `tris` (gridded in `grid`) past its first
/// 0.2 mm (ours, heroface81): the shipped surface behind a replaced triangle, on the way from
/// it to the skin under it ([`RestFit::leaves_shown`]).
fn shipped_between(tris: &[[Vertex; 3]], grid: &TriGrid, from: Vec3, to: Vec3) -> bool {
    let dir = to - from;
    let len = dir.length();
    if len <= 1e-6 {
        return false;
    }
    let lo = [from.x.min(to.x), from.y.min(to.y), from.z.min(to.z)];
    let hi = [from.x.max(to.x), from.y.max(to.y), from.z.max(to.z)];
    let start = 0.0002 / len;
    grid.candidates_box(lo, hi).into_iter().any(|i| {
        let Some(t) = tris.get(i as usize) else {
            return false;
        };
        let [a, b, c] = t.map(|v| Vec3::from_array(v.position));
        let (e1, e2) = (b - a, c - a);
        let p = dir.cross(e2);
        let det = e1.dot(p);
        if det.abs() < 1e-12 {
            return false;
        }
        let inv = 1.0 / det;
        let s = from - a;
        let u = s.dot(p) * inv;
        if !(0.0..=1.0).contains(&u) {
            return false;
        }
        let q = s.cross(e1);
        let v = dir.dot(q) * inv;
        if v < 0.0 || u + v > 1.0 {
            return false;
        }
        let t = e2.dot(q) * inv;
        t > start && t <= 1.0
    })
}

/// The point of triangle `abc` nearest `p` and its barycentric weights.
pub(crate) fn closest_point(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> (Vec3, [f32; 3]) {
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

/// A blended host face's look, which every head part takes over (FACE-02-23), and the host
/// face's lighting inputs, which every head part carries (FACE-02-37 / RENDER-01-23): diffuse
/// RGB scales the light and self-illumination is added apart from it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct HostLook {
    blend: Blend,
    depth_write: bool,
    alpha: f32,
    diffuse: [f32; 3],
    self_illum: [f32; 3],
    unlit: bool,
}

impl HostLook {
    /// The host face's look (FACE-02-23): the material of the host part's largest submesh. A
    /// ghost's is blended (the `.msb` render mode 1 with a material alpha of 0x77 where the living
    /// twin has mode 0 and 0xff), and its head parts must be too, or a solid face floats in a
    /// translucent figure. Its diffuse RGB and self-illumination are the host's, so a tinted
    /// ghost face is lit like the ghost body (RENDER-01-23).
    fn of_part(mesh: &Mesh, submeshes: &[usize], materials: &[Material]) -> Option<Self> {
        submeshes
            .iter()
            .filter_map(|s| mesh.submeshes.get(*s))
            .max_by_key(|s| s.index_count)
            .and_then(|s| materials.get(s.material))
            .map(HostLook::of)
    }

    /// The look of a host material.
    fn of(m: &Material) -> Self {
        Self {
            blend: m.blend,
            depth_write: m.depth_write,
            alpha: m.base_color[3],
            diffuse: [m.base_color[0], m.base_color[1], m.base_color[2]],
            self_illum: m.self_illum,
            unlit: m.unlit,
        }
    }

    /// Whether the host face material blends (a ghost); a solid host's mouth stays deep.
    fn blended(self) -> bool {
        self.blend != Blend::Opaque
    }

    /// The host's lighting inputs on every part; its blending and depth writing on a blended
    /// host, with the part's alpha scaled by the host's.
    fn apply(self, m: &mut Material) {
        for (c, host) in m.base_color[..3].iter_mut().zip(self.diffuse) {
            *c *= host;
        }
        m.self_illum = self.self_illum;
        m.unlit = self.unlit;
        if self.blend != Blend::Opaque {
            m.blend = self.blend;
            m.depth_write = self.depth_write;
            m.base_color[3] *= self.alpha;
        }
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
            cut: None,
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
            parents: vec![None, Some(0)],
            unmoved: None,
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

    /// A floor with a wall behind it: a triangle upright on the floor with its corners on both
    /// is a fin; one spanning the corner flatly, and one on the floor, are not.
    #[test]
    fn a_blade_between_chin_and_neck_is_a_fin_and_the_skin_is_not() {
        let v = |p: [f32; 3]| Vertex {
            position: p,
            normal: [0.0; 3],
            uv: [0.0; 2],
        };
        let shipped = [
            [[-0.05, 0.0, 0.0], [0.05, 0.0, 0.0], [0.0, 0.05, 0.0]],
            [[-0.05, 0.0, 0.0], [0.05, 0.0, 0.0], [0.0, 0.0, -0.05]],
        ]
        .map(|t| t.map(v));
        let grid = TriGrid::from_vertices(&shipped);
        let fin = |t: [[f32; 3]; 3]| is_fin(&t.map(v), &shipped, &grid);
        assert!(fin([[0.0, 0.03, 0.0], [0.0, 0.02, 0.0], [0.0, 0.0, -0.02]]));
        assert!(!fin([
            [-0.01, 0.01, 0.0],
            [0.01, 0.01, 0.0],
            [0.0, 0.0, -0.01]
        ]));
        assert!(!fin([
            [-0.01, 0.01, 0.0],
            [0.01, 0.01, 0.0],
            [0.0, 0.02, 0.0]
        ]));
        // A fan across an opening, longer than any seam: off the surface it goes, on it it stays.
        assert!(fin([
            [-0.04, 0.0, 0.0],
            [0.04, 0.0, 0.0],
            [0.0, 0.03, 0.03]
        ]));
        assert!(!fin([
            [-0.04, 0.0, 0.0],
            [0.04, 0.0, 0.0],
            [0.0, 0.03, 0.0]
        ]));
    }

    /// A shipped triangle the head covers leaves no gap; one of which a strip lies bare does, and
    /// so does one with cover only out of reach behind it.
    #[test]
    fn a_shipped_triangle_nothing_covers_leaves_a_gap() {
        let v = |p: [f32; 3]| Vertex {
            position: p,
            normal: [0.0, 0.0, 1.0],
            uv: [0.0; 2],
        };
        let shipped = [[0.0, 0.0, 0.0], [0.02, 0.0, 0.0], [0.0, 0.02, 0.0]].map(v);
        let cover = |x: f32, z: f32| vec![[[-0.1, -0.1, z], [x, -0.1, z], [x, 0.4, z]].map(v)];
        for (x, z, gap) in [
            (0.021, 0.001, false),
            (0.015, 0.001, true),
            (0.021, -0.01, true),
        ] {
            let covers = cover(x, z);
            let grid = TriGrid::from_vertices(&covers);
            assert_eq!(leaves_gap(&shipped, &covers, &grid), gap, "{x} {z}");
        }
    }

    /// Corners on two islands of the host's texture wear what lies between; the face's own do not.
    /// FACE-02-61: a shipped lid over the modelled eyeball goes, a strand hanging past it stays.
    #[test]
    fn the_shipped_lids_are_the_eyes_and_a_long_strand_is_not() {
        let ball = PointGrid::new(&[Vec3::new(0.0, 0.0, 0.0)], EYE_LIDS);
        let t = |x: f32, z: f32, size: f32| {
            [
                Vec3::new(x, 0.0, z),
                Vec3::new(x + size, 0.0, z),
                Vec3::new(x, 0.0, z + size),
            ]
        };
        assert!(
            is_of_the_eye(t(0.003, 0.0, 0.05), &ball),
            "touches the ball"
        );
        assert!(
            is_of_the_eye(t(0.006, 0.002, 0.003), &ball),
            "a lid beside it"
        );
        assert!(!is_of_the_eye(t(0.006, 0.002, 0.05), &ball), "runs past it");
        assert!(!is_of_the_eye(t(0.02, 0.0, 0.003), &ball), "the temple");
    }

    #[test]
    fn a_triangle_across_a_texture_seam_is_off_its_paint() {
        let v = |p: [f32; 3], uv: [f32; 2]| Vertex {
            position: p,
            normal: [0.0, 0.0, 1.0],
            uv,
        };
        let shipped = [[
            v([0.0, 0.0, 0.0], [0.1, 0.1]),
            v([0.03, 0.0, 0.0], [0.16, 0.1]),
            v([0.0, 0.03, 0.0], [0.1, 0.16]),
        ]];
        let grid = TriGrid::from_vertices(&shipped);
        let mut t = [
            v([0.001, 0.001, 0.0], [0.102, 0.102]),
            v([0.01, 0.001, 0.0], [0.12, 0.102]),
            v([0.001, 0.01, 0.0], [0.102, 0.12]),
        ];
        assert!(!off_paint(&t, &shipped, &grid));
        t[2].uv = [0.8, 0.7];
        assert!(off_paint(&t, &shipped, &grid));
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

    /// FACE-02-23 / RENDER-01-23: a ghost's head parts are blended as its face is and carry its
    /// diffuse and self-illumination; a living host's stay opaque and still pass on its lighting
    /// inputs.
    #[test]
    fn a_ghost_head_takes_the_hosts_blending_and_opacity() {
        let tint = [0.25, 0.5, 0.75];
        let glow = [0.1, 0.2, 0.3];
        for (blend, alpha) in [(Blend::Additive, 0x77 as f32 / 255.0), (Blend::Opaque, 1.0)] {
            let (mut mesh, skin) = host_mesh();
            let mut host = Material::flat(None, [tint[0], tint[1], tint[2], alpha]);
            host.blend = blend;
            host.depth_write = blend == Blend::Opaque;
            host.self_illum = glow;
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
                assert_eq!(&m.base_color[..3], &tint, "{kind:?}");
                assert_eq!(m.self_illum, glow, "{kind:?}");
                assert!(!m.unlit, "{kind:?}");
            }
        }
    }

    /// facelock63: the cornea is not drawn (its lit white over the iris turned brown eyes
    /// blue-grey). Replaces `the_cornea_is_found_by_its_material_and_nothing_else`, retired with
    /// its premise: it asserted that an appended cornea's material is told apart, and no cornea is
    /// appended any more (FACE-02-45).
    #[test]
    fn the_cornea_is_left_out_and_nothing_else() {
        let (mut mesh, skin) = host_mesh();
        let mut i = input();
        let mut cornea = i.parts[1].clone();
        cornea.kind = HeadPartKind::Cornea;
        i.parts.push(cornea);
        let (mut mats, mut tex, mut files) =
            (vec![Material::flat(None, [1.0; 4])], Vec::new(), Vec::new());
        let vertices_before = mesh.vertices.len();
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
        let kinds: Vec<HeadPartKind> = a.head.part_materials.iter().map(|(_, k)| *k).collect();
        assert_eq!(kinds, vec![HeadPartKind::Skin, HeadPartKind::Teeth]);
        assert!(a
            .head
            .part_materials
            .iter()
            .all(|(m, _)| !a.head.is_cornea(*m)));
        let drawn: usize = i
            .parts
            .iter()
            .filter(|p| p.kind.drawn())
            .map(|p| p.vertices.len())
            .sum();
        assert_eq!(
            a.head.vertex_count as usize, drawn,
            "the cornea's vertices are not appended"
        );
        assert!(mesh.vertices.len() > vertices_before);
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

    /// facelock63: the face skin goes onto the shipped face it replaces, wholly away from the
    /// openings' rims and not at all on them; an eye and a skin part off the face stay.
    #[test]
    fn the_head_at_rest_takes_the_shipped_shape_away_from_its_openings() {
        let v = |x: f32, y: f32, z: f32| Vertex {
            position: [x, y, z],
            normal: [0.0, 0.0, 1.0],
            uv: [0.0; 2],
        };
        // The shipped face: the plane z = 0, 0.2 m square.
        let shipped = [
            [v(-0.1, -0.1, 0.0), v(0.1, -0.1, 0.0), v(0.1, 0.1, 0.0)],
            [v(-0.1, -0.1, 0.0), v(0.1, 0.1, 0.0), v(-0.1, 0.1, 0.0)],
        ];
        // The face skin: a 5 mm grid 2 mm in front of it, with a hole round the centre (an eye
        // opening); an eye ring in the hole; a skin part 30 mm behind (a socket, off the face).
        let n = 33usize;
        let step = 0.005f32;
        let at = |i: usize| (i as f32 - 16.0) * step;
        let mut grid = Vec::new();
        for j in 0..n {
            for i in 0..n {
                grid.push(v(at(i), at(j), 0.002));
            }
        }
        let mut indices = Vec::new();
        for j in 0..n - 1 {
            for i in 0..n - 1 {
                let (cx, cy) = (at(i) + step / 2.0, at(j) + step / 2.0);
                if (cx * cx + cy * cy).sqrt() < 0.009 {
                    continue;
                }
                let k = (j * n + i) as u32;
                let m = n as u32;
                indices.extend([k, k + 1, k + m + 1, k, k + m + 1, k + m]);
            }
        }
        let part = |kind: HeadPartKind, vertices: Vec<Vertex>, indices: Vec<u32>| {
            let count = vertices.len();
            HeadPartInput {
                kind,
                vertices,
                joints: vec![[0; 4]; count],
                weights: vec![[1.0, 0.0, 0.0, 0.0]; count],
                indices,
                texture: None,
                colour: [1.0; 4],
                morph: vec![Vec::new(); count],
            }
        };
        let ring: Vec<Vertex> = (0..12)
            .map(|k| {
                let a = k as f32 * std::f32::consts::TAU / 12.0;
                v(0.008 * a.cos(), 0.008 * a.sin(), 0.001)
            })
            .collect();
        let socket = vec![
            v(0.0, 0.0, -0.03),
            v(0.004, 0.0, -0.03),
            v(0.0, 0.004, -0.03),
        ];
        let mut head = input();
        head.parts = vec![
            part(HeadPartKind::Skin, grid.clone(), indices),
            part(HeadPartKind::Eye, ring, vec![0, 1, 2]),
            part(HeadPartKind::Skin, socket, vec![0, 1, 2]),
        ];
        let fit = rest_fit(&head, None, &shipped, &shipped);
        assert!(fit.on_face(0) && !fit.on_face(1) && !fit.on_face(2));
        assert!(
            !fit.rims.is_empty(),
            "the hole's border next to the eye is a rim"
        );
        assert!(fit.offsets[1]
            .iter()
            .chain(&fit.offsets[2])
            .all(|d| *d == [0.0; 3]));
        let (mut far, mut kept) = (0, 0);
        for (p, d) in grid.iter().zip(&fit.offsets[0]) {
            let p = Vec3::from_array(p.position);
            let to_rim = fit
                .rims
                .iter()
                .map(|r| (*r - p).length())
                .fold(f32::INFINITY, f32::min);
            let z = p.z + d[2];
            if to_rim >= RIM_SNAP {
                assert!(
                    z.abs() < 1e-6,
                    "on the shipped face away from the rims: z {z}"
                );
                assert!(d[0].abs() < 1e-6 && d[1].abs() < 1e-6, "straight onto it");
                far += 1;
            } else if to_rim <= RIM_KEEP {
                assert_eq!(*d, [0.0; 3], "a rim keeps its modelled place");
                kept += 1;
            } else {
                assert!(
                    z > -1e-6 && z < 0.002 + 1e-6,
                    "blended between the two: z {z}"
                );
            }
        }
        // 1008 and 8: the hole's border is the only rim, the rest of the grid lies beyond.
        assert!(far > 500 && kept >= 4, "{far} snapped, {kept} kept");
        // A replaced triangle under the reshaped skin is hidden; one 5 mm in front of it (hair
        // over the face) stays drawn (facepolish79's clause); shallow ones at the eye opening
        // and the paint on the shipped plane behind the modelled rim skin stay hidden.
        // Avatarface80: nearness to a border vertex no longer hides a strand - the
        // second fit is border-aware instead (see `rest_offsets`) - so the strand at
        // the hole, 4 mm in front of the rim skin that stands still under it, stays
        // drawn too; the shallow one at the opening (signed height at `NOT_UNDER`)
        // stays hidden.
        let tri = |x: f32, y: f32, z: f32| [v(x, y, z), v(x + 0.004, y, z), v(x, y + 0.004, z)];
        let sg = TriGrid::from_vertices(&shipped);
        let behind = |a: Vec3, b: Vec3| shipped_between(&shipped, &sg, a, b);
        assert!(!fit.leaves_shown(&tri(0.05, 0.05, 0.0), &behind));
        assert!(fit.leaves_shown(&tri(0.05, 0.05, 0.005), &behind));
        assert!(fit.leaves_shown(&tri(0.0, 0.0, 0.004), &behind));
        assert!(!fit.leaves_shown(&tri(0.0, 0.0, 0.003), &behind));
        assert!(!fit.leaves_shown(&tri(0.0, 0.0, 0.0), &behind));
        // Heroface81: the same triangle at the hole with no shipped surface behind it is the
        // shipped face itself standing off the modelled opening (an inner eye corner), not a
        // strand: it stays hidden.
        assert!(!fit.leaves_shown(&tri(0.0, 0.0, 0.004), &|_, _| false));
        // Lane face166: so it is away from the openings (a brow's ridge), up to `RIDGE_MAX`.
        let ridge = |z: f32| fit.leaves_shown(&tri(0.05, 0.05, z), &|_, _| false);
        assert!(!ridge(0.004));
        assert!(ridge(RIDGE_MAX + 0.001));
        // No shipped face: nothing moves, nothing stays drawn.
        let none = rest_fit(&head, None, &[], &[]);
        assert!(none.offsets.iter().flatten().all(|d| *d == [0.0; 3]));
        assert!(!none.leaves_shown(&tri(0.05, 0.05, 0.005), &behind));
    }

    /// Lane face166: skin the shipped face would take back through an eyeball stays over it.
    #[test]
    fn the_skin_over_an_eyeball_stays_over_it() {
        // An eyeball of 12 mm as an octahedron split twice, and one skin vertex in front.
        let r = 0.012f32;
        let axes = [Vec3::new(1.0, 0.0, 0.0), Vec3::Y, Vec3::new(0.0, 0.0, 1.0)];
        let mut tris: Vec<[Vec3; 3]> = Vec::new();
        for s in 0..8u32 {
            let c = [0usize, 1, 2].map(|k| axes[k].scale(if s >> k & 1 == 1 { -1.0 } else { 1.0 }));
            tris.push(c);
        }
        for _ in 0..3 {
            tris = tris
                .iter()
                .flat_map(|[a, b, c]| {
                    let m = |p: Vec3, q: Vec3| (p + q).normalize_or(p);
                    let (ab, bc, ca) = (m(*a, *b), m(*b, *c), m(*c, *a));
                    [[*a, ab, ca], [ab, *b, bc], [ca, bc, *c], [ab, bc, ca]]
                })
                .collect();
        }
        let ball: Vec<Vec3> = tris.iter().flatten().map(|p| p.scale(r)).collect();
        let vertex = |p: Vec3| Vertex {
            position: p.to_array(),
            normal: [0.0, 0.0, 1.0],
            uv: [0.0; 2],
        };
        let mut head = input();
        head.parts[0].kind = HeadPartKind::Eye;
        head.parts[0].vertices = ball.iter().map(|p| vertex(*p)).collect();
        head.parts[0].indices = (0..ball.len() as u32).collect();
        let skin = [Vec3::new(0.0, 0.0, 0.014), Vec3::new(0.05, 0.0, 0.014)];
        head.parts[1].vertices = skin.iter().map(|p| vertex(*p)).collect();
        let at = vec![ball, skin.to_vec()];
        // Both are to go 5 mm back: the first into the ball, the second beside it.
        let back = [0.0, 0.0, -0.005];
        let mut offsets = vec![vec![[0.0; 3]; at[0].len()], vec![back; 2]];
        eyeballs_stay_covered(&head, &at, &mut offsets);
        let z = 0.014 + offsets[1][0][2];
        assert!((z - r - EYE_COVER).abs() < 3e-4, "{z}");
        assert_eq!(offsets[1][1], back);
    }

    /// Lane face166: the mouth's lining goes back with the skin in front of it, a lining far
    /// behind (the tongue) does not.
    #[test]
    fn the_mouths_lining_goes_back_with_the_skin() {
        let skin: Vec<Vec3> = (0..5)
            .flat_map(|j| (0..5).map(move |i| Vec3::new(i as f32 * 0.003, j as f32 * 0.003, 0.0)))
            .collect();
        let lining = vec![
            Vec3::new(0.006, 0.006, -0.004),
            Vec3::new(0.006, 0.006, -0.03),
        ];
        let mut head = input();
        head.parts.truncate(1);
        head.parts.insert(0, head.parts[0].clone());
        head.parts[0].kind = HeadPartKind::Skin;
        head.parts[1].kind = HeadPartKind::Mouth;
        let normals = vec![vec![Vec3::new(0.0, 0.0, 1.0); skin.len()], vec![Vec3::Y; 2]];
        let moves = vec![Some((Vec::new(), Vec::new())), None];
        let mut offsets = vec![vec![[0.0, 0.0, -0.005]; skin.len()], vec![[0.0; 3]; 2]];
        lining_follows(&head, &[skin, lining], &normals, &moves, &mut offsets);
        assert!(
            (offsets[1][0][2] + 0.005).abs() < 1e-6,
            "{:?}",
            offsets[1][0]
        );
        assert_eq!(offsets[1][1], [0.0; 3]);
    }

    /// Heroface81: the face skin wears the shipped paint where it lies on the shipped face,
    /// and keeps its bake round the openings. The shipped face is the plane z = 0 painted
    /// orange; the skin is a 5 mm grid 2 mm in front of it with an eye in a hole at the
    /// centre, its bake dark grey; a second skin part painted with the shipped UVs (a host
    /// patch) is left alone.
    #[test]
    fn the_skin_on_the_shipped_face_wears_the_shipped_paint_and_the_rims_keep_the_bake() {
        let v = |x: f32, y: f32, z: f32| Vertex {
            position: [x, y, z],
            normal: [0.0, 0.0, 1.0],
            uv: [(x + 0.1) / 0.2, (y + 0.1) / 0.2],
        };
        let shipped = [
            [v(-0.1, -0.1, 0.0), v(0.1, -0.1, 0.0), v(0.1, 0.1, 0.0)],
            [v(-0.1, -0.1, 0.0), v(0.1, 0.1, 0.0), v(-0.1, 0.1, 0.0)],
        ];
        let n = 33usize;
        let step = 0.005f32;
        let at = |i: usize| (i as f32 - 16.0) * step;
        let mut grid = Vec::new();
        for j in 0..n {
            for i in 0..n {
                let mut p = v(at(i), at(j), 0.002);
                // The bake's own UVs: the grid over the whole texture.
                p.uv = [i as f32 / (n - 1) as f32, j as f32 / (n - 1) as f32];
                grid.push(p);
            }
        }
        let mut indices = Vec::new();
        for j in 0..n - 1 {
            for i in 0..n - 1 {
                let (cx, cy) = (at(i) + step / 2.0, at(j) + step / 2.0);
                if (cx * cx + cy * cy).sqrt() < 0.009 {
                    continue;
                }
                let k = (j * n + i) as u32;
                let m = n as u32;
                indices.extend([k, k + 1, k + m + 1, k, k + m + 1, k + m]);
            }
        }
        let part = |kind: HeadPartKind, vertices: Vec<Vertex>, indices: Vec<u32>, texture| {
            let count = vertices.len();
            HeadPartInput {
                kind,
                vertices,
                joints: vec![[0; 4]; count],
                weights: vec![[1.0, 0.0, 0.0, 0.0]; count],
                indices,
                texture,
                colour: [1.0; 4],
                morph: vec![Vec::new(); count],
            }
        };
        let ring: Vec<Vertex> = (0..12)
            .map(|k| {
                let a = k as f32 * std::f32::consts::TAU / 12.0;
                v(0.008 * a.cos(), 0.008 * a.sin(), 0.001)
            })
            .collect();
        let patch = vec![v(0.04, 0.04, 0.0), v(0.1, 0.04, 0.0), v(0.1, 0.1, 0.0)];
        let size = 64u32;
        let bake = [40u8, 40, 40, 255].repeat((size * size) as usize);
        let mut head = input();
        head.textures = vec![(size, size, bake.clone()), (4, 4, bake[..64].to_vec())];
        head.parts = vec![
            part(HeadPartKind::Skin, grid, indices, Some(0)),
            part(HeadPartKind::Eye, ring, vec![0, 1, 2], None),
            part(HeadPartKind::Skin, patch, vec![0, 1, 2], Some(1)),
        ];
        let fit = rest_fit(&head, None, &shipped, &shipped);
        let paint = ShippedPaint {
            width: 4,
            height: 4,
            texels: [200u8, 100, 50, 255].repeat(16),
            uv_scale: [1.0, 1.0],
        };
        let out = repaint_from_shipped(
            &head,
            None,
            &fit,
            &shipped,
            &[Some(0), Some(0)],
            &[paint],
            &TriGrid::from_vertices(&shipped),
        );
        assert_eq!(
            out.len(),
            1,
            "the bake is repainted, the shipped-UV patch is not"
        );
        let (index, texels) = &out[0];
        assert_eq!(*index, 0);
        let texel = |u: f32, w: f32| {
            let (x, y) = ((u * size as f32) as usize, (w * size as f32) as usize);
            let i = (y * size as usize + x) * 4;
            [texels[i], texels[i + 1], texels[i + 2]]
        };
        // Far from the eye (40 mm and more): the shipped paint whole.
        assert_eq!(texel(0.05, 0.05), [200, 100, 50]);
        assert_eq!(texel(0.95, 0.9), [200, 100, 50]);
        // Next to the eye's rim (the grid's centre, about 10 mm out): the bake.
        assert_eq!(texel(0.5, 0.5 + 0.011 / 0.16), [40, 40, 40]);
        // No shipped face: nothing is repainted.
        let none = rest_fit(&head, None, &[], &[]);
        assert!(
            repaint_from_shipped(&head, None, &none, &[], &[], &[], &TriGrid::default()).is_empty()
        );
    }

    /// Lane face166: a triangle across a seam of the shipped paint is not one painted surface,
    /// however short the jump; beside the seam it is.
    #[test]
    fn a_short_jump_of_the_paint_is_a_seam() {
        // The paint runs along x, one UV a metre, and jumps by 0.015 at x = 0.
        let on = |p: Vec3| Some((0.0, 0, [p.x + if p.x > 0.0 { 0.515 } else { 0.5 }, p.y]));
        let one = |x: f32| {
            let [a, b, c] = [[x, 0.0], [x + 0.005, 0.0], [x, 0.005]].map(|[x, y]| {
                let p = Vec3::new(x, y, 0.0);
                (p, [0.0; 2], 1.0, on(p))
            });
            one_paint([&a, &b, &c], &on)
        };
        assert!(one(0.001) && one(-0.006));
        assert!(!one(-0.002));
    }

    /// Facepolish79: a kept triangle lying on skin that moves with the shapes is a rider
    /// (hidden again in `append`); on still skin it is not. The shipped face is the plane
    /// z = 0; the skin grid lies 2 mm in front and snaps onto it.
    #[test]
    fn a_triangle_on_moving_skin_is_a_rider_and_one_on_still_skin_is_not() {
        let v = |x: f32, y: f32, z: f32| Vertex {
            position: [x, y, z],
            normal: [0.0, 0.0, 1.0],
            uv: [0.0; 2],
        };
        let shipped = [
            [v(-0.1, -0.1, 0.0), v(0.1, -0.1, 0.0), v(0.1, 0.1, 0.0)],
            [v(-0.1, -0.1, 0.0), v(0.1, 0.1, 0.0), v(-0.1, 0.1, 0.0)],
        ];
        let n = 9usize;
        let step = 0.01f32;
        let at = |i: usize| (i as f32 - 4.0) * step;
        let mut grid = Vec::new();
        for j in 0..n {
            for i in 0..n {
                grid.push(v(at(i), at(j), 0.002));
            }
        }
        let mut indices = Vec::new();
        for j in 0..n - 1 {
            for i in 0..n - 1 {
                let k = (j * n + i) as u32;
                let m = n as u32;
                indices.extend([k, k + 1, k + m + 1, k, k + m + 1, k + m]);
            }
        }
        let tri = |x: f32, y: f32, z: f32| [v(x, y, z), v(x + 0.004, y, z), v(x, y + 0.004, z)];
        let head_with = |travel: f32| {
            let count = grid.len();
            let morph = if travel > 0.0 {
                vec![
                    vec![MorphEntry {
                        shape: 28,
                        position: [0.0, 0.0, -travel],
                        normal: [0.0; 3],
                    }];
                    count
                ]
            } else {
                vec![Vec::new(); count]
            };
            let mut head = input();
            head.parts = vec![HeadPartInput {
                kind: HeadPartKind::Skin,
                vertices: grid.clone(),
                joints: vec![[0; 4]; count],
                weights: vec![[1.0, 0.0, 0.0, 0.0]; count],
                indices: indices.clone(),
                texture: None,
                colour: [1.0; 4],
                morph,
            }];
            head
        };
        // 1.5 mm behind the reshaped skin (z = 0): kept drawn by the distance rule, and a
        // rider on moving skin; not a rider on still skin.
        let sg = TriGrid::from_vertices(&shipped);
        let under = |a: Vec3, b: Vec3| shipped_between(&shipped, &sg, a, b);
        let behind = tri(0.02, 0.02, -0.0015);
        let moving = rest_fit(&head_with(0.02), None, &shipped, &shipped);
        assert!(moving.leaves_shown(&behind, &under));
        assert!(moving.rides_moving_skin(&behind));
        let still = rest_fit(&head_with(0.0), None, &shipped, &shipped);
        assert!(still.leaves_shown(&behind, &under));
        assert!(!still.rides_moving_skin(&behind));
        // 5 mm behind: beyond the rider distance on either.
        let deep = tri(0.02, 0.02, -0.005);
        assert!(!moving.rides_moving_skin(&deep));
        // 1.5 mm in front of the skin: a rider over jaw-scale motion (20 mm), not over
        // still skin, and not over brow-scale motion (6 mm: a strand in front of the brow
        // stays drawn over skin that moves a few millimetres).
        let front = tri(0.02, 0.02, 0.0015);
        assert!(moving.rides_moving_skin(&front));
        assert!(!still.rides_moving_skin(&front));
        let brow = rest_fit(&head_with(0.006), None, &shipped, &shipped);
        assert!(!brow.rides_moving_skin(&front));
        assert!(brow.rides_moving_skin(&behind));
        // In front of still skin away from any rim (no features here, so no rims): stays
        // drawn even though it is within RIM_SNAP of nothing - the hair-strand clause.
        assert!(still.leaves_shown(&tri(0.02, 0.02, 0.005), &under));
    }

    /// Avatarface80: the second fit is border-aware. Interior skin vertices snap only
    /// to the triangles that stay hidden (under a shown strand, onto the plane), while
    /// border vertices keep the whole replaced set (onto the strand at the corner) -
    /// so a shown strand near the border neither pulls the interior skin up through
    /// the hairline nor moves the seam's rim band off the visible host.
    #[test]
    fn the_border_aware_fit_snaps_the_border_to_the_strand_and_the_interior_under_it() {
        let v = |x: f32, y: f32, z: f32| Vertex {
            position: [x, y, z],
            normal: [0.0, 0.0, 1.0],
            uv: [0.0; 2],
        };
        // Skin grid 5x5 at z = 2 mm over the shipped plane z = 0; the corner vertex
        // (index 24) and its neighbours are border/adjacency.
        let n = 5usize;
        let mut grid = Vec::new();
        for j in 0..n {
            for i in 0..n {
                grid.push(v(i as f32 * 0.01, j as f32 * 0.01, 0.002));
            }
        }
        let mut indices = Vec::new();
        for j in 0..n - 1 {
            for i in 0..n - 1 {
                let k = (j * n + i) as u32;
                let m = n as u32;
                indices.extend([k, k + 1, k + m + 1, k, k + m + 1, k + m]);
            }
        }
        let count = grid.len();
        let mut head = input();
        head.parts = vec![HeadPartInput {
            kind: HeadPartKind::Skin,
            vertices: grid,
            joints: vec![[0; 4]; count],
            weights: vec![[1.0, 0.0, 0.0, 0.0]; count],
            indices,
            texture: None,
            colour: [1.0; 4],
            morph: vec![Vec::new(); count],
        }];
        // The shipped plane (the triangles that stay hidden) and a strand in front
        // of it over the far corner (the triangle that stays drawn).
        let plane = [
            [v(-0.1, -0.1, 0.0), v(0.1, -0.1, 0.0), v(0.1, 0.1, 0.0)],
            [v(-0.1, -0.1, 0.0), v(0.1, 0.1, 0.0), v(-0.1, 0.1, 0.0)],
        ];
        let strand = [
            v(0.03, 0.03, 0.0035),
            v(0.05, 0.03, 0.0035),
            v(0.04, 0.05, 0.0035),
        ];
        let mut all: Vec<[Vertex; 3]> = plane.to_vec();
        all.push(strand);
        let fit = rest_fit(&head, None, &plane, &all);
        let corner = 24usize; // (0.04, 0.04) - a border vertex under the strand
        let neighbour = 18usize; // (0.03, 0.03) - interior, under the strand's corner
        let centre = 12usize; // (0.02, 0.02)
        assert!(
            fit.offsets[0][corner][2] > 0.001,
            "border vertex snaps onto the strand: {:?}",
            fit.offsets[0][corner]
        );
        assert!(
            fit.offsets[0][neighbour][2] < -0.001,
            "interior vertex beside it snaps under the strand to the plane: {:?}",
            fit.offsets[0][neighbour]
        );
        assert!(
            fit.offsets[0][centre][2] < -0.001,
            "centre snaps to the plane: {:?}",
            fit.offsets[0][centre]
        );
    }

    /// Facepolish79: the grid's nearest triangle is the linear scan's (first minimum on
    /// ties), on a deterministic scatter of triangles, duplicated ones included.
    #[test]
    fn the_grid_nearest_is_the_scans_nearest() {
        let mut seed = 0x1234_5678u32;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed % 1000) as f32 / 250.0 - 2.0
        };
        let mut tris: Vec<[Vec3; 3]> = (0..300)
            .map(|_| {
                [
                    Vec3::new(next(), next(), next()),
                    Vec3::new(next(), next(), next()),
                    Vec3::new(next(), next(), next()),
                ]
            })
            .collect();
        // Duplicates: exact ties go to the lower index in both.
        tris.push(tris[7]);
        tris.push(tris[42]);
        let grid = TriGrid::new(&tris);
        for _ in 0..200 {
            let p = Vec3::new(next(), next(), next());
            let mut best: Option<(usize, Vec3, [f32; 3], f32)> = None;
            for (i, t) in tris.iter().enumerate() {
                let [a, b, c] = *t;
                let (q, w) = closest_point(p, a, b, c);
                let d = (p - q).length();
                if best.as_ref().is_none_or(|(_, _, _, e)| d < *e) {
                    best = Some((i, q, w, d));
                }
            }
            let got = grid.nearest(p);
            assert_eq!(got, best.map(|(i, q, w, _)| (i, q, w)), "p={p:?}");
        }
        assert!(TriGrid::default().nearest(Vec3::ZERO).is_none());
        let pts: Vec<Vec3> = (0..50).map(|_| Vec3::new(next(), next(), next())).collect();
        let pgrid = PointGrid::new(&pts, 0.01);
        for _ in 0..50 {
            let p = Vec3::new(next(), next(), next());
            let want = pts
                .iter()
                .map(|q| (*q - p).length())
                .fold(f32::INFINITY, f32::min);
            assert_eq!(pgrid.nearest_dist(p), want, "p={p:?}");
            assert_eq!(pgrid.any_within(p, 0.3), want <= 0.3, "p={p:?}");
        }
    }

    /// Facepolish79: `overlay_layers` (gridded) agrees with the plain double loop it
    /// replaced, on a deterministic scatter with duplicated triangles.
    #[test]
    fn overlay_layers_matches_the_plain_double_loop() {
        fn slow(vertices: &[Vertex], triangles: &[[u32; 3]], gap: (f32, f32)) -> Vec<bool> {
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
            let mut info = Vec::new();
            for t in triangles {
                let [t0, t1, t2] = *t;
                let p = match (
                    vertices.get(t0 as usize),
                    vertices.get(t1 as usize),
                    vertices.get(t2 as usize),
                ) {
                    (Some(a), Some(b), Some(c)) => [a.position, b.position, c.position],
                    _ => {
                        info.push(None);
                        continue;
                    }
                };
                let n = unit(cross(sub(p[1], p[0]), sub(p[2], p[0])));
                let mut smooth = [0.0f32; 3];
                let mut ok = true;
                for vi in t {
                    match vertices.get(*vi as usize) {
                        Some(v) => {
                            for (s, nv) in smooth.iter_mut().zip(v.normal) {
                                *s += nv;
                            }
                        }
                        None => ok = false,
                    }
                }
                if !ok {
                    info.push(None);
                    continue;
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
                info.push(Some((p, c, n)));
            }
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
                        let tt = f * dot(e2, q);
                        tt >= 0.0 && tt <= reach
                    })
                })
                .collect()
        }
        let mut seed = 0x8765_4321u32;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed % 1000) as f32 / 5000.0 - 0.1
        };
        let v = |p: [f32; 3]| Vertex {
            position: p,
            normal: [0.0, 0.0, 1.0],
            uv: [0.0; 2],
        };
        let mut vertices = Vec::new();
        let mut triangles = Vec::new();
        for i in 0..120u32 {
            let base = vertices.len() as u32;
            for _ in 0..3 {
                vertices.push(v([next(), next(), next()]));
            }
            triangles.push([base, base + 1, base + 2]);
            if i % 17 == 0 {
                triangles.push([base, base + 1, base + 2]);
            }
        }
        // One out-of-range triangle: never a layer, never behind one.
        triangles.push([9_999, 0, 1]);
        for gap in [(0.0005, 0.013), (0.0, 0.05), (0.01, 0.02)] {
            assert_eq!(
                overlay_layers(&vertices, &triangles, gap),
                slow(&vertices, &triangles, gap),
                "gap {gap:?}"
            );
        }
    }
}
