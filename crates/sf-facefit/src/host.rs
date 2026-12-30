// SPDX-License-Identifier: GPL-3.0-or-later
//! The shipped head an insert is fitted to: its `.msb` head part, its face texture and FACE-01's
//! rig (the landmark finder). Read-only use of `sf-assets` and `sf-face`.

use std::path::{Path, PathBuf};

use sf_assets::{BorDocument, BsiDocument, MsbDocument};
use sf_core::error::{Error, ErrorKind, R};
use sf_face::head::{is_head_bone, HeadMesh};
use sf_face::landmarks::find_rig;
use sf_face::overrides::Override;
use sf_face::preview::Texture;
use sf_face::rig::FaceRig;
use sf_face::track::fnv1a64;
use sf_face::v3::{self, V3};

use crate::surface::{orient, vertex_normals, Surface};

/// An RGBA8 picture.
#[derive(Clone, Debug, Default)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Image {
    /// Nearest texel, wrapping.
    pub fn sample(&self, u: f32, v: f32) -> [f32; 3] {
        if self.width == 0 || self.height == 0 {
            return [0.5; 3];
        }
        let x = ((u.rem_euclid(1.0)) * self.width as f32) as u32 % self.width;
        let y = ((v.rem_euclid(1.0)) * self.height as f32) as u32 % self.height;
        let i = ((y as usize) * (self.width as usize) + x as usize) * 4;
        match self.rgba.get(i..i + 4) {
            Some([r, g, b, _]) => [
                f32::from(*r) / 255.0,
                f32::from(*g) / 255.0,
                f32::from(*b) / 255.0,
            ],
            _ => [0.5; 3],
        }
    }

    /// Nearest texel's alpha (0..1), wrapping; an empty image is opaque.
    pub fn alpha(&self, u: f32, v: f32) -> f32 {
        if self.width == 0 || self.height == 0 {
            return 1.0;
        }
        let x = ((u.rem_euclid(1.0)) * self.width as f32) as u32 % self.width;
        let y = ((v.rem_euclid(1.0)) * self.height as f32) as u32 % self.height;
        let i = ((y as usize) * (self.width as usize) + x as usize) * 4 + 3;
        self.rgba.get(i).map_or(1.0, |a| f32::from(*a) / 255.0)
    }

    /// Bilinear texel (used by the bake: the host texture is sampled between texels).
    pub fn sample_bilinear(&self, u: f32, v: f32) -> [f32; 3] {
        if self.width == 0 || self.height == 0 {
            return [0.5; 3];
        }
        let fx = u.rem_euclid(1.0) * self.width as f32 - 0.5;
        let fy = v.rem_euclid(1.0) * self.height as f32 - 0.5;
        let x0 = fx.floor();
        let y0 = fy.floor();
        let (tx, ty) = (fx - x0, fy - y0);
        let texel = |x: f32, y: f32| -> [f32; 3] {
            let xi = (x as i64).rem_euclid(i64::from(self.width)) as u32;
            let yi = (y as i64).rem_euclid(i64::from(self.height)) as u32;
            let i = ((yi as usize) * (self.width as usize) + xi as usize) * 4;
            match self.rgba.get(i..i + 4) {
                Some([r, g, b, _]) => [
                    f32::from(*r) / 255.0,
                    f32::from(*g) / 255.0,
                    f32::from(*b) / 255.0,
                ],
                _ => [0.5; 3],
            }
        };
        let (c00, c10) = (texel(x0, y0), texel(x0 + 1.0, y0));
        let (c01, c11) = (texel(x0, y0 + 1.0), texel(x0 + 1.0, y0 + 1.0));
        let mut out = [0.0f32; 3];
        for c in 0..3 {
            let a = c00[c] * (1.0 - tx) + c10[c] * tx;
            let b = c01[c] * (1.0 - tx) + c11[c] * tx;
            out[c] = a * (1.0 - ty) + b * ty;
        }
        out
    }

    /// A [`Texture`] view for sf-face's previewer.
    pub fn view(&self) -> Texture<'_> {
        Texture {
            width: self.width,
            height: self.height,
            rgba: &self.rgba,
        }
    }
}

/// One shipped head, as the fitter sees it.
#[derive(Clone, Debug)]
pub struct Host {
    pub stem: String,
    /// Head part of the `.msb` (all submeshes with head-bone vertices).
    pub head: HeadMesh,
    /// FACE-01's rig: the landmarks in bind space and the painted overlays.
    pub rig: FaceRig,
    /// The head's face texture, when it decodes.
    pub texture: Option<Image>,
    /// Head-bone triangles (indices into [`Host::head`]'s positions).
    pub triangles: Vec<[u32; 3]>,
    /// Indices of the vertices mostly on the head bone.
    pub surface: Vec<u32>,
    /// The face submesh's head region, welded (the shipped, faceted surface).
    pub region: Surface,
    /// The surface the insert is fitted to, cut and stitched into: the HD file's face region
    /// as the game draws it ([`Host::load_hd`]), or [`Host::region`] after PN-triangle
    /// refinement when there is no HD file.
    pub smooth: Surface,
    /// The surface the fit *reads* (`crate::fit`, `crate::features`): the head region at the
    /// source mesh's [`PN_SEGMENTS`] density, whatever the figure quality the HD file was
    /// written at (FACE-02-40). [`Host::smooth`] split flatly to that density: same shape, same
    /// UVs, more samples - the stitch, the patch and the hide list keep `smooth`, whose
    /// triangles the game draws (the orc variant, `crate::orc`, reads `smooth` too).
    pub fit: Surface,
    /// Mean edge length of the shipped head region after [`PN_SEGMENTS`] PN steps (the density
    /// [`Host::fit`] is held at), in mesh units.
    pub preview_edge: f32,
    /// Which mesh [`Host::smooth`] is: an insert's hide list is only valid on that mesh.
    pub version: HostVersion,
    /// For an HD host: `(submesh, triangle)` in the HD file of each [`Host::smooth`]
    /// triangle (empty for the PN-refined shipped host, whose triangles the game never draws).
    pub smooth_origin: Vec<(u32, u32)>,
    /// How [`Host::rig`] was obtained (FACE-02-15).
    pub rig_repair: crate::rigcheck::RigRepair,
    /// The mesh's override (FACE-01-13): the built-in one, with the player's laid over it by
    /// [`Host::set_user_override`]. Its landmark edits are applied to [`Host::rig`] after the
    /// rig check; its eyeball edits place the insert's eyeball units (FACE-02-22). Its tuning
    /// and mouth-lens flag are FACE-01's and not used here.
    pub overrides: Override,
    /// The head's other drawn submeshes (beard, cap, hair, hood; FACE-02-33): they hide the
    /// mouth's inside where their texture is opaque.
    pub layers: Vec<Layer>,
    /// Whether the face material is alpha-tested (blend modes 0-2): its cut texels are not drawn
    /// and its region leaves out the triangles they cover ([`alpha_cut`], FACE-02-33).
    pub face_alpha_tested: bool,
    /// The painted row of bared teeth the rig's mouth was moved onto
    /// ([`crate::orc::bare_painted_mouth`], FACE-02-38); `None` for every other head.
    pub bared_teeth: Option<crate::orc::FangBand>,
}

/// The renderer's alpha test (`sf-render`'s `ALPHA_CUT`): a texel at or below this alpha is
/// discarded on an alpha-tested material.
pub const ALPHA_DRAWN: f32 = 0.5 / 255.0;
/// A face-region triangle whose texture the alpha test discards over more than this share of
/// it is not drawn (ours: half), so it is no surface for the fit, the stitch, the bake or the
/// checks (FACE-02-33: the stepped heads' fringe cards over the forehead, alpha 0 but for the
/// strands; fitted around, their transparent area lay as dark shards over the brow).
pub const CUT_SHARE: f32 = 0.5;
/// Samples per triangle edge for [`alpha_cut`] (15 barycentric points).
const CUT_SAMPLES: u32 = 4;

/// Whether the alpha test discards more than [`CUT_SHARE`] of a triangle with corner texture
/// coordinates `uv` (sampled at the points of a 4-step barycentric grid).
pub fn alpha_cut(texture: &Image, uv: [[f32; 2]; 3]) -> bool {
    let n = CUT_SAMPLES;
    let (mut cut, mut all) = (0u32, 0u32);
    for i in 0..=n {
        for j in 0..=n - i {
            let (a, b) = (i as f32 / n as f32, j as f32 / n as f32);
            let c = 1.0 - a - b;
            let u = uv[0][0] * a + uv[1][0] * b + uv[2][0] * c;
            let v = uv[0][1] * a + uv[1][1] * b + uv[2][1] * c;
            all += 1;
            if texture.alpha(u, v) <= ALPHA_DRAWN {
                cut += 1;
            }
        }
    }
    cut as f32 > CUT_SHARE * all as f32
}

/// A submesh of the head other than the face one, as the game draws it over the face.
#[derive(Clone, Debug, Default)]
pub struct Layer {
    /// The `.msb` submesh index.
    pub submesh: usize,
    /// Its triangles (indices into [`Host::head`]'s positions and uvs).
    pub triangles: Vec<[u32; 3]>,
    /// The material's texture name (`.dds` stem, lower case), when it names one.
    pub texture_name: Option<String>,
    /// The decoded texture ([`Host::set_layer_textures`]); `None`: unknown, hides nothing.
    pub texture: Option<Image>,
    /// The material's blend mode byte (`+0x0A`; 0 `ONE_ZERO`, 2 `SRCALPHA_INVSRCALPHA`).
    pub blend: u8,
    /// The material's opacity byte (`+0x0B`, `Opacity * 255`).
    pub opacity: u8,
}

/// A layer texel at least this opaque hides what lies behind it (ours: half; the game's alpha
/// test draws any texel above 0.5/255 in full on a `ONE_ZERO` material, so half is the
/// stricter reading of a blended edge).
pub const LAYER_OPAQUE: f32 = 0.5;

impl Layer {
    /// Whether the layer hides what lies behind it at texture coordinate `uv`: an opaque
    /// (`ONE_ZERO`) or alpha-blended material at least [`LAYER_OPAQUE`] opaque, whose texel there
    /// is too. Additive and the colour-multiplying modes hide nothing; neither does a layer
    /// whose texture is not known.
    pub fn hides(&self, uv: [f32; 2]) -> bool {
        if !matches!(self.blend, 0 | 2) || f32::from(self.opacity) / 255.0 < LAYER_OPAQUE {
            return false;
        }
        self.texture
            .as_ref()
            .is_some_and(|t| t.alpha(uv[0], uv[1]) >= LAYER_OPAQUE)
    }
}

/// Where the host surface came from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HostSource {
    /// The shipped `.msb`, PN-refined here (a preview only: the game draws other triangles).
    #[default]
    ShippedPn,
    /// `models_hd/<stem>.glb` as written by sf-meshhd, used as it is.
    Hd,
}

/// The identity of the host mesh an insert was stitched into (FACE-02-12): the game refuses an
/// explicit hide list made for another mesh of the same figure (FACE-02-20, `host_triangles`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostVersion {
    pub source: HostSource,
    /// FNV-1a 64 of the file the surface was read from.
    pub file_hash: u64,
    /// The face submesh's index in that file.
    pub face_submesh: u32,
    /// Triangles per submesh of that file, in file order.
    pub submesh_triangles: Vec<u32>,
}

impl HostVersion {
    /// The whole mesh's triangle count (the contract's `host_triangles`).
    pub fn host_triangles(&self) -> u32 {
        self.submesh_triangles.iter().sum()
    }
}

/// The HD model folder the game's setup writes (`%LOCALAPPDATA%\OpenForce\gamedata\models_hd`),
/// unless `OPENFORCE_MODELS_HD` names another: [`hd_dir_shard`] first, then the per-user cache (the
/// fitter tools' own default).
pub fn hd_dir() -> Option<PathBuf> {
    if let Some(p) = hd_dir_shard() {
        return Some(p);
    }
    std::env::var_os("LOCALAPPDATA").map(|l| {
        PathBuf::from(l)
            .join("OpenForce")
            .join("gamedata")
            .join("models_hd")
    })
}

/// The HD model folder a **test routine** may read: `OPENFORCE_MODELS_HD`, else the curated game
/// folder the shard names (`OPENFORCE_GAMEDATA`, or `SPELLFORCE_INSTALL` / `SPELLFORCE_CORPUS`
/// when it holds a conversion). Never the player's per-user cache (owner row 2026-11-25: a test
/// routine works in its shard); `None` means the test skips.
pub fn hd_dir_shard() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("OPENFORCE_MODELS_HD") {
        return Some(PathBuf::from(p));
    }
    sf_assets::GamedataDir::resolve_shard().map(|dir| dir.models_hd_dir())
}

/// PN steps per source edge for the smooth host (ours: 4 gives ~16 triangles per facet, finer
/// than the insert's rim spacing on a hero head).
pub const PN_SEGMENTS: u32 = 4;
/// The figure crease angle of sf-meshhd (`ASSETS-03-3`).
pub const PN_CREASE_DEG: f32 = 50.0;
/// The most flat splits [`Host::fit`] takes to reach [`PN_SEGMENTS`]' density (ours: a 3-segment
/// figure's head region is 1.3 the edge of the source's 4-step preview, so 2; the bound only
/// keeps a broken HD file from splitting without end).
pub const MAX_FIT_SPLITS: u32 = 4;

/// Mean edge length of a surface's triangles, in its units (0 for a surface without triangles).
pub fn mean_edge(surface: &Surface) -> f32 {
    let (mut sum, mut n) = (0.0f32, 0usize);
    for t in &surface.triangles {
        for k in 0..3 {
            let (Some(a), Some(b)) = (
                surface.positions.get(t[k] as usize),
                surface.positions.get(t[(k + 1) % 3] as usize),
            ) else {
                continue;
            };
            sum += v3::len(v3::sub(*a, *b));
            n += 1;
        }
    }
    sum / n.max(1) as f32
}

/// How many flat splits a host surface with edge length `drawn_edge` needs to be read at
/// `preview_edge`, the source mesh's [`PN_SEGMENTS`] density (FACE-02-40): none when it is
/// already that dense (an HD file written at 4 segments per edge), the ratio rounded up
/// otherwise, and never more than [`MAX_FIT_SPLITS`] however broken the file.
pub fn fit_splits(drawn_edge: f32, preview_edge: f32) -> u32 {
    (drawn_edge / preview_edge.max(1e-9))
        .ceil()
        .clamp(1.0, MAX_FIT_SPLITS as f32) as u32
}

/// `surface` split flatly `splits` times per edge with its vertex normals recomputed: the same
/// shape and UVs, that many times denser, its normals the finer surface's (FACE-02-40), on the
/// side `surface`'s are on (lane face166). The game's meshes wind their triangles inwards;
/// recomputed from the winding alone the normals pointed into the head on every HD host, so no
/// rule that asks whether the host faces the skin's way held: [`crate::fit`] cut the skin off
/// round the eyes wherever its border was far enough off to look, and the host's own face stayed
/// drawn over them.
fn densified(surface: &Surface, splits: u32) -> Surface {
    let n = splits.max(1);
    if n == 1 {
        return surface.clone();
    }
    let chosen = vec![true; surface.triangles.len()];
    let mut out = surface.refined_subset(&chosen, n);
    // The splits' interpolated normals say which side is out.
    let side = std::mem::take(&mut out.normals);
    out.normals = vertex_normals(&out.positions, &out.triangles);
    let agree: f32 = out
        .normals
        .iter()
        .zip(&side)
        .map(|(n, s)| v3::dot(*n, *s).signum())
        .sum();
    if agree < 0.0 {
        for n in &mut out.normals {
            *n = v3::scale(*n, -1.0);
        }
    }
    out
}

impl Host {
    /// Load a figure mesh from the unpacked corpus. `stem` is a `figure_*` name.
    pub fn load(corpus: &Path, stem: &str) -> R<Self> {
        let msb = read(&corpus.join(format!("skinning/b20/{stem}.msb")))?;
        let bsi = read(&corpus.join(format!("skinning/b20/{stem}.bsi")))?;
        let bor = read(&corpus.join(format!("animation/{stem}.bor")))?;
        let lookup = |name: &str| {
            std::fs::read(corpus.join(format!("texture/{}.dds", texture_stem(name)))).ok()
        };
        let mut host = Self::shipped(stem, &msb, &bsi, &bor, &lookup)?;
        host.set_layer_textures(&lookup);
        Ok(host)
    }

    /// Make the host from its sources as bytes, with no folder (FACE-02-18): the shipped
    /// `.msb`, `.bsi` and `.bor`, the face texture's `.dds` (the one the mesh's face material
    /// names; `None` paints nothing) and the HD file when the game draws it. A broken HD file
    /// is an error here; [`Host::use_hd`] lets a caller fall back to the shipped mesh.
    pub fn from_bytes(
        stem: &str,
        msb: &[u8],
        bsi: &[u8],
        bor: &[u8],
        texture: Option<&[u8]>,
        hd: Option<&[u8]>,
    ) -> R<Self> {
        let mut host = Self::shipped(stem, msb, bsi, bor, &|_| texture.map(<[u8]>::to_vec))?;
        if let Some(bytes) = hd {
            host.use_hd(bytes, &format!("{stem}.glb"))?;
        }
        Ok(host)
    }

    /// The shipped host from its mesh bytes; `texture` answers the face material's texture
    /// name with the `.dds` bytes.
    fn shipped(
        stem: &str,
        msb_bytes: &[u8],
        bsi: &[u8],
        bor: &[u8],
        texture: &dyn Fn(&str) -> Option<Vec<u8>>,
    ) -> R<Self> {
        let msb = MsbDocument::parse(msb_bytes).map_err(|e| fail(format!("{stem}.msb: {e}")))?;
        let bsi = BsiDocument::parse(bsi).map_err(|e| fail(format!("{stem}.bsi: {e}")))?;
        let bor = BorDocument::parse(bor).map_err(|e| fail(format!("{stem}.bor: {e}")))?;
        let head = HeadMesh::extract(&msb, &bsi, &bor);
        if head.head_vertex_count() < 24 {
            return Err(fail(format!(
                "{stem}: only {} head vertices",
                head.head_vertex_count()
            )));
        }
        let texture = head
            .face_texture
            .as_ref()
            .and_then(|n| texture(n))
            .and_then(|bytes| decode_texture(&bytes));
        let rig = {
            let t = texture.as_ref().map(Image::view);
            find_rig(stem, fnv1a64(msb_bytes), &head, t.as_ref())
                .map_err(|e| fail(format!("{stem}: no face rig: {e:?}")))?
        };
        let weight = |i: u32| head.head_weight.get(i as usize).copied().unwrap_or(0.0);
        let triangles: Vec<[u32; 3]> = head
            .triangles
            .iter()
            .filter(|t| (weight(t[0]) + weight(t[1]) + weight(t[2])) / 3.0 >= 0.5)
            .copied()
            .collect();
        let surface: Vec<u32> = (0..head.positions.len() as u32)
            .filter(|i| weight(*i) >= 0.5)
            .collect();
        // The drawn and measured region: the face submesh's triangles that the head bone and
        // its jaw bones carry at least a quarter of (ours: keeps the neck's transition ring,
        // drops the body; the jaw, FACE-02-26).
        let face_range = head
            .submeshes
            .iter()
            .find(|(s, _, _)| Some(*s) == head.face_submesh)
            .map(|(_, first, count)| *first..*first + *count)
            .unwrap_or(0..head.positions.len() as u32);
        let face_alpha_tested = head
            .face_submesh
            .and_then(|f| msb.submeshes.get(f))
            .is_none_or(|m| m.material_raw.get(0x0A).copied().unwrap_or(0) <= 2);
        // FACE-02-33: what the alpha test discards is not drawn, so it is not the face.
        let drawn = |t: &[u32; 3]| {
            let Some(image) = texture.as_ref().filter(|_| face_alpha_tested) else {
                return true;
            };
            let uv = t.map(|v| head.uvs.get(v as usize).copied().unwrap_or([0.0; 2]));
            !alpha_cut(image, uv)
        };
        let region_tris: Vec<[u32; 3]> = head
            .triangles
            .iter()
            .filter(|t| t.iter().all(|v| face_range.contains(v)))
            .filter(|t| (weight(t[0]) + weight(t[1]) + weight(t[2])) / 3.0 >= 0.25)
            .filter(|t| drawn(t))
            .copied()
            .collect();
        let mut region = Surface::weld(&head.positions, &head.uvs, &region_tris, 1e-5);
        let mut smooth = region.pn_refined(PN_SEGMENTS, PN_CREASE_DEG);
        // Normals point away from the head's middle.
        for s in [&mut region, &mut smooth] {
            let (lo, hi) = s.bounds();
            let mid = v3::scale(v3::add(lo, hi), 0.5);
            let positions = s.positions.clone();
            orient(&mut s.normals, &positions, |p| v3::sub(p, mid));
        }
        // FACE-02-15: a rig that is not a face is found again before anything is fitted to it.
        let (mut rig, rig_repair) = crate::rigcheck::checked(
            stem,
            fnv1a64(msb_bytes),
            &head,
            texture.as_ref(),
            &smooth,
            rig,
        );
        // FACE-02-22: the built-in override's landmark edits (a broken one leaves the rig as
        // found; the built-in list is checked by sf-face's tests).
        let overrides = sf_face::overrides::resolve(stem, None).unwrap_or_default();
        let edited = overrides.landmarks_only().apply(&mut rig).is_ok();
        let rig_repair = rig_repair.after_override(
            crate::rigcheck::RigShape::of(&rig),
            edited && !overrides.landmarks.is_empty(),
        );
        let layers = layers_of(&msb, &head);
        let version = HostVersion {
            source: HostSource::ShippedPn,
            file_hash: fnv1a64(msb_bytes),
            face_submesh: head.face_submesh.unwrap_or(0) as u32,
            submesh_triangles: msb
                .submeshes
                .iter()
                .map(|s| s.triangle_count() as u32)
                .collect(),
        };
        // FACE-02-40: the fit reads the shipped head at the PN preview's density; an HD host
        // below that density is split up to it in `use_hd`.
        let preview_edge = mean_edge(&smooth);
        let fit = smooth.clone();
        Ok(Self {
            stem: stem.to_string(),
            head,
            rig,
            texture,
            triangles,
            surface,
            region,
            smooth,
            fit,
            preview_edge,
            version,
            smooth_origin: Vec::new(),
            rig_repair,
            overrides,
            layers,
            face_alpha_tested,
            bared_teeth: None,
        })
    }

    /// Decode each layer's texture: `texture` answers a texture stem (lower case, no `.dds`)
    /// with its bytes (FACE-02-33). A layer whose texture is not found hides nothing.
    pub fn set_layer_textures(&mut self, texture: &dyn Fn(&str) -> Option<Vec<u8>>) {
        for l in &mut self.layers {
            l.texture = l
                .texture_name
                .as_deref()
                .and_then(texture)
                .and_then(|bytes| decode_texture(&bytes));
        }
    }

    /// Lay the player's override file `text` (`faces/overrides/<stem>.json`) over the
    /// built-in one: its landmark edits move the rig's landmarks, its eyeball edits place the
    /// eyeball units. An override that does not parse or check (unknown landmark or side, a
    /// number out of range) is an error, and the host is left as it was.
    pub fn set_user_override(&mut self, text: &str) -> R<()> {
        let merged = sf_face::overrides::resolve(&self.stem, Some(text))?;
        let mut rig = self.rig.clone();
        merged.apply(&mut rig.clone())?;
        merged.landmarks_only().apply(&mut rig)?;
        self.rig_repair = self.rig_repair.after_override(
            crate::rigcheck::RigShape::of(&rig),
            !merged.landmarks.is_empty(),
        );
        self.rig = rig;
        self.overrides = merged;
        Ok(())
    }

    /// Load the host with its HD mesh (`<hd_dir>/<stem>.glb`) as the surface: the shipped mesh
    /// still gives the rig and the texture; the insert is fitted to, cut from and stitched into
    /// the triangles the game draws. The HD file must have the shipped file's submeshes in
    /// order and a head bone.
    pub fn load_hd(corpus: &Path, stem: &str, hd_dir: &Path) -> R<Self> {
        let mut host = Self::load(corpus, stem)?;
        let path = hd_dir.join(format!("{stem}.glb"));
        let bytes = read(&path)?;
        host.use_hd(&bytes, &path.display().to_string())?;
        Ok(host)
    }

    /// Make the HD file's face submesh (`bytes`, called `path` in errors) the surface the
    /// insert is fitted to. On an error the host is left as it was (the shipped mesh).
    pub fn use_hd(&mut self, bytes: &[u8], path: &str) -> R<()> {
        let host = self;
        let hd = sf_assets::gltf::read_glb(bytes).map_err(|e| fail(format!("{path}: {e}")))?;
        let face = host.head.face_submesh.unwrap_or(0);
        let Some(sub) = hd.submeshes.get(face) else {
            return Err(fail(format!("{}: no submesh {face}", path)));
        };
        if let (Some(a), Some(b)) = (&sub.texture, &host.head.face_texture) {
            if !texture_stem(a).eq_ignore_ascii_case(texture_stem(b)) {
                return Err(fail(format!(
                    "{}: submesh {face} draws {a}, the shipped face {b}",
                    path
                )));
            }
        }
        // The HD file's bones have no parents: the shipped skeleton's jaw bones join the head
        // bone by name (FACE-02-26).
        let head_bones: Vec<bool> = hd
            .bones
            .iter()
            .map(|b| is_head_bone(&b.name) || host.head.jaw_bones.contains(&b.name))
            .collect();
        let Some(skin) = &sub.skin else {
            return Err(fail(format!("{}: face submesh unskinned", path)));
        };
        let weight: Vec<f32> = skin
            .iter()
            .map(|s| {
                s.bone
                    .iter()
                    .zip(s.weight)
                    .filter(|(b, _)| head_bones.get(usize::from(**b)) == Some(&true))
                    .map(|(_, w)| w)
                    .sum()
            })
            .collect();
        let w = |v: u32| weight.get(v as usize).copied().unwrap_or(0.0);
        let positions: Vec<V3> = sub.vertices.iter().map(|v| v.position).collect();
        let uvs: Vec<[f32; 2]> = sub.vertices.iter().map(|v| v.uv).collect();
        let all: Vec<[u32; 3]> = sub.indices.as_chunks::<3>().0.to_vec();
        // The same region rule as the shipped head (a quarter of the head bone on average).
        let texture = host.texture.as_ref().filter(|_| host.face_alpha_tested);
        let picked: Vec<u32> = (0..all.len() as u32)
            .filter(|t| {
                let t = all[*t as usize];
                (w(t[0]) + w(t[1]) + w(t[2])) / 3.0 >= 0.25
                    // FACE-02-33: the alpha test's cut triangles are not drawn.
                    && texture.is_none_or(|image| {
                        !alpha_cut(
                            image,
                            t.map(|v| uvs.get(v as usize).copied().unwrap_or([0.0; 2])),
                        )
                    })
            })
            .collect();
        let tris: Vec<[u32; 3]> = picked.iter().map(|t| all[*t as usize]).collect();
        let mut smooth = Surface::weld(&positions, &uvs, &tris, 1e-5);
        if smooth.triangles.len() < 24 {
            return Err(fail(format!("{}: head region too small", path)));
        }
        let (lo, hi) = smooth.bounds();
        let mid = v3::scale(v3::add(lo, hi), 0.5);
        let p = smooth.positions.clone();
        orient(&mut smooth.normals, &p, |q| v3::sub(q, mid));
        host.smooth_origin = smooth
            .origin
            .iter()
            .map(|o| (face as u32, picked.get(*o as usize).copied().unwrap_or(0)))
            .collect();
        host.smooth = smooth;
        // FACE-02-40: the fit reads the head region at the source mesh's PN density, not at the
        // figure quality the file was written at (3 or 4 segments per edge, O5-42): a head is
        // fitted - and so judged by the gate - the same either way. Flat splits keep the
        // triangles the game draws exactly where they are.
        let splits = fit_splits(mean_edge(&host.smooth), host.preview_edge);
        host.fit = densified(&host.smooth, splits);
        host.version = HostVersion {
            source: HostSource::Hd,
            file_hash: fnv1a64(bytes),
            face_submesh: face as u32,
            submesh_triangles: hd
                .submeshes
                .iter()
                .map(|s| (s.indices.len() / 3) as u32)
                .collect(),
        };
        Ok(())
    }

    /// Mean edge length of [`Host::smooth`] triangles whose middle lies within `reach` of any
    /// of `points`, and their count (the seam's host density, FACE-02-12).
    pub fn edge_length_near(&self, points: &[V3], reach: f32) -> (f32, usize) {
        let s = &self.smooth;
        let (mut sum, mut n, mut tris) = (0.0f32, 0usize, 0usize);
        for t in &s.triangles {
            let c = t.map(|v| s.positions[v as usize]);
            let mid = v3::scale(v3::add(v3::add(c[0], c[1]), c[2]), 1.0 / 3.0);
            if points.iter().any(|p| v3::len(v3::sub(*p, mid)) < reach) {
                tris += 1;
                for k in 0..3 {
                    sum += v3::len(v3::sub(c[k], c[(k + 1) % 3]));
                    n += 1;
                }
            }
        }
        (sum / n.max(1) as f32, tris)
    }

    /// The surface positions the fit snaps to.
    pub fn surface_points(&self) -> Vec<V3> {
        self.surface
            .iter()
            .filter_map(|i| self.head.positions.get(*i as usize).copied())
            .collect()
    }

    /// The face frame FACE-01's rig records (x left, z up, -y forward).
    pub fn frame(&self) -> ([f32; 3], [f32; 3], [f32; 3]) {
        let f = &self.rig.frame;
        (f.right, f.up, f.forward)
    }
}

/// The head's submeshes other than the face one, with their materials (FACE-02-33).
fn layers_of(msb: &MsbDocument, head: &HeadMesh) -> Vec<Layer> {
    head.submeshes
        .iter()
        .filter(|(s, _, _)| Some(*s) != head.face_submesh)
        .map(|(s, first, count)| {
            let range = *first..*first + *count;
            let sub = msb.submeshes.get(*s);
            let raw = sub.map_or(&[][..], |m| m.material_raw.as_slice());
            Layer {
                submesh: *s,
                triangles: head
                    .triangles
                    .iter()
                    .filter(|t| t.iter().all(|v| range.contains(v)))
                    .copied()
                    .collect(),
                texture_name: sub
                    .and_then(|m| m.material_texture_name())
                    .map(|n| texture_stem(&n).to_ascii_lowercase()),
                texture: None,
                blend: raw.get(0x0A).copied().unwrap_or(0),
                opacity: raw.get(0x0B).copied().unwrap_or(255),
            }
        })
        .collect()
}

fn read(path: &Path) -> R<Vec<u8>> {
    std::fs::read(path).map_err(|e| fail(format!("read {}: {e}", path.display())))
}

fn fail(msg: String) -> Error {
    Error::new(ErrorKind::Io).context(msg)
}

/// A material's texture name without a `.dds` extension: most `.msb` files name the texture
/// bare, a few (`figure_hero_male_head_bright_blond2`) with the extension (FACE-02-15).
pub fn texture_stem(name: &str) -> &str {
    let n = name.len();
    match name.get(n.saturating_sub(4)..) {
        Some(ext) if n > 4 && ext.eq_ignore_ascii_case(".dds") => name.get(..n - 4).unwrap_or(name),
        _ => name,
    }
}

/// Load and decode a face texture by virtual name (`texture/<name>.dds`).
pub fn load_texture(corpus: &Path, name: &str) -> Option<Image> {
    let path = corpus.join(format!("texture/{}.dds", texture_stem(name)));
    decode_texture(&std::fs::read(&path).ok()?)
}

/// Decode a face texture's `.dds` bytes.
pub fn decode_texture(bytes: &[u8]) -> Option<Image> {
    let d = sf_image::decode_dds(bytes).ok()?;
    Some(Image {
        width: d.width,
        height: d.height,
        rgba: d.pixels,
    })
}

/// The corpus and template path from the environment, with the owner's local defaults.
pub fn corpus_dir() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_CORPUS")
        .map(PathBuf::from)
        .filter(|p| p.exists())
}

/// The read-only ICT checkout (`..\external\ICT-FaceKit\FaceXModel`), unless `ICT_FACEKIT` says
/// otherwise.
pub fn ict_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("ICT_FACEKIT") {
        return PathBuf::from(p);
    }
    PathBuf::from(r"D:\spellforce_reconstruction\external\ICT-FaceKit\FaceXModel")
}

#[cfg(test)]
mod tests {
    use super::{
        alpha_cut, densified, fit_splits, mean_edge, texture_stem, Host, Image, Layer, Surface,
        MAX_FIT_SPLITS,
    };

    /// A square of two triangles, so the density rule has something to measure.
    fn ridge() -> Surface {
        Surface::weld(
            &[
                [0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [1.0, 1.0, 0.0],
            ],
            &[[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]],
            &[[0, 1, 2], [1, 3, 2]],
            1e-5,
        )
    }

    /// FACE-02-40: the fit reads the head region at the source mesh's PN density whatever the
    /// figure quality: a surface already that dense is left alone (an HD file at 4 segments is
    /// fitted exactly as before), a coarser one is split up to it, and a broken one is bounded.
    #[test]
    fn the_fit_density_follows_the_source_not_the_figure_setting() {
        let preview = 0.01f32;
        assert_eq!(fit_splits(preview, preview), 1);
        assert_eq!(fit_splits(preview * 0.97, preview), 1);
        // A 3-segment figure's head region: 1.3 the edges of the 4-step preview.
        assert_eq!(fit_splits(preview * 1.32, preview), 2);
        assert_eq!(fit_splits(preview * 2.0, preview), 2);
        assert_eq!(fit_splits(f32::MAX, preview), MAX_FIT_SPLITS);
        assert_eq!(fit_splits(preview, 0.0), MAX_FIT_SPLITS);
    }

    /// The densified fit surface is the drawn one, only finer: every sample is on the drawn
    /// triangles (so the rim, the strip and the hide list keep their geometry) and the edge
    /// length drops with the splits.
    #[test]
    fn the_fit_surface_is_the_drawn_surface_split_finer() {
        let drawn = ridge();
        let coarse = mean_edge(&drawn);
        let finer = densified(&drawn, 2);
        assert_eq!(finer.triangles.len(), drawn.triangles.len() * 4);
        assert!((mean_edge(&finer) - coarse / 2.0).abs() < 1e-6);
        let grid = crate::surface::TriGrid::new(&drawn.positions, &drawn.triangles);
        for p in &finer.positions {
            let off = grid.nearest(*p, f32::MAX).map_or(f32::MAX, |h| h.distance);
            assert!(off < 1e-6, "off the drawn surface by {off}");
        }
        // Split once, the surface is the same object.
        assert_eq!(densified(&drawn, 1).triangles, drawn.triangles);
    }

    /// Lane face166: a drawn surface wound inwards, with its normals turned out the way
    /// [`Host::use_hd`] turns them, keeps them out when it is split.
    #[test]
    fn the_fit_surface_faces_the_way_the_drawn_one_does() {
        let mut drawn = ridge();
        for n in &mut drawn.normals {
            *n = n.map(|x| -x);
        }
        let out = drawn.normals.first().copied().unwrap_or_default();
        for splits in 1..=3 {
            for n in &densified(&drawn, splits).normals {
                let along = sf_face::v3::dot(*n, out);
                assert!(along > 0.99, "{splits} splits: {n:?} against {out:?}");
            }
        }
    }

    #[test]
    fn broken_source_bytes_are_an_error_not_a_panic() {
        let junk = [0u8, 1, 2, 3, 0xff, 0xfe];
        assert!(
            Host::from_bytes("figure_x", &junk, &junk, &junk, Some(&junk), Some(&junk)).is_err()
        );
        assert!(Host::from_bytes("figure_x", &[], &[], &[], None, None).is_err());
    }

    #[test]
    fn a_texture_name_with_its_extension_names_the_same_file() {
        assert_eq!(texture_stem("figure_a.dds"), "figure_a");
        assert_eq!(texture_stem("figure_a.DDS"), "figure_a");
        assert_eq!(texture_stem("figure_a"), "figure_a");
        assert_eq!(texture_stem(".dds"), ".dds");
        assert_eq!(texture_stem("dds"), "dds");
    }

    /// A 2 x 1 texture: the left texel opaque, the right one cut out.
    fn half_cut() -> Image {
        Image {
            width: 2,
            height: 1,
            rgba: vec![10, 20, 30, 255, 10, 20, 30, 0],
        }
    }

    /// FACE-02-33: a layer hides behind its opaque texels only, on a material that draws them
    /// over what lies behind (`ONE_ZERO`, alpha-blended at half opacity or more), and not at
    /// all without its texture.
    #[test]
    fn a_layer_hides_only_where_it_is_drawn_opaque() {
        let layer = |blend: u8, opacity: u8, texture: Option<Image>| Layer {
            blend,
            opacity,
            texture,
            ..Layer::default()
        };
        let (opaque, cut) = ([0.25, 0.5], [0.75, 0.5]);
        assert!(layer(0, 255, Some(half_cut())).hides(opaque));
        assert!(!layer(0, 255, Some(half_cut())).hides(cut));
        assert!(layer(2, 200, Some(half_cut())).hides(opaque));
        assert!(!layer(2, 100, Some(half_cut())).hides(opaque));
        assert!(!layer(1, 255, Some(half_cut())).hides(opaque));
        assert!(!layer(0, 255, None).hides(opaque));
    }

    /// FACE-02-33: a triangle over cut-out texels is not drawn; one over opaque texels is, and
    /// one reaching into the cut with a corner stays (the strands of a card).
    #[test]
    fn a_triangle_over_cut_texels_is_not_drawn() {
        let t = half_cut();
        assert!(alpha_cut(&t, [[0.6, 0.1], [0.9, 0.1], [0.9, 0.9]]));
        assert!(!alpha_cut(&t, [[0.1, 0.1], [0.4, 0.1], [0.4, 0.9]]));
        assert!(!alpha_cut(&t, [[0.1, 0.1], [0.1, 0.9], [0.8, 0.5]]));
    }
}
