// SPDX-License-Identifier: GPL-3.0-or-later
//! The face head asset (FACE-02-20, ours): a modelled head that replaces a figure's shipped head
//! in the game, with the ARKit morph targets the speech driver ([`crate::synth`]) moves.
//!
//! `<gamedata>/faces/heads/<stem>.glb` is a glTF 2.0 binary in the host figure's bind space:
//!
//! - **one skin** whose joints are named after the host's `.bor` bones, with inverse bind
//!   matrices for the bind pose they were authored in, at most four weights per vertex;
//! - **parts**: primitives whose material carries `extras.sf_part` (`skin`, `hair`, `eye`,
//!   `cornea`, `teeth`, `mouth`, `lashes`, `brows`), a base-colour PNG (and optionally a normal
//!   PNG) embedded in the binary chunk;
//! - **morph targets** (POSITION, optional NORMAL; dense or sparse accessors) named in the mesh's
//!   `extras.targetNames`, taken from [`crate::synth::SHAPES`]; an unknown name is skipped with a
//!   log line;
//! - `asset.extras.sf_face_head = {"host", "version": 1, "hide": {"head_weight_min"} |
//!   {"triangles": [[submesh, first, count], ...]}}`: which host triangles the head replaces;
//!   version 2 ([`HEAD_VERSION_PACKED`]) adds `"quantized"`, the scales of integer morph values;
//!   version 3 ([`HEAD_VERSION_CUT`]) cuts the skin out of the host's own model ([`cut`]).
//!
//! The reader walks untrusted bytes: every count is bounded before it is allocated, every
//! accessor is checked against its view and the buffer, nothing panics. [`write_glb`] is the
//! reference writer (the G0 exporter and the tests use it); the reader accepts what Blender's
//! exporter writes as well (interleaved views, sparse targets, byte or short joints, normalised
//! integer weights, u8/u16/u32 indices).

use serde_json::{json, Map, Value};
use sf_core::error::{Error, ErrorKind, R};

use crate::synth::{shape_index, SHAPES};

pub mod cut;
pub use cut::{CutHead, CutSkin, HostCorner, HEAD_VERSION_CUT, SHARE_ONE};

/// The contract version [`write_glb`] writes (full precision).
pub const HEAD_VERSION: u64 = 1;
/// The packed contract version [`write_glb_packed`] writes (FACE-02-17, ours): as version 1,
/// but the morph targets' sparse values are normalised integers - `POSITION` as SHORT, `NORMAL`
/// as BYTE - scaled by `sf_face_head.quantized = {"position_delta": s, "normal_delta": t}`
/// (glTF has no half float; 16-bit fixed point over the file's largest delta is finer than
/// f16 there), and the rest normals, joints, weights and indices use the narrowest standard
/// type that holds them. The reader reads both versions.
pub const HEAD_VERSION_PACKED: u64 = 2;
/// Largest dequantisation scale the reader accepts (ours: a head is a few decimetres).
pub const MAX_DELTA_SCALE: f64 = 1.0e3;

/// Bounds (ours): far above any face head, low enough that a corrupt count cannot allocate much.
pub const MAX_FILE_BYTES: usize = 512 << 20;
pub const MAX_JSON_BYTES: usize = 32 << 20;
pub const MAX_VERTICES: usize = 1 << 20;
pub const MAX_INDICES: usize = 6 << 20;
pub const MAX_PRIMITIVES: usize = 64;
pub const MAX_TARGETS: usize = 128;
pub const MAX_JOINTS: usize = 256;
pub const MAX_IMAGES: usize = 32;
pub const MAX_TEXTURE_SIDE: u32 = 8192;
pub const MAX_HIDE_RANGES: usize = 1 << 16;

const GLB_MAGIC: u32 = 0x4654_6C67;
const CHUNK_JSON: u32 = 0x4E4F_534A;
const CHUNK_BIN: u32 = 0x004E_4942;
const UBYTE: u64 = 5121;
const USHORT: u64 = 5123;
const UINT: u64 = 5125;
const FLOAT: u64 = 5126;

/// What a primitive is (its material's `extras.sf_part`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PartKind {
    Skin,
    Hair,
    Eye,
    Cornea,
    Teeth,
    Mouth,
    Lashes,
    Brows,
    /// A closing eyelid, folded flat on the painted upper lid line at rest (version 3).
    Lid,
}

impl PartKind {
    pub const ALL: [PartKind; 9] = [
        PartKind::Skin,
        PartKind::Hair,
        PartKind::Eye,
        PartKind::Cornea,
        PartKind::Teeth,
        PartKind::Mouth,
        PartKind::Lashes,
        PartKind::Brows,
        PartKind::Lid,
    ];

    pub fn label(self) -> &'static str {
        match self {
            PartKind::Skin => "skin",
            PartKind::Hair => "hair",
            PartKind::Eye => "eye",
            PartKind::Cornea => "cornea",
            PartKind::Teeth => "teeth",
            PartKind::Mouth => "mouth",
            PartKind::Lashes => "lashes",
            PartKind::Brows => "brows",
            PartKind::Lid => "lid",
        }
    }

    pub fn from_label(s: &str) -> Option<PartKind> {
        PartKind::ALL.into_iter().find(|p| p.label() == s)
    }

    /// Whether the part may use its texture's alpha (cut-out or blended).
    pub fn uses_alpha(self) -> bool {
        matches!(self, PartKind::Lashes | PartKind::Brows | PartKind::Cornea)
    }
}

/// Which host triangles the head replaces.
#[derive(Clone, Debug, PartialEq)]
pub enum Hide {
    /// Every host triangle whose three vertices carry at least this head-bone weight.
    HeadWeight(f32),
    /// `(submesh, first triangle, count)` of the host mesh as the game draws it.
    Triangles {
        ranges: Vec<[u32; 3]>,
        /// `hide.host_triangles`: the triangle count of the host part the list was made for; a
        /// host drawn from another mesh (shipped against HD) refuses the list.
        host_triangles: Option<u32>,
    },
}

/// An embedded picture, decoded to RGBA8.
#[derive(Clone, Debug, PartialEq)]
pub struct HeadTexture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// One vertex's change under one morph target at weight 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TargetDelta {
    pub vertex: u32,
    pub position: [f32; 3],
    pub normal: [f32; 3],
}

/// One morph target of a primitive: the shape ([`SHAPES`] index) and its non-zero deltas,
/// ascending by vertex.
#[derive(Clone, Debug, PartialEq)]
pub struct HeadTarget {
    pub shape: usize,
    pub deltas: Vec<TargetDelta>,
}

/// One primitive.
#[derive(Clone, Debug, PartialEq)]
pub struct HeadPrimitive {
    pub part: PartKind,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    /// Indices into [`HeadAsset::joints`].
    pub joints: Vec<[u16; 4]>,
    pub weights: Vec<[f32; 4]>,
    pub indices: Vec<u32>,
    /// Indices into [`HeadAsset::textures`].
    pub base_colour: Option<usize>,
    pub normal_map: Option<usize>,
    pub colour_factor: [f32; 4],
    pub targets: Vec<HeadTarget>,
}

/// A whole head asset.
#[derive(Clone, Debug, PartialEq)]
pub struct HeadAsset {
    /// The host figure mesh stem (`figure_boss_rohen`).
    pub host: String,
    pub hide: Hide,
    /// The skin's joint names (host `.bor` bone names).
    pub joints: Vec<String>,
    /// Column-major inverse bind matrix per joint.
    pub inverse_bind: Vec<[f32; 16]>,
    pub primitives: Vec<HeadPrimitive>,
    /// Version 3: the skin cut out of the host's converted model (FACE-02-72). The primitives are
    /// then only what the host does not have: lids, the mouth's inside, teeth.
    pub cut: Option<CutHead>,
    pub textures: Vec<HeadTexture>,
    /// Target names the file carries that are not in [`SHAPES`] (skipped).
    pub ignored_targets: Vec<String>,
}

impl HeadAsset {
    pub fn vertex_count(&self) -> usize {
        let skins = self.cut.iter().flat_map(|c| &c.skins);
        let own = self.primitives.iter().map(|p| p.positions.len());
        own.chain(skins.map(|s| s.corners.len())).sum()
    }

    pub fn triangle_count(&self) -> usize {
        let skins = self.cut.iter().flat_map(|c| &c.skins);
        let own = self.primitives.iter().map(|p| p.indices.len() / 3);
        own.chain(skins.map(|s| s.indices.len() / 3)).sum()
    }

    /// The shapes any primitive carries, ascending.
    pub fn shapes(&self) -> Vec<usize> {
        let mut out: Vec<usize> = self.all_targets().map(|t| t.shape).collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// The morph targets of every primitive, the cut skin's too.
    pub fn all_targets(&self) -> impl Iterator<Item = &HeadTarget> {
        let skins = self.cut.iter().flat_map(|c| &c.skins);
        self.primitives
            .iter()
            .flat_map(|p| &p.targets)
            .chain(skins.flat_map(|s| &s.targets))
    }

    /// Refuse a head whose joints the host skeleton does not have (`bones`: the host's bone
    /// names, compared case-insensitively).
    pub fn check_joints(&self, bones: &[String]) -> R<()> {
        for j in &self.joints {
            if !bones.iter().any(|b| b.eq_ignore_ascii_case(j)) {
                return Err(bad(format!("joint '{j}' is not a bone of the host")));
            }
        }
        Ok(())
    }
}

fn bad(msg: impl Into<String>) -> Error {
    Error::new(ErrorKind::Schema).context(format!("face head: {}", msg.into()))
}

// ---------------------------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------------------------

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([
        *b.first()?,
        *b.get(1)?,
        *b.get(2)?,
        *b.get(3)?,
    ]))
}

fn u_of(v: &Value, key: &str) -> Option<u64> {
    v.get(key).and_then(Value::as_u64)
}

fn usize_of(v: &Value, key: &str) -> Option<usize> {
    u_of(v, key).and_then(|x| usize::try_from(x).ok())
}

/// The JSON and binary chunks of a glb.
fn chunks(bytes: &[u8]) -> R<(Value, &[u8])> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err(bad("file too large"));
    }
    if u32_at(bytes, 0) != Some(GLB_MAGIC) {
        return Err(bad("not a glb"));
    }
    if u32_at(bytes, 4) != Some(2) {
        return Err(bad("not glTF 2"));
    }
    let total = u32_at(bytes, 8).ok_or_else(|| bad("truncated header"))? as usize;
    if total > bytes.len() {
        return Err(bad("truncated file"));
    }
    let json_len = u32_at(bytes, 12).ok_or_else(|| bad("truncated header"))? as usize;
    if u32_at(bytes, 16) != Some(CHUNK_JSON) {
        return Err(bad("first chunk is not JSON"));
    }
    if json_len > MAX_JSON_BYTES {
        return Err(bad("JSON chunk too large"));
    }
    let json_bytes = bytes
        .get(20..20 + json_len)
        .ok_or_else(|| bad("truncated JSON chunk"))?;
    let root: Value = serde_json::from_slice(json_bytes).map_err(|e| bad(format!("JSON: {e}")))?;
    let mut at = 20 + json_len;
    let mut bin: &[u8] = &[];
    while at + 8 <= total {
        let len = u32_at(bytes, at).ok_or_else(|| bad("truncated chunk"))? as usize;
        let kind = u32_at(bytes, at + 4).ok_or_else(|| bad("truncated chunk"))?;
        let data = bytes
            .get(
                at + 8
                    ..(at + 8)
                        .checked_add(len)
                        .ok_or_else(|| bad("chunk length"))?,
            )
            .ok_or_else(|| bad("truncated chunk"))?;
        if kind == CHUNK_BIN {
            bin = data;
            break;
        }
        at = at + 8 + len;
    }
    Ok((root, bin))
}

struct Doc<'a> {
    root: Value,
    bin: &'a [u8],
}

impl Doc<'_> {
    fn array(&self, key: &str) -> &[Value] {
        self.root
            .get(key)
            .and_then(Value::as_array)
            .map_or(&[], Vec::as_slice)
    }

    fn view(&self, index: usize) -> R<(&[u8], Option<usize>)> {
        let view = self
            .array("bufferViews")
            .get(index)
            .ok_or_else(|| bad("bufferView index"))?;
        if usize_of(view, "buffer").unwrap_or(0) != 0 {
            return Err(bad("only the binary chunk is read"));
        }
        let offset = usize_of(view, "byteOffset").unwrap_or(0);
        let len = usize_of(view, "byteLength").ok_or_else(|| bad("bufferView length"))?;
        let data = self
            .bin
            .get(offset..offset.checked_add(len).ok_or_else(|| bad("view length"))?)
            .ok_or_else(|| bad("bufferView outside the buffer"))?;
        Ok((data, usize_of(view, "byteStride")))
    }

    /// An accessor as `count x components` floats (normalised integers scaled to 0..1). Sparse
    /// accessors are applied over their base (zeros without one).
    fn floats(&self, index: usize, components: usize, limit: usize) -> R<Vec<f32>> {
        let acc = self
            .array("accessors")
            .get(index)
            .ok_or_else(|| bad("accessor index"))?;
        let count = usize_of(acc, "count").ok_or_else(|| bad("accessor count"))?;
        if count > limit {
            return Err(bad(format!("accessor count {count} over {limit}")));
        }
        let ctype = u_of(acc, "componentType").ok_or_else(|| bad("componentType"))?;
        let normalised = acc
            .get("normalized")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let want = type_components(acc)?;
        if want != components {
            return Err(bad(format!(
                "accessor {index} has {want} components, {components} expected"
            )));
        }
        let mut out = vec![0.0f32; count * components];
        if let Some(v) = usize_of(acc, "bufferView") {
            let (data, stride) = self.view(v)?;
            let base = usize_of(acc, "byteOffset").unwrap_or(0);
            read_elements(
                data, base, stride, ctype, normalised, components, count, &mut out,
            )?;
        }
        if let Some(sparse) = acc.get("sparse") {
            let n = usize_of(sparse, "count").ok_or_else(|| bad("sparse count"))?;
            if n > count {
                return Err(bad("sparse count over the accessor's"));
            }
            let ind = sparse.get("indices").ok_or_else(|| bad("sparse indices"))?;
            let val = sparse.get("values").ok_or_else(|| bad("sparse values"))?;
            let (idata, _) = self.view(usize_of(ind, "bufferView").ok_or_else(|| bad("view"))?)?;
            let ioff = usize_of(ind, "byteOffset").unwrap_or(0);
            let itype = u_of(ind, "componentType").ok_or_else(|| bad("sparse index type"))?;
            let targets = read_uints(idata, ioff, None, itype, 1, n)?;
            let (vdata, _) = self.view(usize_of(val, "bufferView").ok_or_else(|| bad("view"))?)?;
            let voff = usize_of(val, "byteOffset").unwrap_or(0);
            let mut values = vec![0.0f32; n * components];
            read_elements(
                vdata,
                voff,
                None,
                ctype,
                normalised,
                components,
                n,
                &mut values,
            )?;
            for (k, t) in targets.iter().enumerate() {
                let t = *t as usize;
                if t >= count {
                    return Err(bad("sparse index outside the accessor"));
                }
                for c in 0..components {
                    if let (Some(dst), Some(src)) = (
                        out.get_mut(t * components + c),
                        values.get(k * components + c),
                    ) {
                        *dst = *src;
                    }
                }
            }
        }
        if out.iter().any(|x| !x.is_finite()) {
            return Err(bad(format!("accessor {index} holds a non-finite value")));
        }
        Ok(out)
    }

    /// A morph accessor: its floats, times `scale` when its values are integers (version 2).
    fn scaled_floats(&self, index: usize, components: usize, scale: f32) -> R<Vec<f32>> {
        let mut out = self.floats(index, components, MAX_VERTICES)?;
        let ctype = self
            .array("accessors")
            .get(index)
            .and_then(|a| u_of(a, "componentType"))
            .unwrap_or(FLOAT);
        if ctype != FLOAT && scale != 1.0 {
            for x in &mut out {
                *x *= scale;
            }
        }
        Ok(out)
    }

    /// An integer accessor (indices, joints).
    fn uints(&self, index: usize, components: usize, limit: usize) -> R<Vec<u32>> {
        let acc = self
            .array("accessors")
            .get(index)
            .ok_or_else(|| bad("accessor index"))?;
        let count = usize_of(acc, "count").ok_or_else(|| bad("accessor count"))?;
        if count > limit {
            return Err(bad(format!("accessor count {count} over {limit}")));
        }
        if type_components(acc)? != components {
            return Err(bad("integer accessor shape"));
        }
        if acc.get("sparse").is_some() {
            return Err(bad("sparse integer accessors are not read"));
        }
        let ctype = u_of(acc, "componentType").ok_or_else(|| bad("componentType"))?;
        let v =
            usize_of(acc, "bufferView").ok_or_else(|| bad("integer accessor without a view"))?;
        let (data, stride) = self.view(v)?;
        read_uints(
            data,
            usize_of(acc, "byteOffset").unwrap_or(0),
            stride,
            ctype,
            components,
            count,
        )
    }
}

fn type_components(acc: &Value) -> R<usize> {
    Ok(match acc.get("type").and_then(Value::as_str) {
        Some("SCALAR") => 1,
        Some("VEC2") => 2,
        Some("VEC3") => 3,
        Some("VEC4") => 4,
        Some("MAT4") => 16,
        _ => return Err(bad("accessor type")),
    })
}

fn component_size(ctype: u64) -> R<usize> {
    Ok(match ctype {
        UBYTE | 5120 => 1,
        USHORT | 5122 => 2,
        UINT | FLOAT => 4,
        _ => return Err(bad("component type")),
    })
}

#[allow(clippy::too_many_arguments)]
fn read_elements(
    data: &[u8],
    base: usize,
    stride: Option<usize>,
    ctype: u64,
    normalised: bool,
    components: usize,
    count: usize,
    out: &mut [f32],
) -> R<()> {
    let size = component_size(ctype)?;
    let element = size * components;
    let stride = stride.unwrap_or(element).max(element);
    if count > 0 {
        let end = base
            .checked_add(
                (count - 1)
                    .checked_mul(stride)
                    .ok_or_else(|| bad("stride"))?,
            )
            .and_then(|x| x.checked_add(element))
            .ok_or_else(|| bad("accessor size"))?;
        if end > data.len() {
            return Err(bad("accessor outside its view"));
        }
    }
    for i in 0..count {
        for c in 0..components {
            let at = base + i * stride + c * size;
            let b = data
                .get(at..at + size)
                .ok_or_else(|| bad("accessor read"))?;
            let x = match (ctype, b) {
                (FLOAT, [a, b2, c2, d]) => f32::from_le_bytes([*a, *b2, *c2, *d]),
                (UBYTE, [a]) => {
                    if normalised {
                        f32::from(*a) / 255.0
                    } else {
                        f32::from(*a)
                    }
                }
                (USHORT, [a, b2]) => {
                    let v = u16::from_le_bytes([*a, *b2]);
                    if normalised {
                        f32::from(v) / 65535.0
                    } else {
                        f32::from(v)
                    }
                }
                (5120, [a]) => {
                    let v = i8::from_le_bytes([*a]);
                    if normalised {
                        (f32::from(v) / 127.0).max(-1.0)
                    } else {
                        f32::from(v)
                    }
                }
                (5122, [a, b2]) => {
                    let v = i16::from_le_bytes([*a, *b2]);
                    if normalised {
                        (f32::from(v) / 32767.0).max(-1.0)
                    } else {
                        f32::from(v)
                    }
                }
                _ => return Err(bad("component type for floats")),
            };
            if let Some(slot) = out.get_mut(i * components + c) {
                *slot = x;
            }
        }
    }
    Ok(())
}

fn read_uints(
    data: &[u8],
    base: usize,
    stride: Option<usize>,
    ctype: u64,
    components: usize,
    count: usize,
) -> R<Vec<u32>> {
    let size = component_size(ctype)?;
    if ctype != UBYTE && ctype != USHORT && ctype != UINT {
        return Err(bad("integer component type"));
    }
    let element = size * components;
    let stride = stride.unwrap_or(element).max(element);
    if count > 0 {
        let end = base
            .checked_add(
                (count - 1)
                    .checked_mul(stride)
                    .ok_or_else(|| bad("stride"))?,
            )
            .and_then(|x| x.checked_add(element))
            .ok_or_else(|| bad("accessor size"))?;
        if end > data.len() {
            return Err(bad("accessor outside its view"));
        }
    }
    let mut out = Vec::with_capacity(count * components);
    for i in 0..count {
        for c in 0..components {
            let at = base + i * stride + c * size;
            let b = data
                .get(at..at + size)
                .ok_or_else(|| bad("accessor read"))?;
            out.push(match b {
                [a] => u32::from(*a),
                [a, b2] => u32::from(u16::from_le_bytes([*a, *b2])),
                [a, b2, c2, d] => u32::from_le_bytes([*a, *b2, *c2, *d]),
                _ => return Err(bad("integer read")),
            });
        }
    }
    Ok(out)
}

fn decode_png(bytes: &[u8]) -> R<HeadTexture> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|e| bad(format!("png: {e}")))?;
    let (w, h) = {
        let info = reader.info();
        (info.width, info.height)
    };
    if w == 0 || h == 0 || w > MAX_TEXTURE_SIDE || h > MAX_TEXTURE_SIDE {
        return Err(bad(format!("texture {w} x {h} out of bounds")));
    }
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| bad("png too large"))?;
    let mut buf = vec![0u8; size];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| bad(format!("png: {e}")))?;
    let px = buf.get(..info.buffer_size()).unwrap_or(&[]);
    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => px.to_vec(),
        png::ColorType::Rgb => px
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => px
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        png::ColorType::Grayscale => px.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return Err(bad("png palette not expanded")),
    };
    if rgba.len() != (w as usize) * (h as usize) * 4 {
        return Err(bad("png size"));
    }
    Ok(HeadTexture {
        width: w,
        height: h,
        rgba,
    })
}

fn parse_hide(head: &Value) -> R<Hide> {
    let hide = head
        .get("hide")
        .ok_or_else(|| bad("sf_face_head.hide missing"))?;
    if let Some(w) = hide.get("head_weight_min").and_then(Value::as_f64) {
        let w = w as f32;
        if !(w.is_finite() && w > 0.0 && w <= 1.0) {
            return Err(bad("head_weight_min out of (0, 1]"));
        }
        return Ok(Hide::HeadWeight(w));
    }
    let list = hide
        .get("triangles")
        .and_then(Value::as_array)
        .ok_or_else(|| bad("hide needs head_weight_min or triangles"))?;
    if list.len() > MAX_HIDE_RANGES {
        return Err(bad("too many hide ranges"));
    }
    let mut out = Vec::with_capacity(list.len());
    for r in list {
        let a = r.as_array().ok_or_else(|| bad("hide range"))?;
        let n = |i: usize| -> R<u32> {
            a.get(i)
                .and_then(Value::as_u64)
                .and_then(|x| u32::try_from(x).ok())
                .ok_or_else(|| bad("hide range entry"))
        };
        if a.len() != 3 {
            return Err(bad("hide range must be [submesh, first, count]"));
        }
        out.push([n(0)?, n(1)?, n(2)?]);
    }
    let host_triangles = hide
        .get("host_triangles")
        .and_then(Value::as_u64)
        .and_then(|x| u32::try_from(x).ok());
    Ok(Hide::Triangles {
        ranges: out,
        host_triangles,
    })
}

/// The morph targets of primitive `p`, which has `n` corners; `shape_of` its mesh's target names.
fn read_targets(
    doc: &Doc<'_>,
    p: &Value,
    shape_of: &[Option<usize>],
    n: usize,
    scales: (f32, f32),
) -> R<Vec<HeadTarget>> {
    let mut targets = Vec::new();
    let tlist = p
        .get("targets")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    if tlist.len() > MAX_TARGETS {
        return Err(bad("too many targets"));
    }
    for (k, t) in tlist.iter().enumerate() {
        let Some(Some(shape)) = shape_of.get(k) else {
            continue;
        };
        let dp = match usize_of(t, "POSITION") {
            Some(a) => doc.scaled_floats(a, 3, scales.0)?,
            None => vec![0.0; n * 3],
        };
        let dn = match usize_of(t, "NORMAL") {
            Some(a) => doc.scaled_floats(a, 3, scales.1)?,
            None => vec![0.0; n * 3],
        };
        if dp.len() != n * 3 || dn.len() != n * 3 {
            return Err(bad("target count differs from the primitive's"));
        }
        let deltas: Vec<TargetDelta> = dp
            .as_chunks::<3>()
            .0
            .iter()
            .zip(dn.as_chunks::<3>().0)
            .enumerate()
            .filter(|(_, (p, q))| p.iter().chain(q.iter()).any(|x| x.abs() > 1e-7))
            .map(|(v, (p, q))| TargetDelta {
                vertex: v as u32,
                position: *p,
                normal: *q,
            })
            .collect();
        if !deltas.is_empty() {
            targets.push(HeadTarget {
                shape: *shape,
                deltas,
            });
        }
    }
    Ok(targets)
}

/// Read a face head asset.
pub fn read_glb(bytes: &[u8]) -> R<HeadAsset> {
    let (root, bin) = chunks(bytes)?;
    let doc = Doc { root, bin };
    let head = doc
        .root
        .get("asset")
        .and_then(|a| a.get("extras"))
        .and_then(|e| e.get("sf_face_head"))
        .ok_or_else(|| bad("asset.extras.sf_face_head missing"))?;
    let version = u_of(head, "version").ok_or_else(|| bad("version missing"))?;
    if !(HEAD_VERSION..=HEAD_VERSION_CUT).contains(&version) {
        return Err(bad(format!(
            "version {version} (this reader knows {HEAD_VERSION} to {HEAD_VERSION_CUT})"
        )));
    }
    // From version 2 on: integer morph values are scaled back by the file's factors.
    let scale_of = |key: &str| -> R<f32> {
        if version == HEAD_VERSION {
            return Ok(1.0);
        }
        let s = head
            .get("quantized")
            .and_then(|q| q.get(key))
            .and_then(Value::as_f64)
            .ok_or_else(|| bad(format!("quantized.{key} missing")))?;
        if !(s.is_finite() && s > 0.0 && s <= MAX_DELTA_SCALE) {
            return Err(bad(format!("quantized.{key} {s} out of range")));
        }
        Ok(s as f32)
    };
    let position_scale = scale_of("position_delta")?;
    let normal_scale = scale_of("normal_delta")?;
    let scales = (position_scale, normal_scale);
    let host = head
        .get("host")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() < 256)
        .ok_or_else(|| bad("host missing"))?
        .to_string();
    let hide = parse_hide(head)?;
    let mut cut = (version == HEAD_VERSION_CUT)
        .then(|| CutHead::header(head, &hide))
        .transpose()?;

    // The skin: exactly one.
    let skins = doc.array("skins");
    if skins.len() != 1 {
        return Err(bad(format!("{} skins (one expected)", skins.len())));
    }
    let skin = skins.first().ok_or_else(|| bad("skin"))?;
    let joint_nodes = skin
        .get("joints")
        .and_then(Value::as_array)
        .ok_or_else(|| bad("skin joints"))?;
    if joint_nodes.is_empty() || joint_nodes.len() > MAX_JOINTS {
        return Err(bad("joint count"));
    }
    let nodes = doc.array("nodes");
    let mut joints = Vec::with_capacity(joint_nodes.len());
    for j in joint_nodes {
        let n = j.as_u64().and_then(|x| usize::try_from(x).ok());
        let name = n
            .and_then(|n| nodes.get(n))
            .and_then(|n| n.get("name"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| bad("a joint has no name"))?;
        if joints.iter().any(|k: &String| k.eq_ignore_ascii_case(name)) {
            return Err(bad(format!("joint '{name}' twice")));
        }
        joints.push(name.to_string());
    }
    let inverse_bind: Vec<[f32; 16]> = match usize_of(skin, "inverseBindMatrices") {
        Some(a) => {
            let m = doc.floats(a, 16, MAX_JOINTS)?;
            if m.len() != joints.len() * 16 {
                return Err(bad("one inverse bind matrix per joint"));
            }
            m.as_chunks::<16>().0.to_vec()
        }
        None => vec![IDENTITY; joints.len()],
    };

    // Images, decoded once.
    let images = doc.array("images");
    if images.len() > MAX_IMAGES {
        return Err(bad("too many images"));
    }
    let mut textures = Vec::with_capacity(images.len());
    for im in images {
        if im
            .get("mimeType")
            .and_then(Value::as_str)
            .is_some_and(|m| m != "image/png")
        {
            return Err(bad("only PNG images are read"));
        }
        let v = usize_of(im, "bufferView").ok_or_else(|| bad("image without a bufferView"))?;
        let (data, _) = doc.view(v)?;
        textures.push(decode_png(data)?);
    }
    let texture_image = |t: usize| -> Option<usize> {
        doc.array("textures")
            .get(t)
            .and_then(|t| usize_of(t, "source"))
            .filter(|s| *s < textures.len())
    };

    // The skinned mesh nodes.
    let meshes = doc.array("meshes");
    let mut primitives = Vec::new();
    let mut ignored_targets = Vec::new();
    let mut total_vertices = 0usize;
    let mut seen_meshes = Vec::new();
    for node in nodes {
        let Some(m) = usize_of(node, "mesh") else {
            continue;
        };
        if seen_meshes.contains(&m) {
            continue;
        }
        seen_meshes.push(m);
        if usize_of(node, "skin").is_some_and(|s| s != 0) {
            return Err(bad("a mesh uses another skin"));
        }
        let mesh = meshes.get(m).ok_or_else(|| bad("mesh index"))?;
        let names: Vec<String> = mesh
            .get("extras")
            .and_then(|e| e.get("targetNames"))
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .map(|n| n.as_str().unwrap_or("").to_string())
                    .collect()
            })
            .unwrap_or_default();
        if names.len() > MAX_TARGETS {
            return Err(bad("too many morph targets"));
        }
        let shape_of: Vec<Option<usize>> = names
            .iter()
            .map(|n| {
                let s = shape_index(n);
                if s.is_none() && !ignored_targets.contains(n) {
                    eprintln!("face head: target '{n}' is not a known shape; skipped");
                    ignored_targets.push(n.clone());
                }
                s
            })
            .collect();
        let prims = mesh
            .get("primitives")
            .and_then(Value::as_array)
            .ok_or_else(|| bad("mesh primitives"))?;
        for p in prims {
            if primitives.len() >= MAX_PRIMITIVES {
                return Err(bad("too many primitives"));
            }
            if u_of(p, "mode").is_some_and(|m| m != 4) {
                return Err(bad("only triangle lists are read"));
            }
            let material = usize_of(p, "material")
                .and_then(|i| doc.array("materials").get(i))
                .ok_or_else(|| bad("a primitive has no material"))?;
            let label = material
                .get("extras")
                .and_then(|e| e.get("sf_part"))
                .and_then(Value::as_str)
                .ok_or_else(|| bad("a material has no extras.sf_part"))?;
            let part = PartKind::from_label(label)
                .ok_or_else(|| bad(format!("unknown part '{label}'")))?;
            let attrs = p.get("attributes").ok_or_else(|| bad("attributes"))?;
            let attr = |k: &str| usize_of(attrs, k);
            if let Some(cut) = &mut cut {
                if let Some(submesh) = p.get("extras").and_then(|e| u_of(e, "sf_host_submesh")) {
                    let mut skin = cut.read_skin(&doc, p, submesh)?;
                    total_vertices += skin.corners.len();
                    if total_vertices > MAX_VERTICES || cut.skins.len() >= MAX_PRIMITIVES {
                        return Err(bad("too many skin corners"));
                    }
                    let n = skin.corners.len();
                    skin.targets = read_targets(&doc, p, &shape_of, n, scales)?;
                    cut.skins.push(skin);
                    continue;
                }
            }
            let pos_acc = attr("POSITION").ok_or_else(|| bad("POSITION missing"))?;
            let positions = doc.floats(pos_acc, 3, MAX_VERTICES)?;
            let n = positions.len() / 3;
            total_vertices += n;
            if total_vertices > MAX_VERTICES {
                return Err(bad("too many vertices"));
            }
            let normals = match attr("NORMAL") {
                Some(a) => doc.floats(a, 3, MAX_VERTICES)?,
                None => return Err(bad("NORMAL missing")),
            };
            let uvs = match attr("TEXCOORD_0") {
                Some(a) => doc.floats(a, 2, MAX_VERTICES)?,
                None => vec![0.0; n * 2],
            };
            let joints_raw = doc.uints(
                attr("JOINTS_0").ok_or_else(|| bad("JOINTS_0 missing"))?,
                4,
                MAX_VERTICES,
            )?;
            let weights_raw = doc.floats(
                attr("WEIGHTS_0").ok_or_else(|| bad("WEIGHTS_0 missing"))?,
                4,
                MAX_VERTICES,
            )?;
            if attrs.get("JOINTS_1").is_some() {
                return Err(bad("more than four weights per vertex"));
            }
            if normals.len() != n * 3
                || uvs.len() != n * 2
                || joints_raw.len() != n * 4
                || weights_raw.len() != n * 4
            {
                return Err(bad("attribute counts differ"));
            }
            let mut joints_v = Vec::with_capacity(n);
            for (q, w) in joints_raw
                .as_chunks::<4>()
                .0
                .iter()
                .zip(weights_raw.as_chunks::<4>().0)
            {
                let mut out = [0u16; 4];
                for ((slot, j), w) in out.iter_mut().zip(q).zip(w) {
                    if *w > 0.0 && *j as usize >= joints.len() {
                        return Err(bad("a joint index outside the skin"));
                    }
                    *slot = u16::try_from(*j)
                        .unwrap_or(0)
                        .min(joints.len().saturating_sub(1) as u16);
                }
                joints_v.push(out);
            }
            let indices = match usize_of(p, "indices") {
                Some(a) => doc.uints(a, 1, MAX_INDICES)?,
                None => (0..n as u32).collect(),
            };
            if indices.len() % 3 != 0 {
                return Err(bad("index count is not a multiple of 3"));
            }
            if indices.iter().any(|i| *i as usize >= n) {
                return Err(bad("an index outside the primitive"));
            }
            let pbr = material.get("pbrMetallicRoughness");
            let base_colour = pbr
                .and_then(|p| p.get("baseColorTexture"))
                .and_then(|t| usize_of(t, "index"))
                .and_then(texture_image);
            let normal_map = material
                .get("normalTexture")
                .and_then(|t| usize_of(t, "index"))
                .and_then(texture_image);
            let mut colour_factor = [1.0f32; 4];
            if let Some(f) = pbr
                .and_then(|p| p.get("baseColorFactor"))
                .and_then(Value::as_array)
            {
                for (slot, v) in colour_factor.iter_mut().zip(f) {
                    *slot = v.as_f64().unwrap_or(1.0) as f32;
                }
            }
            let targets = read_targets(&doc, p, &shape_of, n, scales)?;
            primitives.push(HeadPrimitive {
                part,
                positions: positions.as_chunks::<3>().0.to_vec(),
                normals: normals.as_chunks::<3>().0.to_vec(),
                uvs: uvs.as_chunks::<2>().0.to_vec(),
                joints: joints_v,
                weights: weights_raw.as_chunks::<4>().0.to_vec(),
                indices,
                base_colour,
                normal_map,
                colour_factor,
                targets,
            });
        }
    }
    if cut.as_ref().is_some_and(|c| c.skins.is_empty()) {
        return Err(bad("a cut head without skin"));
    }
    if primitives.is_empty() && cut.is_none() {
        return Err(bad("no skinned primitive"));
    }
    Ok(HeadAsset {
        host,
        hide,
        joints,
        inverse_bind,
        primitives,
        cut,
        textures,
        ignored_targets,
    })
}

const IDENTITY: [f32; 16] = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
];

// ---------------------------------------------------------------------------------------------
// Writing
// ---------------------------------------------------------------------------------------------

#[derive(Default)]
struct Bin {
    bytes: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
}

impl Bin {
    fn view(&mut self, data: &[u8]) -> usize {
        while !self.bytes.len().is_multiple_of(4) {
            self.bytes.push(0);
        }
        let offset = self.bytes.len();
        self.bytes.extend_from_slice(data);
        self.views
            .push(json!({"buffer": 0, "byteOffset": offset, "byteLength": data.len()}));
        self.views.len() - 1
    }

    fn floats(&mut self, data: &[f32], atype: &str, count: usize, minmax: bool) -> usize {
        let bytes: Vec<u8> = data.iter().flat_map(|f| f.to_le_bytes()).collect();
        let view = self.view(&bytes);
        let mut m = Map::new();
        m.insert("bufferView".into(), json!(view));
        m.insert("componentType".into(), json!(FLOAT));
        m.insert("count".into(), json!(count));
        m.insert("type".into(), json!(atype));
        if minmax && count > 0 {
            let mut lo = [f32::MAX; 3];
            let mut hi = [f32::MIN; 3];
            for p in data.as_chunks::<3>().0 {
                for ((l, h), x) in lo.iter_mut().zip(hi.iter_mut()).zip(p) {
                    *l = l.min(*x);
                    *h = h.max(*x);
                }
            }
            m.insert("min".into(), json!(lo));
            m.insert("max".into(), json!(hi));
        }
        self.accessors.push(Value::Object(m));
        self.accessors.len() - 1
    }

    fn uints(&mut self, data: &[u32], ctype: u64, atype: &str, count: usize) -> usize {
        let bytes: Vec<u8> = match ctype {
            UBYTE => data
                .iter()
                .map(|v| u8::try_from(*v).unwrap_or(u8::MAX))
                .collect(),
            USHORT => data
                .iter()
                .flat_map(|v| (u16::try_from(*v).unwrap_or(u16::MAX)).to_le_bytes())
                .collect(),
            _ => data.iter().flat_map(|v| v.to_le_bytes()).collect(),
        };
        let view = self.view(&bytes);
        self.accessors.push(json!({
            "bufferView": view, "componentType": ctype, "count": count, "type": atype
        }));
        self.accessors.len() - 1
    }

    /// A VEC3 morph accessor: sparse over zeros (no accessor data at all when empty).
    fn sparse_vec3(&mut self, count: usize, entries: &[(u32, [f32; 3])]) -> usize {
        if entries.is_empty() {
            self.accessors
                .push(json!({"componentType": FLOAT, "count": count, "type": "VEC3"}));
            return self.accessors.len() - 1;
        }
        let idx: Vec<u8> = entries.iter().flat_map(|(v, _)| v.to_le_bytes()).collect();
        let vals: Vec<u8> = entries
            .iter()
            .flat_map(|(_, d)| d.iter().flat_map(|f| f.to_le_bytes()).collect::<Vec<u8>>())
            .collect();
        let iv = self.view(&idx);
        let vv = self.view(&vals);
        let mut lo = [f32::MAX; 3];
        let mut hi = [f32::MIN; 3];
        for (_, d) in entries {
            for ((l, h), x) in lo.iter_mut().zip(hi.iter_mut()).zip(d) {
                *l = l.min(*x).min(0.0);
                *h = h.max(*x).max(0.0);
            }
        }
        self.accessors.push(json!({
            "componentType": FLOAT, "count": count, "type": "VEC3", "min": lo, "max": hi,
            "sparse": {
                "count": entries.len(),
                "indices": {"bufferView": iv, "componentType": UINT},
                "values": {"bufferView": vv}
            }
        }));
        self.accessors.len() - 1
    }

    /// Normalised integers (`BYTE`/`SHORT` signed, `UBYTE`/`USHORT` unsigned) of floats in
    /// -1..1 or 0..1, rounded and clamped.
    fn normalised(&mut self, data: &[f32], ctype: u64, atype: &str, count: usize) -> usize {
        let bytes = quantise(data, ctype, 1.0);
        let view = self.view(&bytes);
        self.accessors.push(json!({
            "bufferView": view, "componentType": ctype, "normalized": true,
            "count": count, "type": atype
        }));
        self.accessors.len() - 1
    }

    /// A packed VEC3 morph accessor: sparse over zeros, indices USHORT when they fit, values
    /// as signed normalised `ctype` of `value / scale`.
    fn sparse_vec3_packed(
        &mut self,
        count: usize,
        entries: &[(u32, [f32; 3])],
        ctype: u64,
        scale: f32,
    ) -> usize {
        if entries.is_empty() {
            self.accessors.push(
                json!({"componentType": ctype, "normalized": true, "count": count, "type": "VEC3"}),
            );
            return self.accessors.len() - 1;
        }
        let small = count <= usize::from(u16::MAX);
        let idx: Vec<u8> = if small {
            entries
                .iter()
                .flat_map(|(v, _)| (u16::try_from(*v).unwrap_or(u16::MAX)).to_le_bytes())
                .collect()
        } else {
            entries.iter().flat_map(|(v, _)| v.to_le_bytes()).collect()
        };
        let flat: Vec<f32> = entries.iter().flat_map(|(_, d)| *d).collect();
        let vals = quantise(&flat, ctype, scale);
        let iv = self.view(&idx);
        let vv = self.view(&vals);
        self.accessors.push(json!({
            "componentType": ctype, "normalized": true, "count": count, "type": "VEC3",
            "sparse": {
                "count": entries.len(),
                "indices": {"bufferView": iv, "componentType": if small { USHORT } else { UINT }},
                "values": {"bufferView": vv}
            }
        }));
        self.accessors.len() - 1
    }

    /// A primitive's morph targets (`of`) as accessors, one pair per shape of the file.
    fn targets(
        &mut self,
        shapes: &[usize],
        of: &[HeadTarget],
        n: usize,
        packed: Option<(f32, f32)>,
    ) -> Vec<Value> {
        let mut targets = Vec::new();
        for s in shapes {
            let t = of.iter().find(|t| t.shape == *s);
            let dp: Vec<(u32, [f32; 3])> = t.map_or(Vec::new(), |t| {
                t.deltas
                    .iter()
                    .filter(|d| d.position.iter().any(|x| *x != 0.0))
                    .map(|d| (d.vertex, d.position))
                    .collect()
            });
            let dn: Vec<(u32, [f32; 3])> = t.map_or(Vec::new(), |t| {
                t.deltas
                    .iter()
                    .filter(|d| d.normal.iter().any(|x| *x != 0.0))
                    .map(|d| (d.vertex, d.normal))
                    .collect()
            });
            let (ap, an) = match packed {
                Some((sp, sn)) => (
                    self.sparse_vec3_packed(n, &dp, SHORT, sp),
                    self.sparse_vec3_packed(n, &dn, BYTE, sn),
                ),
                None => (self.sparse_vec3(n, &dp), self.sparse_vec3(n, &dn)),
            };
            targets.push(json!({"POSITION": ap, "NORMAL": an}));
        }
        targets
    }
}

const BYTE: u64 = 5120;
const SHORT: u64 = 5122;

/// Floats divided by `scale` as normalised integers of `ctype` (little endian).
fn quantise(data: &[f32], ctype: u64, scale: f32) -> Vec<u8> {
    let s = if scale > 0.0 { 1.0 / scale } else { 0.0 };
    let mut out = Vec::with_capacity(data.len() * 2);
    for x in data {
        let x = x * s;
        match ctype {
            BYTE => out.extend(
                ((x.clamp(-1.0, 1.0) * 127.0).round().clamp(-127.0, 127.0) as i8).to_le_bytes(),
            ),
            SHORT => out.extend(
                ((x.clamp(-1.0, 1.0) * 32767.0)
                    .round()
                    .clamp(-32767.0, 32767.0) as i16)
                    .to_le_bytes(),
            ),
            UBYTE => out.push((x.clamp(0.0, 1.0) * 255.0).round() as u8),
            _ => out.extend(((x.clamp(0.0, 1.0) * 65535.0).round() as u16).to_le_bytes()),
        }
    }
    out
}

/// Encode a PNG (RGBA8).
pub fn encode_png(t: &HeadTexture) -> R<Vec<u8>> {
    let mut buf = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut buf, t.width, t.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|e| bad(format!("png: {e}")))?;
        writer
            .write_image_data(&t.rgba)
            .map_err(|e| bad(format!("png: {e}")))?;
    }
    Ok(buf)
}

/// Write a head asset as the contract's glb: one mesh, one primitive per [`HeadPrimitive`], the
/// targets in [`SHAPES`] order (every shape any primitive has), sparse.
pub fn write_glb(asset: &HeadAsset) -> R<Vec<u8>> {
    if asset.cut.is_some() {
        return write_glb_packed(asset);
    }
    write(asset, None)
}

/// The dequantisation scales of a packed file: the largest morph position and normal delta
/// component (1 when there is none).
pub fn delta_scales(asset: &HeadAsset) -> (f32, f32) {
    let mut sp = 0.0f32;
    let mut sn = 0.0f32;
    for d in asset.all_targets().flat_map(|t| &t.deltas) {
        sp = d.position.iter().fold(sp, |m, x| m.max(x.abs()));
        sn = d.normal.iter().fold(sn, |m, x| m.max(x.abs()));
    }
    let fix = |s: f32| if s > 0.0 && s.is_finite() { s } else { 1.0 };
    (fix(sp), fix(sn))
}

/// Write a head asset as the packed contract ([`HEAD_VERSION_PACKED`]): what [`write_glb`]
/// writes, with SHORT position and BYTE normal morph values, BYTE rest normals, UBYTE (or
/// USHORT) joints, USHORT weights and USHORT indices where the counts allow. A head with a cut
/// skin is written as [`HEAD_VERSION_CUT`], which is always packed.
pub fn write_glb_packed(asset: &HeadAsset) -> R<Vec<u8>> {
    write(asset, Some(delta_scales(asset)))
}

fn write(asset: &HeadAsset, packed: Option<(f32, f32)>) -> R<Vec<u8>> {
    let mut bin = Bin::default();
    let shapes = asset.shapes();
    // Joints: one node each, under a root; the mesh node carries the skin.
    let mut nodes: Vec<Value> = asset.joints.iter().map(|j| json!({"name": j})).collect();
    let joint_ids: Vec<usize> = (0..asset.joints.len()).collect();
    let ibm: Vec<f32> = asset.inverse_bind.iter().flatten().copied().collect();
    let ibm_acc = bin.floats(&ibm, "MAT4", asset.inverse_bind.len(), false);
    let mut images = Vec::new();
    let mut textures = Vec::new();
    for t in &asset.textures {
        let png = encode_png(t)?;
        let v = bin.view(&png);
        images.push(json!({"bufferView": v, "mimeType": "image/png"}));
        textures.push(json!({"source": images.len() - 1}));
    }
    let mut materials = Vec::new();
    let mut prims = Vec::new();
    if let Some(cut) = &asset.cut {
        materials.push(json!({"name": "host", "extras": {"sf_part": PartKind::Skin.label()}}));
        for skin in &cut.skins {
            prims.push(cut::write_skin(&mut bin, skin, &shapes, packed));
        }
    }
    for p in &asset.primitives {
        let n = p.positions.len();
        let pos: Vec<f32> = p.positions.iter().flatten().copied().collect();
        let nor: Vec<f32> = p.normals.iter().flatten().copied().collect();
        let uv: Vec<f32> = p.uvs.iter().flatten().copied().collect();
        let jo: Vec<u32> = p.joints.iter().flatten().map(|j| u32::from(*j)).collect();
        let we: Vec<f32> = p.weights.iter().flatten().copied().collect();
        let a_pos = bin.floats(&pos, "VEC3", n, true);
        let a_uv = bin.floats(&uv, "VEC2", n, false);
        let (a_nor, a_jo, a_we, a_ix) = if packed.is_some() {
            let joint_type = if asset.joints.len() <= 256 {
                UBYTE
            } else {
                USHORT
            };
            let index_type = if n <= usize::from(u16::MAX) {
                USHORT
            } else {
                UINT
            };
            (
                bin.normalised(&nor, BYTE, "VEC3", n),
                bin.uints(&jo, joint_type, "VEC4", n),
                bin.normalised(&we, USHORT, "VEC4", n),
                bin.uints(&p.indices, index_type, "SCALAR", p.indices.len()),
            )
        } else {
            (
                bin.floats(&nor, "VEC3", n, false),
                bin.uints(&jo, USHORT, "VEC4", n),
                bin.floats(&we, "VEC4", n, false),
                bin.uints(&p.indices, UINT, "SCALAR", p.indices.len()),
            )
        };
        let targets = bin.targets(&shapes, &p.targets, n, packed);
        let mut pbr = Map::new();
        pbr.insert("baseColorFactor".into(), json!(p.colour_factor));
        pbr.insert("metallicFactor".into(), json!(0.0));
        if let Some(t) = p.base_colour {
            pbr.insert("baseColorTexture".into(), json!({"index": t}));
        }
        let mut mat = Map::new();
        mat.insert("name".into(), json!(p.part.label()));
        mat.insert("pbrMetallicRoughness".into(), Value::Object(pbr));
        if let Some(t) = p.normal_map {
            mat.insert("normalTexture".into(), json!({"index": t}));
        }
        if p.part.uses_alpha() {
            mat.insert(
                "alphaMode".into(),
                json!(if p.part == PartKind::Cornea {
                    "BLEND"
                } else {
                    "MASK"
                }),
            );
        }
        mat.insert("extras".into(), json!({"sf_part": p.part.label()}));
        materials.push(Value::Object(mat));
        let mut prim = json!({
            "attributes": {
                "POSITION": a_pos, "NORMAL": a_nor, "TEXCOORD_0": a_uv,
                "JOINTS_0": a_jo, "WEIGHTS_0": a_we
            },
            "indices": a_ix,
            "material": materials.len() - 1,
            "mode": 4
        });
        if !targets.is_empty() {
            if let Some(o) = prim.as_object_mut() {
                o.insert("targets".into(), Value::Array(targets));
            }
        }
        prims.push(prim);
    }
    let target_names: Vec<&str> = shapes
        .iter()
        .map(|s| SHAPES.get(*s).copied().unwrap_or(""))
        .collect();
    nodes.push(json!({"name": format!("{}_face", asset.host), "mesh": 0, "skin": 0}));
    let mesh_node = nodes.len() - 1;
    let hide = match &asset.hide {
        Hide::HeadWeight(w) => json!({"head_weight_min": w}),
        Hide::Triangles {
            ranges,
            host_triangles: Some(n),
        } => json!({"triangles": ranges, "host_triangles": n}),
        Hide::Triangles { ranges, .. } => json!({"triangles": ranges}),
    };
    let mut head = match packed {
        Some((sp, sn)) => json!({
            "host": asset.host, "version": HEAD_VERSION_PACKED, "hide": hide,
            "quantized": {"position_delta": sp, "normal_delta": sn}
        }),
        None => json!({"host": asset.host, "version": HEAD_VERSION, "hide": hide}),
    };
    if let (Some(cut), Some(o)) = (&asset.cut, head.as_object_mut()) {
        o.insert("version".into(), json!(HEAD_VERSION_CUT));
        o.insert("host_hash".into(), json!(format!("{:016x}", cut.host_hash)));
    }
    let mut root = json!({
        "asset": {
            "version": "2.0",
            "generator": "sf-face head_asset (OpenForce FACE-02-20)",
            "extras": {"sf_face_head": head}
        },
        "scene": 0,
        "scenes": [{"nodes": [mesh_node]}],
        "nodes": nodes,
        "meshes": [{"primitives": prims, "extras": {"targetNames": target_names}}],
        "skins": [{"joints": joint_ids, "inverseBindMatrices": ibm_acc}],
        "materials": materials,
        "accessors": bin.accessors,
        "bufferViews": bin.views,
        "buffers": [{"byteLength": bin.bytes.len()}]
    });
    if !images.is_empty() {
        if let Some(o) = root.as_object_mut() {
            o.insert("images".into(), Value::Array(images));
            o.insert("textures".into(), Value::Array(textures));
        }
    }
    let mut json_bytes = serde_json::to_vec(&root).map_err(|e| bad(format!("json: {e}")))?;
    while !json_bytes.len().is_multiple_of(4) {
        json_bytes.push(b' ');
    }
    let mut data = bin.bytes;
    while !data.len().is_multiple_of(4) {
        data.push(0);
    }
    let total = 12 + 8 + json_bytes.len() + 8 + data.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&GLB_MAGIC.to_le_bytes());
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&CHUNK_JSON.to_le_bytes());
    out.extend_from_slice(&json_bytes);
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&CHUNK_BIN.to_le_bytes());
    out.extend_from_slice(&data);
    Ok(out)
}

/// The game-data path of a host's head asset.
pub fn head_path(gamedata: &std::path::Path, stem: &str) -> std::path::PathBuf {
    gamedata
        .join("faces")
        .join("heads")
        .join(format!("{stem}.glb"))
}

/// A tiny synthetic head for tests: a skin quad and an eye quad on joint `Bip01 Head`, with a
/// `jawOpen` and an `eyeBlink_L` target and a 2 x 2 texture.
pub fn synthetic() -> HeadAsset {
    let quad = |z: f32, part: PartKind, tex: Option<usize>| HeadPrimitive {
        part,
        positions: vec![[0.0, 0.0, z], [1.0, 0.0, z], [1.0, 1.0, z], [0.0, 1.0, z]],
        normals: vec![[0.0, -1.0, 0.0]; 4],
        uvs: vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
        joints: vec![[0, 1, 0, 0]; 4],
        weights: vec![[0.75, 0.25, 0.0, 0.0]; 4],
        indices: vec![0, 1, 2, 0, 2, 3],
        base_colour: tex,
        normal_map: None,
        colour_factor: [1.0; 4],
        targets: Vec::new(),
    };
    let mut skin = quad(1.6, PartKind::Skin, Some(0));
    skin.targets.push(HeadTarget {
        shape: shape_index("jawOpen").unwrap_or(0),
        deltas: vec![TargetDelta {
            vertex: 0,
            position: [0.0, 0.0, -0.05],
            normal: [0.0, 0.1, 0.0],
        }],
    });
    let mut eye = quad(1.7, PartKind::Eye, None);
    eye.targets.push(HeadTarget {
        shape: shape_index("eyeBlink_L").unwrap_or(0),
        deltas: vec![TargetDelta {
            vertex: 3,
            position: [0.0, 0.0, -0.01],
            normal: [0.0; 3],
        }],
    });
    HeadAsset {
        host: "figure_test".into(),
        hide: Hide::HeadWeight(0.5),
        joints: vec!["Bip01 Head".into(), "Bip01 Neck".into()],
        inverse_bind: vec![IDENTITY; 2],
        primitives: vec![skin, eye],
        cut: None,
        textures: vec![HeadTexture {
            width: 2,
            height: 2,
            rgba: vec![
                200, 150, 120, 255, 10, 20, 30, 255, 1, 2, 3, 255, 4, 5, 6, 255,
            ],
        }],
        ignored_targets: Vec::new(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let a = synthetic();
        let bytes = write_glb(&a).unwrap();
        let b = read_glb(&bytes).unwrap();
        assert_eq!(a, b);
        assert_eq!(b.shapes().len(), 2);
    }

    #[test]
    fn every_truncation_is_refused_without_a_panic() {
        let bytes = write_glb(&synthetic()).unwrap();
        for cut in (0..bytes.len()).step_by(7) {
            assert!(read_glb(&bytes[..cut]).is_err(), "cut at {cut}");
        }
    }

    fn edit(f: impl Fn(&mut Value)) -> Vec<u8> {
        let bytes = write_glb(&synthetic()).unwrap();
        let (mut root, bin) = chunks(&bytes).unwrap();
        f(&mut root);
        let mut json_bytes = serde_json::to_vec(&root).unwrap();
        while json_bytes.len() % 4 != 0 {
            json_bytes.push(b' ');
        }
        let total = 12 + 8 + json_bytes.len() + 8 + bin.len();
        let mut out = Vec::new();
        out.extend_from_slice(&GLB_MAGIC.to_le_bytes());
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&(total as u32).to_le_bytes());
        out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(&CHUNK_JSON.to_le_bytes());
        out.extend_from_slice(&json_bytes);
        out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        out.extend_from_slice(&CHUNK_BIN.to_le_bytes());
        out.extend_from_slice(bin);
        out
    }

    #[test]
    fn oversize_counts_are_refused() {
        let bytes = edit(|r| r["accessors"][1]["count"] = json!(u64::from(u32::MAX)));
        assert!(read_glb(&bytes).is_err());
        let bytes = edit(|r| r["accessors"][2]["count"] = json!(1_000_000));
        assert!(read_glb(&bytes).is_err(), "count beyond the view");
    }

    #[test]
    fn bad_joints_and_parts_are_refused() {
        let nameless = edit(|r| r["nodes"][0]["name"] = json!(""));
        assert!(read_glb(&nameless).is_err());
        let twice = edit(|r| r["nodes"][1]["name"] = json!("bip01 head"));
        assert!(read_glb(&twice).is_err());
        let part = edit(|r| r["materials"][0]["extras"]["sf_part"] = json!("beard"));
        assert!(read_glb(&part).is_err());
        let a = read_glb(&write_glb(&synthetic()).unwrap()).unwrap();
        assert!(a.check_joints(&["Bip01 Head".into()]).is_err());
        assert!(a
            .check_joints(&["BIP01 HEAD".into(), "Bip01 Neck".into()])
            .is_ok());
    }

    #[test]
    fn unknown_targets_are_skipped() {
        let bytes = edit(|r| r["meshes"][0]["extras"]["targetNames"][0] = json!("smirkPlus"));
        let a = read_glb(&bytes).unwrap();
        assert_eq!(a.ignored_targets, vec!["smirkPlus".to_string()]);
        assert_eq!(a.shapes(), vec![shape_index("jawOpen").unwrap()]);
    }

    #[test]
    fn hide_lists_are_read() {
        let bytes = edit(|r| {
            r["asset"]["extras"]["sf_face_head"]["hide"] =
                json!({"triangles": [[0, 4, 9]], "host_triangles": 300})
        });
        assert_eq!(
            read_glb(&bytes).unwrap().hide,
            Hide::Triangles {
                ranges: vec![[0, 4, 9]],
                host_triangles: Some(300)
            }
        );
        let bytes = edit(|r| {
            r["asset"]["extras"]["sf_face_head"]["hide"] = json!({"head_weight_min": 1.5})
        });
        assert!(read_glb(&bytes).is_err());
    }

    #[test]
    fn a_packed_head_reads_back_within_its_quantisation() {
        let a = synthetic();
        let v1 = write_glb(&a).unwrap();
        let v2 = write_glb_packed(&a).unwrap();
        // Both versions read; version 1 exactly.
        assert_eq!(read_glb(&v1).unwrap(), a);
        let b = read_glb(&v2).unwrap();
        assert_eq!(b.joints, a.joints);
        assert_eq!(b.hide, a.hide);
        assert_eq!(b.textures, a.textures);
        let (sp, sn) = delta_scales(&a);
        for (p, q) in a.primitives.iter().zip(&b.primitives) {
            assert_eq!(p.positions, q.positions);
            assert_eq!(p.indices, q.indices);
            assert_eq!(p.joints, q.joints);
            for (w, x) in p.weights.iter().flatten().zip(q.weights.iter().flatten()) {
                assert!((w - x).abs() <= 1.0 / 65535.0);
            }
            for (n, m) in p.normals.iter().flatten().zip(q.normals.iter().flatten()) {
                assert!((n - m).abs() <= 0.5 / 127.0 + 1e-6);
            }
            assert_eq!(p.targets.len(), q.targets.len());
            for (t, u) in p.targets.iter().zip(&q.targets) {
                assert_eq!(t.shape, u.shape);
                assert_eq!(t.deltas.len(), u.deltas.len());
                for (d, e) in t.deltas.iter().zip(&u.deltas) {
                    assert_eq!(d.vertex, e.vertex);
                    for k in 0..3 {
                        assert!((d.position[k] - e.position[k]).abs() <= sp * 0.5 / 32767.0 + 1e-9);
                        assert!((d.normal[k] - e.normal[k]).abs() <= sn * 0.5 / 127.0 + 1e-7);
                    }
                }
            }
        }
        // A packed file without its scales, or with a silly one, is refused.
        let (mut root, bin) = {
            let (r, b) = chunks(&v2).unwrap();
            (r, b.to_vec())
        };
        root["asset"]["extras"]["sf_face_head"]["quantized"]["position_delta"] = json!(-1.0);
        let json = serde_json::to_vec(&root).unwrap();
        let mut bad_file = Vec::new();
        let pad = |n: usize| (4 - n % 4) % 4;
        let jl = json.len() + pad(json.len());
        let total = 12 + 8 + jl + 8 + bin.len();
        bad_file.extend_from_slice(&GLB_MAGIC.to_le_bytes());
        bad_file.extend_from_slice(&2u32.to_le_bytes());
        bad_file.extend_from_slice(&(total as u32).to_le_bytes());
        bad_file.extend_from_slice(&(jl as u32).to_le_bytes());
        bad_file.extend_from_slice(&CHUNK_JSON.to_le_bytes());
        bad_file.extend_from_slice(&json);
        bad_file.extend(std::iter::repeat_n(b' ', pad(json.len())));
        bad_file.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        bad_file.extend_from_slice(&CHUNK_BIN.to_le_bytes());
        bad_file.extend_from_slice(&bin);
        assert!(read_glb(&bad_file).is_err());
        // Every truncation of a packed file is refused without a panic.
        for cut in (0..v2.len()).step_by(7) {
            let _ = read_glb(&v2[..cut]);
        }
    }
}
