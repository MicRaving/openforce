// SPDX-License-Identifier: GPL-3.0-or-later
//! Drawing what the evaluation emits: the effect meshes loaded once, each frame's billboards
//! and meshes turned into one vertex stream, and a pass of it after the scene's translucent
//! submeshes (EFFECT-01-11).
//!
//! * A **billboard** is its mesh turned to the camera: the mesh's two widest axes (x and z for the
//!   shipped quads, which span -1..1) become the screen's right and up, scaled by the particle
//!   frame's x and z axis lengths. Billboards are self-lit (the scripts set
//!   `kDrwIlluminationNone`).
//! * A **mesh** is its triangles in the particle frame, unlit here (draft).
//! * A **decal** is its quad (whose x and z become the ground's x and y) laid over the terrain's
//!   own triangles under it, unlit; one that spans fewer than [`DECAL_GRID`] height samples
//!   shows twice its colour (EFFECT-02-17).
//! * Colours multiply the texture. The blend is the mesh material's, unless the scripts gave the
//!   mesh a render mode (`DrwMeshChangeRenderMode`); an opaque material takes the script's fade
//!   as alpha but writes depth (OBJECT-01-13).
//! * The pass tests depth; only solid (opaque-material) parts write it. Alpha-blended quads go
//!   back to front, additive ones in any order.
//!
//! Textures live in array textures by size tier ([`TIER_SIDES`]): a texture takes the smallest tier
//! whose side holds it (a particle sprite is 64 or 128 texels, a gate's atlas 1024), so a
//! world mesh an effect draws (a gate's door leaf, a town gate, an obelisk) keeps the resolution
//! its mesh was authored for instead of the old single 128-texel layer (RENDER-05-H1).

use super::eval::{Draw, Emitted};
use super::library::EffectLibrary;
use super::movie::Frame;
use crate::art::Art;
use crate::camera::Camera;
use crate::error::R;
use crate::math::{Mat4, Vec3};
use crate::objects::{ground_pieces, DECAL_LIFT};
use crate::scene::{Blend, Material, Mesh};
use crate::std_camera::{to_render, CELL_SIZE};
use sf_assets::MsbDocument;
use std::collections::BTreeMap;

/// The side, in texels, of each size tier's layers. Tier 0 is the particle sprites' 128.
pub const TIER_SIDES: [u32; 4] = [128, 256, 512, 1024];
/// The most layers one tier holds.
const MAX_LAYERS: usize = 256;
/// A layer reference is `tier * LAYER_STRIDE + index in the tier` (a vertex carries it as a float).
const LAYER_STRIDE: u32 = 1024;

/// The tier a texture of this size takes: the smallest side that holds its longer edge (the
/// largest for anything above 512).
fn tier_of(width: u32, height: u32) -> usize {
    let edge = width.max(height);
    TIER_SIDES
        .iter()
        .position(|&side| edge <= side)
        .unwrap_or(TIER_SIDES.len() - 1)
}
/// The height samples a side of the ground a decal covers, below which the engine draws it through
/// the small decal grid (0x007B5F50 -> 0x0094B7C0): texture times colour, doubled. From here on it
/// takes the terrain-patch draw (0x008A9440 -> 0x0094A880), which shows the colour as the script
/// gives it (EFFECT-02-17).
const DECAL_GRID: f32 = 7.0;
/// How far past a piece's sphere the view test still keeps it, world units: the decal lift, the
/// rounding of a script's own extents, and the billboard's roll inside its plane.
const CULL_SLACK: f32 = 1.0;

/// One drawable part of an effect mesh: its triangles (game space) and its look.
#[derive(Clone, Debug)]
pub(super) struct Part {
    pub(super) positions: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    pub(super) indices: Vec<u32>,
    layer: u32,
    pub(super) blend: Blend,
    pub(super) opacity: f32,
    /// The mean screen colour an adding part's texture gives ([`super::glow`]).
    pub(super) mean: [f32; 3],
    /// The part's area in mesh units squared: on the billboard plane, as a body, on the floor.
    pub(super) areas: [f32; 3],
    /// A colour the look multiplies the script's by (ours: the portal's caustic plane is a
    /// water caustic texture, grey as shipped; a cool tint reads as a gateway, EFFECT-01's look
    /// being free under D19).
    pub(super) tint: [f32; 3],
}

/// An effect mesh: its parts and, for billboards, the plane it lies in.
#[derive(Clone, Debug)]
pub(super) struct FxMesh {
    pub(super) parts: Vec<Part>,
    /// The two axes the mesh spreads widest along (the billboard plane: right, up).
    pub(super) plane: (usize, usize),
    /// The middle of the mesh's box, mesh units.
    pub(super) middle: [f32; 3],
    /// The lowest and highest z of the mesh's box, mesh units.
    pub(super) floor: [f32; 2],
    /// The farthest vertex from the frame's origin, in mesh units: bounds the mesh's sphere.
    pub(super) radius: f32,
    /// The farthest billboard point from its centre per unit of width or height (the plane's
    /// two axes as a length): bounds a billboard's sphere.
    plane_radius: f32,
}

/// A mesh listing: `(blend, opacity, layer)` per part and the billboard plane's size.
pub type MeshInfo = (Vec<(Blend, f32, u32)>, [f32; 2]);

/// The effect meshes and their texture layers.
#[derive(Clone, Debug, Default)]
pub struct EffectArt {
    pub(super) meshes: BTreeMap<String, FxMesh>,
    /// RGBA8 layers by size tier, each tier's layers `TIER_SIDES[tier]` square. Tier 0 layer 0 is
    /// the white fallback for a part with no texture.
    pub tiers: [Vec<Vec<u8>>; TIER_SIDES.len()],
    /// Meshes that did not load.
    pub missing: Vec<String>,
}

impl EffectArt {
    /// Load every mesh an element of `lib` names (`mesh/<name>.msb`) and its textures.
    pub fn load(art: &Art, lib: &EffectLibrary) -> EffectArt {
        let mut out = EffectArt {
            tiers: [
                vec![vec![255u8; (TIER_SIDES[0] * TIER_SIDES[0] * 4) as usize]],
                Vec::new(),
                Vec::new(),
                Vec::new(),
            ],
            ..EffectArt::default()
        };
        let mut layer_of: BTreeMap<String, u32> = BTreeMap::new();
        let names: std::collections::BTreeSet<String> = (0..lib.objects.len())
            .flat_map(|o| lib.meshes_of(o))
            .collect();
        // A streaming load keeps no texture bytes (PERF-01-RAM): the layers' textures are read
        // ahead of the loop, on the art's readers, as the map's own textures are.
        if art.streaming() {
            let mut textures: Vec<String> = Vec::new();
            for name in &names {
                textures.extend(mesh_texture_names(art, name));
            }
            art.prefetch_textures(textures);
        }
        for name in names {
            match out.load_mesh(art, lib, &name, &mut layer_of) {
                Some(mesh) => {
                    out.meshes.insert(name, mesh);
                }
                None => out.missing.push(name),
            }
        }
        // Always in the atlas, so a switch to Lighting Extreme mid-game draws our flames. The
        // sixteen layers never changed a Classic picture: det41's two differing runs came from the
        // light map's sweep (RENDER-01-R37-atlas43-1); the extra upload only moved the load's
        // timing.
        out.add_flames();
        // The effect atlas's layers as they will be uploaded (lane hdload30): one line a load, so
        // a log says whether the HD sprites reached the tiers at their own size.
        let tiers: Vec<String> = out
            .tiers
            .iter()
            .zip(TIER_SIDES)
            .filter(|(layers, _)| !layers.is_empty())
            .map(|(layers, side)| format!("{side}px x{}", layers.len()))
            .collect();
        eprintln!(
            "effects: {} mesh(es), {} layer(s) ({}), {} missing",
            out.meshes.len(),
            out.layer_count(),
            tiers.join(", "),
            out.missing.len()
        );
        out
    }

    /// Our flame flipbook (`super::glow`, Lighting Extreme only draws it): one upright
    /// additive quad a frame, beside the install's meshes.
    fn add_flames(&mut self) {
        let side = TIER_SIDES[0];
        for (frame, name) in super::glow::FLAME_MESHES.iter().enumerate() {
            if self.tiers[0].len() >= MAX_LAYERS {
                return;
            }
            let layer = self.tiers[0].len() as u32;
            let texels = super::glow::flame_texels(frame, side);
            let uvs = vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];
            let mean = super::glow::mean_texel(&texels, side, &uvs, Blend::Additive);
            self.tiers[0].push(texels);
            let part = Part {
                positions: vec![
                    [-1.0, 0.0, -1.0],
                    [1.0, 0.0, -1.0],
                    [1.0, 0.0, 1.0],
                    [-1.0, 0.0, 1.0],
                ],
                uvs,
                indices: vec![0, 1, 2, 0, 2, 3],
                layer,
                blend: Blend::Additive,
                opacity: 1.0,
                mean,
                areas: [4.0, 2.0, 4.0],
                tint: [1.0; 3],
            };
            self.meshes.insert(
                (*name).to_string(),
                FxMesh {
                    parts: vec![part],
                    plane: (0, 2),
                    middle: [0.0; 3],
                    floor: [-1.0, 1.0],
                    radius: std::f32::consts::SQRT_2,
                    plane_radius: std::f32::consts::SQRT_2,
                },
            );
        }
    }

    fn load_mesh(
        &mut self,
        art: &Art,
        lib: &EffectLibrary,
        name: &str,
        layer_of: &mut BTreeMap<String, u32>,
    ) -> Option<FxMesh> {
        // The compiled mesh when the install ships one, else the Krass `.msh` source (seven of
        // the shipped effect meshes ship only the source: the portal's `effect_caustic`, the
        // lantern glows, the swamp sphere, the player decal and the rune ring 02).
        let (mesh, msb, msh) = if let Some(bytes) = art.read(&format!("mesh/{name}.msb")) {
            let doc = MsbDocument::parse(&bytes).ok()?;
            let (mesh, _) = Mesh::from_msb(&doc, name.to_string(), None);
            (mesh, Some(doc), None)
        } else {
            let bytes = art.read(&format!("mesh/{name}.msh"))?;
            let doc = sf_assets::MshDocument::parse(&bytes).ok()?;
            let mesh = Mesh::from_msh(&doc, name.to_string());
            (mesh, None, Some(doc))
        };
        let override_blend = lib.render_mode(name).map(Blend::from_mode);
        let msh_materials = msh.as_ref().map(sf_assets::MshDocument::materials);
        let mut parts = Vec::new();
        for (s, sm) in mesh.submeshes.iter().enumerate() {
            let block = msb.as_ref().and_then(|d| d.submeshes.get(s));
            let raw = block.map_or(&[][..], |b| &b.material_raw[..]);
            let material = Material::from_block(None, None, raw);
            let texture = block.and_then(|b| b.material_texture_name()).or_else(|| {
                msh_materials
                    .as_ref()
                    .and_then(|list| list.get(sm.material))
                    .and_then(|m| m.maps.iter().find_map(|map| map.bitmap.clone()))
            });
            let layer = texture
                .and_then(|t| self.layer(art, &t, layer_of))
                .unwrap_or(0);
            let range = sm.first_index..sm.first_index + sm.index_count;
            let indices: Vec<u32> = mesh.indices.get(range).unwrap_or(&[]).to_vec();
            let used: Vec<usize> = {
                let mut v: Vec<usize> = indices.iter().map(|i| *i as usize).collect();
                v.sort_unstable();
                v.dedup();
                v
            };
            let remap: BTreeMap<usize, u32> = used
                .iter()
                .enumerate()
                .map(|(n, i)| (*i, n as u32))
                .collect();
            let verts: Vec<&crate::scene::Vertex> =
                used.iter().filter_map(|i| mesh.vertices.get(*i)).collect();
            if verts.len() != used.len() {
                continue;
            }
            // A `.msh` material states its blend in the text (`TrancparencyType`); the effect
            // meshes that ship only the source are all `SRCALPHA_INVSRCALPHA`. Three of them are
            // light maps rather than pictures (the portal's caustic plane, the two lantern
            // glows): drawn as written they are a flat grey wall, so they are added instead
            // (ours; EFFECT-01's look is free under D19).
            let blend = match name {
                "effect_caustic" | "effect_light_blend1" | "effect_light_blend2" => Blend::Additive,
                _ if msb.is_some() => material.blend,
                _ => Blend::Alpha,
            };
            let blend = override_blend.unwrap_or(blend);
            let uvs: Vec<[f32; 2]> = verts.iter().map(|v| v.uv).collect();
            let (tier, index) = (
                (layer / LAYER_STRIDE) as usize,
                (layer % LAYER_STRIDE) as usize,
            );
            let mean = self
                .tiers
                .get(tier)
                .and_then(|t| t.get(index))
                .map_or([0.0; 3], |t| {
                    super::glow::mean_texel(
                        t,
                        TIER_SIDES.get(tier).copied().unwrap_or(0),
                        &uvs,
                        blend,
                    )
                });
            parts.push(Part {
                mean,
                areas: [0.0; 3],
                positions: verts.iter().map(|v| v.position).collect(),
                uvs,
                indices: indices
                    .iter()
                    .filter_map(|i| remap.get(&(*i as usize)).copied())
                    .collect(),
                layer,
                blend,
                opacity: material.base_color[3],
                tint: match name {
                    "effect_caustic" => [0.55, 0.75, 1.0],
                    _ => [1.0, 1.0, 1.0],
                },
            });
        }
        if parts.is_empty() {
            return None;
        }
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for p in parts.iter().flat_map(|p| p.positions.iter()) {
            for k in 0..3 {
                if let (Some(l), Some(h), Some(v)) = (lo.get_mut(k), hi.get_mut(k), p.get(k)) {
                    *l = l.min(*v);
                    *h = h.max(*v);
                }
            }
        }
        let extent = |k: usize| hi.get(k).zip(lo.get(k)).map_or(0.0, |(h, l)| h - l);
        let mut axes = [0usize, 1, 2];
        axes.sort_by(|a, b| extent(*b).total_cmp(&extent(*a)));
        let (mut a, mut b) = (axes[0], axes[1]);
        // The billboard's up is the mesh's z when z is one of the plane's axes.
        if a == 2 {
            std::mem::swap(&mut a, &mut b);
        }
        let radius = parts
            .iter()
            .flat_map(|p| p.positions.iter())
            .fold(0.0f32, |m, p| {
                m.max((p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt())
            });
        let plane_radius = parts
            .iter()
            .flat_map(|p| p.positions.iter())
            .fold(0.0f32, |m, p| {
                let (pa, pb) = (
                    p.get(a).copied().unwrap_or(0.0),
                    p.get(b).copied().unwrap_or(0.0),
                );
                m.max((pa * pa + pb * pb).sqrt())
            });
        for part in &mut parts {
            part.areas = super::glow::areas(part, (a, b));
        }
        let mid = |k: usize| {
            (hi.get(k).copied().unwrap_or(0.0) + lo.get(k).copied().unwrap_or(0.0)) * 0.5
        };
        Some(FxMesh {
            parts,
            middle: [mid(0), mid(1), mid(2)],
            floor: [lo[2], hi[2]],
            plane: (a, b),
            // The sphere bounds the view test reads ([`EffectBatch::build`]): the farthest vertex
            // from the frame's origin, and the farthest billboard point per unit of width or
            // height (a vertex `p` shows at `right * p[a] * width + up * p[b] * height`, and
            // right and up are unit vectors, so `hypot(p[a], p[b])` is its reach).
            radius,
            plane_radius,
        })
    }

    fn layer(
        &mut self,
        art: &Art,
        texture: &str,
        layer_of: &mut BTreeMap<String, u32>,
    ) -> Option<u32> {
        if let Some(l) = layer_of.get(texture) {
            return Some(*l);
        }
        let data = art.decoded_texture(texture)?;
        let tier = tier_of(data.width, data.height);
        if data.width.max(data.height) > TIER_SIDES.get(tier).copied().unwrap_or(0) {
            // The atlas's largest tier, named rather than silent (lane hdload30): an effect mesh
            // that draws a world texture above it loses resolution here, and only here.
            eprintln!(
                "effects: '{texture}' is {}x{}, drawn at the {}px tier",
                data.width,
                data.height,
                TIER_SIDES.get(tier).copied().unwrap_or(0)
            );
        }
        let held = self.tiers.get_mut(tier)?;
        if held.len() >= MAX_LAYERS {
            return None;
        }
        let texels = data.texels().ok()?;
        let side = TIER_SIDES.get(tier).copied()?;
        let layer = tier as u32 * LAYER_STRIDE + held.len() as u32;
        held.push(resample(&texels, data.width, data.height, side));
        layer_of.insert(texture.to_string(), layer);
        Some(layer)
    }

    /// How many texture layers the art holds, over all tiers.
    pub fn layer_count(&self) -> usize {
        self.tiers.iter().map(Vec::len).sum()
    }
}

/// The textures the effect mesh `name` names, read off its blocks without building it (the
/// streaming load's read-ahead, PERF-01-RAM): its `.msb`'s material blocks, else its `.msh`'s.
fn mesh_texture_names(art: &Art, name: &str) -> Vec<String> {
    if let Some(bytes) = art.read(&format!("mesh/{name}.msb")) {
        if let Ok(doc) = MsbDocument::parse(&bytes) {
            return doc
                .submeshes
                .iter()
                .filter_map(|b| b.material_texture_name())
                .collect();
        }
    }
    let Some(bytes) = art.read(&format!("mesh/{name}.msh")) else {
        return Vec::new();
    };
    let Ok(doc) = sf_assets::MshDocument::parse(&bytes) else {
        return Vec::new();
    };
    doc.materials()
        .iter()
        .flat_map(|m| m.maps.iter().filter_map(|map| map.bitmap.clone()))
        .collect()
}

impl EffectArt {
    /// How many meshes loaded.
    pub fn mesh_count(&self) -> usize {
        self.meshes.len()
    }

    /// Whether `mesh` loaded.
    /// What a loaded effect mesh looks like: each part's blend mode, opacity and layer, and the
    /// billboard plane's width and height (a listing for the coverage tests).
    pub fn mesh_info(&self, mesh: &str) -> Option<MeshInfo> {
        let m = self.meshes.get(mesh)?;
        let extent = |k: usize| {
            let values = m
                .parts
                .iter()
                .flat_map(|p| p.positions.iter())
                .filter_map(|p| p.get(k));
            let hi = values.clone().fold(f32::MIN, |a, v| a.max(*v));
            let lo = values.fold(f32::MAX, |a, v| a.min(*v));
            hi - lo
        };
        let parts = m
            .parts
            .iter()
            .map(|p| (p.blend, p.opacity, p.layer))
            .collect();
        Some((parts, [extent(m.plane.0), extent(m.plane.1)]))
    }

    pub fn has_mesh(&self, mesh: &str) -> bool {
        self.meshes.contains_key(mesh)
    }
}

/// A box-filtered resample of an RGBA8 image to `side`².
fn resample(rgba: &[u8], width: u32, height: u32, side: u32) -> Vec<u8> {
    let (w, h, s) = (width.max(1) as usize, height.max(1) as usize, side as usize);
    let mut out = vec![0u8; s * s * 4];
    for y in 0..s {
        let (y0, y1) = (y * h / s, ((y + 1) * h / s).max(y * h / s + 1).min(h));
        for x in 0..s {
            let (x0, x1) = (x * w / s, ((x + 1) * w / s).max(x * w / s + 1).min(w));
            let mut acc = [0u32; 4];
            let mut n = 0u32;
            for yy in y0..y1 {
                for xx in x0..x1 {
                    let at = (yy * w + xx) * 4;
                    if let Some(px) = rgba.get(at..at + 4) {
                        for (a, p) in acc.iter_mut().zip(px) {
                            *a += u32::from(*p);
                        }
                        n += 1;
                    }
                }
            }
            let at = (y * s + x) * 4;
            if let (Some(dst), true) = (out.get_mut(at..at + 4), n > 0) {
                for (d, a) in dst.iter_mut().zip(acc) {
                    *d = (a / n) as u8;
                }
            }
        }
    }
    out
}

/// One vertex of the effect stream (render space).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct FxVertex {
    pub position: [f32; 3],
    pub uv: [f32; 2],
    pub colour: [f32; 4],
    pub layer: f32,
    /// How the frame's fog fades the part ([`FOG_NONE`], [`FOG_COLOUR`], [`FOG_BLACK`],
    /// [`FOG_WHITE`], [`FOG_GREY`]): a solid effect mesh and a normal or alpha-blended billboard
    /// fade to the fog colour (RENDER-01-80), an adding billboard to nothing, a multiplying one
    /// to white and a doubling one to grey (the sprite draw's colour by blend mode, 0x0093D860).
    pub fog: f32,
}

/// The part takes no fog.
pub const FOG_NONE: f32 = 0.0;
/// The part takes no fog and its texture-times-colour clips at white before the blend, as the
/// 8-bit texture stage of the decal draw does (a decal's doubled colour, EFFECT-02-17).
pub const FOG_NONE_CLIPPED: f32 = -1.0;
/// The part fades to the frame's fog colour.
pub const FOG_COLOUR: f32 = 1.0;
/// The part fades to black: added light fades to nothing.
pub const FOG_BLACK: f32 = 2.0;
/// The part fades to white: a multiply fades to no change.
pub const FOG_WHITE: f32 = 3.0;
/// The part fades to grey: a doubling multiply fades to no change.
pub const FOG_GREY: f32 = 4.0;

/// The fog a billboard of `blend` takes (RENDER-01-80, render158): the sprite draw 0x0093EC00
/// uploads the frame's fog lines whenever the fog is on (0x0093E590) and 0x0093D860 picks the
/// fog colour by the blend mode - modes 0 and 2 the frame's colour; 1, 3, 4, 6 and 7 black;
/// 5 and 9 white; 8 grey [decomp].
pub fn billboard_fog(blend: Blend) -> f32 {
    match blend {
        Blend::Opaque | Blend::Alpha => FOG_COLOUR,
        Blend::Additive | Blend::DestAdd | Blend::Invert | Blend::Premultiplied | Blend::AddOne => {
            FOG_BLACK
        }
        Blend::DestInvAlpha | Blend::Multiply => FOG_WHITE,
        Blend::Modulate2x => FOG_GREY,
    }
}

const FX_VERTEX_BYTES: u64 = std::mem::size_of::<FxVertex>() as u64;
/// The view-projection and the four fog rows.
const FX_UNIFORM_BYTES: u64 = 128;

thread_local! {
    /// The batch builder's shared vertex arena, kept between builds (cpuframe-r46):
    /// a fight's batch used to allocate one heap Vec per piece, hundreds per frame.
    static PIECE_ARENA: std::cell::RefCell<Vec<FxVertex>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// A frame's effect geometry: triangles by blend, in draw order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EffectBatch {
    pub vertices: Vec<FxVertex>,
    /// `(blend, first vertex, vertex count)`.
    pub runs: Vec<(Blend, u32, u32)>,
    /// How many of the first `runs` are drawn under the water ([`Emitted::under_water`]),
    /// before the water surface ([`EffectRenderer::draw_under_water`]).
    pub under_water_runs: usize,
    /// Beside each run, whether it is a picture laid over the scene by its alpha - an
    /// alpha-blended billboard or decal: its colours are screen values and blend on the screen
    /// value (EFFECT-02-18). An alpha-blended mesh (a door leaf, a wall) is a lit body and
    /// blends in linear light. A run past the list's end is not one.
    pub over_screen: Vec<bool>,
    /// The effect lights this frame, in renderer space (the nearest few; EFFECT-01-01).
    pub lights: Vec<EffectLight>,
    /// Lighting Extreme's own lists (ours, RENDER-01-R34-xlight34-2); `None` at every other
    /// level. [`Self::lights`] stays as every level builds it.
    pub extreme: Option<ExtremeLights>,
    /// The triangles of the solid effect meshes whose effect casts a shadow
    /// ([`Emitted::shadow_draws`]): drawn into the sun's shadow map only. The camera's view
    /// does not cull them (a gate behind the eye still shades the ground in view).
    pub casters: Vec<FxVertex>,
    /// The solid faces among [`Self::vertices`], left unlit: the renderer lights them with the
    /// light of the frame it draws ([`Self::lit_vertices`]), so the batch, built on the app's
    /// thread, never reads a light the render thread is changing (RENDER-01-R45-det45-1).
    pub solid_faces: Vec<SolidFace>,
}

/// A light of Lighting Extreme's lists, with whether it is a fire's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClassedLight {
    pub light: EffectLight,
    /// A fire or a torch ([`super::eval::LightClass::fire`]): it may cast shadows.
    pub fire: bool,
    /// How strongly the light shows in the air (`crate::xvolume`; 0 = not at all), and how
    /// much taller than wide its column stands.
    pub volume: f32,
    pub stretch: f32,
}

/// What Lighting Extreme lights the world with (ours, owner 2026-12-08).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExtremeLights {
    /// Every standing light of the map (never culled to the view): the world light grid's.
    pub fixed: Vec<ClassedLight>,
    /// The lights that move or pass (spells, projectiles, burning, carried torches): the
    /// nearest [`MAX_EFFECT_LIGHTS`] in view.
    pub moving: Vec<ClassedLight>,
}

/// A light an effect puts in the scene: its centre (renderer space), its reach and its colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EffectLight {
    pub pos: [f32; 3],
    pub range: f32,
    /// Encoded rgb of one light draw (the fade is already in the rgb); the alpha is the ground
    /// stamp's code ([`super::eval::POOL_LIGHT`]).
    pub colour: [f32; 4],
    /// How many identical light draws this slot stands for. The engine appends one light entry
    /// per draw and merges none (EFFECT-01-05, 0x008A8430), so the shaders take
    /// `colour x draws`: a lit lantern's `NewMovie(2)` submits its light twice.
    pub draws: u32,
    /// The brightness the frame uniform multiplies this slot's colour by: 1, or an elf or dark
    /// elf lantern's in the Modern light (FX-01-R33-elflight33-1). The view test, the strength
    /// sort and the slot budget read the data's colour.
    pub boost: f32,
}

/// How much farther a world light (a building's lantern, a torch, the monument's fire: the
/// scene's own effects, [`Emitted::world_light`]) reaches in the Modern light with its point
/// lights on (O5-40, ours, the owner's modernisation; FX-01-4): the data's lantern reaches 3.1
/// units, a pool round its own wall; a real lantern lights the ground and the figures a few
/// metres off. The Classic and Original light keep the data's reach.
pub const MODERN_WORLD_LIGHT_REACH: f32 = 2.2;

/// The world lights' reach factor this frame: [`MODERN_WORLD_LIGHT_REACH`] in the Modern light
/// with its point lights on, else 1.
pub(super) fn world_light_reach() -> f32 {
    let modern = crate::lighting::lighting_mode() == crate::lighting::LightingMode::Modern
        && crate::quality::modern_point_lights();
    if modern {
        MODERN_WORLD_LIGHT_REACH
    } else {
        1.0
    }
}

/// An instance's [`EffectLight::boost`] from the frame's world-light factor
/// ([`world_light_reach`]: 1 at Low): the lantern's own where that factor applies
/// (FX-01-R33-elflight33-1), else 1.
fn light_boost(e: &Emitted<'_>, world_reach: f32) -> f32 {
    e.lantern_boost.filter(|_| world_reach > 1.0).unwrap_or(1.0)
}

/// Raise a spell's moving light to Lighting Extreme's minimum reach and gain (ours, owner
/// 2026-12-11, RENDER-02-19a): the data's spell reaches are 0.3..2 units (RENDER-02-16), too
/// small to light the ground round the caster, while the peak of our falloff does not fall
/// with the reach - the wider pool keeps its brightness. The gain lifts the dimmest colours,
/// held at full strength (1 a channel) so a spell never outshines a fire; the colour itself
/// (its hue) stays the data's. Both numbers are `xgi.*` rows (Lighting Extreme only).
fn raise_spell_light(light: &mut EffectLight) {
    use crate::xtune::{get, K};
    light.range = light.range.max(get(K::SpellLightReach));
    let gain = get(K::SpellLightGain);
    for channel in light.colour.iter_mut().take(3) {
        // Never below the data's own value: a channel already above 1 is not dimmed.
        *channel = (*channel * gain).min(channel.max(1.0));
    }
}

/// How many effect lights the scene's shaders take (the frame uniform's slots). The engine
/// stamped every light into its 512-texel map; our per-pixel sum used to take 16 (round 33), which
/// dropped most lanterns of a night town. Owner 2026-12-06: the **64 nearest** lights, nearest
/// first by the strength sort below, so a ~70-lantern view lights most of them. The standing
/// lights (a lantern's, a torch's, a monument's) take their share first: the original's map holds
/// every one of them, and a town's are not pushed out by a battle's spell flashes (lightsrc54).
pub const MAX_EFFECT_LIGHTS: usize = 64;

impl EffectBatch {
    pub fn is_empty(&self) -> bool {
        self.vertices.is_empty() && self.casters.is_empty()
    }

    /// The vertices as the frame lit by `light` draws them: every solid face's rgb times the
    /// light its normal takes (RENDER-02-11). Without a light (or without a solid face) they are
    /// the batch's own.
    pub fn lit_vertices(&self, light: Option<&SolidLight>) -> std::borrow::Cow<'_, [FxVertex]> {
        let Some(light) = light.filter(|_| !self.solid_faces.is_empty()) else {
            return std::borrow::Cow::Borrowed(&self.vertices);
        };
        let mut out = self.vertices.clone();
        for face in &self.solid_faces {
            let lit = lit_face(light, face.normal);
            let range = face.first as usize..face.first as usize + face.count as usize;
            for v in out.get_mut(range).unwrap_or_default() {
                for (ch, l) in v.colour.iter_mut().zip(lit) {
                    *ch *= l;
                }
            }
        }
        std::borrow::Cow::Owned(out)
    }

    /// Build the batch of everything `emitted` holds, seen by `camera` with the viewport's
    /// `aspect` (width / height). Every decal lies on a flat ground at its own frame's height;
    /// over a terrain use [`Self::build_on`].
    pub fn build(
        art: &EffectArt,
        emitted: &[Emitted<'_>],
        camera: &Camera,
        aspect: f32,
    ) -> EffectBatch {
        Self::build_on(art, emitted, camera, aspect, None)
    }

    /// [`Self::build`] with the decals laid over the drawn ground `ground` gives at a
    /// renderer-space `(x, z)` (EFFECT-02-17).
    pub fn build_on(
        art: &EffectArt,
        emitted: &[Emitted<'_>],
        camera: &Camera,
        aspect: f32,
        ground: Option<&dyn Fn(f32, f32) -> f32>,
    ) -> EffectBatch {
        let forward = (camera.target - camera.eye).normalize_or(Vec3::new(0.0, 0.0, 1.0));
        let right = camera
            .up
            .cross(forward)
            .normalize_or(Vec3::new(1.0, 0.0, 0.0));
        let up = forward.cross(right).normalize_or(Vec3::Y);
        let view_heading = camera_heading(forward, up);
        // The view's six clip planes: a piece whose sphere stands entirely outside them cannot
        // light a pixel (the GPU would clip every triangle), so it is not built at all. The
        // planes come from the camera the batch is drawn with ([`crate::gpu`]'s cull reads the
        // same ones). The lights below are kept whatever the geometry's visibility: a light
        // still lights the ground the camera sees.
        let planes = crate::gpu::frustum_planes(&camera.view_projection(aspect));
        // (blend, sort depth, vertex range in the arena) - the triangles land in one
        // shared arena instead of a heap Vec per piece (cpuframe-r46): a fight's batch
        // was hundreds of small allocations per frame, and the sort moved them all.
        let mut arena = PIECE_ARENA.with(|cell| std::mem::take(&mut *cell.borrow_mut()));
        arena.clear();
        let mut pieces: Vec<(Blend, f32, u32, u32, bool, bool)> = Vec::new();
        let mut casters: Vec<FxVertex> = Vec::new();
        // The solid faces, by their place in the arena (pushed in arena order).
        let mut faces: Vec<SolidFace> = Vec::new();
        for e in emitted {
            let under = e.under_water;
            for (index, d) in e.draws.iter().enumerate() {
                if let Draw::Mesh {
                    frame,
                    colour,
                    mesh,
                } = d
                {
                    if colour[3] > 0.0 && e.shadow_draws.iter().any(|r| r.contains(&index)) {
                        if let Some(m) = art.meshes.get(*mesh) {
                            for part in m.parts.iter().filter(|p| is_solid(p.blend)) {
                                let colour = part_colour(part, *colour);
                                mesh_part_unlit(part, frame, colour, &mut casters);
                            }
                        }
                    }
                }
                // Every adding part adds in gamma space (EFFECT-02-06): the world lights'
                // halos (RENDER-02-18) and the bindstone are no longer special.
                match d {
                    Draw::Billboard {
                        centre,
                        width,
                        height,
                        colour,
                        mesh,
                        heading,
                    } => {
                        let Some(m) = art.meshes.get(*mesh) else {
                            continue;
                        };
                        // Under our flame the effect's own adding quads step back
                        // (RENDER-01-R36-xlight36-3).
                        let mut colour = *colour;
                        if e.light_class.flame
                            && !super::glow::FLAME_MESHES.contains(mesh)
                            && art.adds(mesh)
                        {
                            colour[3] *= super::glow::ORIGINAL_SHARE;
                        }
                        let colour = &colour;
                        if *width <= 0.0 && *height <= 0.0 || colour[3] <= 0.0 {
                            continue;
                        }
                        let c = to_render(Vec3::from_array(*centre));
                        let depth = (c - camera.eye).dot(forward);
                        // The billboard's sphere: its centre, its widest extent times the
                        // mesh's own reach in the plane, and the slack.
                        let reach = m.plane_radius * width.abs().max(height.abs()) + CULL_SLACK;
                        if !crate::gpu::sphere_inside(&planes, c, reach) {
                            continue;
                        }
                        let (a, b) = m.plane;
                        let (across, along) =
                            rolled(right, up, *heading - view_heading, *width, *height);
                        for part in &m.parts {
                            let (start, count) =
                                billboard_part(part, (a, b), c, across, along, *colour, &mut arena);
                            let over = part.blend == Blend::Alpha;
                            pieces.push((part.blend, depth, start, count, under, over));
                        }
                    }
                    Draw::Mesh {
                        frame,
                        colour,
                        mesh,
                    }
                    | Draw::Decal {
                        frame,
                        colour,
                        mesh,
                    } => {
                        let Some(m) = art.meshes.get(*mesh) else {
                            continue;
                        };
                        if colour[3] <= 0.0 {
                            continue;
                        }
                        let decal = matches!(d, Draw::Decal { .. });
                        let c = to_render(Vec3::from_array(frame.pos));
                        let depth = (c - camera.eye).dot(forward);
                        // The mesh's sphere: the frame's origin, the mesh's own reach times the
                        // frame's largest axis scale (the frame may scale its vertices).
                        let scale = frame
                            .axis_length(0)
                            .max(frame.axis_length(1))
                            .max(frame.axis_length(2));
                        if !crate::gpu::sphere_inside(&planes, c, m.radius * scale + CULL_SLACK) {
                            continue;
                        }
                        // At Lighting Extreme a beam stretched far into the sky rises from its
                        // foot and fades (RENDER-01-R37-xlight37-1).
                        let beam = (!decal && super::glow::active())
                            .then(|| super::beam::Beam::of(frame, m.floor, camera))
                            .flatten();
                        for part in &m.parts {
                            let (start, count) = match &beam {
                                Some(beam) if part.blend != Blend::Opaque => {
                                    beam_part(part, frame, beam, *colour, &mut arena, &mut faces)
                                }
                                _ if decal => decal_part(part, frame, *colour, ground, &mut arena),
                                _ => mesh_part(part, frame, *colour, &mut arena, &mut faces),
                            };
                            let over = decal && part.blend == Blend::Alpha;
                            pieces.push((part.blend, depth, start, count, under, over));
                        }
                    }
                }
            }
        }
        // Order-independent blends first, then the alpha blends back to front.
        let order = |b: Blend| match b {
            Blend::Additive | Blend::AddOne | Blend::DestAdd => 0,
            _ => 1,
        };
        // The pieces under the water come first (they are drawn before the water surface).
        pieces.sort_by(|x, y| {
            y.4.cmp(&x.4)
                .then(order(x.0).cmp(&order(y.0)))
                .then(if order(x.0) == 1 {
                    y.1.total_cmp(&x.1)
                } else {
                    x.0.mode().cmp(&y.0.mode())
                })
        });
        let mut out = EffectBatch {
            vertices: Vec::with_capacity(arena.len()),
            casters,
            ..EffectBatch::default()
        };
        for (blend, _, start, count, under, over) in pieces {
            let first = out.vertices.len() as u32;
            if count == 0 {
                continue;
            }
            let range = start as usize..start as usize + count as usize;
            let tri = arena.get(range).unwrap_or_default();
            out.vertices.extend_from_slice(tri);
            // The piece's solid faces move with it.
            let from = faces.partition_point(|f| f.first < start);
            for face in faces
                .get(from..)
                .unwrap_or_default()
                .iter()
                .take_while(|f| f.first < start + count)
            {
                out.solid_faces.push(SolidFace {
                    first: first + (face.first - start),
                    ..*face
                });
            }
            // A run never spans the under-water / over-water boundary.
            let joins = (under || out.runs.len() > out.under_water_runs)
                && out.over_screen.last() == Some(&over);
            match out.runs.last_mut() {
                Some(run) if joins && run.0 == blend && run.1 + run.2 == first => run.2 += count,
                _ => {
                    out.runs.push((blend, first, count));
                    out.over_screen.push(over);
                }
            }
            if under {
                out.under_water_runs = out.runs.len();
            }
        }
        arena.clear();
        PIECE_ARENA.with(|cell| {
            if let Ok(mut pooled) = cell.try_borrow_mut() {
                std::mem::swap(&mut *pooled, &mut arena);
            }
        });
        // The spells' lights, nearest the eye first (`MAX_EFFECT_LIGHTS`).
        let world_reach = world_light_reach();
        // Lighting Extreme's lists come from the same light draws, split by whether they stand.
        let mut wide =
            (crate::quality::extreme_lights() && world_reach > 1.0).then(ExtremeLights::default);
        // The strongest effects' own light in the air, and the lights the data does not carry
        // (ours, RENDER-01-R36-xlight36-1/-2).
        // Which of the frame's lights stand where they are (a lantern's, a torch's, a monument's)
        // beside their slot in `out.lights`: the slot budget keeps those before the moving ones
        // (RENDER-02-LIGHTING, lightsrc54).
        let mut stands: Vec<bool> = Vec::new();
        for e in emitted {
            // A world light (a building's lantern, a torch: the scene's own effects) reaches
            // farther in the Modern light (O5-40, [`MODERN_WORLD_LIGHT_REACH`]).
            let reach = if e.world_light { world_reach } else { 1.0 };
            let boost = light_boost(e, world_reach);
            let class = e.light_class;
            let emission = (wide.is_some() && !class.haze).then(|| art.emission(&e.draws));
            let volume = emission.map_or(0.0, |m| {
                if class.flame {
                    super::glow::FLAME_VOLUME
                } else if class.fire {
                    m.volume().min(super::glow::FIRE_VOLUME)
                } else {
                    m.volume()
                        * if class.derive {
                            super::glow::GLOW_AIR
                        } else {
                            1.0
                        }
                }
            });
            let stretch = emission.map_or(1.0, |m| m.stretch);
            let flicker = class.flicker.unwrap_or(1.0);
            let mut shown = false;
            for light in &e.lights {
                if light.range <= 0.0 || light.colour[3] <= 0.0 {
                    continue;
                }
                let p = to_render(Vec3::from_array(light.pos));
                let one = EffectLight {
                    pos: p.to_array(),
                    range: light.range * reach,
                    colour: light.colour,
                    draws: 1,
                    boost,
                };
                out.lights.push(one);
                stands.push(class.fixed);
                if let Some(wide) = &mut wide {
                    // A script's standing fire (`SetEffect`'s campfire) is no world light, so
                    // it keeps the data's reach below Extreme; at Extreme it lights the camp
                    // as far as a map's torch does (RENDER-01-R34-xlight34-2).
                    let mut light = one;
                    if e.light_class.fixed && e.light_class.fire && !e.world_light {
                        light.range *= world_reach;
                    }
                    // A spell's moving light is small in the data (ice 0.3, poison 0.6, a
                    // cast mark 1: RENDER-02-16): at Extreme it gets a minimum reach and a
                    // gain, so a cast lights the ground round the caster and its target
                    // (RENDER-02-19a, ours, owner 2026-12-11).
                    if class.spell && !class.fixed {
                        raise_spell_light(&mut light);
                    }
                    for channel in light.colour.iter_mut().take(3) {
                        *channel *= flicker;
                    }
                    // A fire's light hangs at the top of its flame, not among its embers
                    // (RENDER-01-R35-xlight35-1; renderer space is y up).
                    if let Some(top) = e.light_class.flame_top {
                        light.pos[1] = light.pos[1].max(top);
                    }
                    // The first light of a strong effect carries its column.
                    let classed = ClassedLight {
                        light,
                        fire: e.light_class.fire,
                        volume: if shown { 0.0 } else { volume },
                        stretch,
                    };
                    shown = true;
                    if e.light_class.fixed {
                        wide.fixed.push(classed);
                    } else {
                        wide.moving.push(classed);
                    }
                }
            }
            // An effect with no light of its own in the data gives one from what it adds to
            // the picture (RENDER-01-R36-xlight36-1).
            let (Some(wide), Some(emission)) = (&mut wide, emission) else {
                continue;
            };
            let at = class.anchor.unwrap_or(emission.centre);
            let Some(light) = super::glow::derived_light(&emission, &class, at) else {
                continue;
            };
            let mut colour = light.colour;
            for channel in colour.iter_mut().take(3) {
                *channel *= flicker;
            }
            let classed = ClassedLight {
                light: EffectLight {
                    pos: to_render(Vec3::from_array(light.pos)).to_array(),
                    // A standing glow lights its place as far as a map's torch does, and
                    // always down to the ground under it.
                    range: if class.fixed {
                        let down = super::glow::HANG_REACH * class.hang.max(0.0);
                        (light.range * world_reach)
                            .max(down.min(super::glow::REACH_MAX * world_reach))
                    } else {
                        light.range
                    },
                    colour,
                    draws: 1,
                    boost: 1.0,
                },
                fire: class.fire,
                volume,
                stretch,
            };
            if class.fixed {
                wide.fixed.push(classed);
            } else {
                wide.moving.push(classed);
            }
        }
        // The view test (ours, round 33): a light off the camera's view used to take a slot
        // from a visible one — the eye-distance sort alone kept the nearest few, whatever they
        // lit, so panning the camera made lights pop out. Keep a light when its sphere (its
        // centre, its own reach) can touch the view pyramid: the clip window widened by the
        // reach, and the half-widths at the light's depth widened the same way.
        let tan_v = (camera.fov_y_radians() * 0.5).tan();
        let tan_h = tan_v * aspect;
        let in_view = |light: &EffectLight| {
            let v = Vec3::from_array(light.pos) - camera.eye;
            let depth = v.dot(forward);
            if depth + light.range < camera.near || depth - light.range > camera.far {
                return false;
            }
            let half_w = tan_h * depth.max(0.0) + light.range;
            let half_h = tan_v * depth.max(0.0) + light.range;
            v.dot(right).abs() <= half_w && v.dot(up).abs() <= half_h
        };
        // The slots the scene's shaders take: the strongest lights for the eye's neighbourhood
        // (ours, RENDER-02: the light an effect carries grows with its colour and its own
        // reach, so a spell's pool beats a faint sparkle's, not the reverse; ties break on the
        // position, so the same set sorts the same way each frame).
        let strength = |light: &EffectLight| {
            let [r, g, b, _] = light.colour;
            crate::math::luminance([r, g, b])
        };
        let nearest_first = |a: &EffectLight, b: &EffectLight| {
            let da = (Vec3::from_array(a.pos) - camera.eye).length();
            let db = (Vec3::from_array(b.pos) - camera.eye).length();
            let sa = da * da / (strength(a) * a.range).max(1e-3);
            let sb = db * db / (strength(b) * b.range).max(1e-3);
            sa.total_cmp(&sb)
                .then(a.pos[0].total_cmp(&b.pos[0]))
                .then(a.pos[2].total_cmp(&b.pos[2]))
        };
        // A light object inside a movie reaches the same point once per particle. The engine
        // keeps every one of those draws (EFFECT-01-05: nothing merges them), so one slot takes
        // them all and counts them; dropping the repeats left a lantern at half its light.
        let same_light = |next: &EffectLight, kept: &EffectLight| {
            let d = Vec3::from_array(next.pos) - Vec3::from_array(kept.pos);
            d.length() < 0.1
                && next.range.to_bits() == kept.range.to_bits()
                && next.colour.map(f32::to_bits) == kept.colour.map(f32::to_bits)
                && next.boost.to_bits() == kept.boost.to_bits()
        };
        let merge = |next: &mut EffectLight, kept: &mut EffectLight| {
            let same = same_light(next, kept);
            if same {
                kept.draws += next.draws;
            }
            same
        };
        // The slots: the standing lights first (the original's light map holds every one of
        // them, RENDER-02-14), then the nearest moving ones - the engine's own order is the
        // map's, not the eye's. Within each share the strength sort decides, so a town's
        // lanterns are not pushed out by a battle's spell flashes.
        let lights = std::mem::take(&mut out.lights);
        let mut rows: Vec<(EffectLight, bool)> = lights
            .into_iter()
            .enumerate()
            .map(|(i, light)| (light, stands.get(i).copied().unwrap_or(false)))
            .collect();
        rows.retain(|(light, _)| in_view(light));
        rows.sort_by(|a, b| nearest_first(&a.0, &b.0));
        rows.dedup_by(|next, kept| {
            let same = merge(&mut next.0, &mut kept.0);
            if same {
                kept.1 |= next.1;
            }
            same
        });
        // Stable: each share keeps the strength order above.
        rows.sort_by_key(|(_, standing)| !*standing);
        rows.truncate(MAX_EFFECT_LIGHTS);
        out.lights = rows.into_iter().map(|(light, _)| light).collect();
        if let Some(wide) = &mut wide {
            let classed = |next: &mut ClassedLight, kept: &mut ClassedLight| {
                let same = merge(&mut next.light, &mut kept.light);
                if same {
                    kept.fire |= next.fire;
                    kept.volume = kept.volume.max(next.volume);
                }
                same
            };
            // The standing lights keep their own order (the map's), whatever the camera does.
            wide.fixed.dedup_by(classed);
            wide.moving.retain(|l| in_view(&l.light));
            wide.moving
                .sort_by(|a, b| nearest_first(&a.light, &b.light));
            wide.moving.dedup_by(classed);
            wide.moving.truncate(MAX_EFFECT_LIGHTS);
        }
        out.extreme = wide;
        out
    }
}

/// The colour a script gives, made linear for the sRGB target (the alpha stays).
fn linear(c: [f32; 4], opacity: f32) -> [f32; 4] {
    let l = |v: f32| v.max(0.0).powf(crate::math::DISPLAY_GAMMA);
    [l(c[0]), l(c[1]), l(c[2]), (c[3] * opacity).clamp(0.0, 1.0)]
}

/// The camera's heading in the effects' convention ([`super::movie::Frame::heading`]): the turn of
/// its view direction in the ground plane, counter-clockwise from north (game space, z up; the
/// renderer's space is x, height, y). A view straight down takes the screen's up instead.
fn camera_heading(forward: Vec3, up: Vec3) -> f32 {
    let ground = |v: Vec3| (v.x, v.z);
    let (x, y) = ground(forward);
    let (x, y) = if x * x + y * y > 1e-8 {
        (x, y)
    } else {
        ground(up)
    };
    (-x).atan2(y)
}

/// A billboard's two edge vectors, rolled in the view plane by `roll` radians (EFFECT-01-06b:
/// 0x0093EC00 turns the quad by the difference between the frame's heading and the camera's;
/// positive turns the width towards the screen's up, as a counter-clockwise turn of the ground seen
/// from above does).
fn rolled(right: Vec3, up: Vec3, roll: f32, width: f32, height: f32) -> (Vec3, Vec3) {
    if !roll.is_finite() || roll == 0.0 {
        return (right.scale(width), up.scale(height));
    }
    let (s, c) = roll.sin_cos();
    let across = right.scale(c) + up.scale(s);
    let along = up.scale(c) - right.scale(s);
    (across.scale(width), along.scale(height))
}

/// Whether a part adds light: the material modes `Additive` (`SRCALPHA, ONE`) and `ONE_ONE`
/// (RENDER-01-03, 0x00AFA610). The original adds them into its gamma-encoded 8-bit target;
/// ours adds them the same way ([`gamma_add`], EFFECT-02-06), so their vertices carry the
/// script's colour as it is, not made linear.
pub fn is_gamma_add(blend: Blend) -> bool {
    matches!(blend, Blend::Additive | Blend::AddOne)
}

/// A part's colour: the script's, times the look's tint. An adding part
/// ([`is_gamma_add`]) keeps it as a screen value (the shader adds it in gamma space); every
/// other part is made linear for the linear target.
fn part_colour(part: &Part, colour: [f32; 4]) -> [f32; 4] {
    if is_gamma_add(part.blend) {
        return screen_colour(part, colour);
    }
    let [r, g, b, a] = colour;
    let [tr, tg, tb] = part.tint;
    linear([r * tr, g * tg, b * tb, a], part.opacity)
}

/// A part's colour kept as a screen value: the script's, times the look's tint.
fn screen_colour(part: &Part, colour: [f32; 4]) -> [f32; 4] {
    let [r, g, b, a] = colour;
    let [tr, tg, tb] = part.tint;
    let a = (a * part.opacity).clamp(0.0, 1.0);
    [r * tr, g * tg, b * tb, a]
}

/// The colour of a billboard or decal part: a screen value for the adding and the alpha-blended
/// ones, which blend on the screen value (EFFECT-02-06, -18), else as [`part_colour`].
fn picture_colour(part: &Part, colour: [f32; 4]) -> [f32; 4] {
    if part.blend == Blend::Alpha {
        return screen_colour(part, colour);
    }
    part_colour(part, colour)
}

/// What the original's alpha blend leaves of the linear picture `dst` under a part of screen
/// colour `over` and coverage `alpha` (EFFECT-02-18): the blend works on the 8-bit target's
/// screen values. The light above white keeps the share the part lets through.
pub fn gamma_over(dst: [f32; 3], over: [f32; 3], alpha: f32) -> [f32; 3] {
    let a = alpha.clamp(0.0, 1.0);
    let mut out = [0.0; 3];
    for ((o, d), c) in out.iter_mut().zip(dst).zip(over) {
        let screen = linear_to_screen(d) * (1.0 - a) + c.clamp(0.0, 1.0) * a;
        *o = screen_to_linear(screen) + (d - 1.0).max(0.0) * (1.0 - a);
    }
    out
}

/// The sRGB transfer of an 8-bit screen value `g` (0..1) to linear light: what our sRGB
/// target stores for the byte the original's target would hold.
pub fn screen_to_linear(g: f32) -> f32 {
    let g = g.clamp(0.0, 1.0);
    if g <= 0.04045 {
        g / 12.92
    } else {
        ((g + 0.055) / 1.055).powf(2.4)
    }
}

/// The screen value (0..1) of linear light `l` (clamped to the 8-bit range).
pub fn linear_to_screen(l: f32) -> f32 {
    let l = l.clamp(0.0, 1.0);
    if l <= 0.003_130_8 {
        l * 12.92
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    }
}

/// The original's add (EFFECT-02-06): `add` (the summed screen values of the adding parts,
/// `texel x colour x alpha`) added to the screen value of the linear picture `dst`, clipped at
/// white as an 8-bit target clips, and taken back to linear. A pixel already above white (the
/// HDR target) keeps its value: the add never darkens. The composite shader computes the same.
pub fn gamma_add(dst: [f32; 3], add: [f32; 3]) -> [f32; 3] {
    let mut out = [0.0; 3];
    for ((o, d), a) in out.iter_mut().zip(dst).zip(add) {
        let screen = (linear_to_screen(d) + a.max(0.0)).min(1.0);
        *o = screen_to_linear(screen).max(d);
    }
    out
}

fn billboard_part(
    part: &Part,
    (a, b): (usize, usize),
    at: Vec3,
    right: Vec3,
    up: Vec3,
    colour: [f32; 4],
    out: &mut Vec<FxVertex>,
) -> (u32, u32) {
    let start = out.len() as u32;
    let colour = picture_colour(part, colour);
    for i in &part.indices {
        let p = part.positions.get(*i as usize).copied();
        let uv = part.uvs.get(*i as usize).copied();
        let (Some(p), Some(uv)) = (p, uv) else {
            continue;
        };
        let (Some(pa), Some(pb)) = (p.get(a), p.get(b)) else {
            continue;
        };
        let w = at + right.scale(*pa) + up.scale(*pb);
        out.push(FxVertex {
            position: w.to_array(),
            uv,
            colour,
            layer: part.layer as f32,
            fog: billboard_fog(part.blend),
        });
    }
    (start, out.len() as u32 - start)
}

/// The scene's light on an effect mesh that is a solid world object (RENDER-02-11, ours): the
/// stone gates' door leaves, walls, palisades and portal frames are effect meshes, and the
/// effect pass draws them with their script colour only, flat grey beside the lit pylon. A
/// part drawn opaque or alpha-blended (not a particle's additive/multiplicative modes) takes the
/// objects' own vertex light - `min(ambient + directed * max(n.L, 0), cap) * gain`, toned by the
/// frame's exponent - per triangle. The batch keeps such a face unlit and names it
/// ([`EffectBatch::solid_faces`]); the renderer lights it with the light of the frame that draws
/// the batch ([`EffectBatch::lit_vertices`], RENDER-01-R45-det45-1). Without a light (headless)
/// the mesh keeps its script colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SolidLight {
    pub ambient: [f32; 3],
    pub directed: [f32; 3],
    /// Towards the sun, render axes (y up).
    pub sun_dir: [f32; 3],
    /// The object light's cap (1 in the Original light).
    pub cap: f32,
    /// The doubling gain (`lighting::OBJECT_GAIN` in the Original light).
    pub gain: f32,
    /// The tone exponent (2.2 Original, the Modern light's own).
    pub exponent: f32,
}

/// A run of a batch's vertices that a solid face owns: the scene's light multiplies their rgb
/// by the face's own light ([`SolidLight`]) when the frame that draws the batch is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SolidFace {
    /// The first vertex and how many follow (a mesh triangle's 3, a beam triangle's slices).
    pub first: u32,
    pub count: u32,
    /// The face's normal, render axes (y up), unit length.
    pub normal: [f32; 3],
}

/// The unit normal of the face with corners `a`, `b`, `c` (up for a degenerate one).
fn face_normal(a: Vec3, b: Vec3, c: Vec3) -> [f32; 3] {
    (b - a).cross(c - a).normalize_or(Vec3::Y).to_array()
}

/// Whether a part is a solid surface the scene lights (not a particle's glow).
fn is_solid(blend: Blend) -> bool {
    matches!(blend, Blend::Opaque | Blend::Alpha)
}

/// The vertex light of a face with render-space normal `n`.
fn face_light(light: &SolidLight, n: Vec3) -> [f32; 3] {
    let facing = n
        .dot(Vec3::from_array(light.sun_dir).normalize_or(Vec3::Y))
        .max(0.0);
    let mut out = [0.0; 3];
    for (k, o) in out.iter_mut().enumerate() {
        let a = light.ambient.get(k).copied().unwrap_or(0.0);
        let d = light.directed.get(k).copied().unwrap_or(0.0);
        *o = ((a + d * facing).min(light.cap) * light.gain)
            .max(0.0)
            .powf(light.exponent);
    }
    out
}

/// A mesh's triangles in `frame`.
fn mesh_part(
    part: &Part,
    frame: &Frame,
    colour: [f32; 4],
    out: &mut Vec<FxVertex>,
    faces: &mut Vec<SolidFace>,
) -> (u32, u32) {
    let start = out.len();
    let colour = part_colour(part, colour);
    mesh_part_unlit(part, frame, colour, out);
    if !is_solid(part.blend) {
        return part_range(start, out.len());
    }
    // A solid mesh is drawn by the same element class as every other object's mesh, so it
    // takes the frame's fog (RENDER-01-80).
    for v in out.iter_mut().skip(start) {
        v.fog = FOG_COLOUR;
    }
    // Each triangle takes the scene's light by its own face when its frame is drawn.
    let Some(slice) = out.get(start..) else {
        return part_range(start, out.len());
    };
    for (k, tri) in slice.chunks(3).enumerate() {
        let [a, b, c] = tri else {
            continue;
        };
        faces.push(SolidFace {
            first: (start + k * 3) as u32,
            count: 3,
            normal: face_normal(
                Vec3::from_array(a.position),
                Vec3::from_array(b.position),
                Vec3::from_array(c.position),
            ),
        });
    }
    part_range(start, out.len())
}

/// The light a solid face with unit normal `n` takes. A door leaf is seen from both sides: the
/// face towards the sun takes the light.
fn lit_face(light: &SolidLight, n: [f32; 3]) -> [f32; 3] {
    let n = Vec3::from_array(n);
    let n = if n.dot(Vec3::from_array(light.sun_dir)) < 0.0 && n.y.abs() < 0.2 {
        n.scale(-1.0)
    } else {
        n
    };
    face_light(light, n)
}

/// The `(start, count)` a part builder returns, in vertex counts.
fn part_range(start: usize, len: usize) -> (u32, u32) {
    (start as u32, len.saturating_sub(start) as u32)
}

/// A tall beam's triangles in `frame`, cut into bands and faded (`super::beam`).
fn beam_part(
    part: &Part,
    frame: &Frame,
    beam: &super::beam::Beam,
    colour: [f32; 4],
    out: &mut Vec<FxVertex>,
    faces: &mut Vec<SolidFace>,
) -> (u32, u32) {
    let start = out.len();
    let colour = part_colour(part, colour);
    for [a, b, c] in part.indices.as_chunks::<3>().0 {
        let corner = |i: &u32| {
            let p = part.positions.get(*i as usize).copied()?;
            let uv = part.uvs.get(*i as usize).copied()?;
            Some((p, uv))
        };
        let (Some(a), Some(b), Some(c)) = (corner(a), corner(b), corner(c)) else {
            continue;
        };
        // An alpha-blended beam is lit and fogged as `mesh_part` does it, by the whole face:
        // every slice of the face takes the face's light when its frame is drawn.
        let solid = is_solid(part.blend);
        let first = out.len();
        beam.slice([a, b, c], |local, uv| {
            let w = frame.point(local);
            let at = to_render(Vec3::from_array(w));
            let mut colour = colour;
            colour[3] *= beam.fade(w[2], at);
            out.push(FxVertex {
                position: at.to_array(),
                uv,
                colour,
                layer: part.layer as f32,
                fog: if solid { FOG_COLOUR } else { FOG_NONE },
            });
        });
        if solid && out.len() > first {
            let [pa, pb, pc] = [a, b, c].map(|(p, _)| to_render(Vec3::from_array(frame.point(p))));
            faces.push(SolidFace {
                first: first as u32,
                count: (out.len() - first) as u32,
                normal: face_normal(pa, pb, pc),
            });
        }
    }
    part_range(start, out.len())
}

fn mesh_part_unlit(part: &Part, frame: &Frame, colour: [f32; 4], out: &mut Vec<FxVertex>) {
    for i in &part.indices {
        let p = part.positions.get(*i as usize).copied();
        let uv = part.uvs.get(*i as usize).copied();
        let (Some(p), Some(uv)) = (p, uv) else {
            continue;
        };
        out.push(FxVertex {
            position: to_render(Vec3::from_array(frame.point(p))).to_array(),
            uv,
            colour,
            layer: part.layer as f32,
            fog: FOG_NONE,
        });
    }
}

/// Where a decal frame puts a quad's corner `(x, z)`, game space: the engine takes the size from
/// the length of the frame's y axis alone and the turn from that axis' heading, so a tilt or an
/// uneven scale never lifts or squeezes the decal (0x008B2D00).
fn decal_corner(frame: &Frame, (x, z): (f32, f32)) -> (f32, f32) {
    let size = frame.axis_length(1);
    let y = Vec3::from_array(frame.axis(1)).normalize_or(Vec3::Y);
    let cos = y.y.clamp(-1.0, 1.0);
    let sin = (1.0 - cos * cos).sqrt() * if y.x > 0.0 { 1.0 } else { -1.0 };
    (
        frame.pos[0] + (x * cos + z * sin) * size,
        frame.pos[1] + (z * cos - x * sin) * size,
    )
}

/// The most height samples a side the ground rectangle `lo..hi` covers (0x0094B650).
fn decal_samples(lo: (f32, f32), hi: (f32, f32)) -> f32 {
    let cells = |lo: f32, hi: f32| (hi / CELL_SIZE).ceil() - (lo / CELL_SIZE).floor();
    cells(lo.0, hi.0).max(cells(lo.1, hi.1)) + 1.0
}

/// A decal's quad on the ground (EFFECT-02-17): cut along the terrain's own triangles and laid on
/// them, or flat at the frame's height without a `ground`. A small one's colour is doubled.
fn decal_part(
    part: &Part,
    frame: &Frame,
    colour: [f32; 4],
    ground: Option<&dyn Fn(f32, f32) -> f32>,
    out: &mut Vec<FxVertex>,
) -> (u32, u32) {
    let start = out.len();
    let corner = |i: &u32| {
        let p = part.positions.get(*i as usize)?;
        let uv = part.uvs.get(*i as usize).copied()?;
        Some((decal_corner(frame, (p[0], p[2])), uv))
    };
    let (mut lo, mut hi) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
    for ((x, y), _) in part.indices.iter().filter_map(corner) {
        lo = (lo.0.min(x), lo.1.min(y));
        hi = (hi.0.max(x), hi.1.max(y));
    }
    let gain = if decal_samples(lo, hi) < DECAL_GRID {
        2.0
    } else {
        1.0
    };
    let colour = picture_colour(
        part,
        [
            colour[0] * gain,
            colour[1] * gain,
            colour[2] * gain,
            colour[3],
        ],
    );
    for [a, b, c] in part.indices.as_chunks::<3>().0 {
        let (Some(a), Some(b), Some(c)) = (corner(a), corner(b), corner(c)) else {
            continue;
        };
        let mut push = |(x, z): (f32, f32), uv: [f32; 2]| {
            let height = ground.map_or(frame.pos[2], |g| g(x, z));
            out.push(FxVertex {
                position: [x, height + DECAL_LIFT, z],
                uv,
                colour,
                layer: part.layer as f32,
                fog: FOG_NONE_CLIPPED,
            });
        };
        if ground.is_none() {
            for (at, uv) in [a, b, c] {
                push(at, uv);
            }
            continue;
        }
        ground_pieces([a.0, b.0, c.0], |piece| {
            let mut fan = |&(at, w): &((f32, f32), [f32; 3])| {
                let mix = |k: usize| {
                    [a.1, b.1, c.1]
                        .iter()
                        .zip(w)
                        .map(|(uv, w)| uv.get(k).copied().unwrap_or(0.0) * w)
                        .sum::<f32>()
                };
                push(at, [mix(0), mix(1)]);
            };
            let Some((first, rest)) = piece.split_first() else {
                return;
            };
            for pair in rest.windows(2) {
                fan(first);
                pair.iter().for_each(&mut fan);
            }
        });
    }
    part_range(start, out.len())
}

// ---- the GPU side -----------------------------------------------------------------------

const FX_WGSL: &str = r#"
// `eye` (xyz), the frame's fog (`COMMON_WGSL`'s `fog_colour`, `fog_a`, `fog_b`). In the shadow
// pass `view_proj` is the sun box's matrix and the fog is unused.
struct Uniform {
    view_proj: mat4x4<f32>,
    eye: vec4<f32>,
    fog_colour: vec4<f32>,
    fog_a: vec4<f32>,
    fog_b: vec4<f32>,
};
@group(0) @binding(0) var<uniform> u: Uniform;
@group(0) @binding(1) var layers0: texture_2d_array<f32>;
@group(0) @binding(2) var layers1: texture_2d_array<f32>;
@group(0) @binding(3) var layers2: texture_2d_array<f32>;
@group(0) @binding(4) var layers3: texture_2d_array<f32>;
@group(0) @binding(5) var layer_sampler: sampler;

struct VsIn {
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) colour: vec4<f32>,
    @location(3) layer: f32,
    @location(4) fog: f32,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) colour: vec4<f32>,
    @location(2) @interpolate(flat) layer: i32,
    @location(3) world: vec3<f32>,
    @location(4) @interpolate(flat) fog: f32,
};

@vertex
fn vs_fx(in: VsIn) -> VsOut {
    var out: VsOut;
    out.clip = u.view_proj * vec4<f32>(in.position, 1.0);
    out.uv = in.uv;
    out.colour = in.colour;
    out.layer = i32(in.layer + 0.5);
    out.world = in.position;
    out.fog = in.fog;
    return out;
}

fn texel(in: VsOut) -> vec4<f32> {
    // The tier picks the array; the gradients are taken before the branch so the mip level is
    // the one a plain sample would choose.
    let tier = in.layer / 1024;
    let index = in.layer % 1024;
    let dx = dpdx(in.uv);
    let dy = dpdy(in.uv);
    var t: vec4<f32>;
    if (tier == 0) {
        t = textureSampleGrad(layers0, layer_sampler, in.uv, index, dx, dy);
    } else if (tier == 1) {
        t = textureSampleGrad(layers1, layer_sampler, in.uv, index, dx, dy);
    } else if (tier == 2) {
        t = textureSampleGrad(layers2, layer_sampler, in.uv, index, dx, dy);
    } else {
        t = textureSampleGrad(layers3, layer_sampler, in.uv, index, dx, dy);
    }
    return t;
}

// The world shaders' fog (`COMMON_WGSL`'s `fog_visibility` and `apply_fog`): the curve through
// (a, 1), (b, c), (d, e), mixed in the encoded space towards the part's fog target - the
// frame's colour (mode 1), black (2), white (3) or grey (4), by the part's blend.
fn fogged(colour: vec3<f32>, world: vec3<f32>, mode: f32) -> vec3<f32> {
    if (u.fog_colour.w < 0.5) {
        return colour;
    }
    let encoded = pow(max(colour, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.2));
    return pow(fogged_screen(encoded, world, mode), vec3<f32>(2.2));
}

// The same on a screen value.
fn fogged_screen(encoded: vec3<f32>, world: vec3<f32>, mode: f32) -> vec3<f32> {
    if (u.fog_colour.w < 0.5) {
        return encoded;
    }
    let dist = distance(world, u.eye.xyz);
    let a = u.fog_a.x;
    let b = u.fog_a.y;
    let c = u.fog_a.z;
    let d = u.fog_a.w;
    let e = u.fog_b.x;
    var v: f32;
    if (dist < b) {
        v = 1.0 + (c - 1.0) * (dist - a) / max(b - a, 0.001);
    } else {
        v = c + (e - c) * (dist - b) / max(d - b, 0.001);
    }
    v = clamp(v, 0.0, 1.0);
    if (v >= 1.0) {
        return encoded;
    }
    var toward = u.fog_colour.rgb;
    if (mode > 3.5) {
        toward = vec3<f32>(0.5);
    } else if (mode > 2.5) {
        toward = vec3<f32>(1.0);
    } else if (mode > 1.5) {
        toward = vec3<f32>(0.0);
    }
    return mix(toward, encoded, v);
}

@fragment
fn fs_fx(in: VsOut) -> @location(0) vec4<f32> {
    let c = texel(in) * in.colour;
    if (c.a <= 0.002) {
        discard;
    }
    if (in.fog > 0.5) {
        return vec4<f32>(fogged(c.rgb, in.world, in.fog), c.a);
    }
    return c;
}

// The sun's depth pass over the casting meshes: the object shadow pass's half-alpha test.
@fragment
fn fs_fx_shadow(in: VsOut) {
    if (texel(in).a * in.colour.a < 0.5) {
        discard;
    }
}

fn screen_to_linear(g: vec3<f32>) -> vec3<f32> {
    let s = clamp(g, vec3<f32>(0.0), vec3<f32>(1.0));
    return select(pow((s + 0.055) / 1.055, vec3<f32>(2.4)), s / 12.92, s <= vec3<f32>(0.04045));
}

// The adding parts' screen value: the texel (bound unconverted, as the original's target
// takes it) times the colour, times the alpha for `SRCALPHA, ONE` (EFFECT-02-06).
fn screen_add(in: VsOut, by_alpha: bool) -> vec3<f32> {
    let t = texel(in);
    let a = t.a * in.colour.a;
    if (a <= 0.002) {
        discard;
    }
    var s = t.rgb * in.colour.rgb;
    if (in.fog < -0.5) {
        s = min(s, vec3<f32>(1.0));
    }
    if (by_alpha) {
        s = s * a;
    }
    return s;
}

// Drawn inside the scene pass (under the water, or single-sampled): the screen value over
// black, added in linear light - exact over a dark ground (EFFECT-02-06's fallback).
@fragment
fn fs_screen_add(in: VsOut) -> @location(0) vec4<f32> {
    return vec4<f32>(screen_to_linear(screen_add(in, true)), 0.0);
}

@fragment
fn fs_screen_one(in: VsOut) -> @location(0) vec4<f32> {
    return vec4<f32>(screen_to_linear(screen_add(in, false)), 0.0);
}

// An alpha-blended billboard's or decal's screen value and coverage (EFFECT-02-18).
fn screen_over(in: VsOut) -> vec4<f32> {
    let t = texel(in);
    let a = t.a * in.colour.a;
    if (a <= 0.002) {
        discard;
    }
    let s = min(t.rgb * in.colour.rgb, vec3<f32>(1.0));
    if (in.fog > 0.5) {
        return vec4<f32>(fogged_screen(s, in.world, in.fog), a);
    }
    return vec4<f32>(s, a);
}

// Drawn inside the scene pass (under the water, or single-sampled): blended in linear light.
@fragment
fn fs_screen_over(in: VsOut) -> @location(0) vec4<f32> {
    let o = screen_over(in);
    return vec4<f32>(screen_to_linear(o.rgb), o.a);
}

// The gamma-space accumulation (EFFECT-02-06): the screen values summed into the add target,
// weighted by the share of the pixel's depth samples the piece lies in front of (the scene
// pass's depth test, done here because the add target has one sample).
@group(1) @binding(0) var scene_depth: texture_depth_multisampled_2d;

// The depth is the piece's own at each sample's place (the standard pattern of four), as the
// scene pass's rasteriser takes it: a decal a centimetre over a slanting ground would lose the
// samples whose ground stands higher than its middle.
fn coverage(p: vec4<f32>) -> f32 {
    let xy = vec2<i32>(p.xy);
    let n = textureNumSamples(scene_depth);
    let slope = vec2<f32>(dpdx(p.z), dpdy(p.z));
    var at = array<vec2<f32>, 4>(
        vec2<f32>(-0.125, -0.375), vec2<f32>(0.375, -0.125),
        vec2<f32>(-0.375, 0.125), vec2<f32>(0.125, 0.375));
    var inside = 0.0;
    for (var i = 0u; i < n; i = i + 1u) {
        var z = p.z;
        if (n == 4u) {
            z = z + dot(slope, at[i]);
        }
        if (z <= textureLoad(scene_depth, xy, i32(i))) {
            inside = inside + 1.0;
        }
    }
    return inside / f32(max(n, 1u));
}

@fragment
fn fs_glow_add(in: VsOut) -> @location(0) vec4<f32> {
    let s = screen_add(in, true);
    let k = coverage(in.clip);
    if (k <= 0.0) {
        discard;
    }
    return vec4<f32>(s * k, 0.0);
}

// An alpha-blended piece over the target: its share of the screen value goes in, what lay there
// and the target's alpha - how much of the scene still shows - are thinned by its coverage.
@fragment
fn fs_glow_over(in: VsOut) -> @location(0) vec4<f32> {
    let o = screen_over(in);
    let a = o.a * coverage(in.clip);
    if (a <= 0.0) {
        discard;
    }
    return vec4<f32>(o.rgb * a, a);
}

@fragment
fn fs_glow_one(in: VsOut) -> @location(0) vec4<f32> {
    let s = screen_add(in, false);
    let k = coverage(in.clip);
    if (k <= 0.0) {
        discard;
    }
    return vec4<f32>(s * k, 0.0);
}
"#;

/// The composite of the gamma-space blends (EFFECT-02-06, -18): the target holds the screen value
/// `A` the parts put down and, in its alpha, the share `T` of the scene they let through. Each
/// sample `D` of the scene becomes `linear(min(screen(D) * T + A, 1))`, the light above white
/// keeping its share, and their mean replaces the resolved picture. With one kind of part alone
/// the same as [`gamma_add`] and [`gamma_over`].
const COMPOSE_WGSL: &str = r#"
@group(0) @binding(0) var scene: texture_multisampled_2d<f32>;
@group(0) @binding(1) var added: texture_2d<f32>;

@vertex
fn vs_full(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let x = f32((i << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(i & 2u) * 2.0 - 1.0;
    return vec4<f32>(x, y, 0.0, 1.0);
}

fn screen_to_linear(g: vec3<f32>) -> vec3<f32> {
    let s = clamp(g, vec3<f32>(0.0), vec3<f32>(1.0));
    return select(pow((s + 0.055) / 1.055, vec3<f32>(2.4)), s / 12.92, s <= vec3<f32>(0.04045));
}

fn linear_to_screen(l: vec3<f32>) -> vec3<f32> {
    let s = clamp(l, vec3<f32>(0.0), vec3<f32>(1.0));
    return select(1.055 * pow(s, vec3<f32>(1.0 / 2.4)) - 0.055, s * 12.92, s <= vec3<f32>(0.0031308));
}

@fragment
fn fs_compose(@builtin(position) p: vec4<f32>) -> @location(0) vec4<f32> {
    let xy = vec2<i32>(p.xy);
    let put = textureLoad(added, xy, 0);
    if (all(put == vec4<f32>(0.0, 0.0, 0.0, 1.0))) {
        discard;
    }
    let n = textureNumSamples(scene);
    var sum = vec3<f32>(0.0);
    for (var i = 0u; i < n; i = i + 1u) {
        let d = max(textureLoad(scene, xy, i32(i)).rgb, vec3<f32>(0.0));
        let s = min(linear_to_screen(d) * put.a + put.rgb, vec3<f32>(1.0));
        sum = sum + screen_to_linear(s) + max(d - vec3<f32>(1.0), vec3<f32>(0.0)) * put.a;
    }
    return vec4<f32>(sum / f32(max(n, 1u)), 1.0);
}
"#;

/// The add target's format: 8 bits a channel, as the original's target (the sum clips at 1,
/// where the screen clips anyway).
const ADD_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// The `One, One` blend of the adding draws (the alpha is left as it is).
fn add_blend() -> wgpu::BlendState {
    let one = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::One,
        operation: wgpu::BlendOperation::Add,
    };
    wgpu::BlendState {
        color: one,
        alpha: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Zero,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        },
    }
}

/// The accumulation's blend of an alpha-blended part (`fs_glow_over`, already weighted).
fn over_blend() -> wgpu::BlendState {
    let part = |src_factor| wgpu::BlendComponent {
        src_factor,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    };
    wgpu::BlendState {
        color: part(wgpu::BlendFactor::One),
        alpha: part(wgpu::BlendFactor::Zero),
    }
}

/// The screen bounds `(x, y, width, height)` of `vertices` under `view_proj` in a
/// `width x height` frame; the whole frame when one lies behind the eye. `None` when nothing
/// falls on the frame.
fn screen_bounds(
    vertices: &[FxVertex],
    view_proj: &Mat4,
    (width, height): (u32, u32),
) -> Option<(u32, u32, u32, u32)> {
    if width == 0 || height == 0 || vertices.is_empty() {
        return None;
    }
    let m = view_proj.to_arrays();
    let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
    for v in vertices {
        let [x, y, z] = v.position;
        let row = |r: usize| -> f32 {
            m.iter()
                .zip([x, y, z, 1.0])
                .map(|(column, p)| column.get(r).copied().unwrap_or(0.0) * p)
                .sum()
        };
        let w = row(3);
        if w <= 1e-4 {
            return Some((0, 0, width, height));
        }
        let (sx, sy) = (row(0) / w, row(1) / w);
        lo = [lo[0].min(sx), lo[1].min(sy)];
        hi = [hi[0].max(sx), hi[1].max(sy)];
    }
    // Clip space to pixels (y down), a pixel's margin for the filtering.
    let px = |c: f32| ((c * 0.5 + 0.5) * width as f32).clamp(0.0, width as f32);
    let py = |c: f32| ((0.5 - c * 0.5) * height as f32).clamp(0.0, height as f32);
    let x0 = (px(lo[0]) - 1.0).max(0.0).floor() as u32;
    let x1 = (px(hi[0]) + 1.0).min(width as f32).ceil() as u32;
    let y0 = (py(hi[1]) - 1.0).max(0.0).floor() as u32;
    let y1 = (py(lo[1]) + 1.0).min(height as f32).ceil() as u32;
    (x1 > x0 && y1 > y0).then(|| (x0, y0, x1 - x0, y1 - y0))
}

/// The effect pass's GPU state: the pipelines by blend, the layers, the stream.
pub struct EffectRenderer {
    pipelines: BTreeMap<u8, wgpu::RenderPipeline>,
    /// The alpha-blended pictures drawn inside the pass ([`EffectBatch::over_screen`]).
    over_pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
    /// The same layers bound unconverted (`Rgba8Unorm` views): the adding parts take the
    /// texels as screen values (EFFECT-02-06).
    raw_bind_group: wgpu::BindGroup,
    /// The gamma-space add of the adding parts over the water (multisampled frames only):
    /// the accumulation pipelines by blend, the composite, their layouts.
    add: Option<AddPass>,
    /// The view-projection of the last [`EffectRenderer::prepare`] (the composite's bounds).
    view_proj: std::sync::Mutex<Mat4>,
    uniform: wgpu::Buffer,
    /// The shadow pass over the casting meshes: its pipeline, uniform (the sun box) and group.
    shadow_pipeline: wgpu::RenderPipeline,
    shadow_uniform: wgpu::Buffer,
    shadow_group: wgpu::BindGroup,
    /// The same for the near sun cascade of Lighting Extreme (its own matrix).
    near_uniform: wgpu::Buffer,
    near_group: wgpu::BindGroup,
    /// The same for Extreme's own wide cascade (lane shadowflicker82 follow-up).
    far_uniform: wgpu::Buffer,
    far_group: wgpu::BindGroup,
    casters: std::sync::Mutex<(wgpu::Buffer, u64, u32)>,
    /// The frame's fog as [`EffectRenderer::prepare`] writes it: eye, colour, curve a, curve b.
    fog: std::sync::Mutex<[[f32; 4]; 4]>,
    stream: std::sync::Mutex<(wgpu::Buffer, u64)>,
    batch: std::sync::Mutex<EffectBatch>,
    _layers: Vec<wgpu::Texture>,
}

/// The gamma-space add's GPU state (EFFECT-02-06).
struct AddPass {
    /// The accumulation pipelines by blend mode: `Alpha`, `Additive` and `ONE_ONE`.
    pipelines: BTreeMap<u8, wgpu::RenderPipeline>,
    depth_layout: wgpu::BindGroupLayout,
    compose: wgpu::RenderPipeline,
    compose_layout: wgpu::BindGroupLayout,
    /// The add target, kept per frame size.
    target: std::sync::Mutex<Option<((u32, u32), wgpu::TextureView)>>,
}

impl EffectRenderer {
    /// Upload the layers and build the pipelines for the scene pass's target.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        art: &EffectArt,
        format: wgpu::TextureFormat,
        samples: u32,
    ) -> R<EffectRenderer> {
        let upload = |tier: usize, layers: &Vec<Vec<u8>>| {
            let side = TIER_SIDES.get(tier).copied().unwrap_or(TIER_SIDES[0]);
            let levels = side.ilog2() + 1;
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("sf-render effect layers"),
                size: wgpu::Extent3d {
                    width: side,
                    height: side,
                    depth_or_array_layers: layers.len().max(1) as u32,
                },
                mip_level_count: levels,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[wgpu::TextureFormat::Rgba8Unorm],
            });
            for (z, layer) in layers.iter().enumerate() {
                let mut chain = vec![(side, side, layer.clone())];
                chain.extend(crate::texprep::mip_chain(layer, side, side));
                for (level, (w, h, data)) in chain.iter().enumerate().take(levels as usize) {
                    queue.write_texture(
                        wgpu::TexelCopyTextureInfo {
                            texture: &texture,
                            mip_level: level as u32,
                            origin: wgpu::Origin3d {
                                x: 0,
                                y: 0,
                                z: z as u32,
                            },
                            aspect: wgpu::TextureAspect::All,
                        },
                        data,
                        wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(w * 4),
                            rows_per_image: Some(*h),
                        },
                        wgpu::Extent3d {
                            width: *w,
                            height: *h,
                            depth_or_array_layers: 1,
                        },
                    );
                }
            }
            let view = texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                ..Default::default()
            });
            let raw = texture.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                format: Some(wgpu::TextureFormat::Rgba8Unorm),
                ..Default::default()
            });
            (texture, (view, raw))
        };
        let no_layers: Vec<Vec<u8>> = Vec::new();
        let [(t0, v0), (t1, v1), (t2, v2), (t3, v3)] =
            std::array::from_fn(|tier| upload(tier, art.tiers.get(tier).unwrap_or(&no_layers)));
        let textures = vec![t0, t1, t2, t3];
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("sf-render effect sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: crate::gpu::ANISOTROPY,
            ..Default::default()
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sf-render effect uniform"),
            size: FX_UNIFORM_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let shadow_uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sf-render effect shadow uniform"),
            size: FX_UNIFORM_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let near_uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sf-render effect near shadow uniform"),
            size: FX_UNIFORM_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let far_uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sf-render effect wide shadow uniform"),
            size: FX_UNIFORM_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sf-render effect layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let group = |uniform: &wgpu::Buffer, views: [&wgpu::TextureView; 4], label: &str| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: uniform.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(views[0]),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(views[1]),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: wgpu::BindingResource::TextureView(views[2]),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(views[3]),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: wgpu::BindingResource::Sampler(&sampler),
                    },
                ],
            })
        };
        let bind_group = group(
            &uniform,
            [&v0.0, &v1.0, &v2.0, &v3.0],
            "sf-render effect bind group",
        );
        let shadow_group = group(
            &shadow_uniform,
            [&v0.0, &v1.0, &v2.0, &v3.0],
            "sf-render effect shadow bind group",
        );
        let near_group = group(
            &near_uniform,
            [&v0.0, &v1.0, &v2.0, &v3.0],
            "sf-render effect near shadow bind group",
        );
        let far_group = group(
            &far_uniform,
            [&v0.0, &v1.0, &v2.0, &v3.0],
            "sf-render effect wide shadow bind group",
        );
        let raw_bind_group = group(
            &uniform,
            [&v0.1, &v1.1, &v2.1, &v3.1],
            "sf-render effect bind group (screen values)",
        );
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sf-render effect shader"),
            source: wgpu::ShaderSource::Wgsl(FX_WGSL.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sf-render effect pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let vertex_attributes = wgpu::vertex_attr_array![
            0 => Float32x3, 1 => Float32x2, 2 => Float32x4, 3 => Float32, 4 => Float32
        ];
        let vertex_buffers = [Some(wgpu::VertexBufferLayout {
            array_stride: FX_VERTEX_BYTES,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &vertex_attributes,
        })];
        // One pipeline per blend; the adding blends draw their screen value (`fs_screen_*`,
        // `One, One`) - in this pass they are the under-water pieces and, single-sampled, all.
        let in_pass = |blend: Blend, over: bool| {
            let (entry, blend_state) = match blend {
                _ if over => ("fs_screen_over", crate::gpu::blend_state(Blend::Alpha)),
                Blend::Additive => ("fs_screen_add", add_blend()),
                Blend::AddOne => ("fs_screen_one", add_blend()),
                // A solid part still takes the script's fade as alpha, so it blends like an
                // alpha part; what makes it solid is the depth write below (OBJECT-01-13).
                Blend::Opaque => ("fs_fx", crate::gpu::blend_state(Blend::Alpha)),
                other => ("fs_fx", crate::gpu::blend_state(other)),
            };
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("sf-render effect pipeline"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_fx"),
                    compilation_options: Default::default(),
                    buffers: &vertex_buffers,
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(blend_state),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    // A solid mesh (a gate's door leaf, a wall) is a z-buffered body: its own
                    // faces hide each other by depth, not by the order of its triangles.
                    depth_write_enabled: Some(blend == Blend::Opaque),
                    depth_compare: Some(wgpu::CompareFunction::LessEqual),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: samples,
                    ..Default::default()
                },
                multiview_mask: None,
                cache: None,
            })
        };
        let mut pipelines = BTreeMap::new();
        for blend in Blend::ALL {
            pipelines.insert(blend.mode(), in_pass(blend, false));
        }
        let over_pipeline = in_pass(Blend::Alpha, true);
        let add =
            (samples > 1).then(|| AddPass::new(device, &shader, &layout, &vertex_buffers, format));
        let shadow_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sf-render effect shadow pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_fx"),
                compilation_options: Default::default(),
                buffers: &vertex_buffers,
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_fx_shadow"),
                compilation_options: Default::default(),
                targets: &[],
            }),
            primitive: wgpu::PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: crate::gpu::SHADOW_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                // The object shadow pass's bias.
                bias: wgpu::DepthBiasState {
                    constant: 0,
                    slope_scale: 2.0,
                    clamp: 0.0,
                },
            }),
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        let casters = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sf-render effect caster stream"),
            size: 256 * FX_VERTEX_BYTES,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let capacity = 4096u64;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sf-render effect stream"),
            size: capacity * FX_VERTEX_BYTES,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Ok(EffectRenderer {
            pipelines,
            over_pipeline,
            bind_group,
            raw_bind_group,
            add,
            view_proj: std::sync::Mutex::new(Mat4::IDENTITY),
            uniform,
            shadow_pipeline,
            shadow_uniform,
            shadow_group,
            near_uniform,
            near_group,
            far_uniform,
            far_group,
            casters: std::sync::Mutex::new((casters, 256, 0)),
            fog: std::sync::Mutex::new([[0.0; 4]; 4]),
            stream: std::sync::Mutex::new((buffer, capacity)),
            batch: std::sync::Mutex::new(EffectBatch::default()),
            _layers: textures,
        })
    }

    /// The batch the next renders draw.
    pub fn set_batch(&self, batch: EffectBatch) {
        if let Ok(mut b) = self.batch.lock() {
            *b = batch;
        }
    }

    /// The effect lights the last batch carries (EFFECT-01-01), for the scene's shaders.
    pub fn lights(&self) -> Vec<EffectLight> {
        self.batch
            .lock()
            .map(|b| b.lights.clone())
            .unwrap_or_default()
    }

    /// The last batch's [`EffectBatch::extreme`] lists.
    pub fn extreme_lights(&self) -> Option<ExtremeLights> {
        self.batch.lock().ok().and_then(|b| b.extreme.clone())
    }

    /// The frame's fog for the next [`EffectRenderer::prepare`]: the eye, the encoded colour
    /// with the fog switch, and the curve's two rows (the world shaders' `Frame` fields).
    pub fn set_fog(&self, fog: [[f32; 4]; 4]) {
        if let Ok(mut held) = self.fog.lock() {
            *held = fog;
        }
    }

    /// Write the casting meshes and the sun box before the shadow passes. Returns whether
    /// there is anything to cast.
    pub fn prepare_shadow(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        light_vp: &Mat4,
    ) -> bool {
        let (Ok(batch), Ok(mut held)) = (self.batch.lock(), self.casters.lock()) else {
            return false;
        };
        let count = batch.casters.len() as u64;
        if count == 0 {
            held.2 = 0;
            return false;
        }
        if count > held.1 {
            let capacity = count.next_power_of_two();
            held.0 = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("sf-render effect caster stream"),
                size: capacity * FX_VERTEX_BYTES,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            held.1 = capacity;
        }
        queue.write_buffer(&held.0, 0, bytemuck::cast_slice(&batch.casters));
        held.2 = count as u32;
        queue.write_buffer(
            &self.shadow_uniform,
            0,
            bytemuck::cast_slice(&light_vp.to_arrays()),
        );
        true
    }

    /// Draw the casting meshes into the bound shadow map. Returns the draw count.
    pub fn draw_shadow(&self, pass: &mut wgpu::RenderPass<'_>) -> u32 {
        let Ok(held) = self.casters.lock() else {
            return 0;
        };
        if held.2 == 0 {
            return 0;
        }
        pass.set_pipeline(&self.shadow_pipeline);
        pass.set_bind_group(0, &self.shadow_group, &[]);
        pass.set_vertex_buffer(0, held.0.slice(..));
        pass.draw(0..held.2, 0..1);
        1
    }

    /// Write the near cascade's box ([`Self::prepare_shadow`] wrote the casters).
    pub fn prepare_near_shadow(&self, queue: &wgpu::Queue, light_vp: &Mat4) {
        queue.write_buffer(
            &self.near_uniform,
            0,
            bytemuck::cast_slice(&light_vp.to_arrays()),
        );
    }

    /// Write Extreme's wide cascade's box (lane shadowflicker82 follow-up).
    pub fn prepare_far_shadow(&self, queue: &wgpu::Queue, light_vp: &Mat4) {
        queue.write_buffer(
            &self.far_uniform,
            0,
            bytemuck::cast_slice(&light_vp.to_arrays()),
        );
    }

    /// Draw the casting meshes into the bound wide cascade. Returns the draw count.
    pub fn draw_far_shadow(&self, pass: &mut wgpu::RenderPass<'_>) -> u32 {
        let Ok(held) = self.casters.lock() else {
            return 0;
        };
        if held.2 == 0 {
            return 0;
        }
        pass.set_pipeline(&self.shadow_pipeline);
        pass.set_bind_group(0, &self.far_group, &[]);
        pass.set_vertex_buffer(0, held.0.slice(..));
        pass.draw(0..held.2, 0..1);
        1
    }

    /// Draw the casting meshes into the bound near cascade. Returns the draw count.
    pub fn draw_near_shadow(&self, pass: &mut wgpu::RenderPass<'_>) -> u32 {
        let Ok(held) = self.casters.lock() else {
            return 0;
        };
        if held.2 == 0 {
            return 0;
        }
        pass.set_pipeline(&self.shadow_pipeline);
        pass.set_bind_group(0, &self.near_group, &[]);
        pass.set_vertex_buffer(0, held.0.slice(..));
        pass.draw(0..held.2, 0..1);
        1
    }

    /// Write the view-projection and the stream before the pass.
    pub fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        view_projection: &Mat4,
        solid: Option<&SolidLight>,
    ) {
        queue.write_buffer(
            &self.uniform,
            0,
            bytemuck::cast_slice(&view_projection.to_arrays()),
        );
        if let Ok(fog) = self.fog.lock() {
            queue.write_buffer(&self.uniform, 64, bytemuck::cast_slice(&*fog));
        }
        if let Ok(mut vp) = self.view_proj.lock() {
            *vp = *view_projection;
        }
        let Ok(batch) = self.batch.lock() else {
            return;
        };
        if batch.vertices.is_empty() {
            return;
        }
        let Ok(mut stream) = self.stream.lock() else {
            return;
        };
        let needed = batch.vertices.len() as u64;
        if needed > stream.1 {
            let capacity = needed.next_power_of_two();
            stream.0 = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("sf-render effect stream"),
                size: capacity * FX_VERTEX_BYTES,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            stream.1 = capacity;
        }
        // The solid faces take this frame's light here, on the thread that draws the frame.
        queue.write_buffer(
            &stream.0,
            0,
            bytemuck::cast_slice(&batch.lit_vertices(solid)),
        );
    }

    /// Draw the batch's under-water runs ([`EffectBatch::under_water_runs`]) inside the scene
    /// pass, before the water surface. Returns the draw count.
    pub fn draw_under_water(&self, pass: &mut wgpu::RenderPass<'_>) -> u32 {
        self.draw_runs(pass, true)
    }

    /// Draw the rest of the batch inside the scene pass - all of it but the adding parts the
    /// gamma-space add takes ([`EffectRenderer::adds_after_pass`]). Returns the draw count.
    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) -> u32 {
        self.draw_runs(pass, false)
    }

    /// Whether this frame's adding and alpha-blended pictures over the water are drawn by
    /// [`EffectRenderer::encode_add`] after the scene pass (a multisampled frame with any):
    /// the scene pass then keeps its multisampled colour and depth for it.
    pub fn adds_after_pass(&self) -> bool {
        self.add.is_some()
            && self.batch.lock().is_ok_and(|b| {
                b.over_water_runs()
                    .any(|(r, over)| over || is_gamma_add(r.0))
            })
    }

    fn draw_runs(&self, pass: &mut wgpu::RenderPass<'_>, under_water: bool) -> u32 {
        let (Ok(batch), Ok(stream)) = (self.batch.lock(), self.stream.lock()) else {
            return 0;
        };
        if batch.vertices.is_empty() {
            return 0;
        }
        let runs: Vec<_> = if under_water {
            batch.under_water().collect()
        } else {
            batch.over_water_runs().collect()
        };
        if runs.is_empty() {
            return 0;
        }
        // Over the water, a multisampled frame blends these on the screen value after the pass.
        let deferred = !under_water && self.add.is_some();
        pass.set_vertex_buffer(0, stream.0.slice(..));
        let mut draws = 0;
        let mut raw: Option<bool> = None;
        for ((blend, first, count), over) in runs {
            let screen = over || is_gamma_add(blend);
            if screen && deferred {
                continue;
            }
            let p = if over {
                Some(&self.over_pipeline)
            } else {
                self.pipelines.get(&blend.mode())
            };
            let Some(p) = p else {
                continue;
            };
            if raw != Some(screen) {
                let group = if screen {
                    &self.raw_bind_group
                } else {
                    &self.bind_group
                };
                pass.set_bind_group(0, group, &[]);
                raw = Some(screen);
            }
            pass.set_pipeline(p);
            pass.draw(first..first + count, 0..1);
            draws += 1;
        }
        draws
    }

    /// The gamma-space blends (EFFECT-02-06, -18), after the scene pass of a multisampled frame:
    /// the alpha-blended pictures over the water, back to front, and then the adding parts
    /// gather their screen values in the add target (depth-tested against `depth`, the pass's
    /// multisampled depth). The composite puts them over the screen value of `colour` (the pass's
    /// multisampled colour) and writes the mean into `resolved` (the picture the pass resolved
    /// into) where a part drew. Returns the draw count; 0 when there is no such part.
    pub fn encode_add(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        (colour, depth): (&wgpu::TextureView, &wgpu::TextureView),
        resolved: &wgpu::TextureView,
        size: (u32, u32),
    ) -> u32 {
        let Some(add) = &self.add else {
            return 0;
        };
        let (Ok(batch), Ok(stream)) = (self.batch.lock(), self.stream.lock()) else {
            return 0;
        };
        let mut runs: Vec<((Blend, u32, u32), bool)> = batch
            .over_water_runs()
            .filter(|(r, over)| *over || is_gamma_add(r.0))
            .collect();
        // The adding parts lie over the alpha-blended ones; each kind keeps its order.
        runs.sort_by_key(|(_, over)| !*over);
        if runs.is_empty() || batch.vertices.is_empty() {
            return 0;
        }
        let view_proj = self.view_proj.lock().map(|v| *v).unwrap_or_default();
        let mut bounds: Option<(u32, u32, u32, u32)> = None;
        for &((_, first, count), _) in &runs {
            let range = first as usize..first as usize + count as usize;
            let Some(b) = screen_bounds(
                batch.vertices.get(range).unwrap_or_default(),
                &view_proj,
                size,
            ) else {
                continue;
            };
            bounds = Some(match bounds {
                None => b,
                Some(a) => {
                    let (x0, y0) = (a.0.min(b.0), a.1.min(b.1));
                    let (x1, y1) = ((a.0 + a.2).max(b.0 + b.2), (a.1 + a.3).max(b.1 + b.3));
                    (x0, y0, x1 - x0, y1 - y0)
                }
            });
        }
        let Some((x, y, w, h)) = bounds else {
            return 0;
        };
        let target = add.target(device, size);
        let depth_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sf-render effect add depth"),
            layout: &add.depth_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(depth),
            }],
        });
        let mut draws = 0;
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sf-render effect add"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                ..Default::default()
            });
            pass.set_scissor_rect(x, y, w, h);
            pass.set_bind_group(0, &self.raw_bind_group, &[]);
            pass.set_bind_group(1, &depth_group, &[]);
            pass.set_vertex_buffer(0, stream.0.slice(..));
            for &((blend, first, count), _) in &runs {
                let Some(p) = add.pipelines.get(&blend.mode()) else {
                    continue;
                };
                pass.set_pipeline(p);
                pass.draw(first..first + count, 0..1);
                draws += 1;
            }
        }
        let compose_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("sf-render effect add composite"),
            layout: &add.compose_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(colour),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&target),
                },
            ],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("sf-render effect add composite"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: resolved,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            ..Default::default()
        });
        pass.set_scissor_rect(x, y, w, h);
        pass.set_pipeline(&add.compose);
        pass.set_bind_group(0, &compose_group, &[]);
        pass.draw(0..3, 0..1);
        draws + 1
    }
}

impl EffectBatch {
    /// The runs drawn before the water surface.
    fn under_water(&self) -> impl Iterator<Item = ((Blend, u32, u32), bool)> + '_ {
        self.marked_runs().take(self.under_water_runs)
    }

    /// Every run beside whether it is an alpha-blended picture ([`Self::over_screen`]).
    fn marked_runs(&self) -> impl Iterator<Item = ((Blend, u32, u32), bool)> + '_ {
        let over = self.over_screen.iter().copied();
        self.runs
            .iter()
            .copied()
            .zip(over.chain(std::iter::repeat(false)))
    }

    /// The runs drawn after the water surface.
    fn over_water_runs(&self) -> impl Iterator<Item = ((Blend, u32, u32), bool)> + '_ {
        self.marked_runs().skip(self.under_water_runs)
    }
}

impl AddPass {
    fn new(
        device: &wgpu::Device,
        shader: &wgpu::ShaderModule,
        layers: &wgpu::BindGroupLayout,
        vertex_buffers: &[Option<wgpu::VertexBufferLayout<'_>>],
        format: wgpu::TextureFormat,
    ) -> AddPass {
        let depth_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sf-render effect add depth layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Depth,
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: true,
                },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("sf-render effect add layout"),
            bind_group_layouts: &[Some(layers), Some(&depth_layout)],
            immediate_size: 0,
        });
        let mut pipelines = BTreeMap::new();
        for (blend, entry, state) in [
            (Blend::Alpha, "fs_glow_over", over_blend()),
            (Blend::Additive, "fs_glow_add", add_blend()),
            (Blend::AddOne, "fs_glow_one", add_blend()),
        ] {
            let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("sf-render effect add pipeline"),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: shader,
                    entry_point: Some("vs_fx"),
                    compilation_options: Default::default(),
                    buffers: vertex_buffers,
                },
                fragment: Some(wgpu::FragmentState {
                    module: shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: ADD_FORMAT,
                        blend: Some(state),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            });
            pipelines.insert(blend.mode(), pipeline);
        }
        let compose_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("sf-render effect add composite layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: true,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let compose_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sf-render effect add composite shader"),
            source: wgpu::ShaderSource::Wgsl(COMPOSE_WGSL.into()),
        });
        let compose_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("sf-render effect add composite pipeline layout"),
                bind_group_layouts: &[Some(&compose_layout)],
                immediate_size: 0,
            });
        let compose = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("sf-render effect add composite"),
            layout: Some(&compose_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &compose_module,
                entry_point: Some("vs_full"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &compose_module,
                entry_point: Some("fs_compose"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::COLOR,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        AddPass {
            pipelines,
            depth_layout,
            compose,
            compose_layout,
            target: std::sync::Mutex::new(None),
        }
    }

    /// The add target for a frame of `size`, made on first use and on a resize.
    fn target(&self, device: &wgpu::Device, size: (u32, u32)) -> wgpu::TextureView {
        let mut slot = match self.target.lock() {
            Ok(slot) => slot,
            Err(poisoned) => poisoned.into_inner(),
        };
        if let Some((at, view)) = slot.as_ref() {
            if *at == size {
                return view.clone();
            }
        }
        let view = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("sf-render effect add target"),
                size: wgpu::Extent3d {
                    width: size.0.max(1),
                    height: size.1.max(1),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: ADD_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        *slot = Some((size, view.clone()));
        view
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::effects::eval::LightDraw;

    #[test]
    fn a_texture_takes_the_smallest_tier_that_holds_it() {
        assert_eq!(tier_of(64, 64), 0);
        assert_eq!(tier_of(128, 128), 0);
        assert_eq!(tier_of(256, 128), 1);
        assert_eq!(tier_of(512, 512), 2);
        assert_eq!(tier_of(1024, 1024), 3);
        assert_eq!(tier_of(2048, 2048), 3);
    }

    fn quad_mesh() -> FxMesh {
        FxMesh {
            middle: [0.0; 3],
            floor: [-1.0, 1.0],
            parts: vec![Part {
                mean: [0.0; 3],
                areas: [0.0; 3],
                positions: vec![
                    [-1.0, 0.0, -1.0],
                    [1.0, 0.0, -1.0],
                    [1.0, 0.0, 1.0],
                    [-1.0, 0.0, 1.0],
                ],
                uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
                indices: vec![0, 1, 2, 0, 2, 3],
                layer: 0,
                blend: Blend::Additive,
                opacity: 1.0,
                tint: [1.0; 3],
            }],
            plane: (0, 2),
            radius: (2.0f32).sqrt(),
            plane_radius: (2.0f32).sqrt(),
        }
    }

    /// RENDER-01-R36-xlight36-1: a derived light comes only from the parts that add to the
    /// picture. An alpha-blended billboard - smoke, dust, blood, a leaf, a water splash - adds
    /// nothing, however bright its colour, so it derives no light; an adding part does. The
    /// banks of haze add but are no source.
    #[test]
    fn only_adding_parts_derive_a_light() {
        use crate::effects::eval::LightClass;
        let class = LightClass {
            derive: true,
            ..LightClass::default()
        };
        let emission_of = |blend: Blend| {
            let mut art = EffectArt::default();
            let mut mesh = quad_mesh();
            mesh.parts[0].blend = blend;
            mesh.parts[0].mean = [1.0; 3];
            mesh.parts[0].areas = [1.0; 3];
            art.meshes.insert("q".to_string(), mesh);
            art.emission(&[Draw::Billboard {
                centre: [0.0; 3],
                width: 1.0,
                height: 1.0,
                colour: [1.0; 4],
                mesh: "q",
                heading: 0.0,
            }])
        };
        for blend in [Blend::Alpha, Blend::DestAdd] {
            let emission = emission_of(blend);
            assert_eq!(emission.power(), 0.0, "{blend:?}");
            assert!(
                crate::effects::glow::derived_light(&emission, &class, [0.0; 3]).is_none(),
                "{blend:?} derived a light"
            );
        }
        for blend in [Blend::Additive, Blend::AddOne, Blend::Premultiplied] {
            let emission = emission_of(blend);
            assert!(emission.power() > 0.0, "{blend:?}");
            assert!(
                crate::effects::glow::derived_light(&emission, &class, [0.0; 3]).is_some(),
                "{blend:?} derived none"
            );
        }
        let haze = LightClass {
            derive: true,
            haze: true,
            ..LightClass::default()
        };
        let emission = emission_of(Blend::Additive);
        assert!(crate::effects::glow::derived_light(&emission, &haze, [0.0; 3]).is_none());
        // No atom means nothing to keep the data's light from: a class that does not derive
        // gives none.
        assert!(
            crate::effects::glow::derived_light(&emission, &LightClass::default(), [0.0; 3])
                .is_none()
        );
    }

    /// RENDER-01-79/80: a solid mesh of a casting effect goes into the caster list,
    /// even behind the camera, and takes the fog; a mesh of an effect that casts nothing and an
    /// adding part do not.
    #[test]
    fn a_solid_effect_mesh_casts_by_its_effects_flag_and_takes_the_fog() {
        let mut art = EffectArt::default();
        let mut solid = quad_mesh();
        solid.parts[0].blend = Blend::Opaque;
        art.meshes.insert("door".to_string(), solid);
        art.meshes.insert("glow".to_string(), quad_mesh());
        let camera =
            Camera::look_at(Vec3::ZERO, Vec3::new(0.0, 0.0, 1.0), Vec3::Y).with_clip(0.4, 1000.0);
        let one = |mesh: &'static str, at: [f32; 3], casts: bool| Emitted {
            draws: vec![Draw::Mesh {
                frame: Frame::at(at),
                colour: [1.0; 4],
                mesh,
            }],
            shadow_draws: std::iter::once(0..1).filter(|_| casts).collect(),
            ..Emitted::default()
        };
        let build = |e: Emitted<'_>| EffectBatch::build(&art, &[e], &camera, 16.0 / 9.0);
        let ahead = build(one("door", [0.0, 5.0, 0.0], true));
        assert_eq!(ahead.casters.len(), 6);
        assert!(ahead.vertices.iter().all(|v| v.fog == 1.0), "{ahead:?}");
        let behind = build(one("door", [0.0, -50.0, 0.0], true));
        assert_eq!((behind.vertices.len(), behind.casters.len()), (0, 6));
        assert!(!behind.is_empty());
        assert!(build(one("door", [0.0, 5.0, 0.0], false))
            .casters
            .is_empty());
        let glow = build(one("glow", [0.0, 5.0, 0.0], true));
        assert!(glow.casters.is_empty());
        assert!(glow.vertices.iter().all(|v| v.fog == 0.0), "{glow:?}");
    }

    /// RENDER-01-80 (render158): a billboard takes the frame's fog, towards the colour its blend
    /// mode picks in the sprite draw (0x0093D860): the fog colour for modes 0 and 2, black for
    /// the adding modes 1, 3, 4, 6, 7, white for 5 and 9, grey for 8.
    #[test]
    fn a_billboard_fades_to_the_fog_colour_its_blend_mode_picks() {
        let want = [
            (Blend::Opaque, FOG_COLOUR),
            (Blend::Additive, FOG_BLACK),
            (Blend::Alpha, FOG_COLOUR),
            (Blend::DestAdd, FOG_BLACK),
            (Blend::Invert, FOG_BLACK),
            (Blend::DestInvAlpha, FOG_WHITE),
            (Blend::Premultiplied, FOG_BLACK),
            (Blend::AddOne, FOG_BLACK),
            (Blend::Modulate2x, FOG_GREY),
            (Blend::Multiply, FOG_WHITE),
        ];
        for ((blend, fog), mode) in want.into_iter().zip(Blend::ALL) {
            assert_eq!(blend, mode, "the table is in mode order");
            assert_eq!(billboard_fog(blend), fog, "{blend:?}");
        }
        let mut part = quad_mesh().parts.remove(0);
        part.blend = Blend::AddOne;
        let mut out = Vec::new();
        let _ = billboard_part(
            &part,
            (0, 1),
            Vec3::ZERO,
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::Y,
            [1.0; 4],
            &mut out,
        );
        assert!(!out.is_empty());
        assert!(out.iter().all(|v| v.fog == FOG_BLACK), "{out:?}");
    }

    /// RENDER-01-R45-det45-1: the batch leaves a solid face unlit and names it; the frame that
    /// draws the batch lights it (RENDER-02-11's face light), and an adding part is never lit. The
    /// batch itself reads no light, so it is the same whatever the render thread drew last.
    #[test]
    fn a_solid_face_takes_the_light_of_the_frame_that_draws_it() {
        let mut art = EffectArt::default();
        let mut solid = quad_mesh();
        solid.parts[0].blend = Blend::Opaque;
        art.meshes.insert("door".to_string(), solid);
        art.meshes.insert("glow".to_string(), quad_mesh());
        let camera =
            Camera::look_at(Vec3::ZERO, Vec3::new(0.0, 0.0, 1.0), Vec3::Y).with_clip(0.4, 1000.0);
        let draw = |mesh: &'static str, at: [f32; 3]| Draw::Mesh {
            frame: Frame::at(at),
            colour: [1.0; 4],
            mesh,
        };
        let emitted = Emitted {
            draws: vec![draw("glow", [0.0, 4.0, 0.0]), draw("door", [0.0, 6.0, 0.0])],
            ..Emitted::default()
        };
        let batch = EffectBatch::build(&art, &[emitted], &camera, 16.0 / 9.0);
        assert_eq!(batch.vertices.len(), 12);
        // Two triangles of the door, covering exactly its (fogged) vertices.
        assert_eq!(batch.solid_faces.len(), 2, "{batch:?}");
        let mut owned = [false; 12];
        for face in &batch.solid_faces {
            for i in face.first..face.first + face.count {
                owned[i as usize] = true;
            }
        }
        for (v, owned) in batch.vertices.iter().zip(owned) {
            assert_eq!(owned, v.fog == 1.0, "{v:?}");
        }
        // Without a light the vertices are the batch's own.
        assert_eq!(&*batch.lit_vertices(None), &batch.vertices[..]);
        let light = SolidLight {
            ambient: [0.2, 0.3, 0.4],
            directed: [0.5, 0.5, 0.5],
            sun_dir: [0.0, 1.0, 0.0],
            cap: 1.0,
            gain: 1.0,
            exponent: 1.0,
        };
        let lit = batch.lit_vertices(Some(&light));
        for (k, (before, after)) in batch.vertices.iter().zip(lit.iter()).enumerate() {
            let want = if owned[k] {
                let face = batch
                    .solid_faces
                    .iter()
                    .find(|f| (f.first..f.first + f.count).contains(&(k as u32)))
                    .map(|f| lit_face(&light, f.normal))
                    .unwrap_or([1.0; 3]);
                [
                    before.colour[0] * want_channel(&face, 0),
                    before.colour[1] * want_channel(&face, 1),
                    before.colour[2] * want_channel(&face, 2),
                    before.colour[3],
                ]
            } else {
                before.colour
            };
            assert_eq!(after.colour, want, "vertex {k}");
            assert_eq!(after.position, before.position);
        }
        // The door faces the eye (no sun on it): ambient only, so the light did change it.
        assert_ne!(&*lit, &batch.vertices[..]);
    }

    fn want_channel(face: &[f32; 3], k: usize) -> f32 {
        face.get(k).copied().unwrap_or(1.0)
    }

    /// EFFECT-01-06b: a billboard is rolled by its frame's heading less the camera's; a quarter
    /// turn lays the width along the screen's up. A camera looking north has heading 0.
    #[test]
    fn a_billboard_rolls_by_its_heading_less_the_cameras() {
        let (right, up) = (Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0));
        let (a, b) = rolled(right, up, 0.0, 0.2, 2.0);
        assert_eq!((a, b), (right.scale(0.2), up.scale(2.0)));
        let (a, b) = rolled(right, up, std::f32::consts::FRAC_PI_2, 0.2, 2.0);
        assert!((a - up.scale(0.2)).length() < 1e-5, "{a:?}");
        assert!((b + right.scale(2.0)).length() < 1e-5, "{b:?}");
        // Renderer space is (x, height, y): a view towards +y (north), tilted down.
        let north = Vec3::new(0.0, -0.63, 0.77);
        assert!(camera_heading(north, Vec3::Y).abs() < 1e-6);
        let west = Vec3::new(-0.77, -0.63, 0.0);
        assert!((camera_heading(west, Vec3::Y) - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
    }

    /// The view test (perf12): a piece whose sphere stands outside the camera's clip planes is
    /// not built - the GPU would clip every triangle - while one that reaches into the view, or
    /// whose mesh is big enough to reach it from outside, is kept (the same vertices as before).
    #[test]
    fn a_piece_outside_the_view_is_not_built() {
        let mut art = EffectArt::default();
        art.meshes.insert("q".to_string(), quad_mesh());
        // Eye at the origin looking along render +z, which is game +y (`to_render`).
        let camera =
            Camera::look_at(Vec3::ZERO, Vec3::new(0.0, 0.0, 1.0), Vec3::Y).with_clip(0.4, 1000.0);
        let billboard = |centre: [f32; 3], size: f32| Emitted {
            draws: vec![Draw::Billboard {
                centre,
                width: size,
                height: size,
                colour: [1.0; 4],
                mesh: "q",
                heading: 0.0,
            }],
            ..Emitted::default()
        };
        let verts = |e: Emitted<'_>| {
            EffectBatch::build(&art, &[e], &camera, 16.0 / 9.0)
                .vertices
                .len()
        };
        // In front (game (0, 5, 0) is render (0, 0, 5)): built, six vertices.
        assert_eq!(verts(billboard([0.0, 5.0, 0.0], 1.0)), 6);
        // Behind the eye: nothing of it can reach a pixel.
        assert_eq!(verts(billboard([0.0, -50.0, 0.0], 1.0)), 0);
        // Far to the side, out of the 45-degree view, and small: dropped.
        assert_eq!(verts(billboard([80.0, 5.0, 0.0], 1.0)), 0);
        // The same place, a quad big enough for its edge to reach the view: kept (the test is a
        // sphere, so it keeps what the GPU would draw part of).
        assert_eq!(verts(billboard([80.0, 5.0, 0.0], 160.0)), 6);
        // A mesh piece behind the camera is dropped, one in front kept.
        let mesh = |at: [f32; 3]| Emitted {
            draws: vec![Draw::Mesh {
                frame: Frame::at(at),
                colour: [1.0; 4],
                mesh: "q",
            }],
            ..Emitted::default()
        };
        assert_eq!(verts(mesh([0.0, -50.0, 0.0])), 0);
        assert_eq!(verts(mesh([0.0, 5.0, 0.0])), 6);
    }

    /// blend-r70 (EFFECT-02-06, the general rule): an adding part (`Additive`, `ONE_ONE`)
    /// carries the script's colour as a screen value - tinted, alpha times the opacity - for
    /// the gamma-space add; an alpha part is made linear as before. The base made every part
    /// linear except the bindstone's (`gamma_add`), so the MonumentBind diamond's red 0.34
    /// arrived as 0.34^2.2.
    #[test]
    fn an_adding_part_keeps_its_colour_as_a_screen_value() {
        let mut part = quad_mesh().parts.remove(0);
        part.opacity = 0.5;
        let c = [1.0, 0.65, 0.37, 0.68];
        assert_eq!(part_colour(&part, c), [1.0, 0.65, 0.37, 0.34]);
        part.blend = Blend::AddOne;
        assert_eq!(part_colour(&part, c), [1.0, 0.65, 0.37, 0.34]);
        part.blend = Blend::Alpha;
        let l = |v: f32| v.powf(crate::math::DISPLAY_GAMMA);
        let got = part_colour(&part, c);
        for (g, want) in got.iter().zip([1.0, l(0.65), l(0.37), 0.34]) {
            assert!((g - want).abs() < 1e-5, "{got:?}");
        }
    }

    /// The linear add the base drew: `dst + linear(colour) x alpha`, per part.
    fn linear_add(dst: [f32; 3], parts: &[[f32; 4]]) -> [f32; 3] {
        let mut out = dst;
        for p in parts {
            for (o, c) in out.iter_mut().zip(p) {
                *o += c.powf(crate::math::DISPLAY_GAMMA) * p[3];
            }
        }
        out
    }

    /// The screen value (0..1) of a linear colour.
    fn screen3(l: [f32; 3]) -> [f32; 3] {
        l.map(linear_to_screen)
    }

    /// The summed screen values of `parts` (`colour x alpha`).
    fn summed(parts: &[[f32; 4]]) -> [f32; 3] {
        let mut a = [0.0; 3];
        for p in parts {
            for (s, c) in a.iter_mut().zip(p) {
                *s += c * p[3];
            }
        }
        a
    }

    /// blend-r70 (EFFECT-02-06): the original's add, `screen(dst) + colour x alpha`, clipped at
    /// white. Over black it is the summed screen values; overlapping fire particles (1, 0.3, 0)
    /// x 0.3 saturate towards yellow (green rises with the sum once red clips), where the base's
    /// linear add stayed red; a faint tail reads its own alpha, not alpha^(1/2.4); over a lit
    /// ground (a day fire) the add is larger than the linear one; an HDR pixel above white
    /// keeps its value.
    #[test]
    fn the_gamma_add_is_the_originals_add_on_the_screen_value() {
        let black = [0.0; 3];
        // Over black: the MonumentBind diamond's red 0.34 reads 0.34.
        let s = screen3(gamma_add(black, [0.34, 0.22, 0.13]));
        assert!(
            (s[0] - 0.34).abs() < 1e-4 && (s[2] - 0.13).abs() < 1e-4,
            "{s:?}"
        );
        // Five overlapping fire particles over a dark ground (screen 0.1).
        let ground = [screen_to_linear(0.1); 3];
        let fire = [[1.0, 0.3, 0.0, 0.3]; 5];
        let ours = screen3(gamma_add(ground, summed(&fire)));
        let base = screen3(linear_add(ground, &fire));
        assert!(ours[0] > 0.999, "red clips: {ours:?}");
        assert!((ours[1] - 0.55).abs() < 1e-3, "yellow-orange: {ours:?}");
        assert!(
            base[1] < 0.42,
            "the base's linear add stays red-orange: {base:?}"
        );
        // The statue's faint upright ray: alpha 0.02 of white over black.
        let tail = [[1.0, 1.0, 1.0, 0.02]];
        let ours = screen3(gamma_add(black, summed(&tail)));
        let base = screen3(linear_add(black, &tail));
        assert!((ours[0] - 0.02).abs() < 1e-4, "{ours:?}");
        assert!(base[0] > 4.0 * ours[0], "the base read {base:?}");
        // A day fire over a lit ground (screen 0.6): green adds 0.09 on screen, the base's
        // linear add moved it by under 0.03.
        let day = [screen_to_linear(0.6); 3];
        let one = [[1.0, 0.3, 0.0, 0.3]];
        let ours = screen3(gamma_add(day, summed(&one)));
        let base = screen3(linear_add(day, &one));
        assert!((ours[1] - 0.69).abs() < 1e-3, "{ours:?}");
        assert!(base[1] - 0.6 < 0.03, "{base:?}");
        // HDR: above white the add leaves the pixel as it is, below it clips at white.
        let hdr = gamma_add([2.0, 0.5, 0.0], [0.5, 0.9, 0.0]);
        assert_eq!(hdr[0], 2.0);
        assert!((hdr[1] - 1.0).abs() < 1e-6, "{hdr:?}");
        // The two transfers are inverse.
        for g in [0.0f32, 0.02, 0.04, 0.3, 0.6, 1.0] {
            assert!((linear_to_screen(screen_to_linear(g)) - g).abs() < 1e-5);
        }
    }

    /// blend-r70 (EFFECT-02-06), on the GPU: three overlapping additive quads of (1, 0.3, 0) x
    /// 0.3 over an alpha-blended grey sheet land on the picture as the original's add -
    /// `gamma_add(grey, 3 x 0.3 x colour)` - within a rounding step on screen. Needs a
    /// multisampled adapter (the add's path); single-sampled the fallback adds the screen value
    /// over black, and the test checks that instead.
    #[test]
    fn the_gpu_adds_the_effects_in_gamma_space() {
        let _gpu = crate::capture::switches_lock();
        let Some(context) = crate::gpu::GpuContext::create().unwrap() else {
            return;
        };
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let scene = crate::scene::Scene::empty();
        let mut art = EffectArt::default();
        // The white layer 0 a loaded art carries (`EffectArt::load`).
        art.tiers[0] = vec![vec![255u8; (TIER_SIDES[0] * TIER_SIDES[0] * 4) as usize]];
        art.meshes.insert("q".into(), quad_mesh());
        let mut sheet = quad_mesh();
        sheet.parts[0].blend = Blend::Alpha;
        art.meshes.insert("sheet".into(), sheet);
        let camera =
            Camera::look_at(Vec3::new(0.0, 0.0, -10.0), Vec3::ZERO, Vec3::Y).with_clip(0.1, 100.0);
        let draw = |mesh: &'static str, z: f32, size: f32, colour: [f32; 4]| Draw::Billboard {
            centre: [0.0, z, 0.0],
            width: size,
            height: size,
            colour,
            mesh,
            heading: 0.0,
        };
        let grey = draw("sheet", 2.0, 8.0, [0.5, 0.5, 0.5, 1.0]);
        let fire = [1.0, 0.3, 0.0, 0.3];
        let render = |draws: Vec<Draw<'static>>| {
            let mut renderer = crate::gpu::GpuRenderer::new(&context, &scene, format).unwrap();
            renderer.attach_effects(&context, &art).unwrap();
            let emitted = vec![Emitted {
                draws,
                ..Emitted::default()
            }];
            renderer.set_effect_batch(EffectBatch::build(&art, &emitted, &camera, 1.0));
            renderer.set_camera(camera);
            let frame = renderer
                .render_offscreen(&context.device, &context.queue, &scene, 64, 64, format)
                .unwrap();
            let at = (32 * 64 + 32) * 4;
            [0, 1, 2].map(|k| f32::from(frame.rgba8[at + k]) / 255.0)
        };
        let under = render(vec![grey.clone()]);
        let over = render(vec![
            grey,
            draw("q", 0.0, 2.0, fire),
            draw("q", -0.1, 2.0, fire),
            draw("q", -0.2, 2.0, fire),
        ]);
        let multisampled = render_samples(&context, format) > 1;
        let want = if multisampled {
            screen3(gamma_add(under.map(screen_to_linear), summed(&[fire; 3])))
        } else {
            // Each part adds its own screen value over black, in linear light.
            let one = summed(&[fire]);
            let l =
                |a: f32, s: f32| linear_to_screen(screen_to_linear(a) + 3.0 * screen_to_linear(s));
            [
                l(under[0], one[0]),
                l(under[1], one[1]),
                l(under[2], one[2]),
            ]
        };
        // A lit ground under the fire (the clear colour, or the sheet over it), not black.
        assert!(under[1] > 0.2, "the ground under the fire: {under:?}");
        for (got, want) in over.iter().zip(want) {
            assert!(
                (got - want).abs() <= 2.5 / 255.0,
                "over {under:?}: got {over:?}, want {want:?} (multisampled {multisampled})"
            );
        }
    }

    /// EFFECT-02-18: an alpha-blended billboard blends on the screen value, as the original's 8-bit
    /// target does. A dark half-covering part over a lit ground halves its screen value; the base
    /// blended in linear light and left it about three quarters as bright.
    #[test]
    fn the_gpu_blends_an_alpha_part_on_the_screen_value() {
        let _gpu = crate::capture::switches_lock();
        let Some(context) = crate::gpu::GpuContext::create().unwrap() else {
            return;
        };
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        if render_samples(&context, format) <= 1 {
            return;
        }
        let scene = crate::scene::Scene::empty();
        let mut art = EffectArt::default();
        art.tiers[0] = vec![vec![255u8; (TIER_SIDES[0] * TIER_SIDES[0] * 4) as usize]];
        let mut sheet = quad_mesh();
        sheet.parts[0].blend = Blend::Alpha;
        art.meshes.insert("sheet".into(), sheet);
        let camera =
            Camera::look_at(Vec3::new(0.0, 0.0, -10.0), Vec3::ZERO, Vec3::Y).with_clip(0.1, 100.0);
        let render = |parts: &[[f32; 4]]| {
            let mut renderer = crate::gpu::GpuRenderer::new(&context, &scene, format).unwrap();
            renderer.attach_effects(&context, &art).unwrap();
            let draws = parts
                .iter()
                .enumerate()
                .map(|(k, colour)| Draw::Billboard {
                    centre: [0.0, -0.1 * k as f32, 0.0],
                    width: 8.0,
                    height: 8.0,
                    colour: *colour,
                    mesh: "sheet",
                    heading: 0.0,
                })
                .collect();
            let emitted = vec![Emitted {
                draws,
                ..Emitted::default()
            }];
            renderer.set_effect_batch(EffectBatch::build(&art, &emitted, &camera, 1.0));
            renderer.set_camera(camera);
            let frame = renderer
                .render_offscreen(&context.device, &context.queue, &scene, 64, 64, format)
                .unwrap();
            let at = (32 * 64 + 32) * 4;
            [0, 1, 2].map(|k| f32::from(frame.rgba8[at + k]) / 255.0)
        };
        let ground = render(&[]);
        assert!(ground[1] > 0.2, "a lit ground: {ground:?}");
        let (disc, dust) = ([0.5, 0.3, 0.0], [0.6, 0.52, 0.44]);
        let got = render(&[[0.5, 0.3, 0.0, 0.5], [0.6, 0.52, 0.44, 0.25]]);
        let laid = gamma_over(ground.map(screen_to_linear), disc, 0.5);
        let want = screen3(gamma_over(laid, dust, 0.25));
        for (k, (got, want)) in got.iter().zip(want).enumerate() {
            let plain = (ground[k] * 0.5 + disc[k] * 0.5) * 0.75 + dust[k] * 0.25;
            assert!((want - plain).abs() < 1e-3, "the rule: {want} {plain}");
            assert!((got - want).abs() <= 2.5 / 255.0, "{got} want {want}");
        }
    }

    /// OBJECT-01-13 (owner's stone gate seen from above): a solid effect mesh hides its own far
    /// faces by depth. The door leaf's top face is the first triangle pair of its file and its
    /// back face one of the last; with the pass not writing depth the back face's inside was
    /// drawn over the top ("two slabs with an open gap"). Here the near quad (red) is emitted
    /// first and the far quad (blue) after it, at the same sort depth: the far one must lose.
    #[test]
    fn a_solid_mesh_hides_its_far_face_by_depth_not_by_order() {
        let _gpu = crate::capture::switches_lock();
        let Some(context) = crate::gpu::GpuContext::create().unwrap() else {
            return;
        };
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let scene = crate::scene::Scene::empty();
        let mut art = EffectArt::default();
        art.tiers[0] = vec![vec![255u8; (TIER_SIDES[0] * TIER_SIDES[0] * 4) as usize]];
        // A quad in the plane game y = `y` (game z is up; renderer z is game y).
        let wall = |y: f32| {
            let mut m = quad_mesh();
            let part = &mut m.parts[0];
            part.blend = Blend::Opaque;
            part.positions = vec![
                [-1.0, y, -1.0],
                [1.0, y, -1.0],
                [1.0, y, 1.0],
                [-1.0, y, 1.0],
            ];
            m
        };
        art.meshes.insert("near".into(), wall(-1.0));
        art.meshes.insert("far".into(), wall(1.0));
        let camera =
            Camera::look_at(Vec3::new(0.0, 0.0, -10.0), Vec3::ZERO, Vec3::Y).with_clip(0.1, 100.0);
        let draw = |mesh: &'static str, colour: [f32; 4]| Draw::Mesh {
            frame: Frame::at([0.0, 0.0, 0.0]),
            colour,
            mesh,
        };
        let emitted = vec![Emitted {
            draws: vec![
                draw("near", [1.0, 0.0, 0.0, 1.0]),
                draw("far", [0.0, 0.0, 1.0, 1.0]),
            ],
            ..Emitted::default()
        }];
        let batch = EffectBatch::build(&art, &emitted, &camera, 1.0);
        assert!(
            batch.runs.iter().all(|r| r.0 == Blend::Opaque),
            "a solid part keeps its own run: {:?}",
            batch.runs
        );
        let mut renderer = crate::gpu::GpuRenderer::new(&context, &scene, format).unwrap();
        renderer.attach_effects(&context, &art).unwrap();
        renderer.set_effect_batch(batch);
        renderer.set_camera(camera);
        let frame = renderer
            .render_offscreen(&context.device, &context.queue, &scene, 64, 64, format)
            .unwrap();
        let at = (32 * 64 + 32) * 4;
        let (r, b) = (frame.rgba8[at], frame.rgba8[at + 2]);
        assert!(r > 128 && b < 64, "the near face shows: r {r}, b {b}");
    }

    /// The sample count the renderer picks for `format`.
    fn render_samples(context: &crate::gpu::GpuContext, format: wgpu::TextureFormat) -> u32 {
        crate::gpu::GpuRenderer::new(context, &crate::scene::Scene::empty(), format)
            .map_or(1, |r| r.sample_count())
    }

    /// render-r66: an effect drawn under the water (the fish) comes first in its own runs, so
    /// the renderer draws it before the water surface and the rest after; a run never spans
    /// the two. The base had one run for both.
    /// EFFECT-02-R37-matemit35-1: the adding draw is `SRCALPHA, ONE` for `Additive` (the part's
    /// texel alpha times its vertex alpha weights the colour) and `ONE, ONE` for `AddOne`; the
    /// weight is applied in the shader before the target's `One, One`, so the blend state itself
    /// stays `One, One`.
    #[test]
    fn the_additive_part_is_weighted_by_its_vertex_alpha() {
        assert!(FX_WGSL.contains("let a = t.a * in.colour.a;"));
        assert!(FX_WGSL.contains("screen_add(in, true)"), "Additive weighs");
        assert!(FX_WGSL.contains("screen_add(in, false)"), "AddOne does not");
        let blend = add_blend();
        assert_eq!(blend.color.src_factor, wgpu::BlendFactor::One);
        assert_eq!(blend.color.dst_factor, wgpu::BlendFactor::One);
    }

    #[test]
    fn the_under_water_effects_come_first_in_their_own_runs() {
        let mut art = EffectArt::default();
        art.meshes.insert("q".into(), quad_mesh());
        let quad = |x: f32| Draw::Billboard {
            centre: [x, 0.0, 0.0],
            width: 1.0,
            height: 1.0,
            colour: [1.0; 4],
            mesh: "q",
            heading: 0.0,
        };
        let emitted = vec![
            Emitted {
                draws: vec![quad(1.0)],
                ..Emitted::default()
            },
            Emitted {
                draws: vec![quad(-1.0)],
                under_water: true,
                ..Emitted::default()
            },
        ];
        let camera = Camera::look_at(Vec3::new(0.0, 0.0, -10.0), Vec3::ZERO, Vec3::Y);
        let batch = EffectBatch::build(&art, &emitted, &camera, 1.0);
        assert_eq!(batch.under_water_runs, 1);
        assert_eq!(
            batch.runs,
            vec![(Blend::Additive, 0, 6), (Blend::Additive, 6, 6)]
        );
        // The under-water quad is the first run.
        let alone = EffectBatch::build(&art, &emitted[1..], &camera, 1.0);
        assert_eq!(&batch.vertices[..6], &alone.vertices[..]);
    }

    /// FX-01-R33-elflight33-1 (owner 2026-12-07): the elf and dark elf lanterns burn twice as
    /// bright in the Modern light; Low (a world-light factor of 1) and every other race keep 1.
    #[test]
    fn elf_and_dark_elf_lanterns_are_boosted_only_in_the_modern_light() {
        use crate::building_effects::{light_effect, modern_lantern_boost};
        for race in 1..=6 {
            let e = Emitted {
                world_light: true,
                lantern_boost: modern_lantern_boost(light_effect(race).unwrap()),
                ..Emitted::default()
            };
            let want = if race == 3 || race == 6 { 2.0 } else { 1.0 };
            assert_eq!(
                light_boost(&e, MODERN_WORLD_LIGHT_REACH),
                want,
                "race {race}"
            );
            assert_eq!(light_boost(&e, 1.0), 1.0, "race {race} at Low");
        }
        assert_eq!(modern_lantern_boost("Bindstone"), None);
    }

    /// RENDER-02-18 (liannonfx-r69) under blend-r70's general rule: a world light's halo (a draw
    /// noted in `world_halos`) and the instance's other additive draws carry the same screen
    /// value colour (the lantern's 0.7 x 0.1 adds 0.07 over black, EFFECT-02-06); before
    /// blend-r70 only the noted halo did, the rest read 0.245.
    #[test]
    fn a_world_lights_halo_adds_like_every_adding_part() {
        let mut art = EffectArt::default();
        art.meshes.insert("q".into(), quad_mesh());
        let quad = |x: f32| Draw::Billboard {
            centre: [x, 0.0, 0.0],
            width: 1.0,
            height: 1.0,
            colour: [0.7, 0.4, 0.0, 0.1],
            mesh: "q",
            heading: 0.0,
        };
        let emitted = vec![Emitted {
            draws: vec![quad(1.0), quad(-1.0)],
            world_light: true,
            world_halos: std::iter::once(1..2).collect(),
            ..Emitted::default()
        }];
        let camera = Camera::look_at(Vec3::new(0.0, 0.0, -10.0), Vec3::ZERO, Vec3::Y);
        let batch = EffectBatch::build(&art, &emitted, &camera, 1.0);
        for v in &batch.vertices {
            assert_eq!(v.colour, [0.7, 0.4, 0.0, 0.1]);
        }
        let s = gamma_add([0.0; 3], [0.07, 0.04, 0.0]).map(linear_to_screen);
        assert!((s[0] - 0.07).abs() < 1e-4, "{s:?}");
    }

    #[test]
    fn a_billboard_faces_the_camera_at_its_size() {
        let mut art = EffectArt::default();
        art.meshes.insert("q".into(), quad_mesh());
        let emitted = vec![Emitted {
            light_class: Default::default(),
            lantern_boost: None,
            draws: vec![Draw::Billboard {
                centre: [0.0, 0.0, 0.0],
                width: 2.0,
                height: 1.0,
                colour: [1.0; 4],
                mesh: "q",
                heading: 0.0,
            }],
            tint: None,
            under_water: false,
            world_light: false,
            world_halos: Vec::new(),
            shadow_draws: Vec::new(),
            lights: Vec::new(),
        }];
        // Looking along render +z: right is render -x or +x, up is +y.
        let camera = Camera::look_at(Vec3::new(0.0, 0.0, -10.0), Vec3::ZERO, Vec3::Y);
        let batch = EffectBatch::build(&art, &emitted, &camera, 1.0);
        assert_eq!(batch.vertices.len(), 6);
        assert_eq!(batch.runs, vec![(Blend::Additive, 0, 6)]);
        let xs: Vec<f32> = batch.vertices.iter().map(|v| v.position[0].abs()).collect();
        let ys: Vec<f32> = batch.vertices.iter().map(|v| v.position[1].abs()).collect();
        // The quad spans -1..1: a frame of x length 2 draws it 4 wide.
        assert!(xs.iter().all(|x| (x - 2.0).abs() < 1e-4), "{xs:?}");
        assert!(ys.iter().all(|y| (y - 1.0).abs() < 1e-4), "{ys:?}");
        assert!(batch.vertices.iter().all(|v| v.position[2].abs() < 1e-4));
    }

    /// EFFECT-02-17: a decal lies on the terrain's own triangles (a hump under it is followed, not
    /// drawn over it) and a small one shows twice its script colour. The base drew one flat quad
    /// at the frame's height, which the hump hid, at the plain colour.
    #[test]
    fn a_decal_lies_on_the_ground_and_a_small_one_shows_twice_its_colour() {
        let mut art = EffectArt::default();
        let mut quad = quad_mesh();
        quad.parts[0].blend = Blend::Alpha;
        art.meshes.insert("q".into(), quad);
        let camera = Camera::look_at(
            Vec3::new(14.0, 30.0, -10.0),
            Vec3::new(14.0, 0.0, 14.0),
            Vec3::Y,
        );
        // A ridge along the grid line x = 10 cells, half a unit high.
        let ridge = |x: f32, _: f32| (0.5 - (x / CELL_SIZE - 10.0).abs() * 0.5).max(0.0);
        let built = |scale: f32, tilt: bool| {
            let rows = if tilt {
                [[scale, 0.0, 0.0], [0.0, 0.0, scale], [0.0, -scale, 0.0]]
            } else {
                [[scale, 0.0, 0.0], [0.0, scale, 0.0], [0.0, 0.0, scale]]
            };
            let emitted = Emitted {
                draws: vec![Draw::Decal {
                    frame: Frame {
                        pos: [14.0, 14.0, 0.0],
                        rows,
                    },
                    colour: [0.25, 0.15, 0.0, 0.8],
                    mesh: "q",
                }],
                ..Emitted::default()
            };
            EffectBatch::build_on(&art, &[emitted], &camera, 1.0, Some(&ridge))
        };
        let small = built(1.7, false);
        let mut area = 0.0;
        for tri in small.vertices.chunks(3) {
            for v in tri {
                let [x, y, z] = v.position;
                assert!(
                    (y - ridge(x, z) - DECAL_LIFT).abs() < 1e-4,
                    "{:?}",
                    v.position
                );
            }
            // Laid, not only touching at its corners: the middle is on the ground too.
            let mid = |k: usize| tri.iter().map(|v| v.position[k]).sum::<f32>() / 3.0;
            assert!((mid(1) - ridge(mid(0), mid(2)) - DECAL_LIFT).abs() < 1e-4);
            let [a, b, c] = [tri[0].position, tri[1].position, tri[2].position];
            area += ((b[0] - a[0]) * (c[2] - a[2]) - (b[2] - a[2]) * (c[0] - a[0])).abs() / 2.0;
        }
        assert!((area - 3.4 * 3.4).abs() < 1e-2, "the whole quad: {area}");
        // A screen value (EFFECT-02-18), not made linear.
        assert_eq!(small.vertices[0].colour, [0.5, 0.3, 0.0, 0.8]);
        // Its size and turn come from the frame's y axis: a tilted frame still lies flat.
        assert!(!built(1.7, true).vertices.is_empty());
        // 14 units across is over the engine's small grid: the plain colour.
        let large = built(7.0, false);
        assert_eq!(large.vertices[0].colour, [0.25, 0.15, 0.0, 0.8]);
    }

    /// The view test (round 33): a light behind the camera used to take its slot by eye
    /// distance alone, and the light in view dropped out as the camera swung. The near-but-
    /// behind light loses; the visible one keeps its slot.
    #[test]
    fn a_light_off_the_view_loses_its_slot_to_a_visible_one() {
        let art = EffectArt::default();
        // Game space (x, y, z up): (0, -20, 2) sits ten units behind a camera at render
        // (0, 0, -10) looking along +z — nearer than the light in view, so the eye-distance
        // rule alone kept it; to_render swaps y and z.
        let emitted = vec![Emitted {
            light_class: Default::default(),
            lantern_boost: None,
            draws: Vec::new(),
            tint: None,
            under_water: false,
            world_light: false,
            world_halos: Vec::new(),
            shadow_draws: Vec::new(),
            lights: vec![
                LightDraw {
                    pos: [0.0, -20.0, 2.0],
                    range: 3.0,
                    colour: [2.0, 1.0, 1.0, 1.0],
                },
                LightDraw {
                    pos: [0.0, 10.0, 2.0],
                    range: 3.0,
                    colour: [2.0, 1.0, 1.0, 1.0],
                },
            ],
        }];
        let camera = Camera::look_at(
            Vec3::new(0.0, 0.0, -10.0),
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::Y,
        );
        let batch = EffectBatch::build(&art, &emitted, &camera, 1.0);
        assert_eq!(batch.lights.len(), 1, "{:?}", batch.lights);
        // The survivor is the light in view (game y +10 -> render z +10, dead ahead).
        assert!(
            (batch.lights[0].pos[2] - 10.0).abs() < 1e-4,
            "{:?}",
            batch.lights
        );
    }

    /// A lantern's `NewMovie(2)` submits the same light twice and the engine keeps both draws
    /// (EFFECT-01-05, 0x008A8430): one slot, counted twice. Two different lights at one spot keep
    /// their own slots.
    #[test]
    fn a_repeated_light_draw_is_counted_not_dropped() {
        let art = EffectArt::default();
        let draw = |colour: [f32; 4]| LightDraw {
            pos: [0.0, 10.0, 2.0],
            range: 3.0,
            colour,
        };
        let emitted = vec![Emitted {
            light_class: Default::default(),
            lantern_boost: None,
            draws: Vec::new(),
            tint: None,
            under_water: false,
            world_light: false,
            world_halos: Vec::new(),
            shadow_draws: Vec::new(),
            lights: vec![
                draw([0.5, 0.5, 0.6, 3.3]),
                draw([0.5, 0.5, 0.6, 3.3]),
                draw([1.0, 0.0, 0.0, 3.3]),
            ],
        }];
        let camera = Camera::look_at(Vec3::new(0.0, 0.0, -10.0), Vec3::ZERO, Vec3::Y);
        let batch = EffectBatch::build(&art, &emitted, &camera, 1.0);
        let mut rows: Vec<(f32, u32)> = batch
            .lights
            .iter()
            .map(|l| (l.colour[0], l.draws))
            .collect();
        rows.sort_by(|a, b| a.0.total_cmp(&b.0));
        assert_eq!(rows, vec![(0.5, 2), (1.0, 1)]);
    }

    /// The slots the uniform carries: a night view with more lights than the budget keeps the
    /// strongest `MAX_EFFECT_LIGHTS` instead of dropping the rest (owner 2026-12-06: 64).
    #[test]
    fn the_light_list_fills_the_uniforms_slots() {
        let art = EffectArt::default();
        let lights = (0..(MAX_EFFECT_LIGHTS as i32 + 24))
            .map(|i| LightDraw {
                pos: [i as f32 * 0.5, 0.0, 2.0],
                range: 3.0,
                colour: [2.0, 1.0, 1.0, 1.0],
            })
            .collect();
        let emitted = vec![Emitted {
            light_class: Default::default(),
            lantern_boost: None,
            draws: Vec::new(),
            tint: None,
            under_water: false,
            world_light: false,
            world_halos: Vec::new(),
            shadow_draws: Vec::new(),
            lights,
        }];
        // The camera centred over the row's middle: every light is in view.
        let camera = Camera::look_at(
            Vec3::new(22.0, 0.0, -90.0),
            Vec3::new(22.0, 0.0, 0.0),
            Vec3::Y,
        );
        let batch = EffectBatch::build(&art, &emitted, &camera, 1.0);
        assert_eq!(batch.lights.len(), MAX_EFFECT_LIGHTS);
        assert_eq!(MAX_EFFECT_LIGHTS, 64, "the uniform's slot count");
    }

    /// The slot budget keeps a standing light (a lantern's, a torch's, a monument's) before the
    /// moving ones: the original's light map holds every light (RENDER-02-14), so a town's
    /// lantern must not vanish because a battle's spell flashes are nearer (lightsrc54).
    #[test]
    fn a_standing_light_keeps_its_slot_against_nearer_moving_lights() {
        use crate::effects::eval::LightClass;
        let art = EffectArt::default();
        let light = |pos: [f32; 3], range: f32, colour: [f32; 4]| LightDraw { pos, range, colour };
        let standing = Emitted {
            light_class: LightClass {
                fixed: true,
                ..LightClass::default()
            },
            world_light: true,
            lights: vec![light([0.0, 40.0, 1.0], 4.0, [0.3, 0.3, 0.3, 1.0])],
            ..Emitted::default()
        };
        let moving: Vec<Emitted> = (0..MAX_EFFECT_LIGHTS)
            .map(|i| Emitted {
                light_class: LightClass::default(),
                lights: vec![light(
                    [i as f32 * 0.1 - 3.0, 0.0, 1.0],
                    6.0,
                    [1.0, 1.0, 1.0, 1.0],
                )],
                ..Emitted::default()
            })
            .collect();
        let mut emitted = moving;
        emitted.push(standing);
        let camera = Camera::look_at(Vec3::new(0.0, 0.0, -10.0), Vec3::ZERO, Vec3::Y);
        let batch = EffectBatch::build(&art, &emitted, &camera, 1.0);
        assert!(
            batch.lights.iter().any(|l| (l.pos[2] - 40.0).abs() < 1e-3),
            "the standing light kept its slot: {:?}",
            batch.lights.iter().map(|l| l.pos).collect::<Vec<_>>()
        );
    }

    /// RENDER-02-19a (ours, owner 2026-12-11): at Lighting Extreme a spell's moving light gets
    /// the minimum reach and the gain; below Extreme the data's reach and colour stay; a fire
    /// is not a spell and keeps its own light at both levels.
    #[test]
    fn a_spell_light_is_raised_at_extreme_only() {
        use crate::effects::eval::LightClass;
        use crate::xtune;
        let art = EffectArt::default();
        let light = |range: f32, colour: [f32; 4]| LightDraw {
            pos: [0.0, 0.0, 1.0],
            range,
            colour,
        };
        let emitted = vec![
            Emitted {
                light_class: LightClass {
                    spell: true,
                    ..LightClass::default()
                },
                lights: vec![light(0.3, [0.4, 0.3, 0.1, 3.3])],
                ..Emitted::default()
            },
            Emitted {
                light_class: LightClass {
                    fixed: true,
                    fire: true,
                    ..LightClass::default()
                },
                lights: vec![light(6.3, [0.5, 0.25, 0.1, 3.3])],
                ..Emitted::default()
            },
        ];
        let camera = Camera::look_at(Vec3::new(0.0, 0.0, -10.0), Vec3::ZERO, Vec3::Y);
        // These rows and the level are process-wide: keep what the test found and put it back.
        let saved = (
            crate::quality::extreme_lights(),
            crate::quality::light_override(),
            crate::quality::modern_point_lights(),
            xtune::value("spell_light_reach"),
            xtune::value("spell_light_gain"),
        );
        crate::quality::set_light_override(Some(true));
        crate::quality::set_modern_point_lights(true);
        xtune::set("spell_light_reach", 3.0);
        xtune::set("spell_light_gain", 1.5);

        // Below Extreme (High): the data's light.
        crate::quality::set_extreme_lights(false);
        let high = EffectBatch::build(&art, &emitted, &camera, 1.0);
        assert!(high.extreme.is_none());
        let high_ranges: Vec<f32> = high.lights.iter().map(|l| l.range).collect();
        assert!(high_ranges.contains(&0.3), "{high_ranges:?}");
        assert!(high_ranges.contains(&6.3), "{high_ranges:?}");
        assert!(
            high.lights.iter().any(|l| l.colour == [0.4, 0.3, 0.1, 3.3]),
            "the spell's own colour below Extreme: {:?}",
            high.lights
        );

        // At Extreme: the spell's 0.3 reach comes out at the minimum, its colour gained; the
        // campfire keeps the fire rule's reach (the Modern world reach) and its own colour.
        crate::quality::set_extreme_lights(true);
        let extreme = EffectBatch::build(&art, &emitted, &camera, 1.0);
        let lists = extreme.extreme.as_ref().unwrap();
        let spell = lists.moving.first().unwrap();
        assert!((spell.light.range - 3.0).abs() < 1e-6, "{:?}", spell.light);
        let gained = [0.4 * 1.5, 0.3 * 1.5, 0.1 * 1.5, 3.3];
        assert_eq!(spell.light.colour, gained);
        let fire = lists.fixed.first().unwrap();
        assert!(
            (fire.light.range - 6.3 * MODERN_WORLD_LIGHT_REACH).abs() < 1e-4,
            "{:?}",
            fire.light
        );
        assert_eq!(fire.light.colour, [0.5, 0.25, 0.1, 3.3]);

        crate::quality::set_extreme_lights(saved.0);
        crate::quality::set_light_override(saved.1);
        crate::quality::set_modern_point_lights(saved.2);
        for (name, value) in [
            ("spell_light_reach", saved.3),
            ("spell_light_gain", saved.4),
        ] {
            if let Some(v) = value {
                xtune::set(name, v);
            }
        }
    }
}
