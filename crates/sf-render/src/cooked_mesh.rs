// SPDX-License-Identifier: GPL-3.0-or-later
//! The cooked mesh (`.ofm`): the HD model set's compact binary twin of its `.glb` files
//! (`docs/MODERNISATION.md` 3.4, `docs/spec/ASSETS-03-HDMESH.md` ASSETS-03-17).
//!
//! The pack cache (`openforce.ofpak`, `models_hd.ofpak`) carries `models_hd/<stem>.glb`, the
//! converter's glTF. A cooked file `models_hd/<stem>.ofm` beside it holds the same [`HdMesh`] in
//! a quantised layout the loader reads without a JSON parse: [`crate::hd_models`] takes the
//! `.ofm` first and the `.glb` behind it, so a set without cooked files loads exactly as before.
//! [`cook_folder`] writes the cooked twins of a loose `models_hd/` folder; [`cook_stale`] brings
//! them up to date (the tooling runs it after converting and before packing, so a twin never
//! shadows a newer `.glb`).
//!
//! Layout (little-endian, version 1):
//!
//! | field | encoding |
//! |---|---|
//! | magic, version | `b"OFM1"`, `u16` 1, `u16` 0 |
//! | bounds | 6 x `f32` (min, max), verbatim: the `fits` test compares them |
//! | bones | `u16` count, then per bone a `u8` length and the name bytes |
//! | submeshes | `u16` count, then per submesh: |
//! | - flags | `u8`: bit 0 skin, bit 1 texture, bit 2 `u32` indices, bit 3 places on the file's polygons |
//! | - texture | `u8` length and the name bytes (bit 1) |
//! | - counts | `u32` vertices, `u32` indices |
//! | - box | 6 x `f32`: the submesh's position minimum and extent |
//! | - vertex | position `u16 x 3` over the box, normal octahedral `i16 x 2`, uv `f32 x 2` |
//! | - skin | bone `u8 x 4`, weight `u8 x 4` (sum 255) per vertex (bit 0) |
//! | - file | per vertex 2 x `u8` steps and `u16` triangle, `u16` triangle count, 3 x `u32` corners each (bit 3) |
//! | - indices | `u16` or `u32` (bit 2) |
//!
//! A figure with places on the file's polygons (FACE-02-71) has one box for all its submeshes, so
//! copies of a point in two of them are read back at the same place.
//!
//! A vertex is 18 bytes (26 skinned) against the glTF's 32 (52). Positions keep 1/65535 of the
//! submesh's extent (0.25 mm on a 16-unit building), normals about 0.01 degrees, uvs exactly (the
//! shipped uvs reach outside 0..1, so they are not quantised). The pack compresses each entry
//! itself (zstd), so the file carries no compression of its own.
//!
//! Every count is bounded before anything is allocated, and the reader never panics on input.

use std::path::Path;

use sf_assets::gltf::{
    pack_place, unpack_place, FilePolygons, HdBone, HdMesh, HdSkin, HdSubMesh, HdVertex,
    HD_MAX_BONES,
};

use crate::error::{err, ErrorKind, R};

/// The file's magic.
pub const MAGIC: &[u8; 4] = b"OFM1";
/// The layout version this build reads and writes.
pub const VERSION: u16 = 1;
/// The cooked twin's extension.
pub const EXTENSION: &str = "ofm";
/// The most vertices or indices one submesh may declare (the largest refined model is far below).
const MAX_ELEMENTS: u32 = 16 * 1024 * 1024;
/// The most submeshes one model may declare.
const MAX_SUBMESHES: u16 = 1024;

/// The bytes of one cooked vertex: position `u16 x 3`, normal `i16 x 2`, uv `f32 x 2`.
const VERTEX_BYTES: usize = 18;

const FLAG_SKIN: u8 = 1;
const FLAG_TEXTURE: u8 = 2;
const FLAG_WIDE_INDICES: u8 = 4;
const FLAG_FILE: u8 = 8;

// ---------------------------------------------------------------------------------------------
// Writing
// ---------------------------------------------------------------------------------------------

fn put_name(out: &mut Vec<u8>, name: &str) {
    // A name is at most 255 bytes; a longer one is cut at a character boundary.
    let mut end = name.len().min(255);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    let bytes = name.as_bytes().get(..end).unwrap_or_default();
    out.push(bytes.len() as u8);
    out.extend_from_slice(bytes);
}

fn put_f32s(out: &mut Vec<u8>, values: &[f32]) {
    for v in values {
        out.extend_from_slice(&v.to_le_bytes());
    }
}

/// A unit normal on the octahedron, as two signed 16-bit numbers.
fn encode_normal(n: [f32; 3]) -> [i16; 2] {
    let l1 = n[0].abs() + n[1].abs() + n[2].abs();
    if l1.is_nan() || l1 <= 0.0 || !l1.is_finite() {
        return [0, 0];
    }
    let (mut x, mut y) = (n[0] / l1, n[1] / l1);
    if n[2] < 0.0 {
        let (ox, oy) = (x, y);
        x = (1.0 - oy.abs()) * ox.signum();
        y = (1.0 - ox.abs()) * oy.signum();
    }
    let q = |v: f32| (v.clamp(-1.0, 1.0) * 32767.0).round() as i16;
    [q(x), q(y)]
}

/// The normal of an octahedral pair, unit length (`[0, 0, 1]` for the zero pair).
fn decode_normal(e: [i16; 2]) -> [f32; 3] {
    let x = f32::from(e[0]) / 32767.0;
    let y = f32::from(e[1]) / 32767.0;
    let z = 1.0 - x.abs() - y.abs();
    let (x, y) = if z < 0.0 {
        ((1.0 - y.abs()) * x.signum(), (1.0 - x.abs()) * y.signum())
    } else {
        (x, y)
    };
    let l = (x * x + y * y + z * z).sqrt();
    if l > 0.0 {
        [x / l, y / l, z / l]
    } else {
        [0.0, 0.0, 1.0]
    }
}

/// Four weights as bytes summing to 255 (the largest takes the rounding).
fn encode_weights(w: [f32; 4]) -> [u8; 4] {
    let total: f32 = w.iter().map(|v| v.max(0.0)).sum();
    if total.is_nan() || total <= 0.0 || !total.is_finite() {
        return [255, 0, 0, 0];
    }
    let mut out = w.map(|v| ((v.max(0.0) / total) * 255.0).round() as u8);
    let sum: i32 = out.iter().map(|&b| i32::from(b)).sum();
    let largest = (0..4)
        .max_by(|&a, &b| {
            let wa = w.get(a).copied().unwrap_or(0.0);
            let wb = w.get(b).copied().unwrap_or(0.0);
            wa.total_cmp(&wb)
        })
        .unwrap_or(0);
    if let Some(slot) = out.get_mut(largest) {
        *slot = (i32::from(*slot) + 255 - sum).clamp(0, 255) as u8;
    }
    out
}

/// The cooked bytes of an HD model.
pub fn write_ofm(mesh: &HdMesh) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    put_f32s(&mut out, &mesh.bounds.0);
    put_f32s(&mut out, &mesh.bounds.1);
    out.extend_from_slice(&(mesh.bones.len().min(usize::from(u16::MAX)) as u16).to_le_bytes());
    for bone in mesh.bones.iter().take(usize::from(u16::MAX)) {
        put_name(&mut out, &bone.name);
    }
    let submeshes = mesh.submeshes.len().min(usize::from(MAX_SUBMESHES));
    out.extend_from_slice(&(submeshes as u16).to_le_bytes());
    let one_box = mesh.submeshes.iter().any(|sm| sm.file.is_some());
    for sm in mesh.submeshes.iter().take(submeshes) {
        let wide = sm.vertices.len() > usize::from(u16::MAX) + 1;
        let mut flags = 0u8;
        if sm.skin.is_some() {
            flags |= FLAG_SKIN;
        }
        if sm.texture.is_some() {
            flags |= FLAG_TEXTURE;
        }
        if wide {
            flags |= FLAG_WIDE_INDICES;
        }
        if sm.file.is_some() {
            flags |= FLAG_FILE;
        }
        out.push(flags);
        if let Some(t) = &sm.texture {
            put_name(&mut out, t);
        }
        out.extend_from_slice(&(sm.vertices.len() as u32).to_le_bytes());
        out.extend_from_slice(&(sm.indices.len() as u32).to_le_bytes());
        let mut lo = [f32::MAX; 3];
        let mut hi = [f32::MIN; 3];
        let boxed = if one_box {
            mesh.submeshes.as_slice()
        } else {
            std::slice::from_ref(sm)
        };
        for v in boxed.iter().flat_map(|sm| &sm.vertices) {
            for ((l, h), p) in lo.iter_mut().zip(hi.iter_mut()).zip(v.position) {
                // Written out: which zero `min` keeps of 0.0 and -0.0 is the compiler's choice.
                if p <= *l {
                    *l = p;
                }
                if p >= *h {
                    *h = p;
                }
            }
        }
        if boxed.iter().all(|sm| sm.vertices.is_empty()) {
            lo = [0.0; 3];
            hi = [0.0; 3];
        }
        let extent = [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]];
        put_f32s(&mut out, &lo);
        put_f32s(&mut out, &extent);
        for v in &sm.vertices {
            for ((p, l), e) in v.position.iter().zip(lo).zip(extent) {
                let q = if e > 0.0 {
                    (((p - l) / e).clamp(0.0, 1.0) * 65535.0).round() as u16
                } else {
                    0
                };
                out.extend_from_slice(&q.to_le_bytes());
            }
            for c in encode_normal(v.normal) {
                out.extend_from_slice(&c.to_le_bytes());
            }
            put_f32s(&mut out, &v.uv);
        }
        if let Some(skin) = &sm.skin {
            for k in 0..sm.vertices.len() {
                let s = skin.get(k).copied().unwrap_or(HdSkin::ZERO);
                out.extend_from_slice(&s.bone);
                out.extend_from_slice(&encode_weights(s.weight));
            }
        }
        if let Some(file) = &sm.file {
            for at in &file.at {
                out.extend_from_slice(&pack_place(at));
            }
            let count = file.triangles.len().min(usize::from(u16::MAX));
            out.extend_from_slice(&(count as u16).to_le_bytes());
            for corner in file.triangles.iter().take(count).flatten() {
                out.extend_from_slice(&corner.to_le_bytes());
            }
        }
        for &i in &sm.indices {
            if wide {
                out.extend_from_slice(&i.to_le_bytes());
            } else {
                out.extend_from_slice(&(i.min(u32::from(u16::MAX)) as u16).to_le_bytes());
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------------------------

struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> R<&'a [u8]> {
        let end = self
            .at
            .checked_add(n)
            .ok_or_else(|| err(ErrorKind::Parse, "ofm: offset overflow"))?;
        let s = self.bytes.get(self.at..end).ok_or_else(|| {
            err(
                ErrorKind::Parse,
                format!("ofm: truncated at byte {}", self.at),
            )
        })?;
        self.at = end;
        Ok(s)
    }
    fn array<const N: usize>(&mut self) -> R<[u8; N]> {
        let s = self.take(N)?;
        let mut a = [0u8; N];
        a.copy_from_slice(s);
        Ok(a)
    }
    fn u8(&mut self) -> R<u8> {
        Ok(u8::from_le_bytes(self.array()?))
    }
    fn u16(&mut self) -> R<u16> {
        Ok(u16::from_le_bytes(self.array()?))
    }
    fn u32(&mut self) -> R<u32> {
        Ok(u32::from_le_bytes(self.array()?))
    }
    fn f32(&mut self) -> R<f32> {
        Ok(f32::from_le_bytes(self.array()?))
    }
    fn f32x3(&mut self) -> R<[f32; 3]> {
        Ok([self.f32()?, self.f32()?, self.f32()?])
    }
    fn name(&mut self) -> R<String> {
        let n = usize::from(self.u8()?);
        Ok(String::from_utf8_lossy(self.take(n)?).into_owned())
    }
    /// Refuse a count whose elements of `size` bytes cannot fit in what is left.
    fn bounded(&self, count: u32, size: usize) -> R<usize> {
        let count = count as usize;
        let left = self.bytes.len().saturating_sub(self.at);
        if count > MAX_ELEMENTS as usize || count.saturating_mul(size) > left {
            return Err(err(
                ErrorKind::Limit,
                format!("ofm: {count} elements of {size} bytes, {left} bytes left"),
            ));
        }
        Ok(count)
    }
}

/// An HD model from its cooked bytes.
pub fn read_ofm(bytes: &[u8]) -> R<HdMesh> {
    let mut c = Cursor { bytes, at: 0 };
    if &c.array::<4>()? != MAGIC {
        return Err(err(ErrorKind::Parse, "ofm: not a cooked mesh (magic)"));
    }
    let version = c.u16()?;
    if version != VERSION {
        return Err(err(
            ErrorKind::Unsupported,
            format!("ofm: version {version}, this build reads {VERSION}"),
        ));
    }
    let _reserved = c.u16()?;
    let bounds = (c.f32x3()?, c.f32x3()?);
    let bone_count = c.u16()?;
    if usize::from(bone_count) > HD_MAX_BONES {
        return Err(err(ErrorKind::Limit, format!("ofm: {bone_count} bones")));
    }
    let mut bones = Vec::with_capacity(usize::from(bone_count));
    for _ in 0..bone_count {
        bones.push(HdBone { name: c.name()? });
    }
    let submesh_count = c.u16()?;
    if submesh_count > MAX_SUBMESHES {
        return Err(err(
            ErrorKind::Limit,
            format!("ofm: {submesh_count} submeshes"),
        ));
    }
    let mut submeshes = Vec::with_capacity(usize::from(submesh_count));
    for _ in 0..submesh_count {
        let flags = c.u8()?;
        let texture = if flags & FLAG_TEXTURE != 0 {
            Some(c.name()?)
        } else {
            None
        };
        let vertex_count = c.u32()?;
        let index_count = c.u32()?;
        let lo = c.f32x3()?;
        let extent = c.f32x3()?;
        let n = c.bounded(vertex_count, VERTEX_BYTES)?;
        let block = c.take(n * VERTEX_BYTES)?;
        let scale = extent.map(|e| e / 65535.0);
        let vertices: Vec<HdVertex> = block
            .as_chunks::<VERTEX_BYTES>()
            .0
            .iter()
            .map(|v| {
                let u16_at = |a: u8, b: u8| f32::from(u16::from_le_bytes([a, b]));
                let i16_at = |a: u8, b: u8| i16::from_le_bytes([a, b]);
                HdVertex {
                    position: [
                        lo[0] + scale[0] * u16_at(v[0], v[1]),
                        lo[1] + scale[1] * u16_at(v[2], v[3]),
                        lo[2] + scale[2] * u16_at(v[4], v[5]),
                    ],
                    normal: decode_normal([i16_at(v[6], v[7]), i16_at(v[8], v[9])]),
                    uv: [
                        f32::from_le_bytes([v[10], v[11], v[12], v[13]]),
                        f32::from_le_bytes([v[14], v[15], v[16], v[17]]),
                    ],
                }
            })
            .collect();
        let skin = if flags & FLAG_SKIN != 0 {
            let n = c.bounded(vertex_count, 8)?;
            let block = c.take(n * 8)?;
            let bones = usize::from(bone_count).max(1);
            let mut skin = Vec::with_capacity(n);
            for s in block.as_chunks::<8>().0 {
                let bone = [s[0], s[1], s[2], s[3]];
                if bone.iter().any(|&x| usize::from(x) >= bones) {
                    return Err(err(ErrorKind::Schema, "ofm: a joint past the bone list"));
                }
                skin.push(HdSkin {
                    bone,
                    weight: [s[4], s[5], s[6], s[7]].map(|w| f32::from(w) / 255.0),
                });
            }
            Some(skin)
        } else {
            None
        };
        let file = if flags & FLAG_FILE != 0 {
            let n = c.bounded(vertex_count, 4)?;
            let at = c.take(n * 4)?.as_chunks::<4>().0;
            let at = at.iter().map(|a| unpack_place(*a)).collect();
            let n = u32::from(c.u16()?);
            let n = c.bounded(n, 12)?;
            let corners: Vec<u32> = c
                .take(n * 12)?
                .as_chunks::<4>()
                .0
                .iter()
                .map(|a| u32::from_le_bytes(*a))
                .collect();
            let file = FilePolygons {
                triangles: corners.as_chunks::<3>().0.to_vec(),
                at,
            };
            if !file.fits(vertices.len()) {
                return Err(err(
                    ErrorKind::Schema,
                    "ofm: places on the file's polygons do not fit",
                ));
            }
            Some(file)
        } else {
            None
        };
        let wide = flags & FLAG_WIDE_INDICES != 0;
        let width = if wide { 4 } else { 2 };
        let n = c.bounded(index_count, width)?;
        let block = c.take(n * width)?;
        let indices: Vec<u32> = if wide {
            block
                .as_chunks::<4>()
                .0
                .iter()
                .map(|a| u32::from_le_bytes(*a))
                .collect()
        } else {
            block
                .as_chunks::<2>()
                .0
                .iter()
                .map(|a| u32::from(u16::from_le_bytes(*a)))
                .collect()
        };
        if indices.iter().any(|&i| i >= vertex_count) {
            return Err(err(ErrorKind::Schema, "ofm: an index past the vertices"));
        }
        submeshes.push(HdSubMesh {
            vertices,
            indices,
            texture,
            skin,
            file,
        });
    }
    if c.at != bytes.len() {
        return Err(err(
            ErrorKind::Parse,
            format!("ofm: {} trailing bytes", bytes.len() - c.at),
        ));
    }
    Ok(HdMesh {
        submeshes,
        bones,
        bounds,
    })
}

/// What [`cook_folder`] or [`cook_stale`] did: twins cooked, `.glb` files skipped (unreadable:
/// their twin is removed), twins already fresh, orphan twins removed, and the bytes cooked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CookReport {
    pub cooked: usize,
    pub skipped: usize,
    pub fresh: usize,
    pub removed: usize,
    pub glb_bytes: u64,
    pub ofm_bytes: u64,
}

/// The cooked twin's path of a `.glb`.
pub fn twin_of(glb: &Path) -> std::path::PathBuf {
    glb.with_extension(EXTENSION)
}

/// Write the cooked twin of `mesh` beside `glb` (through a temporary name, so a half-written twin
/// never stands). On failure the old twin is removed: a twin that does not match its `.glb`
/// must not stay, the loader would take it first.
pub fn write_twin(glb: &Path, mesh: &HdMesh) -> R<u64> {
    let twin = twin_of(glb);
    let bytes = write_ofm(mesh);
    let temp = twin.with_extension("ofm.tmp");
    let written = std::fs::write(&temp, &bytes).and_then(|()| std::fs::rename(&temp, &twin));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&temp);
        let _ = std::fs::remove_file(&twin);
        return Err(crate::error::path_err(ErrorKind::Io, &twin, e));
    }
    Ok(bytes.len() as u64)
}

/// The files of `dir` with extension `ext` (any case), sorted.
fn files_with(dir: &Path, ext: &str) -> R<Vec<std::path::PathBuf>> {
    let entries =
        std::fs::read_dir(dir).map_err(|e| crate::error::path_err(ErrorKind::Io, dir, e))?;
    let mut paths: Vec<_> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension()
                .and_then(|x| x.to_str())
                .is_some_and(|x| x.eq_ignore_ascii_case(ext))
        })
        .collect();
    paths.sort();
    Ok(paths)
}

/// Whether `twin` exists and was written no earlier than `glb`.
fn is_fresh(glb: &Path, twin: &Path) -> bool {
    let modified = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    match (modified(glb), modified(twin)) {
        (Some(g), Some(t)) => t >= g,
        _ => false,
    }
}

/// Cook one `.glb` into its twin; an unreadable `.glb` loses its twin and counts as skipped.
fn cook_one(glb: &Path, report: &mut CookReport) -> R<()> {
    let mesh = std::fs::read(glb)
        .ok()
        .and_then(|bytes| Some((sf_assets::gltf::read_glb(&bytes).ok()?, bytes.len())));
    let Some((mesh, glb_len)) = mesh else {
        let _ = std::fs::remove_file(twin_of(glb));
        report.skipped += 1;
        return Ok(());
    };
    report.ofm_bytes += write_twin(glb, &mesh)?;
    report.glb_bytes += glb_len as u64;
    report.cooked += 1;
    Ok(())
}

/// Cook every `<stem>.glb` of a loose `models_hd/` folder into `<stem>.ofm` beside it (an existing
/// cooked file is rewritten). The pack builder packs the folder as it finds it, so a pack built
/// after this carries both, and the loader takes the cooked one.
pub fn cook_folder(models_hd: &Path) -> R<CookReport> {
    let mut report = CookReport::default();
    for glb in files_with(models_hd, "glb")? {
        cook_one(&glb, &mut report)?;
    }
    report.removed = remove_orphans(models_hd)?;
    Ok(report)
}

/// Bring a loose `models_hd/` folder's twins up to date: a `.glb` whose `.ofm` is missing or
/// older is cooked, and an `.ofm` with no `.glb` beside it is removed. The loader takes a twin
/// before its `.glb`, so a twin older than its `.glb` would show the old model; every writer of
/// a `.glb` runs this (or [`write_twin`]) after writing.
pub fn cook_stale(models_hd: &Path) -> R<CookReport> {
    let mut report = CookReport::default();
    for glb in files_with(models_hd, "glb")? {
        if is_fresh(&glb, &twin_of(&glb)) {
            report.fresh += 1;
        } else {
            cook_one(&glb, &mut report)?;
        }
    }
    report.removed = remove_orphans(models_hd)?;
    Ok(report)
}

/// Remove the twins of `models_hd` whose `.glb` is gone.
fn remove_orphans(models_hd: &Path) -> R<usize> {
    let mut removed = 0;
    for twin in files_with(models_hd, EXTENSION)? {
        if !twin.with_extension("glb").is_file() && std::fs::remove_file(&twin).is_ok() {
            removed += 1;
        }
    }
    Ok(removed)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]
mod tests {
    use super::*;

    fn sample(skinned: bool, vertices: usize) -> HdMesh {
        let verts: Vec<HdVertex> = (0..vertices)
            .map(|i| {
                let t = i as f32 * 0.37;
                let n = [t.sin(), t.cos() * 0.5, -0.8];
                let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
                HdVertex {
                    position: [t.cos() * 4.0, t.sin() * 3.0 - 1.0, (i % 7) as f32 * 0.9],
                    normal: [n[0] / l, n[1] / l, n[2] / l],
                    uv: [t * 0.1 - 0.5, 1.75 - t * 0.01],
                }
            })
            .collect();
        let indices: Vec<u32> = (0..vertices as u32 - 2)
            .flat_map(|i| [i, i + 1, i + 2])
            .collect();
        let skin = skinned.then(|| {
            (0..vertices)
                .map(|i| HdSkin {
                    bone: [(i % 3) as u8, 1, 2, 0],
                    weight: [0.6, 0.3, 0.1, 0.0],
                })
                .collect()
        });
        HdMesh {
            submeshes: vec![HdSubMesh {
                vertices: verts,
                indices,
                texture: Some("figure_hero_female_robe".into()),
                skin,
                file: skinned.then(|| FilePolygons {
                    triangles: vec![[0, 1, 2], [2, 1, 0]],
                    at: vec![([3, 9], 1); vertices],
                }),
            }],
            bones: if skinned {
                ["Bip01", "Bip01 Pelvis", "Bip01 Spine"]
                    .map(|n| HdBone { name: n.into() })
                    .to_vec()
            } else {
                Vec::new()
            },
            bounds: ([-4.0, -4.0, 0.0], [4.0, 2.0, 5.4]),
        }
    }

    fn assert_close(a: &HdMesh, b: &HdMesh) {
        assert_eq!(a.bounds, b.bounds);
        assert_eq!(a.bones, b.bones);
        assert_eq!(a.submeshes.len(), b.submeshes.len());
        for (x, y) in a.submeshes.iter().zip(&b.submeshes) {
            assert_eq!(x.indices, y.indices);
            assert_eq!(x.texture, y.texture);
            assert_eq!(x.file, y.file);
            assert_eq!(x.vertices.len(), y.vertices.len());
            for (p, q) in x.vertices.iter().zip(&y.vertices) {
                for k in 0..3 {
                    assert!((p.position[k] - q.position[k]).abs() < 1e-4, "{p:?} {q:?}");
                    assert!((p.normal[k] - q.normal[k]).abs() < 1e-3, "{p:?} {q:?}");
                }
                assert_eq!(p.uv, q.uv);
            }
            match (&x.skin, &y.skin) {
                (Some(s), Some(t)) => {
                    for (u, v) in s.iter().zip(t) {
                        assert_eq!(u.bone, v.bone);
                        for k in 0..4 {
                            // Rounding to bytes, plus the sum's correction on the largest.
                            assert!((u.weight[k] - v.weight[k]).abs() <= 2.0 / 255.0);
                        }
                    }
                }
                (None, None) => {}
                _ => panic!("skin lost"),
            }
        }
    }

    #[test]
    fn a_cooked_model_reads_back_within_its_quantisation() {
        for skinned in [false, true] {
            let mesh = sample(skinned, 300);
            let bytes = write_ofm(&mesh);
            assert_close(&mesh, &read_ofm(&bytes).unwrap());
            // 18 bytes a vertex (26 skinned, 30 with its place) and u16 indices.
            let per = if skinned { 30 } else { 18 };
            assert!(
                bytes.len() < 300 * per + 298 * 3 * 2 + 200,
                "{}",
                bytes.len()
            );
        }
    }

    #[test]
    fn a_point_two_submeshes_share_stays_one_place() {
        let mut mesh = sample(true, 40);
        let mut other = mesh.submeshes[0].clone();
        other
            .vertices
            .iter_mut()
            .for_each(|v| v.position[0] += 3.21);
        other.vertices[7].position = mesh.submeshes[0].vertices[11].position;
        mesh.submeshes.push(other);
        let back = read_ofm(&write_ofm(&mesh)).unwrap();
        assert_eq!(
            back.submeshes[1].vertices[7].position,
            back.submeshes[0].vertices[11].position
        );
    }

    #[test]
    fn a_large_submesh_takes_wide_indices() {
        let mesh = sample(false, 70_000);
        let back = read_ofm(&write_ofm(&mesh)).unwrap();
        assert_eq!(back.submeshes[0].indices, mesh.submeshes[0].indices);
    }

    #[test]
    fn damaged_bytes_are_refused_not_panicked_on() {
        let bytes = write_ofm(&sample(true, 40));
        for cut in 0..bytes.len() {
            assert!(read_ofm(&bytes[..cut]).is_err(), "cut {cut}");
        }
        for at in (0..bytes.len()).step_by(3) {
            let mut b = bytes.clone();
            b[at] ^= 0xA5;
            let _ = read_ofm(&b);
        }
        let mut huge = bytes.clone();
        huge.truncate(4 + 4 + 24);
        huge.extend_from_slice(&0u16.to_le_bytes());
        huge.extend_from_slice(&1u16.to_le_bytes());
        huge.push(0);
        huge.extend_from_slice(&u32::MAX.to_le_bytes());
        assert!(read_ofm(&huge).is_err());
    }

    #[test]
    fn a_rewritten_glb_never_keeps_its_old_twin() {
        let dir = std::env::temp_dir().join(format!("of-cook-stale-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let glb = dir.join("house.glb");
        let twin = twin_of(&glb);
        std::fs::write(&glb, sf_assets::gltf::write_glb(&sample(false, 30))).unwrap();
        let first = cook_stale(&dir).unwrap();
        assert_eq!((first.cooked, first.fresh), (1, 0));
        assert_eq!(
            read_ofm(&std::fs::read(&twin).unwrap()).unwrap().submeshes[0]
                .vertices
                .len(),
            30
        );
        // Nothing changed: the twin stands.
        assert_eq!(cook_stale(&dir).unwrap().fresh, 1);
        // The .glb is rewritten with another model (a newer file): the twin follows it.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&glb, sf_assets::gltf::write_glb(&sample(false, 50))).unwrap();
        let again = cook_stale(&dir).unwrap();
        assert_eq!((again.cooked, again.fresh), (1, 0));
        assert_eq!(
            read_ofm(&std::fs::read(&twin).unwrap()).unwrap().submeshes[0]
                .vertices
                .len(),
            50
        );
        // A .glb that no longer reads loses its twin; a twin without a .glb is removed.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&glb, b"not a glb").unwrap();
        let orphan = dir.join("gone.ofm");
        std::fs::write(&orphan, write_ofm(&sample(false, 10))).unwrap();
        let last = cook_stale(&dir).unwrap();
        assert_eq!((last.skipped, last.removed), (1, 1));
        assert!(!twin.exists() && !orphan.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn weights_keep_their_sum() {
        for w in [
            [0.6, 0.3, 0.1, 0.0],
            [0.333, 0.333, 0.334, 0.0],
            [0.0; 4],
            [0.25; 4],
        ] {
            let b = encode_weights(w);
            assert_eq!(b.iter().map(|&x| u32::from(x)).sum::<u32>(), 255, "{w:?}");
        }
    }

    #[test]
    fn normals_survive_the_octahedron() {
        for n in [
            [0.0, 0.0, 1.0],
            [0.0, 0.0, -1.0],
            [1.0, 0.0, 0.0],
            [0.577, -0.577, -0.577],
        ] {
            let d = decode_normal(encode_normal(n));
            let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            for k in 0..3 {
                assert!((d[k] - n[k] / l).abs() < 1e-3, "{n:?} -> {d:?}");
            }
        }
    }
}
