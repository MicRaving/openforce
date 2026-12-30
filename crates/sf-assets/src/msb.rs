// SPDX-License-Identifier: GPL-3.0-or-later
//! The MSB mesh reader (`docs/FORMATS.md` §8).
//!
//! ```text
//! file      [u16 0x0200][u32 submeshCount]
//! submesh   [u16 0x0200][u32 vertexCount][u32 triangleCount]
//!           vertexCount × 40 B   pos +0x00 · normal +0x0C · weights +0x18
//!                                · UV +0x1C · bones +0x24
//!           triangleCount × 8 B  u16 v0 · u16 v1 · u16 v2 · u16 pad
//!           206 B material block
//! trailer   [f32 min ×3][f32 max ×3]
//! ```
//!
//! # What is proven, and by what
//!
//! The **40-byte vertex** is the corrected layout: the knowledge base's "UV at `+0x18`,
//! int32 at `+0x24`, 44 bytes, first vertex at `0x14`" is **refuted** — the decisive evidence
//! is that the paired `.bsi` local-index maps close **781/781** reading the four index bytes
//! from `+0x24` and **0/781** from `+0x20` (`[RW]` §3; rust-reverified on `box.msb`, whose first
//! vertex begins at `0x10`). The first vertex therefore starts at `0x10`, not `0x14`.
//!
//! # Closure
//!
//! A file is exactly `6 + Σ(10 + verts·40 + tris·8 + 206) + 24` bytes long — measured over the
//! whole corpus and asserted by the census. Note that a **submesh header is 10 bytes** (tag +
//! vertexCount + triangleCount) while the 6-byte word is the *file* header, so it is counted
//! once. Anything else — trailing bytes, a short material block — is an error, not a tolerance.
//!
//! # Preserved, never guessed
//!
//! The material block's leading `00 02` tag, its texture-name field (a `char[64]` at byte 18), its
//! UV tiling factor (`f32` at `+0x0E`), its **second texture stage** (a name `char[64]` at `0x62`
//! and a tiling `f32` at `0x5E`) and its six submesh-bound floats (`0xAE`) are decoded fields,
//! each measured over the whole corpus and each documented at its own function. **The rest of the
//! block is still opaque** and is kept **verbatim** in [`SubMesh::material_raw`] and re-emitted by
//! [`MsbDocument::write`]. The name from [`MsbDocument::material_name`] is a documented heuristic
//! (the first printable-ASCII run), not a decoded field.
//!
//! Two further structural facts, measured but not yet given a meaning:
//!
//! * the block is `2 + 0xAC + 32` bytes: the engine's `VEC_Material::Load` (RVA `0x1F6E40`) reads
//!   the `u16` tag and then exactly `0xAC` bytes, and the 32 bytes from `0xAE` are the bounds and
//!   a trailing word that is not part of that payload;
//! * two words and one byte take a small, stable set of values whose meaning is **not**
//!   established: `0x06` (`{0, 1, 3, 5}`, file-uniform in 5,826 / 5,861 files), `0x0C`
//!   (`{2, 3, 6, 7}` plus a `0x100` bit, per-material), and `0x5A` (`0` or `3`, and `3` exactly
//!   on the 241 landscape/water blocks). None correlates with the texture's format, dimensions
//!   or mip count, with the `.msh` records, or with the mesh, so no meaning is claimed for them;
//! * the bytes at `0x08..0x0E`, `0xA2..0xAE` and `0xCA..0xCE` are **not fields at all**: they
//!   carry the build machine's environment text (`PROCESSOR_REVISION=0102`,
//!   `SystemRoot=C:\WINNT`, `PATHEXT=.COM;.EXE;…`) or its `0x00`/`0xff` filler. They are the
//!   uninitialised remainder of the 0xAC-byte `VEC_Material` payload, which is why no
//!   correlation exists to find. [`MATERIAL_UNINITIALISED_SPANS`] lists them.
//!
//! # The engine's own limits, encoded as validation
//!
//! * a submesh may not declare more than [`MAX_VERTICES`] vertices — the original builds 16-bit
//!   index buffers and refuses beyond that (`REB_Mesh::Reconstruct()` → "meshbuffer with index
//!   > U16_MAX detected");
//! * every triangle index must be `< vertexCount`;
//! * every vertex must sit inside the 24-byte trailer's box (measured 0 / 2,522,126 outside
//!   across the corpus — see the census);
//! * the coordinate system is **left-handed**: the data is stored exactly as written, and the
//!   winding is an *audit* statistic rather than a stored transform ([`MeshAudit`]).
//!
//! Nothing here panics: every count is bounded against the input before an allocation and every
//! field read goes through [`sf_io::Cursor`].

use serde::{Deserialize, Serialize};
use sf_core::error::{Error, ErrorKind, R};
use sf_io::Cursor;
use std::cmp::Ordering;

/// The word that opens the file and every submesh header.
pub const SUBMESH_TAG: u16 = 0x0200;
/// `[u16 tag][u32 submeshCount]`.
pub const FILE_HEADER_SIZE: usize = 6;
/// `[u16 tag][u32 vertexCount][u32 triangleCount]`.
pub const SUBMESH_HEADER_SIZE: usize = 10;
/// One vertex — the corrected 40-byte layout (the 44-byte form is refuted).
pub const VERTEX_SIZE: usize = 40;
/// One triangle: three `u16` indices plus the padding word at `+6`.
pub const TRIANGLE_SIZE: usize = 8;
/// The material block: leading tag proven, interior unknown, all 206 bytes preserved.
pub const MATERIAL_BLOCK_SIZE: usize = 206;
/// The offset of the material block's NUL-terminated texture-name field.
///
/// **Measured, not assumed** (see [`material_texture_name_from_block`]): the block's first 18
/// bytes are a fixed prefix (`00 02`, four words and a float) and the name begins at byte 18 in
/// every one of the 11,179 blocks of the corpus. The prefix is *not* decoded here — only its
/// length is relied on.
pub const MATERIAL_TEXTURE_NAME_OFFSET: usize = 18;
/// The longest texture name accepted from a material block. The corpus's longest is 56 bytes
/// (`figure_hero_female_chest_leather_plate_studded_brown_id1`); the cap is generous and exists
/// only so a pathological block cannot yield an unbounded string.
pub const MATERIAL_TEXTURE_NAME_MAX: usize = 128;
/// The material block's fixed **name buffer**: a `char[64]` beginning at
/// [`MATERIAL_TEXTURE_NAME_OFFSET`].
///
/// **Measured**: byte `18 + 64 = 0x52` is `ff ff ff ff` in **11,179 / 11,179** blocks, and every
/// name in the corpus is at most 56 bytes, so the name and its NUL always fit. The bytes between
/// the name's NUL and byte `0x52` are the **uninitialised tail of that buffer** — the build
/// machine's environment strings (`PROCESSOR_REVISION=0102`, `ProgramFiles=C:\Programme`, …)
/// are leftover heap content that happens to sit there, not a field
/// (see [`material_texture_name_from_block`]).
pub const MATERIAL_TEXTURE_NAME_SIZE: usize = 64;
/// The offset of the material block's UV tiling factor: an `f32`, the `TilingU` of the map the
/// name belongs to (see [`material_tiling_u_from_block`]).
pub const MATERIAL_TILING_U_OFFSET: usize = 14;
/// The offset of the material block's **second texture stage** name buffer, a `char[64]`
/// (see [`material_second_texture_name_from_block`]).
///
/// **Measured**: the buffer is `0x62 .. 0xA2` — the same 64 bytes as the first name at byte 18,
/// one 16-byte header later. It is empty (`00`) in **11,057** of the corpus's 11,179 blocks and
/// named in **122**, all in three files: the 120 landscape base maps of
/// `mesh\landscape_island_textures.msb` and one block each in `mesh\landscape_lake_cube.msb` and
/// `mesh\landscape_lake_water.msb`.
pub const MATERIAL_SECOND_TEXTURE_NAME_OFFSET: usize = 0x62;
/// The offset of the second texture stage's UV tiling factor: an `f32`
/// (see [`material_second_tiling_from_block`]).
///
/// **Measured**: `1.0` in 11,059 blocks and `4.0` in the 120 blocks that name a landscape `D`
/// detail map — which is exactly the `TilingU` the paired `.msh` declares for that `Map_Bump`.
pub const MATERIAL_SECOND_TILING_OFFSET: usize = 0x5E;
/// The offset of the byte that takes `3` on the two-stage landscape and water materials
/// (see [`material_second_stage_mode_from_block`]).
///
/// **Measured, meaning not established**: `3` in exactly 241 blocks — all 239 blocks of
/// `landscape_island_textures.msb` plus one block each in `landscape_lake_cube.msb` and
/// `landscape_lake_water.msb` — and `0` in the other 10,938. 119 of the 241 carry no second name,
/// so the byte is **not** a "second name present" flag; what the engine does with it is unknown
/// and it is exposed as a measurement, not as a decoded behaviour.
pub const MATERIAL_SECOND_STAGE_MODE_OFFSET: usize = 0x5A;
/// The material-block spans that are **uninitialised memory, not fields** — the remainder of the
/// `0xAC`-byte `VEC_Material` payload the build's exporter never wrote.
///
/// # Measured, and why this is a refusal rather than a decode
///
/// Each span was tested against every observable the corpus offers — the resolved texture's
/// format (DXT1/3/5), dimensions and mip count, the `.msh` material and map records, the mesh and
/// the directory — and none correlates. The decisive observation is what the bytes *are*: they
/// contain the build machine's environment strings verbatim. `box.msb`'s material block carries
/// `PROCESSOR_REVISION=0102`, `ProgramFiles=C:\Programme`, `PROMPT=$`, `SystemRoot=C:\WINNT` and
/// `TEMP=…`; `nature_bush_a.msb` carries `…mFiles=C:\Programme\Gemeinsame Dateien`,
/// `COMPUTE…`, `…omSpec=C:\WINNT\system32\cmd.exe`, `DEPOT=…`; `ball.msb` carries
/// `PATHEXT=.COM;.EXE;.BAT;.CMD;.VBS;`. A field cannot be an environment variable of the
/// machine that built the assets, so the spans are the uninitialised tail of the record and are
/// preserved verbatim, never interpreted.
///
/// The three spans are `0x08..0x0E` (the 6 bytes between the mode word and the tiling factor),
/// `0xA2..0xAE` (the 12 bytes after the second name buffer) and `0xCA..0xCE` (the last 4 bytes
/// before the block's end at `0xCE`).
pub const MATERIAL_UNINITIALISED_SPANS: [(usize, usize); 3] = [(0x08, 6), (0xA2, 12), (0xCA, 4)];
/// The offset of the material block's six `f32` **submesh bounds**: `min x,y,z` then `max x,y,z`
/// (see [`material_bounds_from_block`]).
///
/// `2 + 0xAC = 0xAE` is where the engine's `VEC_Material::Load` payload ends
/// (`VEC_Material::Load` @ RVA `0x1F6E40` reads a `u16` tag and then exactly `0xAC` bytes), and
/// the 32 bytes from `0xAE` to the block's end are not part of it.
pub const MATERIAL_BOUNDS_OFFSET: usize = 0xAE;
/// The bytes the engine's `VEC_Material::Load` consumes from a material block: the two-byte tag
/// plus its `0xAC`-byte payload.
pub const MATERIAL_VEC_MATERIAL_SIZE: usize = 0xAC;
/// `[f32 min ×3][f32 max ×3]` after the last submesh.
pub const BBOX_TRAILER_SIZE: usize = 24;
/// The 16-bit index cap the original pipeline enforces.
pub const MAX_VERTICES: u32 = 65_535;
/// The shortest printable run accepted as a material name by the heuristic.
pub const MATERIAL_NAME_MIN_RUN: usize = 3;
/// How many failure messages one audit keeps. The census walks a whole corpus, so a pathological
/// file must not be able to turn a report into a memory bomb.
pub const MAX_AUDIT_ERRORS: usize = 64;

/// The smallest a submesh can be: its header and a material block, no geometry.
const MIN_SUBMESH_SIZE: usize = SUBMESH_HEADER_SIZE + MATERIAL_BLOCK_SIZE;

/// Vertex offsets inside the 40-byte record.
const OFF_POSITION: usize = 0x00;
const OFF_NORMAL: usize = 0x0C;
const OFF_WEIGHTS: usize = 0x18;
const OFF_UV: usize = 0x1C;
const OFF_BONE_INDICES: usize = 0x24;

// The decoder asserts the layout on every vertex: the four index bytes end the record.
const _: () = assert!(OFF_BONE_INDICES + 4 == VERTEX_SIZE);
// The submesh header is ten bytes and the file header six; the closure arithmetic depends on
// both, and that difference is the slip the wave brief's formula carried.
const _: () = assert!(SUBMESH_HEADER_SIZE != FILE_HEADER_SIZE);

/// Bit-exact float comparison, so `-0.0`/`0.0` and NaN payloads cannot fake a round-trip.
fn same(a: f32, b: f32) -> bool {
    a.to_bits() == b.to_bits()
}

fn same3(a: &[f32; 3], b: &[f32; 3]) -> bool {
    a.iter().zip(b.iter()).all(|(x, y)| same(*x, *y))
}

fn same2(a: &[f32; 2], b: &[f32; 2]) -> bool {
    a.iter().zip(b.iter()).all(|(x, y)| same(*x, *y))
}

fn finite3(a: &[f32; 3]) -> bool {
    a.iter().all(|v| v.is_finite())
}

fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    let [ax, ay, az] = a;
    let [bx, by, bz] = b;
    [ax - bx, ay - by, az - bz]
}

/// The right-handed cross product. A triangle's *left-handed* front face has this pointing
/// away from the side its vertex normal names, so the product with the normal is negative.
fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    let [ax, ay, az] = a;
    let [bx, by, bz] = b;
    [ay * bz - az * by, az * bx - ax * bz, ax * by - ay * bx]
}

fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    let [ax, ay, az] = a;
    let [bx, by, bz] = b;
    ax * bx + ay * by + az * bz
}

/// One triangle's normal as the engine's smooth-normal rebuild (`mesh_smooth_normals`,
/// 0x005F5F30) forms it: the cross product of the second and first position edges - the
/// left-handed convention the winding audit uses - normalised unless its squared length is
/// within `FLT_EPSILON` of zero (the engine's own test).
fn triangle_normal(a: &MeshVertex, b: &MeshVertex, c: &MeshVertex) -> [f32; 3] {
    let first = sub3(b.position, a.position);
    let second = sub3(c.position, a.position);
    let n = cross3(second, first);
    let len2 = dot3(n, n);
    if len2 < -f32::EPSILON || len2 > f32::EPSILON {
        let inv = 1.0 / (f64::from(len2)).sqrt() as f32;
        [n[0] * inv, n[1] * inv, n[2] * inv]
    } else {
        n
    }
}

/// Normalise a normal in place, the engine's way (a squared length of exactly zero stays zero).
fn normalise3(n: [f32; 3]) -> [f32; 3] {
    let len2 = dot3(n, n);
    if len2 == 0.0 {
        return n;
    }
    let inv = 1.0 / (f64::from(len2)).sqrt() as f32;
    [n[0] * inv, n[1] * inv, n[2] * inv]
}

/// Is `p` inside the closed `[min, max]` box?
fn within(p: [f32; 3], min: [f32; 3], max: [f32; 3]) -> bool {
    let [px, py, pz] = p;
    let [lox, loy, loz] = min;
    let [hix, hiy, hiz] = max;
    px >= lox && px <= hix && py >= loy && py <= hiy && pz >= loz && pz <= hiz
}

fn put_u32(out: &mut Vec<u8>, n: usize) {
    let v = u32::try_from(n).unwrap_or(u32::MAX);
    out.extend_from_slice(&v.to_le_bytes());
}

/// One vertex in the corrected 40-byte layout.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct MeshVertex {
    /// `+0x00`, 12 B.
    pub position: [f32; 3],
    /// `+0x0C`, 12 B.
    pub normal: [f32; 3],
    /// `+0x18`, 4 B — quantised skin weights; a static mesh carries `ff ff ff ff`.
    pub weights: [u8; 4],
    /// `+0x1C`, 8 B.
    pub uv: [f32; 2],
    /// `+0x24`, 4 B — **local** bone/palette indices, read together with the paired `.bsi`.
    pub bone_indices: [u8; 4],
}

impl MeshVertex {
    /// Decode one vertex from a slice that must be exactly [`VERTEX_SIZE`] bytes. Every field is
    /// sought at its documented offset, so a short record fails at the field that is missing.
    fn parse(raw: &[u8]) -> R<MeshVertex> {
        let mut c = Cursor::new(raw);
        c.seek(OFF_POSITION)?;
        let position = [c.f32()?, c.f32()?, c.f32()?];
        c.seek(OFF_NORMAL)?;
        let normal = [c.f32()?, c.f32()?, c.f32()?];
        c.seek(OFF_WEIGHTS)?;
        let weights = [c.u8()?, c.u8()?, c.u8()?, c.u8()?];
        c.seek(OFF_UV)?;
        let uv = [c.f32()?, c.f32()?];
        c.seek(OFF_BONE_INDICES)?;
        let bone_indices = [c.u8()?, c.u8()?, c.u8()?, c.u8()?];
        Ok(Self {
            position,
            normal,
            weights,
            uv,
            bone_indices,
        })
    }

    /// Append this vertex's 40 bytes.
    fn write(&self, out: &mut Vec<u8>) {
        for v in self.position {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for v in self.normal {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&self.weights);
        for v in self.uv {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&self.bone_indices);
    }

    /// Every float finite — a NaN coordinate must never reach the renderer.
    pub fn is_finite(&self) -> bool {
        finite3(&self.position) && finite3(&self.normal) && self.uv.iter().all(|v| v.is_finite())
    }

    /// The four weights are the static-mesh sentinel `ff ff ff ff`.
    pub fn is_static_weighted(&self) -> bool {
        self.weights == [0xff, 0xff, 0xff, 0xff]
    }
}

impl PartialEq for MeshVertex {
    fn eq(&self, other: &Self) -> bool {
        same3(&self.position, &other.position)
            && same3(&self.normal, &other.normal)
            && self.weights == other.weights
            && same2(&self.uv, &other.uv)
            && self.bone_indices == other.bone_indices
    }
}

impl Eq for MeshVertex {}

/// One triangle: three indices plus the padding word the writer emits at `+6`.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct MeshTriangle {
    pub indices: [u16; 3],
    /// The `+6` word, kept verbatim (its meaning is not documented).
    pub control: u16,
}

impl MeshTriangle {
    fn parse(c: &mut Cursor<'_>) -> R<MeshTriangle> {
        Ok(Self {
            indices: [c.u16()?, c.u16()?, c.u16()?],
            control: c.u16()?,
        })
    }

    fn write(&self, out: &mut Vec<u8>) {
        for i in self.indices {
            out.extend_from_slice(&i.to_le_bytes());
        }
        out.extend_from_slice(&self.control.to_le_bytes());
    }
}

impl PartialEq for MeshTriangle {
    fn eq(&self, other: &Self) -> bool {
        self.indices == other.indices && self.control == other.control
    }
}

impl Eq for MeshTriangle {}

/// One submesh: its geometry, its triangles and its 206 raw material bytes.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SubMesh {
    pub vertices: Vec<MeshVertex>,
    pub triangles: Vec<MeshTriangle>,
    /// The 206 material bytes, verbatim. Only the leading `00 02` tag is proven; the interior is
    /// unknown and is never re-interpreted.
    pub material_raw: Vec<u8>,
}

impl SubMesh {
    pub fn vertex_count(&self) -> usize {
        self.vertices.len()
    }

    pub fn triangle_count(&self) -> usize {
        self.triangles.len()
    }

    /// The heuristic name of this submesh's material block ([`material_name_from_block`]).
    pub fn material_name(&self) -> Option<String> {
        material_name_from_block(&self.material_raw)
    }

    /// The texture name this submesh's material block carries
    /// ([`material_texture_name_from_block`]).
    pub fn material_texture_name(&self) -> Option<String> {
        material_texture_name_from_block(&self.material_raw)
    }

    /// The UV tiling factor this submesh's material block carries
    /// ([`material_tiling_u_from_block`]).
    pub fn material_tiling_u(&self) -> Option<f32> {
        material_tiling_u_from_block(&self.material_raw)
    }

    /// The **second** texture-stage name this submesh's material block carries
    /// ([`material_second_texture_name_from_block`]).
    pub fn material_second_texture_name(&self) -> Option<String> {
        material_second_texture_name_from_block(&self.material_raw)
    }

    /// The second texture stage's UV tiling factor
    /// ([`material_second_tiling_from_block`]).
    pub fn material_second_tiling(&self) -> Option<f32> {
        material_second_tiling_from_block(&self.material_raw)
    }

    /// The mode byte at `0x5A` ([`material_second_stage_mode_from_block`]).
    pub fn material_second_stage_mode(&self) -> Option<u8> {
        material_second_stage_mode_from_block(&self.material_raw)
    }

    /// The submesh bounds this submesh's material block carries
    /// ([`material_bounds_from_block`]) — redundant with the vertices, so a check as much as a
    /// value.
    pub fn material_bounds(&self) -> Option<([f32; 3], [f32; 3])> {
        material_bounds_from_block(&self.material_raw)
    }

    /// The smooth normal of one vertex, from the triangles that use it: the engine's
    /// `mesh_smooth_normals` (0x005F5F30) accumulation restricted to this vertex - every
    /// triangle adds its normalised second-edge cross product, then the sum is normalised (a
    /// zero sum stays zero). `None` for an out-of-range vertex or one no triangle uses.
    pub fn smoothed_normal(&self, vertex: usize) -> Option<[f32; 3]> {
        self.vertices.get(vertex)?;
        let mut sum = [0.0f32; 3];
        let mut used = false;
        for tri in &self.triangles {
            let [ia, ib, ic] = tri.indices;
            if ![ia, ib, ic].contains(&(vertex as u16)) {
                continue;
            }
            let [a, b, c] = tri.indices.map(|i| self.vertices.get(i as usize));
            let (Some(a), Some(b), Some(c)) = (a, b, c) else {
                continue;
            };
            used = true;
            let n = triangle_normal(a, b, c);
            for (s, d) in sum.iter_mut().zip(n) {
                *s += d;
            }
        }
        used.then(|| normalise3(sum))
    }

    /// Rebuild every normal from the triangle list exactly as the engine's
    /// `mesh_smooth_normals` (0x005F5F30) does: nothing when there is no triangle, every normal
    /// zeroed, each triangle's normal added to its three vertices, every vertex normalised (a
    /// zero normal stays zero). Triangles with an out-of-range index are skipped (the reader's
    /// `validate` refuses them).
    pub fn rebuild_normals(&mut self) {
        if self.triangles.is_empty() {
            return;
        }
        let mut sums = vec![[0.0f32; 3]; self.vertices.len()];
        for tri in &self.triangles {
            let [a, b, c] = tri.indices.map(|i| self.vertices.get(i as usize));
            let (Some(a), Some(b), Some(c)) = (a, b, c) else {
                continue;
            };
            let n = triangle_normal(a, b, c);
            for i in tri.indices {
                if let Some(slot) = sums.get_mut(i as usize) {
                    for (s, d) in slot.iter_mut().zip(n) {
                        *s += d;
                    }
                }
            }
        }
        for (v, n) in self.vertices.iter_mut().zip(sums) {
            v.normal = normalise3(n);
        }
    }
}

impl PartialEq for SubMesh {
    fn eq(&self, other: &Self) -> bool {
        self.vertices == other.vertices
            && self.triangles == other.triangles
            && self.material_raw == other.material_raw
    }
}

impl Eq for SubMesh {}

/// A parsed MSB mesh: every submesh plus the 24-byte bounding-box trailer.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MsbDocument {
    pub submeshes: Vec<SubMesh>,
    /// `(min, max)` exactly as the trailer stores them — left-handed, never re-ordered.
    pub bounding_box: ([f32; 3], [f32; 3]),
}

impl MsbDocument {
    /// Parse an in-memory MSB image. Every failure names the reason and the offset.
    pub fn parse(bytes: &[u8]) -> R<MsbDocument> {
        let mut cur = Cursor::new(bytes);
        let tag = cur.u16().map_err(|e| {
            e.context("msb file header tag")
                .context(format!("{}-byte file", bytes.len()))
        })?;
        if tag != SUBMESH_TAG {
            return Err(Error::new(ErrorKind::Parse)
                .context(format!(
                    "msb file tag 0x{tag:04x} is not 0x{SUBMESH_TAG:04x}"
                ))
                .context(format!("{}-byte file", bytes.len())));
        }
        let nsub = cur.u32().map_err(|e| e.context("msb submesh count"))?;
        // Bound the count before trusting it: every submesh costs at least its header plus a
        // material block, so a file cannot hold more than this division says. This is a
        // short-read condition (the bytes do not cover what was declared), not an engine limit.
        let room = bytes.len().saturating_sub(FILE_HEADER_SIZE) / MIN_SUBMESH_SIZE;
        if nsub as usize > room {
            return Err(Error::new(ErrorKind::Parse).context(format!(
                "msb declares {nsub} submeshes but a {} byte file cannot hold more than {room} \
                 (smallest submesh is {MIN_SUBMESH_SIZE} bytes)",
                bytes.len()
            )));
        }

        let mut submeshes: Vec<SubMesh> = Vec::with_capacity((nsub as usize).min(4096));
        for i in 0..nsub as usize {
            let base = cur.position();
            let tag = cur
                .u16()
                .map_err(|e| e.context(format!("msb submesh {i} tag at offset 0x{base:x}")))?;
            if tag != SUBMESH_TAG {
                return Err(Error::new(ErrorKind::Parse).context(format!(
                    "msb submesh {i} tag 0x{tag:04x} at offset 0x{base:x} is not 0x{SUBMESH_TAG:04x}"
                )));
            }
            let vertex_count = cur.u32().map_err(|e| {
                e.context(format!("msb submesh {i} vertexCount at offset 0x{base:x}"))
            })?;
            let triangle_count = cur.u32().map_err(|e| {
                e.context(format!(
                    "msb submesh {i} triangleCount at offset 0x{base:x}"
                ))
            })?;
            if vertex_count > MAX_VERTICES {
                return Err(Error::new(ErrorKind::Limit).context(format!(
                    "msb submesh {i} at offset 0x{base:x}: vertexCount {vertex_count} exceeds the \
                     16-bit index cap {MAX_VERTICES} (REB_Mesh::Reconstruct refuses a meshbuffer \
                     with index > U16_MAX)"
                )));
            }
            let room = cur.remaining() / VERTEX_SIZE;
            if vertex_count as usize > room {
                return Err(Error::new(ErrorKind::Parse).context(format!(
                    "msb submesh {i}: vertexCount {vertex_count} needs {} bytes but only {} remain",
                    vertex_count as usize * VERTEX_SIZE,
                    cur.remaining()
                )));
            }
            let room = cur.remaining() / TRIANGLE_SIZE;
            if triangle_count as usize > room {
                return Err(Error::new(ErrorKind::Parse).context(format!(
                    "msb submesh {i}: triangleCount {triangle_count} needs {} bytes but only {} \
                     remain",
                    triangle_count as usize * TRIANGLE_SIZE,
                    cur.remaining()
                )));
            }

            let mut vertices: Vec<MeshVertex> = Vec::with_capacity(vertex_count as usize);
            for _ in 0..vertex_count {
                let raw = cur.bytes(VERTEX_SIZE)?;
                vertices.push(MeshVertex::parse(raw)?);
            }
            let mut triangles: Vec<MeshTriangle> =
                Vec::with_capacity((triangle_count as usize).min(4096));
            for _ in 0..triangle_count {
                triangles.push(MeshTriangle::parse(&mut cur)?);
            }
            let material_raw = cur.bytes(MATERIAL_BLOCK_SIZE)?.to_vec();
            submeshes.push(SubMesh {
                vertices,
                triangles,
                material_raw,
            });
        }

        let trailer_at = cur.position();
        let mut min = [0f32; 3];
        let mut max = [0f32; 3];
        for v in min.iter_mut() {
            *v = cur.f32()?;
        }
        for v in max.iter_mut() {
            *v = cur.f32()?;
        }
        if !cur.at_end() {
            return Err(Error::new(ErrorKind::Schema).context(format!(
                "msb has {} trailing bytes after the bounding-box trailer at offset 0x{trailer_at:x}",
                cur.remaining()
            )));
        }
        Ok(MsbDocument {
            submeshes,
            bounding_box: (min, max),
        })
    }

    /// Parse from disk.
    pub fn load(path: &std::path::Path) -> R<MsbDocument> {
        let bytes = std::fs::read(path).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("read {}", path.display()))
                .context(e.to_string())
        })?;
        Self::parse(&bytes)
    }

    /// Re-encode the document. Byte-stable: `parse(write(doc))` equals `doc`, and
    /// `write(parse(file))` equals `file` for every file the reader accepts.
    ///
    /// A count that does not fit a `u32` saturates; that is not a silent truncation, because
    /// [`MsbDocument::validate`] refuses a submesh over the 16-bit index cap and the census
    /// re-measures the closure. A hand-built document that breaks this is the caller's bug, and
    /// `validate` names it.
    pub fn write(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.encoded_len());
        out.extend_from_slice(&SUBMESH_TAG.to_le_bytes());
        put_u32(&mut out, self.submeshes.len());
        for sm in &self.submeshes {
            out.extend_from_slice(&SUBMESH_TAG.to_le_bytes());
            put_u32(&mut out, sm.vertices.len());
            put_u32(&mut out, sm.triangles.len());
            for v in &sm.vertices {
                v.write(&mut out);
            }
            for t in &sm.triangles {
                t.write(&mut out);
            }
            out.extend_from_slice(&sm.material_raw);
        }
        let (min, max) = self.bounding_box;
        for v in min {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for v in max {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out
    }

    /// The byte length [`MsbDocument::write`] will produce — the closure arithmetic.
    pub fn encoded_len(&self) -> usize {
        let mut n = FILE_HEADER_SIZE + BBOX_TRAILER_SIZE;
        for sm in &self.submeshes {
            n += SUBMESH_HEADER_SIZE;
            n += sm.vertices.len().saturating_mul(VERTEX_SIZE);
            n += sm.triangles.len().saturating_mul(TRIANGLE_SIZE);
            n += sm.material_raw.len();
        }
        n
    }

    /// The heuristic material name of one submesh (`None` for an out-of-range index, or a block
    /// with no printable run).
    pub fn material_name(&self, submesh: usize) -> Option<String> {
        self.submeshes.get(submesh)?.material_name()
    }

    /// The texture name of one submesh's material block (`None` for an out-of-range index or an
    /// empty name field).
    pub fn material_texture_name(&self, submesh: usize) -> Option<String> {
        self.submeshes.get(submesh)?.material_texture_name()
    }

    /// The UV tiling factor of one submesh's material block (`None` for an out-of-range index).
    pub fn material_tiling_u(&self, submesh: usize) -> Option<f32> {
        self.submeshes.get(submesh)?.material_tiling_u()
    }

    /// The second texture-stage name of one submesh's material block (`None` for an out-of-range
    /// index or an empty buffer).
    pub fn material_second_texture_name(&self, submesh: usize) -> Option<String> {
        self.submeshes.get(submesh)?.material_second_texture_name()
    }

    /// The second texture stage's tiling factor (`None` for an out-of-range index).
    pub fn material_second_tiling(&self, submesh: usize) -> Option<f32> {
        self.submeshes.get(submesh)?.material_second_tiling()
    }

    /// The bounds one submesh's material block carries (`None` for an out-of-range index).
    pub fn material_bounds(&self, submesh: usize) -> Option<([f32; 3], [f32; 3])> {
        self.submeshes.get(submesh)?.material_bounds()
    }

    /// The hard invariants, in file order: material-block size, the 16-bit index cap, index
    /// range, float finiteness, bounding-box ordering, and every vertex inside the trailer box
    /// (measured 0 / 2,522,126 outside over the corpus, so containment is a stated invariant).
    ///
    /// **Winding is not one of them.** See [`MeshAudit`] for why, and for the corpus numbers.
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let audit = self.audit();
        if audit.errors.is_empty() {
            Ok(())
        } else {
            Err(audit.errors)
        }
    }

    /// The full measurement: the hard invariant failures plus the winding and bounding-box
    /// statistics the corpus census reports.
    pub fn audit(&self) -> MeshAudit {
        let mut audit = MeshAudit::default();
        let (min, max) = self.bounding_box;
        for ((lo, hi), axis) in min.iter().zip(max.iter()).zip(["x", "y", "z"]) {
            if !lo.is_finite() || !hi.is_finite() {
                audit.note(format!("bounding box {axis}: non-finite ({lo}, {hi})"));
            } else if lo > hi {
                audit.note(format!(
                    "bounding box {axis}: min {lo} is greater than max {hi}"
                ));
            }
        }

        for (i, sm) in self.submeshes.iter().enumerate() {
            audit.submeshes += 1;
            audit.vertices += sm.vertices.len() as u64;
            audit.triangles += sm.triangles.len() as u64;
            if sm.material_raw.len() != MATERIAL_BLOCK_SIZE {
                audit.note(format!(
                    "submesh {i}: material block is {} bytes, expected {MATERIAL_BLOCK_SIZE}",
                    sm.material_raw.len()
                ));
            }
            if sm.vertices.len() as u64 > u64::from(MAX_VERTICES) {
                audit.over_limit_submeshes += 1;
                audit.note(format!(
                    "submesh {i}: vertexCount {} exceeds the 16-bit index cap {MAX_VERTICES}",
                    sm.vertices.len()
                ));
            }
            match sm.material_name() {
                Some(_) => audit.material_names += 1,
                None => audit.material_name_misses += 1,
            }
            for (v, vertex) in sm.vertices.iter().enumerate() {
                if !vertex.is_finite() {
                    audit.note(format!(
                        "submesh {i} vertex {v}: non-finite float in position, normal or uv"
                    ));
                }
                if !within(vertex.position, min, max) {
                    audit.vertices_outside_bbox += 1;
                    audit.note(format!(
                        "submesh {i} vertex {v}: position {:?} is outside the bounding box [{:?}, {:?}]",
                        vertex.position, min, max
                    ));
                }
            }
            for (t, tri) in sm.triangles.iter().enumerate() {
                // Name the first slot whose index is past the vertex count.
                if let Some(slot) = tri
                    .indices
                    .iter()
                    .position(|&idx| idx as usize >= sm.vertices.len())
                {
                    let idx = tri.indices.get(slot).copied().unwrap_or(0);
                    audit.note(format!(
                        "submesh {i} triangle {t}: index {idx} (slot {slot}) >= vertexCount {}",
                        sm.vertices.len()
                    ));
                    continue;
                }
                // The range check above guarantees all three lookups succeed.
                let [a, b, c] = tri.indices.map(|idx| sm.vertices.get(idx as usize));
                if let (Some(a), Some(b), Some(c)) = (a, b, c) {
                    audit.count_winding(a, b, c);
                }
            }
        }
        audit
    }

    pub fn submesh_count(&self) -> usize {
        self.submeshes.len()
    }

    pub fn vertex_count(&self) -> usize {
        self.submeshes.iter().map(SubMesh::vertex_count).sum()
    }

    pub fn triangle_count(&self) -> usize {
        self.submeshes.iter().map(SubMesh::triangle_count).sum()
    }

    pub fn bbox_min(&self) -> [f32; 3] {
        self.bounding_box.0
    }

    pub fn bbox_max(&self) -> [f32; 3] {
        self.bounding_box.1
    }
}

impl PartialEq for MsbDocument {
    fn eq(&self, other: &Self) -> bool {
        self.submeshes == other.submeshes
            && same3(&self.bounding_box.0, &other.bounding_box.0)
            && same3(&self.bounding_box.1, &other.bounding_box.1)
    }
}

impl Eq for MsbDocument {}

/// The measurement surface for one document, and for the census aggregate.
///
/// The engine's convention is left-handed, so a triangle that faces the way its own normal
/// points has `dot(vertexNormal, (v1 - v0) × (v2 - v0)) < 0`. Whether a file obeys that is a
/// property of the data, not a rule the format states — so the winding numbers are reported
/// here and the census measures them over the whole corpus, while [`MsbDocument::validate`]
/// gates only the invariants the format *does* state.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct MeshAudit {
    pub submeshes: usize,
    pub vertices: u64,
    pub triangles: u64,
    /// Product negative: the triangle's winding matches its vertex normal in the left-handed
    /// convention (the `box.msb` golden: normal `(0, -1, 0)` over a clockwise-from-above quad).
    pub triangles_left_handed: u64,
    /// Product positive: the triangle is wound against its own normal.
    pub triangles_inverted: u64,
    /// Product zero — a degenerate triangle, a zero normal, or a perpendicular normal.
    pub triangles_undetermined: u64,
    /// Vertices outside the trailer's box. Measured over the whole corpus this is
    /// **0 / 2,522,126**, so containment is a stated invariant and a failure, not an
    /// observation.
    pub vertices_outside_bbox: u64,
    /// Submeshes whose material block yielded a heuristic name.
    pub material_names: usize,
    /// Submeshes with no printable run of [`MATERIAL_NAME_MIN_RUN`] bytes.
    pub material_name_misses: usize,
    /// Submeshes over the 16-bit index cap [`MAX_VERTICES`] — the documented engine limit,
    /// counted separately so the census can name it rather than infer it from `errors`.
    pub over_limit_submeshes: usize,
    /// Hard invariant failures; empty means [`MsbDocument::validate`] returns `Ok`.
    pub errors: Vec<String>,
}

impl MeshAudit {
    /// Record a failure. At most [`MAX_AUDIT_ERRORS`] messages are kept, so a pathological file
    /// cannot turn a census report into a memory bomb; the marker line says when it happened.
    fn note(&mut self, msg: String) {
        if self.errors.len() < MAX_AUDIT_ERRORS {
            self.errors.push(msg);
        } else if self.errors.len() == MAX_AUDIT_ERRORS {
            self.errors.push(format!(
                "… further failures suppressed (cap {MAX_AUDIT_ERRORS})"
            ));
        }
    }

    fn count_winding(&mut self, a: &MeshVertex, b: &MeshVertex, c: &MeshVertex) {
        let e1 = sub3(b.position, a.position);
        let e2 = sub3(c.position, a.position);
        let d = dot3(a.normal, cross3(e1, e2));
        match d.partial_cmp(&0.0) {
            Some(Ordering::Less) => self.triangles_left_handed += 1,
            Some(Ordering::Greater) => self.triangles_inverted += 1,
            // Zero, or NaN because a non-finite float is already reported as an error.
            _ => self.triangles_undetermined += 1,
        }
    }

    /// Every triangle the winding audit classified.
    pub fn triangles_classified(&self) -> u64 {
        self.triangles_left_handed + self.triangles_inverted + self.triangles_undetermined
    }

    /// The audit is clean when no hard invariant failed.
    pub fn is_clean(&self) -> bool {
        self.errors.is_empty()
    }
}

impl std::fmt::Display for MeshAudit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "msb audit: {} submeshes, {} vertices, {} triangles, {} material names ({} misses), \
             winding {}/{}/{} (left-handed/inverted/undetermined), {} vertices outside bbox, \
             {} submeshes over the 16-bit cap, {} errors",
            self.submeshes,
            self.vertices,
            self.triangles,
            self.material_names,
            self.material_name_misses,
            self.triangles_left_handed,
            self.triangles_inverted,
            self.triangles_undetermined,
            self.vertices_outside_bbox,
            self.over_limit_submeshes,
            self.errors.len()
        )
    }
}

/// Is `b` a printable ASCII byte (space through tilde)?
fn is_printable_ascii(b: u8) -> bool {
    (0x20..=0x7e).contains(&b)
}

/// The first run of at least [`MATERIAL_NAME_MIN_RUN`] printable ASCII bytes in a material
/// block.
///
/// **Heuristic, not a decoded field.** The interior of the 206-byte material block is unknown
/// (`docs/FORMATS.md` §8, open question E-10), so the name is recovered the only way that is
/// honest without inventing offsets: take the first printable run. It is stable across the
/// corpus (11,173 / 11,179 blocks yield a name; the six misses have no three-byte printable run
/// at all) but it is exactly that — a heuristic:
///
/// * the golden `box.msb` block reads **`?glow`**, because the byte before the name is `0x3f`,
///   the low byte of the `1.0f` ending at `+0x10`, and `?` is printable ASCII;
/// * a run that is too short is skipped, so a later run can win;
/// * the same block also carries build-environment text (`PROCESSOR_REVISION=0102`,
///   `ProgramFiles=C:\Programme`, …) *after* the name, which is why nothing here is treated as
///   an offset.
///
/// A consumer that needs a material identity must wait for the REA work on
/// `VEC_Material::Load`.
pub fn material_name_from_block(block: &[u8]) -> Option<String> {
    let mut start: Option<usize> = None;
    for (i, b) in block.iter().enumerate() {
        if is_printable_ascii(*b) {
            if start.is_none() {
                start = Some(i);
            }
            continue;
        }
        if let Some(from) = start.take() {
            if i.saturating_sub(from) >= MATERIAL_NAME_MIN_RUN {
                return run_at(block, from, i);
            }
        }
    }
    if let Some(from) = start.take() {
        if block.len().saturating_sub(from) >= MATERIAL_NAME_MIN_RUN {
            return run_at(block, from, block.len());
        }
    }
    None
}

fn run_at(block: &[u8], from: usize, to: usize) -> Option<String> {
    let slice = block.get(from..to)?;
    Some(String::from_utf8_lossy(slice).into_owned())
}

/// The NUL-terminated ASCII **texture name** a material block carries at byte 18.
///
/// # This is a decoded field, measured against the corpus — not a heuristic
///
/// The block's first 18 bytes are a fixed prefix (`00 02`, then four little-endian words and a
/// float), and the texture name begins at byte 18 as a NUL-terminated printable-ASCII run. That
/// offset is not guessed: on the whole `.msb` corpus (**11,179 submeshes**: 8,077 in `mesh\` and
/// 3,102 in `skinning\`), byte 18 is the start of a printable run in **11,156** blocks and is
/// `00` (an empty name) in the other 23. The name resolves to a shipped texture — a file
/// `<name>.dds`, `.tga` or `.png` anywhere under `texture\`, or a `<name>_l<level>` mip level of
/// one — in **11,118 / 11,156 = 99.66 %** of the named blocks. This is the same population on
/// which the rewrite's extractor measured 11,156 names; the two agree exactly, which is why the
/// offset is treated as decoded rather than as a third heuristic.
///
/// The field is a **fixed 64-byte buffer** ([`MATERIAL_TEXTURE_NAME_SIZE`]): the name and its
/// terminator live inside bytes `18 .. 0x52`, and byte `0x52` is `ff ff ff ff` in every block of
/// the corpus. Whatever follows the NUL inside that buffer is the *uninitialised tail* of the
/// buffer — on the shipped assets, leftover environment text from the build machine — so nothing
/// there is a field.
///
/// The field is **not** a path: it is a bare stem (`building_darkelf_arcanum_id1`), and the
/// consumer appends an extension and searches for it. `box.msb` and `ball.msb` carry the name
/// `glow`; no `glow.dds`/`glow.tga` ships, but `glow_l1.tga` (a 2×2 mip level) does, so the name
/// still resolves through the level rule — the material block is not a guarantee that a
/// *full-size* texture ships with the mesh, so an unresolved name is a normal outcome, not an
/// error.
///
/// [`material_name_from_block`] is kept alongside this because it is the *documented* heuristic
/// and other consumers (the census, the glTF exporter) rely on its definition; this function is
/// the stricter, evidence-backed read of the same block.
pub fn material_texture_name_from_block(block: &[u8]) -> Option<String> {
    let rest = block.get(MATERIAL_TEXTURE_NAME_OFFSET..)?;
    let end = rest
        .iter()
        .position(|b| !is_printable_ascii(*b))
        .unwrap_or(rest.len());
    if end == 0 || end > MATERIAL_TEXTURE_NAME_MAX {
        return None;
    }
    let name = rest.get(..end)?;
    Some(String::from_utf8_lossy(name).into_owned())
}

/// The UV tiling factor (`TilingU`) a material block carries at
/// [`MATERIAL_TILING_U_OFFSET`], or `None` when the block is short or the value is not finite.
///
/// # This is a decoded field, and it is cross-checked against a second file format
///
/// The field is an `f32` and takes exactly four values over the corpus's 11,179 blocks:
/// **1.0** (8,420 — the default), **0.0** (2,520 — screen-space UI and font materials),
/// **16.0** (120) and **4.0** (119). The two non-default positive values are the terrain set:
/// all 239 blocks of `mesh\landscape_island_textures.msb` name `landscape_island_<n>_<kind>`
/// (16.0) or `…_<kind>D` (4.0), and the **paired `.msh`** for that mesh declares exactly
/// `TilingU = 16` for the base bitmap and `TilingU = 4` for its `D` (detail) bitmap.
///
/// Measured across the corpus: for **every** block whose name also appears as a `Bitmap` record
/// in one of the 36 `.msh` files, this field equals that record's `TilingU` — **202 blocks, 0
/// mismatches** (the other `.msh` bitmaps declare `TilingU = 1`, which is the default the blocks
/// carry). The field's *identity* as `TilingU` comes from the `.msh`'s own key and from the
/// rewrite's attestation of the terrain path (`rewrite/docs/plan/P07_textures_and_bindings.md`
/// §3.3/§3.5); its *value* is re-measured here.
///
/// **`0.0` is not the same statement as `1.0`.** The corpus is clear that 0.0 marks the UI and
/// font materials, but what the engine does with a zero tiling is **not established**, so
/// consumers must treat 0.0 as a recorded unknown rather than as "multiply the UV by zero".
pub fn material_tiling_u_from_block(block: &[u8]) -> Option<f32> {
    let bytes = block.get(MATERIAL_TILING_U_OFFSET..MATERIAL_TILING_U_OFFSET + 4)?;
    let value = f32::from_le_bytes(bytes.try_into().ok()?);
    value.is_finite().then_some(value)
}

/// The NUL-terminated ASCII name in a fixed 64-byte buffer at `offset`, or `None` when the buffer
/// is absent, empty or does not begin with a printable byte.
fn name_in_buffer(block: &[u8], offset: usize) -> Option<String> {
    let buffer = block.get(offset..offset.checked_add(MATERIAL_TEXTURE_NAME_SIZE)?)?;
    let end = buffer
        .iter()
        .position(|b| !is_printable_ascii(*b))
        .unwrap_or(buffer.len());
    if end == 0 {
        return None;
    }
    let name = buffer.get(..end)?;
    Some(String::from_utf8_lossy(name).into_owned())
}

/// The **second texture stage's** name a material block carries at
/// [`MATERIAL_SECOND_TEXTURE_NAME_OFFSET`], or `None` when the field is empty or the block is
/// short.
///
/// # This is a decoded field, cross-checked against the `.msh`
///
/// The block carries **two** texture stages. The first is the texture name at byte 18 with its
/// tiling at `+0x0E`; the second is a name in a second fixed `char[64]` buffer at `0x62` with its
/// own tiling `f32` at `0x5E`. The second buffer is empty in **11,057** of the corpus's 11,179
/// blocks and named in **122**:
///
/// * **120** are the landscape base maps of `mesh\landscape_island_textures.msb`
///   (`landscape_island_<n>_<kind>` → `…_<kind>D`), whose second tiling is `4.0`; the paired
///   `mesh\landscape_island_textures.msh` declares the *same* bitmap as a **`[Map_Bump]`** record
///   with `TilingU = 4.000000`. Where both files declare the map, the block's name and tiling
///   agree with the `.msh` in **100 / 100** blocks and disagree in **0** (the 20 `…_blendD` maps
///   are not declared by that `.msh`, which predates them);
/// * **2** are `landscape_lake_cube.msb` and `landscape_lake_water.msb`, both naming
///   `landscape_lake_water_bm` (a water bump map) with a tiling of `1.0`.
///
/// The name is a bare stem, like the first one, and resolves to a shipped file for **122 / 122**
/// blocks (all plain, no `_l<level>` needed). Nothing here changes the first name's population —
/// 11,156 named blocks stay 11,156.
pub fn material_second_texture_name_from_block(block: &[u8]) -> Option<String> {
    name_in_buffer(block, MATERIAL_SECOND_TEXTURE_NAME_OFFSET)
}

/// The second texture stage's UV tiling factor (`f32` at
/// [`MATERIAL_SECOND_TILING_OFFSET`]), or `None` when the block is short or the value is not
/// finite.
///
/// **Measured**: `1.0` in 11,059 blocks and `4.0` in the 120 landscape base blocks that name a `D`
/// detail map — exactly the `TilingU` their `.msh` `[Map_Bump]` record declares. The same rule as
/// the first stage applies to it in the renderer: a positive finite value is a UV scale, and `0.0`
/// is a recorded unknown that is **not** applied.
pub fn material_second_tiling_from_block(block: &[u8]) -> Option<f32> {
    let bytes = block.get(MATERIAL_SECOND_TILING_OFFSET..MATERIAL_SECOND_TILING_OFFSET + 4)?;
    let value = f32::from_le_bytes(bytes.try_into().ok()?);
    value.is_finite().then_some(value)
}

/// The byte at [`MATERIAL_SECOND_STAGE_MODE_OFFSET`], or `None` when the block is short.
///
/// # A measured value whose meaning is NOT established
///
/// It is `3` in exactly **241** blocks — every one of the 239 blocks of
/// `mesh\landscape_island_textures.msb`, plus one block each in `landscape_lake_cube.msb` and
/// `landscape_lake_water.msb` — and `0` in the other 10,938. It is
/// therefore a property of the two-stage landscape/water material set, but **119** of those 241
/// blocks carry no second name, so it is not a presence flag, and no engine behaviour is
/// claimed for it. It is exposed so a later decode can be checked against this exact population,
/// not because it is understood.
pub fn material_second_stage_mode_from_block(block: &[u8]) -> Option<u8> {
    block.get(MATERIAL_SECOND_STAGE_MODE_OFFSET).copied()
}

/// The six `f32` **submesh bounds** a material block carries at [`MATERIAL_BOUNDS_OFFSET`]:
/// `(min, max)`, or `None` when the block is short or any value is not finite.
///
/// # Measured: this is the submesh's own vertex box, and it is redundant with the geometry
///
/// Over the corpus, the six floats equal the minimum and maximum of the *submesh's own* vertex
/// positions in **11,168 / 11,179** blocks (tolerance `1e-4` relative). The 11 that do not are
/// **empty submeshes** (zero vertices), which carry `0,0,0 / 0,0,0` — every one of them is an
/// `equipment_*` attachment or weapon mesh. It equals the *document's* 24-byte trailer box in
/// only 4,154 blocks, so it is the per-submesh box, not the file's.
///
/// The consumer may therefore use it as a check rather than as a source of truth: it must agree
/// with the vertices, and a disagreement is a defect in the reader or in the file.
pub fn material_bounds_from_block(block: &[u8]) -> Option<([f32; 3], [f32; 3])> {
    let mut values = [0f32; 6];
    for (i, slot) in values.iter_mut().enumerate() {
        let at = MATERIAL_BOUNDS_OFFSET.checked_add(i.checked_mul(4)?)?;
        let bytes = block.get(at..at.checked_add(4)?)?;
        let value = f32::from_le_bytes(bytes.try_into().ok()?);
        if !value.is_finite() {
            return None;
        }
        *slot = value;
    }
    let [a, b, c, d, e, f] = values;
    Some(([a, b, c], [d, e, f]))
}
