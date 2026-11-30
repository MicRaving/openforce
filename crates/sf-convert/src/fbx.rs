// SPDX-License-Identifier: GPL-3.0-or-later
//! A minimal reader for the official converter's binary FBX output (`SF1_tool_fbx_io.exe`).
//!
//! This is the **peer-oracle reader** for the mesh leg: the official tool at
//! `modding/SF1 to FBX Converter/SF1_tool_fbx_io.exe` exports a `.msb` to a binary FBX
//! (version 7700, FBX SDK 2020), and this module reads back only the four quantities
//! `docs/FORMATS.md` §13 says may be compared — submesh count, triangle count, material count
//! and bounding box — so the oracle instrument can diff them against `sf-assets`/`sf-convert`.
//!
//! **Dev-time only.** Nothing in the shipped game calls this module; it is exercised by
//! `examples/fbx_oracle.rs` (the instrument) and `tests/fbx_oracle.rs` (the census that pins the
//! comparison). It is not a general FBX reader: it understands the node/property grammar needed
//! to walk `Objects → Geometry`, and nothing else.
//!
//! # Why it is hand-written
//!
//! `AGENTS.md` section 4, "Parallel agents": no new dependency without the owner, and parsing the tool's output by hand
//! is preferable to an FBX crate. FBX arrays are zlib-compressed when that saves space, so the
//! reader carries a small, bounded DEFLATE decoder ([`inflate_zlib`]) rather than pull `flate2`
//! into this crate.
//!
//! # The four compared quantities, and the one that must not be compared
//!
//! * **submeshes** — the tool emits **one `Material` object per source submesh** (even for a
//!   submesh with no geometry), so the material-object count is the tool's submesh count. The
//!   *referenced* material indices are fewer when a submesh is empty, so that count is reported
//!   separately and is not the submesh count.
//! * **triangles** — `PolygonVertexIndex` holds three entries per triangle.
//! * **materials** — the same material-object count, one per submesh.
//! * **bounding box** — the min/max of the exported `Vertices` (the tool **deduplicates** and
//!   **quantises to ~0.001**, so only the box is comparable, never a raw vertex count).
//!
//! # Bounds
//!
//! Every count read from the file is bounded before it is trusted (`AGENTS.md`, rule "No panics on input"): the node
//! nesting, the node count, the property count and the element count of every array. An array
//! whose declared byte size exceeds [`MAX_FBX_ARRAY_BYTES`] is **skipped, not allocated** — its
//! declared length is still reported, which is exactly what lets the instrument name the tool's
//! corrupted skinned-mesh exports instead of inflating 30 MB of zero padding.

use sf_core::error::{Error, ErrorKind, R};

/// The largest FBX array this reader will inflate or allocate (8 MiB). The whole `.msb` corpus's
/// largest file declares 9,577 vertices (`test_lake.msb`, 230 KB as `f64`), so this is generous;
/// the official tool's corrupt skinned-mesh exports declare tens of megabytes and are skipped.
pub const MAX_FBX_ARRAY_BYTES: usize = 8 * 1024 * 1024;
/// Bound on the element count of any one array (independent of element size).
const MAX_FBX_ARRAY_ELEMS: usize = 64 * 1024 * 1024;
/// Bound on the node nesting depth the reader will follow.
const MAX_FBX_DEPTH: usize = 32;
/// Bound on the nodes in one file.
const MAX_FBX_NODES: usize = 2_000_000;
/// Bound on the properties of one node.
const MAX_FBX_PROPS: usize = 256;
/// The 21-byte magic that opens a binary FBX.
const FBX_MAGIC: &[u8] = b"Kaydara FBX Binary  \0";

/// One geometry object the tool wrote.
#[derive(Clone, Debug, Default)]
pub struct FbxGeometry {
    /// Declared vertex count (`Vertices` element count / 3).
    pub declared_vertices: usize,
    /// Triangle count (`PolygonVertexIndex` element count / 3).
    pub triangles: usize,
    /// Distinct material indices actually referenced by polygons. Zero for a geometry with no
    /// polygons; never used as the submesh count (an empty submesh still gets a `Material`).
    pub referenced_materials: usize,
    /// The min/max of the exported vertices, or `None` when the `Vertices` array was too large to
    /// decode (the tool's corrupt skinned-mesh case).
    pub bbox: Option<([f32; 3], [f32; 3])>,
    /// The declared byte size of the `Vertices` array (`declared_vertices × 3 × 8`).
    pub vertices_array_bytes: usize,
    /// Whether the `Vertices` array was actually decoded (so `bbox` is present).
    pub vertices_decoded: bool,
}

/// The parts of an FBX document the oracle compares.
#[derive(Clone, Debug, Default)]
pub struct FbxDocument {
    /// The FBX version word from the header (7,700 for the tool's output).
    pub version: u32,
    /// Every `Objects → Geometry` object.
    pub geometries: Vec<FbxGeometry>,
    /// `Objects → Material` object count — the tool's submesh count.
    pub materials: usize,
    /// `Objects → Model` object count (mesh nodes plus, for a rigged export, bones).
    pub models: usize,
}

impl FbxDocument {
    /// Total triangles over every geometry.
    pub fn triangles(&self) -> usize {
        self.geometries.iter().map(|g| g.triangles).sum()
    }

    /// Total declared vertices over every geometry.
    pub fn declared_vertices(&self) -> usize {
        self.geometries.iter().map(|g| g.declared_vertices).sum()
    }

    /// The min/max over every geometry whose vertices were decoded, or `None` when none was.
    pub fn bbox(&self) -> Option<([f32; 3], [f32; 3])> {
        let mut acc: Option<([f32; 3], [f32; 3])> = None;
        for g in &self.geometries {
            if let Some((mn, mx)) = g.bbox {
                acc = Some(match acc {
                    None => (mn, mx),
                    Some((amn, amx)) => (min3(amn, mn), max3(amx, mx)),
                });
            }
        }
        acc
    }

    /// Parse a binary FBX image.
    pub fn parse(bytes: &[u8]) -> R<FbxDocument> {
        if !bytes.starts_with(FBX_MAGIC) {
            return Err(Error::new(ErrorKind::Parse).context("not a binary FBX (bad magic)"));
        }
        let mut r = Reader::new(bytes);
        r.skip(23)?; // magic (21) + two unknown bytes
        let version = r.u32()?;
        let wide = version >= 7500;

        let mut budget = MAX_FBX_NODES;
        let mut roots: Vec<RawNode> = Vec::new();
        while !r.at_end() {
            if r.at_null(wide) {
                break;
            }
            roots.push(read_node(&mut r, wide, 0, &mut budget)?);
        }

        let objects = roots.iter().find(|n| n.name == "Objects");
        let mut doc = FbxDocument {
            version,
            ..FbxDocument::default()
        };
        let Some(objects) = objects else {
            return Ok(doc);
        };
        for child in &objects.children {
            match child.name.as_str() {
                "Material" => doc.materials = doc.materials.saturating_add(1),
                "Model" => doc.models = doc.models.saturating_add(1),
                "Geometry" => doc.geometries.push(parse_geometry(child)),
                _ => {}
            }
        }
        Ok(doc)
    }

    /// Read and parse a binary FBX from disk.
    pub fn load(path: &std::path::Path) -> R<FbxDocument> {
        let bytes = std::fs::read(path).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("read {}", path.display()))
                .context(e.to_string())
        })?;
        Self::parse(&bytes)
    }
}

fn min3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    let [ax, ay, az] = a;
    let [bx, by, bz] = b;
    [ax.min(bx), ay.min(by), az.min(bz)]
}

fn max3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    let [ax, ay, az] = a;
    let [bx, by, bz] = b;
    [ax.max(bx), ay.max(by), az.max(bz)]
}

fn parse_geometry(node: &RawNode) -> FbxGeometry {
    let mut g = FbxGeometry::default();
    let mut vertices: Option<&Vec<f64>> = None;
    let mut indices: Option<&Vec<i32>> = None;
    for child in &node.children {
        match child.name.as_str() {
            "Vertices" => {
                if let Some(Value::Array(a)) = child.values.first() {
                    g.declared_vertices = a.len / 3;
                    g.vertices_array_bytes = a.bytes;
                    vertices = a.f64s.as_ref();
                }
            }
            "PolygonVertexIndex" => {
                if let Some(Value::Array(a)) = child.values.first() {
                    g.triangles = a.len / 3;
                    indices = a.i32s.as_ref();
                }
            }
            "LayerElementMaterial" => {
                for c in &child.children {
                    if c.name == "Materials" {
                        if let Some(Value::Array(a)) = c.values.first() {
                            if let Some(values) = &a.i32s {
                                g.referenced_materials = distinct_i32(values);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    // The box is taken over the vertices the triangles actually reference: the tool writes
    // placeholder vertices at the origin that no polygon uses, and they must not widen the box.
    g.bbox = match vertices {
        Some(v) => bbox_of_referenced(v, indices.map(Vec::as_slice).unwrap_or(&[])),
        None => None,
    };
    g.vertices_decoded = g.bbox.is_some();
    g
}

/// The min/max over the vertices named by `indices` (`PolygonVertexIndex`: a negative entry marks
/// the last corner of a polygon and encodes `!index`). Falls back to every vertex when there are
/// no indices.
fn bbox_of_referenced(vertices: &[f64], indices: &[i32]) -> Option<([f32; 3], [f32; 3])> {
    let mut mn = [f64::INFINITY; 3];
    let mut mx = [f64::NEG_INFINITY; 3];
    let mut any = false;
    if indices.is_empty() {
        for p in vertices.as_chunks::<3>().0 {
            accumulate(&mut mn, &mut mx, p)?;
            any = true;
        }
    } else {
        for &raw in indices {
            let i = if raw < 0 { !raw } else { raw } as usize;
            let at = i.checked_mul(3)?;
            let p = vertices.get(at..at.checked_add(3)?)?;
            accumulate(&mut mn, &mut mx, p)?;
            any = true;
        }
    }
    if !any {
        return None;
    }
    if !mn.iter().all(|v| v.is_finite()) || !mx.iter().all(|v| v.is_finite()) {
        return None;
    }
    let to_f32 = |a: [f64; 3]| {
        let [x, y, z] = a;
        [x as f32, y as f32, z as f32]
    };
    Some((to_f32(mn), to_f32(mx)))
}

fn accumulate(mn: &mut [f64; 3], mx: &mut [f64; 3], p: &[f64]) -> Option<()> {
    for (i, v) in p.iter().enumerate() {
        if let Some(slot) = mn.get_mut(i) {
            *slot = slot.min(*v);
        }
        if let Some(slot) = mx.get_mut(i) {
            *slot = slot.max(*v);
        }
    }
    Some(())
}

fn distinct_i32(values: &[i32]) -> usize {
    let mut seen: Vec<i32> = Vec::new();
    for v in values {
        if !seen.contains(v) {
            if seen.len() >= 4096 {
                break;
            }
            seen.push(*v);
        }
    }
    seen.len()
}

// ---------------------------------------------------------------------------
// The FBX node/property grammar
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
enum Value {
    /// Any scalar (integer, float, string or raw bytes): parsed to advance the cursor, then
    /// discarded — the oracle compares geometry, not FBX metadata.
    Scalar,
    Array(FbxArray),
}

#[derive(Clone, Debug)]
struct FbxArray {
    /// The declared element count.
    len: usize,
    /// `len × element size`, the declared byte size.
    bytes: usize,
    /// Decoded `f64` values, when the array was small enough and its element type is `d`.
    f64s: Option<Vec<f64>>,
    /// Decoded `i32` values, when the array was small enough and its element type is `i`.
    i32s: Option<Vec<i32>>,
}

#[derive(Clone, Debug)]
struct RawNode {
    name: String,
    values: Vec<Value>,
    children: Vec<RawNode>,
}

fn read_node(r: &mut Reader<'_>, wide: bool, depth: usize, budget: &mut usize) -> R<RawNode> {
    if depth > MAX_FBX_DEPTH {
        return Err(Error::new(ErrorKind::Limit).context("FBX node nesting past the bound"));
    }
    if *budget == 0 {
        return Err(Error::new(ErrorKind::Limit).context("FBX node count past the bound"));
    }
    *budget -= 1;

    let end = if wide {
        usize::try_from(r.u64()?)
            .map_err(|_| Error::new(ErrorKind::Limit).context("FBX node end offset overflow"))?
    } else {
        r.u32()? as usize
    };
    let nprops = if wide {
        usize::try_from(r.u64()?)
            .map_err(|_| Error::new(ErrorKind::Limit).context("FBX property count overflow"))?
    } else {
        r.u32()? as usize
    };
    let _plen = if wide { r.u64()? } else { r.u32()? as u64 };
    if nprops > MAX_FBX_PROPS || nprops > r.remaining() {
        return Err(
            Error::new(ErrorKind::Limit).context(format!("FBX node declares {nprops} properties"))
        );
    }
    let namelen = r.u8()? as usize;
    let name = String::from_utf8_lossy(r.take(namelen)?).into_owned();

    let mut values: Vec<Value> = Vec::with_capacity(nprops);
    for _ in 0..nprops {
        values.push(read_prop(r, &name)?);
    }

    let mut children: Vec<RawNode> = Vec::new();
    while r.position() < end {
        if r.at_null(wide) {
            r.skip(if wide { 25 } else { 13 })?;
            break;
        }
        children.push(read_node(r, wide, depth.saturating_add(1), budget)?);
    }
    Ok(RawNode {
        name,
        values,
        children,
    })
}

fn read_prop(r: &mut Reader<'_>, node_name: &str) -> R<Value> {
    let t = r.u8()?;
    Ok(match t {
        b'Y' => {
            r.i16()?;
            Value::Scalar
        }
        b'C' => {
            r.u8()?;
            Value::Scalar
        }
        b'I' => {
            r.i32()?;
            Value::Scalar
        }
        b'F' => {
            r.f32()?;
            Value::Scalar
        }
        b'D' => {
            r.f64()?;
            Value::Scalar
        }
        b'L' => {
            r.i64()?;
            Value::Scalar
        }
        b'f' | b'd' | b'l' | b'i' | b'b' => read_array(r, t, node_name)?,
        b'S' => {
            let n = r.u32()? as usize;
            r.skip(n)?;
            Value::Scalar
        }
        b'R' => {
            let n = r.u32()? as usize;
            r.skip(n)?;
            Value::Scalar
        }
        other => {
            return Err(Error::new(ErrorKind::Parse)
                .context(format!("unknown FBX property type 0x{other:02x}")));
        }
    })
}

fn read_array(r: &mut Reader<'_>, t: u8, node_name: &str) -> R<Value> {
    let alen = r.u32()? as usize;
    let encoding = r.u32()?;
    let clen = r.u32()? as usize;
    let elem_size = match t {
        b'f' | b'i' => 4,
        b'd' | b'l' => 8,
        b'b' => 1,
        _ => 1,
    };
    let raw = r.take(clen)?;
    let bytes = alen
        .checked_mul(elem_size)
        .ok_or_else(|| Error::new(ErrorKind::Limit).context("FBX array byte size overflow"))?;

    // A corrupt or absurd declared length is reported, never allocated.
    if bytes > MAX_FBX_ARRAY_BYTES || alen > MAX_FBX_ARRAY_ELEMS {
        return Ok(Value::Array(FbxArray {
            len: alen,
            bytes,
            f64s: None,
            i32s: None,
        }));
    }
    let data: Vec<u8> = if encoding == 1 {
        inflate_zlib(raw, bytes)?
    } else {
        raw.to_vec()
    };
    if data.len() != bytes {
        return Err(Error::new(ErrorKind::Parse).context(format!(
            "FBX array of {alen} × {elem_size} B inflated to {} B",
            data.len()
        )));
    }
    let f64s = match (t, node_name) {
        (b'd', "Vertices") => Some(decode_f64(&data)),
        _ => None,
    };
    let i32s = match (t, node_name) {
        (b'i', "Materials") | (b'i', "PolygonVertexIndex") => Some(decode_i32(&data)),
        _ => None,
    };
    Ok(Value::Array(FbxArray {
        len: alen,
        bytes,
        f64s,
        i32s,
    }))
}

fn decode_f64(data: &[u8]) -> Vec<f64> {
    data.as_chunks::<8>()
        .0
        .iter()
        .map(|c| f64::from_le_bytes(*c))
        .collect()
}

fn decode_i32(data: &[u8]) -> Vec<i32> {
    data.as_chunks::<4>()
        .0
        .iter()
        .map(|c| i32::from_le_bytes(*c))
        .collect()
}

/// A bounds-checked forward reader over the file image.
struct Reader<'a> {
    d: &'a [u8],
    p: usize,
}

impl<'a> Reader<'a> {
    fn new(d: &'a [u8]) -> Self {
        Reader { d, p: 0 }
    }

    fn position(&self) -> usize {
        self.p
    }

    fn remaining(&self) -> usize {
        self.d.len().saturating_sub(self.p)
    }

    fn at_end(&self) -> bool {
        self.p >= self.d.len()
    }

    fn take(&mut self, n: usize) -> R<&'a [u8]> {
        let end = self
            .p
            .checked_add(n)
            .ok_or_else(|| Error::new(ErrorKind::Parse).context("FBX read overflow"))?;
        let slice = self
            .d
            .get(self.p..end)
            .ok_or_else(|| Error::new(ErrorKind::Parse).context("FBX read past end of file"))?;
        self.p = end;
        Ok(slice)
    }

    fn skip(&mut self, n: usize) -> R<()> {
        self.take(n).map(|_| ())
    }

    fn u8(&mut self) -> R<u8> {
        Ok(*self
            .take(1)?
            .first()
            .ok_or_else(|| Error::new(ErrorKind::Parse).context("FBX u8 past end"))?)
    }

    fn u16(&mut self) -> R<u16> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes(<[u8; 2]>::try_from(b).map_err(
            |_| Error::new(ErrorKind::Parse).context("FBX u16"),
        )?))
    }

    fn u32(&mut self) -> R<u32> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes(<[u8; 4]>::try_from(b).map_err(
            |_| Error::new(ErrorKind::Parse).context("FBX u32"),
        )?))
    }

    fn u64(&mut self) -> R<u64> {
        let b = self.take(8)?;
        Ok(u64::from_le_bytes(<[u8; 8]>::try_from(b).map_err(
            |_| Error::new(ErrorKind::Parse).context("FBX u64"),
        )?))
    }

    fn i16(&mut self) -> R<i16> {
        Ok(self.u16()? as i16)
    }

    fn i32(&mut self) -> R<i32> {
        Ok(self.u32()? as i32)
    }

    fn i64(&mut self) -> R<i64> {
        Ok(self.u64()? as i64)
    }

    fn f32(&mut self) -> R<f32> {
        let b = self.take(4)?;
        Ok(f32::from_le_bytes(<[u8; 4]>::try_from(b).map_err(
            |_| Error::new(ErrorKind::Parse).context("FBX f32"),
        )?))
    }

    fn f64(&mut self) -> R<f64> {
        let b = self.take(8)?;
        Ok(f64::from_le_bytes(<[u8; 8]>::try_from(b).map_err(
            |_| Error::new(ErrorKind::Parse).context("FBX f64"),
        )?))
    }

    /// Is the null record (the end-of-children marker) at the cursor?
    fn at_null(&self, wide: bool) -> bool {
        let n = if wide { 25 } else { 13 };
        match self.d.get(self.p..self.p.saturating_add(n)) {
            Some(s) => s.iter().all(|b| *b == 0),
            None => false,
        }
    }
}

// ---------------------------------------------------------------------------
// zlib / DEFLATE (a bounded inflater; no external dependency)
// ---------------------------------------------------------------------------

/// Inflate a zlib stream, refusing to produce more than `expected` bytes. `expected` is the
/// declared uncompressed size from the FBX array header, so a malformed stream can neither run
/// away with the allocation nor be mistaken for a short read.
pub fn inflate_zlib(bytes: &[u8], expected: usize) -> R<Vec<u8>> {
    let cmf = *bytes
        .first()
        .ok_or_else(|| inflate_err("zlib stream is empty"))?;
    let flg = *bytes
        .get(1)
        .ok_or_else(|| inflate_err("zlib stream has no header"))?;
    if cmf & 0x0f != 8 {
        return Err(inflate_err("zlib compression method is not deflate"));
    }
    if (u16::from(cmf) * 256 + u16::from(flg)) % 31 != 0 {
        return Err(inflate_err("zlib header check failed"));
    }
    let mut start = 2usize;
    if flg & 0x20 != 0 {
        start = start.saturating_add(4); // FDICT: a preset dictionary we do not use
    }
    let body = bytes
        .get(start..)
        .ok_or_else(|| inflate_err("zlib body past end"))?;
    inflate_raw(body, expected)
}

fn inflate_err(msg: &str) -> Error {
    Error::new(ErrorKind::Parse).context(format!("inflate: {msg}"))
}

/// The raw DEFLATE stream (after the 2-byte zlib header).
fn inflate_raw(bytes: &[u8], expected: usize) -> R<Vec<u8>> {
    let mut bits = Bits::new(bytes);
    let mut out: Vec<u8> = Vec::with_capacity(expected.min(1 << 20));
    loop {
        let bfinal = bits.bit()?;
        let btype = bits.bits(2)?;
        match btype {
            0 => stored_block(&mut bits, &mut out, expected)?,
            1 => {
                let lit = Huff::from_lengths(&fixed_lit_lengths())?;
                let dist = Huff::from_lengths(&[5u8; 32])?;
                inflate_block(&mut bits, &mut out, &lit, &dist, expected)?;
            }
            2 => {
                let (lit, dist) = dynamic_tables(&mut bits)?;
                inflate_block(&mut bits, &mut out, &lit, &dist, expected)?;
            }
            _ => return Err(inflate_err("reserved block type")),
        }
        if bfinal == 1 {
            break;
        }
    }
    Ok(out)
}

fn stored_block(bits: &mut Bits<'_>, out: &mut Vec<u8>, expected: usize) -> R<()> {
    bits.align();
    let len = bits.u16()? as usize;
    let nlen = bits.u16()?;
    if len != usize::from(!nlen) {
        return Err(inflate_err("stored block LEN/NLEN disagree"));
    }
    for _ in 0..len {
        let b = bits.byte()?;
        push_bounded(out, b, expected)?;
    }
    Ok(())
}

fn inflate_block(
    bits: &mut Bits<'_>,
    out: &mut Vec<u8>,
    lit: &Huff,
    dist: &Huff,
    expected: usize,
) -> R<()> {
    loop {
        let sym = lit.decode(bits)?;
        if sym < 256 {
            push_bounded(out, sym as u8, expected)?;
        } else if sym == 256 {
            return Ok(());
        } else {
            let li = (sym - 257) as usize;
            let (base, extra) = length_entry(li)?;
            let len = base + bits.bits(extra)? as usize;
            let dsym = dist.decode(bits)? as usize;
            let (dbase, dextra) = distance_entry(dsym)?;
            let distance = dbase + bits.bits(dextra)? as usize;
            if distance == 0 || distance > out.len() {
                return Err(inflate_err("distance past the output window"));
            }
            let start = out.len() - distance;
            for k in 0..len {
                let byte = *out
                    .get(start + k)
                    .ok_or_else(|| inflate_err("length past the output window"))?;
                push_bounded(out, byte, expected)?;
            }
        }
    }
}

fn push_bounded(out: &mut Vec<u8>, byte: u8, expected: usize) -> R<()> {
    if out.len() >= expected {
        return Err(inflate_err("inflated past the declared size"));
    }
    out.push(byte);
    Ok(())
}

fn fixed_lit_lengths() -> Vec<u8> {
    let mut l = vec![0u8; 288];
    for (i, slot) in l.iter_mut().enumerate() {
        *slot = match i {
            0..=143 => 8,
            144..=255 => 9,
            256..=279 => 7,
            _ => 8,
        };
    }
    l
}

fn length_entry(i: usize) -> R<(usize, u32)> {
    const BASE: [usize; 29] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
        131, 163, 195, 227, 258,
    ];
    const EXTRA: [u32; 29] = [
        0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
    ];
    Ok((
        *BASE.get(i).ok_or_else(|| inflate_err("bad length code"))?,
        *EXTRA.get(i).ok_or_else(|| inflate_err("bad length code"))?,
    ))
}

fn distance_entry(i: usize) -> R<(usize, u32)> {
    const BASE: [usize; 30] = [
        1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
        2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
    ];
    const EXTRA: [u32; 30] = [
        0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12,
        13, 13,
    ];
    Ok((
        *BASE
            .get(i)
            .ok_or_else(|| inflate_err("bad distance code"))?,
        *EXTRA
            .get(i)
            .ok_or_else(|| inflate_err("bad distance code"))?,
    ))
}

fn dynamic_tables(bits: &mut Bits<'_>) -> R<(Huff, Huff)> {
    const ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];
    let hlit = bits.bits(5)? as usize + 257;
    let hdist = bits.bits(5)? as usize + 1;
    let hclen = bits.bits(4)? as usize + 4;
    let mut cl = [0u8; 19];
    for i in 0..hclen {
        let v = bits.bits(3)? as u8;
        let idx = *ORDER
            .get(i)
            .ok_or_else(|| inflate_err("code-length order past 19"))?;
        if let Some(slot) = cl.get_mut(idx) {
            *slot = v;
        }
    }
    let clh = Huff::from_lengths(&cl)?;
    let total = hlit
        .checked_add(hdist)
        .ok_or_else(|| inflate_err("code length overflow"))?;
    let mut lengths = vec![0u8; total];
    let mut i = 0usize;
    while i < total {
        let sym = clh.decode(bits)?;
        match sym {
            0..=15 => {
                if let Some(slot) = lengths.get_mut(i) {
                    *slot = sym as u8;
                }
                i += 1;
            }
            16 => {
                let prev = if i == 0 {
                    0
                } else {
                    *lengths
                        .get(i - 1)
                        .ok_or_else(|| inflate_err("repeat with no previous length"))?
                };
                let n = 3 + bits.bits(2)? as usize;
                for _ in 0..n {
                    if let Some(slot) = lengths.get_mut(i) {
                        *slot = prev;
                    }
                    i += 1;
                }
            }
            17 => {
                let n = 3 + bits.bits(3)? as usize;
                i += n;
            }
            18 => {
                let n = 11 + bits.bits(7)? as usize;
                i += n;
            }
            _ => return Err(inflate_err("bad code-length symbol")),
        }
        if i > total {
            return Err(inflate_err("code lengths overran the table"));
        }
    }
    let lit = Huff::from_lengths(lengths.get(..hlit).unwrap_or(&[]))?;
    let dist = Huff::from_lengths(lengths.get(hlit..).unwrap_or(&[]))?;
    Ok((lit, dist))
}

/// A canonical Huffman decoder (the RFC 1951 "puff" construction).
struct Huff {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl Huff {
    fn from_lengths(lengths: &[u8]) -> R<Huff> {
        let mut counts = [0u16; 16];
        for &l in lengths {
            if l > 15 {
                return Err(inflate_err("code length above 15"));
            }
            if let Some(c) = counts.get_mut(l as usize) {
                *c = c.saturating_add(1);
            }
        }
        if let Some(c) = counts.get_mut(0) {
            *c = 0;
        }
        let mut offs = [0u16; 16];
        let mut running = 0u16;
        for i in 1..16 {
            running = running.saturating_add(*counts.get(i - 1).unwrap_or(&0));
            if let Some(slot) = offs.get_mut(i) {
                *slot = running;
            }
        }
        let mut symbols = vec![0u16; lengths.len()];
        for (sym, &l) in lengths.iter().enumerate() {
            if l == 0 {
                continue;
            }
            let at = *offs.get(l as usize).unwrap_or(&0) as usize;
            if let Some(slot) = symbols.get_mut(at) {
                *slot = sym as u16;
            }
            if let Some(slot) = offs.get_mut(l as usize) {
                *slot = slot.saturating_add(1);
            }
        }
        Ok(Huff { counts, symbols })
    }

    fn decode(&self, bits: &mut Bits<'_>) -> R<u16> {
        let mut code = 0i32;
        let mut first = 0i32;
        let mut index = 0i32;
        for len in 1..16usize {
            code |= bits.bit()? as i32;
            let count = *self.counts.get(len).unwrap_or(&0) as i32;
            if code - first < count {
                let at = (index + (code - first)) as usize;
                return self
                    .symbols
                    .get(at)
                    .copied()
                    .ok_or_else(|| inflate_err("huffman code outside its table"));
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(inflate_err("incomplete huffman code"))
    }
}

/// LSB-first bit reader.
struct Bits<'a> {
    d: &'a [u8],
    byte: usize,
    bit: u32,
}

impl<'a> Bits<'a> {
    fn new(d: &'a [u8]) -> Self {
        Bits { d, byte: 0, bit: 0 }
    }

    fn bit(&mut self) -> R<u32> {
        let b = *self
            .d
            .get(self.byte)
            .ok_or_else(|| inflate_err("bit past end of stream"))?;
        let v = (u32::from(b) >> self.bit) & 1;
        self.bit += 1;
        if self.bit == 8 {
            self.bit = 0;
            self.byte += 1;
        }
        Ok(v)
    }

    fn bits(&mut self, n: u32) -> R<u32> {
        let mut v = 0u32;
        for i in 0..n {
            v |= self.bit()? << i;
        }
        Ok(v)
    }

    fn byte(&mut self) -> R<u8> {
        self.align();
        let b = *self
            .d
            .get(self.byte)
            .ok_or_else(|| inflate_err("byte past end of stream"))?;
        self.byte += 1;
        Ok(b)
    }

    fn align(&mut self) {
        if self.bit != 0 {
            self.bit = 0;
            self.byte += 1;
        }
    }

    fn u16(&mut self) -> R<u16> {
        let lo = self.byte()? as u16;
        let hi = self.byte()? as u16;
        Ok(lo | (hi << 8))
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

    /// A stored-block zlib stream, built here so the inflater is exercised without a codec crate.
    fn zlib_stored(data: &[u8]) -> Vec<u8> {
        let mut out = vec![0x78, 0x01];
        let mut iter = data.chunks(65535).peekable();
        if iter.peek().is_none() {
            // An empty input still needs one (final, empty) stored block.
            out.extend_from_slice(&[0x01, 0x00, 0x00, 0xff, 0xff]);
        }
        while let Some(chunk) = iter.next() {
            let last = if iter.peek().is_none() { 1u8 } else { 0u8 };
            out.push(last);
            let len = chunk.len() as u16;
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&(!len).to_le_bytes());
            out.extend_from_slice(chunk);
        }
        let (mut a, mut b) = (1u32, 0u32);
        for &byte in data {
            a = (a + u32::from(byte)) % 65521;
            b = (b + a) % 65521;
        }
        out.extend_from_slice(&((b << 16) | a).to_be_bytes());
        out
    }

    #[test]
    fn a_stored_zlib_stream_inflates() {
        let plain = b"the official converter writes zlib arrays".to_vec();
        let stream = zlib_stored(&plain);
        assert_eq!(inflate_zlib(&stream, plain.len()).unwrap(), plain);
    }

    /// A real dynamic-Huffman zlib stream (built by a standard compressor over this ASCII text,
    /// not game data), so the Huffman path is exercised without the corpus.
    #[test]
    fn a_dynamic_huffman_zlib_stream_inflates() {
        let plain = b"the official converter writes zlib arrays; this is a hand-checked stream.";
        #[rustfmt::skip]
        let stream: [u8; 72] = [
            0x78, 0xda, 0x0d, 0xc2, 0x81, 0x09, 0x80, 0x30, 0x0c, 0x04, 0xc0, 0x55,
            0x7e, 0x01, 0x5d, 0xc0, 0x69, 0x62, 0xfb, 0x25, 0xc1, 0xda, 0x42, 0x12,
            0x14, 0x9d, 0x5e, 0x8f, 0x4b, 0x25, 0x66, 0x6b, 0x56, 0x4c, 0x3a, 0xca,
            0x1c, 0x17, 0x3d, 0xe9, 0xb8, 0xdd, 0x92, 0x81, 0xb7, 0xdb, 0x0e, 0x71,
            0x97, 0x27, 0x36, 0xa4, 0x5a, 0xe0, 0x2f, 0x50, 0x19, 0x75, 0x29, 0xca,
            0x72, 0xb0, 0x22, 0xd2, 0x29, 0xe7, 0xfa, 0x01, 0xf6, 0x0e, 0x1a, 0xf1,
        ];
        assert_eq!(inflate_zlib(&stream, plain.len()).unwrap(), plain.to_vec());
    }

    #[test]
    fn a_bad_zlib_header_is_refused() {
        assert!(inflate_zlib(&[0x00, 0x00, 0x00], 4).is_err());
    }

    #[test]
    fn inflating_past_the_declared_size_is_refused() {
        let plain = vec![7u8; 100];
        let stream = zlib_stored(&plain);
        assert!(inflate_zlib(&stream, 10).is_err(), "declared 10, got 100");
    }

    #[test]
    fn a_truncated_fbx_is_a_parse_error() {
        assert!(FbxDocument::parse(b"not an fbx").is_err());
        assert!(FbxDocument::parse(b"Kaydara FBX Binary  \0").is_err());
    }
}
