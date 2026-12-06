// SPDX-License-Identifier: GPL-3.0-or-later
//! `CDspMeshFile`: the renderable meshes of a figure or object.
//!
//! `src: 0x00926C00 [decomp]` constructs the class and calls `src: 0x00926A30 [decomp]`, which reads
//! the file body; each mesh is read by `src: 0x00441810 [decomp]` (`DspMeshVariants.cpp`) and its
//! material by `src: 0x0046B8C0 [decomp]` dispatching on a `u16` material id.
//!
//! ```text
//! u32  marker_or_mesh_count   0x4E54F11E then u32 0 then u32 mesh_count, or the count itself
//! f32  bounds[6]              min xyz, max xyz
//! mesh x count:
//!     u32  vertex_count
//!     u32  face_count
//!     u16  faces[face_count * 3]      triangle list
//!     u8   stream_count
//!     stream x stream_count:
//!         u32 revision, u32 stride, u8 data[vertex_count * stride]
//!     f32  bounds[6]
//!     u16  material_id
//!     material tail                see [`Material`]
//! u8   tail[48]               3 x 16 B, only in the marker form
//! ```
//!
//! **Measured over the retail corpus** (3,502 files, 3,502 `CDspMeshFile` nodes): 3,118 use the
//! marker form and carry the 48-byte tail, 384 use the bare count and carry none — the reader's
//! test is the first word, and the legacy branch skips the tail
//! (`src: 0x00926A30 [decomp]`, `if (marker < 0)`). Every node closes exactly.

use crate::cursor::Cursor;
use crate::error::{Error, Result};

/// First word of the marker form: `0x4E54F11E`. rtsmuseum calls this BattleForge's; in Gold it is
/// the common form (`[rtsmuseum]`, measured: 3,118 of 3,502).
pub const MESH_MARKER: u32 = 0x4E54_F11E;

/// Block word of the oldest material tail, and its four successors. `src: 0x0046C1D0 [decomp]`
/// switches on this word; each later block appends one more array.
pub const BLOCK_1: u32 = 0xFADE_D001;
/// Second material tail revision.
pub const BLOCK_2: u32 = 0xFADE_D002;
/// Third material tail revision.
pub const BLOCK_3: u32 = 0xFADE_D003;
/// Fourth material tail revision (adds the flow word).
pub const BLOCK_4: u32 = 0xFADE_D004;
/// Fifth material tail revision.
pub const BLOCK_5: u32 = 0xFADE_D005;

/// Texture role of the colour map: the bytes `sffd` in the file, the engine's tag `dffs`.
pub const ROLE_COLOUR: u32 = 0x6466_6673;
/// Texture role of the specular map: the bytes `lcps`, the engine's tag `spcl`.
pub const ROLE_SPECULAR: u32 = 0x7370_636C;
/// Texture role of the first ice map: the bytes `1tsc`, the engine's tag `cst1`.
pub const ROLE_CST1: u32 = 0x6373_7431;
/// Texture role of the second ice map: the bytes `2tsc`, the engine's tag `cst2`.
pub const ROLE_CST2: u32 = 0x6373_7432;

/// An axis-aligned box, six floats in the file's order (min xyz, max xyz).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Bounds {
    /// Minimum corner.
    pub min: [f32; 3],
    /// Maximum corner.
    pub max: [f32; 3],
}

impl Bounds {
    fn read(c: &mut Cursor<'_>) -> Result<Self> {
        let min = [c.f32()?, c.f32()?, c.f32()?];
        let max = [c.f32()?, c.f32()?, c.f32()?];
        Ok(Self { min, max })
    }
}

/// Which of the two mesh-file forms the body uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeshVariant {
    /// `0x4E54F11E`, then an unread word that is 0 in every shipped file, then the mesh count.
    Marker {
        /// The word between the marker and the count; 0 in all 3,118 marker-form files.
        unknown: u32,
    },
    /// The mesh count directly (384 shipped files, all props and buildings).
    PlainCount,
}

/// How one vertex stream is laid out.
///
/// The revision word names a vertex format; the stride is in the file and is checked against the
/// format. Formats below are from the published notes (`[rtsmuseum]`) and were confirmed against
/// the stride in every stream of the corpus. Tangent and weight streams are recognised by their
/// revision but not decoded (`[rtsmuseum]`: skipped by size).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VertexFormat {
    /// Position, normal, two floats of uv: stride 32, normal at 12, uv at 24.
    PosNormalUv,
    /// Position, normal, 4 unknown bytes, uv as two `i16` scaled by `1/32767`: stride 32.
    PosNormalShortUv,
    /// Position, uv, 4 unknown bytes: stride 24, uv at 12.
    PosUv,
    /// Position and normal, no uv: stride 24, normal at 12.
    PosNormal,
    /// Position and unknown data; the first 12 bytes are the position.
    PositionFirst,
    /// A stream whose revision this reader does not name; the bytes are kept as read.
    Unknown,
}

/// The byte offsets a stream's fields sit at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldLayout {
    /// Bytes per vertex.
    pub stride: u32,
    /// Offset of the normal, when the format has one.
    pub normal: Option<usize>,
    /// Offset of the uv pair, when the format has one.
    pub uv: Option<usize>,
    /// Whether the uv pair is two `i16` divided by 32767 (otherwise two `f32`).
    pub uv_short: bool,
}

/// One vertex stream of a mesh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stream {
    /// The revision word; see [`Stream::format`].
    pub revision: u32,
    /// Bytes per vertex, as the file declares them.
    pub stride: u32,
    /// `vertex_count * stride` bytes.
    pub data: Vec<u8>,
}

impl Stream {
    /// The vertex format this revision names.
    #[must_use]
    pub fn vertex_format(&self) -> VertexFormat {
        match self.revision {
            // 133121, 134365185, 134381569.
            0x0002_0801 | 0x0802_4001 | 0x0802_8001 => VertexFormat::PosNormalUv,
            // 536905729.
            0x2000_8801 => VertexFormat::PosNormalShortUv,
            // 163841.
            0x0002_8001 => VertexFormat::PosUv,
            // 2049: unit vectors at 12 in 92,064 of 92,110 vertices (SF2-ASSETS-STREAMS).
            0x0000_0801 => VertexFormat::PosNormal,
            // 1, 671137793: the first twelve bytes are the position, the rest is not named.
            0x0000_0001 | 0x2800_C001 => VertexFormat::PositionFirst,
            // 12: an eight-byte stream without a position (a tangent pair, `[rtsmuseum]`).
            _ => VertexFormat::Unknown,
        }
    }

    /// The field offsets of this stream, given its format.
    #[must_use]
    pub fn layout(&self) -> FieldLayout {
        match self.vertex_format() {
            VertexFormat::PosNormalUv => FieldLayout {
                stride: self.stride,
                normal: Some(12),
                uv: Some(24),
                uv_short: false,
            },
            VertexFormat::PosNormalShortUv => FieldLayout {
                stride: self.stride,
                normal: Some(12),
                uv: Some(28),
                uv_short: true,
            },
            VertexFormat::PosUv => FieldLayout {
                stride: self.stride,
                normal: None,
                uv: Some(12),
                uv_short: false,
            },
            VertexFormat::PosNormal => FieldLayout {
                stride: self.stride,
                normal: Some(12),
                uv: None,
                uv_short: false,
            },
            VertexFormat::PositionFirst | VertexFormat::Unknown => FieldLayout {
                stride: self.stride,
                normal: None,
                uv: None,
                uv_short: false,
            },
        }
    }

    /// The position of vertex `index`, if the stream is long enough to hold it.
    #[must_use]
    pub fn position(&self, index: usize) -> Option<[f32; 3]> {
        self.floats(index, 0)
    }

    /// Three floats at `offset` inside vertex `index`.
    fn floats(&self, index: usize, offset: usize) -> Option<[f32; 3]> {
        let at = index
            .checked_mul(self.stride as usize)?
            .checked_add(offset)?;
        let mut c = Cursor::slice(&self.data, at, 12, "stream").ok()?;
        Some([c.f32().ok()?, c.f32().ok()?, c.f32().ok()?])
    }

    /// The normal of vertex `index`, when the format has one.
    #[must_use]
    pub fn normal(&self, index: usize) -> Option<[f32; 3]> {
        self.floats(index, self.layout().normal?)
    }

    /// The uv of vertex `index`, when the format has one.
    #[must_use]
    pub fn uv(&self, index: usize) -> Option<[f32; 2]> {
        let layout = self.layout();
        let at = index
            .checked_mul(self.stride as usize)?
            .checked_add(layout.uv?)?;
        let mut c = Cursor::slice(&self.data, at, 8, "stream").ok()?;
        if layout.uv_short {
            let u = f32::from(c.u16().ok()? as i16) / 32767.0;
            let v = f32::from(c.u16().ok()? as i16) / 32767.0;
            Some([u, v])
        } else {
            Some([c.f32().ok()?, c.f32().ok()?])
        }
    }
}

/// One texture reference of a material.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Texture {
    /// The role tag, stored byte-reversed; compare with [`ROLE_COLOUR`] and friends.
    pub role: u32,
    /// The texture name, without extension.
    pub name: String,
    /// The word after the name; 0 in every shipped file this lane measured, meaning open.
    pub suffix: i32,
}

impl Texture {
    /// The role tag with its bytes in the order the engine uses (`sffd` reads as `dffs`).
    #[must_use]
    pub fn role_name(&self) -> String {
        let bytes = self.role.to_le_bytes();
        bytes.iter().rev().map(|b| char::from(*b)).collect()
    }
}

/// One parameter block of `materials`: a four-character tag and a word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParameterBlock {
    /// The tag, stored byte-reversed like [`Texture::role`].
    pub tag: u32,
    /// The word (a float in the blocks this lane read, e.g. `spcl` = 16.0).
    pub value: u32,
}

/// The material of one mesh.
///
/// `src: 0x0046C1D0 [decomp]` reads the block word and then a fixed sequence of arrays; the block
/// word decides how many (`BLOCK_1` … `BLOCK_5`). Textures are `u32 count`, then per texture a
/// `u32` role, a string and a `u32` (`src: 0x0046DAE0 [decomp]`); refraction is `count * 16` bytes
/// (`0x0046D3F0`), materials `count * 8` (`0x0046D460`), lod `count * 4` (`0x0046D4F0`), strings a
/// run of strings (`0x0046DB50`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Material {
    /// The `u16` material id: the shader choice (`0x6426` skinned figure, `0x6470` rigid part,
    /// `0xf8f3` ghost, `0x6268` shadow shell, `0x7272` ice, `0x6c76` the Orc Titan; `[rtsmuseum]`).
    pub id: u16,
    /// The parameter-block word that selects the tail layout.
    pub block: u32,
    /// The flag word after the block word.
    pub flags: u32,
    /// The flow word, only in `BLOCK_4` and `BLOCK_5`.
    pub flow: Option<u32>,
    /// The texture references, in file order.
    pub textures: Vec<Texture>,
    /// The refraction blocks, 16 bytes each, kept raw.
    pub refraction: Vec<Vec<u8>>,
    /// The parameter blocks.
    pub materials: Vec<ParameterBlock>,
    /// The lod words, only from `BLOCK_2` on.
    pub lod: Vec<u32>,
    /// The string list, only from `BLOCK_3` on.
    pub strings: Vec<String>,
}

impl Material {
    fn read(c: &mut Cursor<'_>, id: u16) -> Result<Self> {
        let block = c.u32()?;
        let known = matches!(block, BLOCK_1..=BLOCK_5);
        if !known {
            return Err(Error::Unsupported {
                what: "material block",
                value: block,
            });
        }
        let flow = if block >= BLOCK_4 {
            Some(c.u32()?)
        } else {
            None
        };
        let flags = c.u32()?;

        let count = c.count(8)?;
        let mut textures = Vec::with_capacity(count);
        for _ in 0..count {
            let role = c.u32()?;
            let name = c.string()?;
            let suffix = c.i32()?;
            textures.push(Texture { role, name, suffix });
        }

        let count = c.count(16)?;
        let mut refraction = Vec::with_capacity(count);
        for _ in 0..count {
            refraction.push(c.bytes(16)?.to_vec());
        }

        let count = c.count(8)?;
        let mut materials = Vec::with_capacity(count);
        for _ in 0..count {
            let tag = c.u32()?;
            let value = c.u32()?;
            materials.push(ParameterBlock { tag, value });
        }

        let mut lod = Vec::new();
        if block >= BLOCK_2 {
            let count = c.count(4)?;
            lod.reserve(count);
            for _ in 0..count {
                lod.push(c.u32()?);
            }
        }

        let mut strings = Vec::new();
        if block >= BLOCK_3 {
            let count = c.count(4)?;
            strings.reserve(count);
            for _ in 0..count {
                strings.push(c.string()?);
            }
        }

        Ok(Self {
            id,
            block,
            flags,
            flow,
            textures,
            refraction,
            materials,
            lod,
            strings,
        })
    }

    /// The texture with a given role, if the material has one.
    #[must_use]
    pub fn texture(&self, role: u32) -> Option<&Texture> {
        self.textures.iter().find(|t| t.role == role)
    }

    /// The colour map (role `dffs`), the base texture of every figure material.
    #[must_use]
    pub fn colour_map(&self) -> Option<&Texture> {
        self.texture(ROLE_COLOUR)
    }

    /// The specular map (role `spcl`); its **alpha is the team-colour mask** (`[rtsmuseum]`,
    /// confirmed on an in-game screenshot of Realm crossbowmen).
    #[must_use]
    pub fn specular(&self) -> Option<&Texture> {
        self.texture(ROLE_SPECULAR)
    }

    /// A normal map: a texture whose name ends `_nor` (`[rtsmuseum]`). The corpus keeps the normal
    /// map outside the texture list of the meshes this lane read, so a name search is all there is.
    #[must_use]
    pub fn normal_map(&self) -> Option<&Texture> {
        self.textures
            .iter()
            .find(|t| t.name.to_ascii_lowercase().ends_with("_nor"))
    }

    /// A parameter block by its tag (`dffs`, `spcl`, `cst1`, `cst2`).
    #[must_use]
    pub fn block_named(&self, tag: &str) -> Option<ParameterBlock> {
        let want = tag
            .bytes()
            .rev()
            .chain(core::iter::repeat(0))
            .take(4)
            .collect::<Vec<u8>>();
        let want = match <[u8; 4]>::try_from(want.as_slice()) {
            Ok(bytes) => u32::from_le_bytes(bytes),
            Err(_) => return None,
        };
        self.materials.iter().copied().find(|b| b.tag == want)
    }
}

/// One mesh: a triangle list over one or more vertex streams, with a material.
#[derive(Debug, Clone, PartialEq)]
pub struct Mesh {
    /// Vertices the streams describe.
    pub vertex_count: u32,
    /// Triangle list, three indices per face.
    pub indices: Vec<u16>,
    /// The vertex streams, in file order. The first one carries the position in every shipped
    /// mesh (measured).
    pub streams: Vec<Stream>,
    /// The mesh's own bounds.
    pub bounds: Bounds,
    /// The material id, see [`Material::id`].
    pub material_id: u16,
    /// The material.
    pub material: Material,
}

impl Mesh {
    /// The stream that carries the positions: the first one.
    #[must_use]
    pub fn position_stream(&self) -> Option<&Stream> {
        self.streams.first()
    }

    /// The position of vertex `index`.
    #[must_use]
    pub fn position(&self, index: usize) -> Option<[f32; 3]> {
        self.position_stream()?.position(index)
    }

    /// The normal of vertex `index`, when the first stream carries one.
    #[must_use]
    pub fn normal(&self, index: usize) -> Option<[f32; 3]> {
        self.position_stream()?.normal(index)
    }

    /// The uv of vertex `index`, when the first stream carries one.
    #[must_use]
    pub fn uv(&self, index: usize) -> Option<[f32; 2]> {
        self.position_stream()?.uv(index)
    }

    /// The number of triangles.
    #[must_use]
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    /// The triangles, skipping any trailing partial one.
    pub fn triangles(&self) -> impl Iterator<Item = [u16; 3]> + '_ {
        self.indices.as_chunks::<3>().0.iter().copied()
    }
}

/// A whole `CDspMeshFile` payload.
#[derive(Debug, Clone, PartialEq)]
pub struct MeshFile {
    /// Which of the two body forms the file uses.
    pub variant: MeshVariant,
    /// The file-wide bounds.
    pub bounds: Bounds,
    /// The meshes.
    pub meshes: Vec<Mesh>,
    /// The 48 raw bytes at the end of the marker form (3 × 16); empty in the plain-count form.
    /// Their meaning is open; they are preserved.
    pub tail: Vec<u8>,
}

impl MeshFile {
    /// Read a `CDspMeshFile` payload.
    pub fn read(c: &mut Cursor<'_>) -> Result<Self> {
        let first = c.u32()?;
        let (variant, count) = if first == MESH_MARKER {
            let unknown = c.u32()?;
            (MeshVariant::Marker { unknown }, c.count(1)?)
        } else {
            (MeshVariant::PlainCount, first as usize)
        };
        if count > 64 {
            return Err(Error::Count {
                what: "mesh count",
                value: u32::try_from(count).unwrap_or(u32::MAX),
                limit: 64,
            });
        }

        let bounds = Bounds::read(c)?;
        let mut meshes = Vec::with_capacity(count);
        for _ in 0..count {
            let vertex_count = c.u32()?;
            let face_count = c.count(6)?;
            let mut indices = Vec::with_capacity(face_count.saturating_mul(3));
            for _ in 0..face_count.saturating_mul(3) {
                indices.push(c.u16()?);
            }

            let stream_count = usize::from(c.u8()?);
            let mut streams = Vec::with_capacity(stream_count);
            for _ in 0..stream_count {
                let revision = c.u32()?;
                let stride = c.u32()?;
                let vertex_count = vertex_count as usize;
                let len = vertex_count
                    .checked_mul(stride as usize)
                    .ok_or(Error::Count {
                        what: "vertex stream",
                        value: stride,
                        limit: u32::MAX,
                    })?;
                let data = c.bytes(len)?.to_vec();
                streams.push(Stream {
                    revision,
                    stride,
                    data,
                });
            }

            let bounds = Bounds::read(c)?;
            let material_id = c.u16()?;
            let material = Material::read(c, material_id)?;
            meshes.push(Mesh {
                vertex_count,
                indices,
                streams,
                bounds,
                material_id,
                material,
            });
        }

        let tail = match variant {
            MeshVariant::Marker { .. } => c.bytes(48)?.to_vec(),
            MeshVariant::PlainCount => Vec::new(),
        };

        Ok(Self {
            variant,
            bounds,
            meshes,
            tail,
        })
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    #[test]
    fn the_role_constants_are_the_stored_bytes() {
        assert_eq!(ROLE_COLOUR.to_le_bytes(), *b"sffd");
        assert_eq!(ROLE_SPECULAR.to_le_bytes(), *b"lcps");
        assert_eq!(ROLE_CST1.to_le_bytes(), *b"1tsc");
        assert_eq!(ROLE_CST2.to_le_bytes(), *b"2tsc");
    }

    #[test]
    fn a_texture_role_reads_backwards() {
        let texture = Texture {
            role: ROLE_COLOUR,
            name: "figure_human_guard_id1_col".to_string(),
            suffix: 0,
        };
        assert_eq!(texture.role_name(), "dffs");
    }

    #[test]
    fn a_vertex_stream_reads_position_normal_and_uv() {
        let mut data = Vec::new();
        for value in [1.0f32, 2.0, 3.0, 0.0, 0.0, 1.0, 0.5, 0.25] {
            data.extend_from_slice(&value.to_le_bytes());
        }
        data.extend_from_slice(&[0u8; 8]);
        let stream = Stream {
            revision: 0x0002_0801,
            stride: 32,
            data,
        };
        assert_eq!(stream.position(0), Some([1.0, 2.0, 3.0]));
        assert_eq!(stream.normal(0), Some([0.0, 0.0, 1.0]));
        assert_eq!(stream.uv(0), Some([0.5, 0.25]));
        assert_eq!(stream.position(1), None);

        let bare = Stream {
            revision: 0x0000_0801,
            stride: 24,
            data: stream.data[..24].to_vec(),
        };
        assert_eq!(bare.normal(0), Some([0.0, 0.0, 1.0]));
        assert_eq!(bare.uv(0), None);
    }
}
