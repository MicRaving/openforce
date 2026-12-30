// SPDX-License-Identifier: GPL-3.0-or-later
//! The `.msh` reader — the **Krass mesh** in the DES-family text container
//! (`docs/FORMATS.md` §9). Written by the Phenomic Krass Viewer / 3DS-MAX Massive DES-File Object
//! Exporter, it is the only one of the four animation-family formats that is *text* rather than
//! binary, and it carries geometry the MSB reader does not: texture coordinates per polygon
//! corner, not per vertex.
//!
//! ```text
//! [Vertex]  { NumOfV = n   V0 = x, y, z   … }
//! [Material]{ NumOfM = m   [M0] { Name, Diffuse, … [Map_Diffuse] { … } } … }
//! [Polygon] { NumOfP = p   [Dimension] { Min_Box, Max_Box, Sphere, Sphereradius }
//!                        [P0] { G, V0, V1, V2, M, P0, P1, P2, [_SED_Texture0] { … } } … }
//! ```
//!
//! # What is established, and by what
//!
//! All 36 corpus files parse, and the re-encode is byte-identical for every one — this reader
//! types nothing it cannot prove and preserves everything else, so `write(parse(file)) == file`
//! holds on the whole population (see the census). Measured over `mesh\*.msh`:
//!
//! | measurement | value |
//! |---|---:|
//! | files | 36 |
//! | `[Section]` headers | **1,357** |
//! | `[Vertex]` / `[Polygon]` / `[Material]` | 36 / 36 / 36 |
//! | `[M<n>]` / `[P<n>]` / `[Map_*]` / `[_SED_Texture<n>]` / `[Dimension]` / `[SortOrder]` | 237 / 472 / 438 / 70 / 25 / 7 |
//! | vertices / polygons / materials declared | 262 / 472 / 237 |
//!
//! The knowledge base records "847 opaque sections typed" for this format. That number is **not**
//! the whole section count: it reproduces exactly as
//! `1,357 − 36 [Vertex] − 36 [Polygon] − 438 [Map_*]`, i.e. the set
//! `{Material, M<n>, P<n>, _SED_Texture<n>, Dimension, SortOrder}`. We expose that reading as
//! [`MshDocument::opaque_sections`] so it stays falsifiable, and the alternative reading
//! (`472 + 70 + 25 + 7 = 574`, the sections no typed field at all touches) as
//! [`MshDocument::untouched_sections`].
//!
//! # What stays opaque
//!
//! `[Map_*]` blocks are typed by [`MshTextureMap`] (the bitmap stem, the mapping type and both
//! `TilingU`/`TilingV` records) — these are the source values the paired `.msb` material block
//! carries at `+0x0E` and `0x5E`+`0x62`. `[_SED_Texture<n>]` blocks carry a `Page` and three UV
//! triplets that the Krass viewer uses for its own page layout; nothing here interprets them.
//! `[Dimension]` is kept as a typed bounds box because its four records read unambiguously, but it
//! is not used by the renderer path. The 100 `Diffuse 0.431373, …` lines in
//! `landscape_island_textures.msh` that carry **no `=`** are a real defect in that file: they are
//! preserved as untyped lines and counted by [`MshDocument::untyped_lines`], never repaired.

use serde::{Deserialize, Serialize};
use sf_core::error::{Error, ErrorKind, R};

use crate::des::{DesBlock, DesDocument, DesItem};
use crate::msb::MAX_VERTICES;

/// The geometry section.
pub const SECTION_VERTEX: &str = "Vertex";
/// The material section.
pub const SECTION_MATERIAL: &str = "Material";
/// The polygon section.
pub const SECTION_POLYGON: &str = "Polygon";
/// The bounds section inside `[Polygon]`.
pub const SECTION_DIMENSION: &str = "Dimension";
/// The declared vertex count.
pub const KEY_NUM_VERTICES: &str = "NumOfV";
/// The declared material count.
pub const KEY_NUM_MATERIALS: &str = "NumOfM";
/// The declared polygon count.
pub const KEY_NUM_POLYGONS: &str = "NumOfP";

/// A parsed `.msh` file.
#[derive(Clone, Debug, PartialEq)]
pub struct MshDocument {
    /// The DES text tree, verbatim. Every accessor here is a typed view over it.
    pub des: DesDocument,
}

impl MshDocument {
    /// Parse a `.msh` image. Failures name the line (via [`DesDocument::parse`]) or the section.
    pub fn parse(bytes: &[u8]) -> R<MshDocument> {
        let des = DesDocument::parse(bytes)?;
        let doc = Self { des };
        if doc.des.root.child(SECTION_VERTEX).is_none() {
            let names: Vec<String> = doc.des.root.children().map(|b| b.name.clone()).collect();
            return Err(Error::new(ErrorKind::Schema)
                .context(format!("msh has no [{SECTION_VERTEX}] section"))
                .context(format!("top-level sections were [{}]", names.join(", "))));
        }
        Ok(doc)
    }

    /// Parse from disk.
    pub fn load(path: &std::path::Path) -> R<MshDocument> {
        let bytes = std::fs::read(path).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("read {}", path.display()))
                .context(e.to_string())
        })?;
        Self::parse(&bytes)
    }

    /// Re-encode the document. Byte-stable — the DES reader preserves every line, including the
    /// `// saved by Phenomic Krass Viewer` headers two of the corpus files carry.
    pub fn write(&self) -> Vec<u8> {
        self.des.write()
    }

    /// The `[Vertex]` block.
    pub fn vertex_block(&self) -> Option<&DesBlock> {
        self.des.root.child(SECTION_VERTEX)
    }

    /// The `[Material]` block.
    pub fn material_block(&self) -> Option<&DesBlock> {
        self.des.root.child(SECTION_MATERIAL)
    }

    /// The `[Polygon]` block.
    pub fn polygon_block(&self) -> Option<&DesBlock> {
        self.des.root.child(SECTION_POLYGON)
    }

    /// `NumOfV`, the declared vertex count.
    pub fn declared_vertex_count(&self) -> Option<u32> {
        self.vertex_block()?.record(KEY_NUM_VERTICES)?.as_u32()
    }

    /// `NumOfM`, the declared material count.
    pub fn declared_material_count(&self) -> Option<u32> {
        self.material_block()?.record(KEY_NUM_MATERIALS)?.as_u32()
    }

    /// `NumOfP`, the declared polygon count.
    pub fn declared_polygon_count(&self) -> Option<u32> {
        self.polygon_block()?.record(KEY_NUM_POLYGONS)?.as_u32()
    }

    /// The vertices, in file order. The Krass exporter writes them as `V<n> = x, y, z` records
    /// inside `[Vertex]`, so a row that does not read as three finite floats is skipped and
    /// reported by [`MshDocument::audit`].
    pub fn vertices(&self) -> Vec<MshVertex> {
        self.vertex_block()
            .map(|b| {
                let mut rows: Vec<(usize, [f32; 3])> = b
                    .indexed_records("V")
                    .filter_map(|(i, r)| Some((i, vec3(r)?)))
                    .collect();
                rows.sort_by_key(|(i, _)| *i);
                rows.into_iter()
                    .map(|(_, position)| MshVertex { position })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The polygons, in file order.
    pub fn polygons(&self) -> Vec<MshPolygon> {
        self.polygon_block()
            .map(|b| b.children().filter_map(MshPolygon::read).collect())
            .unwrap_or_default()
    }

    /// The materials, in file order.
    pub fn materials(&self) -> Vec<MshMaterial> {
        self.material_block()
            .map(|b| b.children().filter_map(MshMaterial::read).collect())
            .unwrap_or_default()
    }

    /// The `[Dimension]` block, when the file carries one.
    pub fn dimension(&self) -> Option<MshBounds> {
        let block = self.polygon_block()?.child(SECTION_DIMENSION)?;
        Some(MshBounds {
            min_box: block.record("Min_Box").and_then(vec3),
            max_box: block.record("Max_Box").and_then(vec3),
            sphere: block.record("Sphere").and_then(vec3),
            sphere_radius: block.record("Sphereradius").and_then(|r| r.as_f32()),
        })
    }

    /// The section census — the numbers the knowledge base records, with their breakdown.
    pub fn sections(&self) -> MshSectionCensus {
        let mut c = MshSectionCensus::default();
        let mut stack: Vec<&DesBlock> = vec![&self.des.root];
        while let Some(block) = stack.pop() {
            for child in block.children() {
                c.total = c.total.saturating_add(1);
                match classify_section(&child.name) {
                    SectionKind::Vertex => c.vertex = c.vertex.saturating_add(1),
                    SectionKind::Material => c.material = c.material.saturating_add(1),
                    SectionKind::IndexedMaterial => {
                        c.indexed_material = c.indexed_material.saturating_add(1)
                    }
                    SectionKind::Polygon => c.polygon = c.polygon.saturating_add(1),
                    SectionKind::IndexedPolygon => {
                        c.indexed_polygon = c.indexed_polygon.saturating_add(1)
                    }
                    SectionKind::Map => c.map = c.map.saturating_add(1),
                    SectionKind::Texture => c.texture = c.texture.saturating_add(1),
                    SectionKind::Dimension => c.dimension = c.dimension.saturating_add(1),
                    SectionKind::SortOrder => c.sort_order = c.sort_order.saturating_add(1),
                    SectionKind::Other => c.other = c.other.saturating_add(1),
                }
                stack.push(child);
            }
        }
        c
    }

    /// The sections this reader types as neither geometry (`[Vertex]`, `[Polygon]`) nor a texture
    /// block (`[Map_*]`). Over the corpus that is **847**, the number the knowledge base records.
    pub fn opaque_sections(&self) -> usize {
        let c = self.sections();
        c.total
            .saturating_sub(c.vertex)
            .saturating_sub(c.polygon)
            .saturating_sub(c.map)
    }

    /// The sections no typed field here reads at all — `[P<n>]`, `[_SED_Texture<n>]`,
    /// `[Dimension]`, `[SortOrder]` and `[M<n>]`. Over the corpus that is 574, the *other* reading
    /// of "opaque"; both are reported so neither can be mistaken for the whole section count.
    pub fn untouched_sections(&self) -> usize {
        let c = self.sections();
        c.indexed_polygon
            .saturating_add(c.texture)
            .saturating_add(c.dimension)
            .saturating_add(c.sort_order)
            .saturating_add(c.indexed_material)
    }

    /// Lines the DES grammar did not type — the 100 `Diffuse x, y, z` lines without an `=` in
    /// `landscape_island_textures.msh` are the corpus's entire population of this.
    pub fn untyped_lines(&self) -> usize {
        let mut n = 0usize;
        let mut stack: Vec<&DesBlock> = vec![&self.des.root];
        while let Some(block) = stack.pop() {
            for item in block.items() {
                match item {
                    DesItem::Untyped(line) => {
                        let s = line.trim();
                        if !s.is_empty() && !s.starts_with("//") {
                            n = n.saturating_add(1);
                        }
                    }
                    DesItem::Block(child) => stack.push(child),
                    DesItem::Record(_) => {}
                }
            }
        }
        n
    }

    /// The hard invariants, as messages. An empty `Vec` means [`MshDocument::validate`] passes.
    pub fn audit(&self) -> MshAudit {
        let mut audit = MshAudit::default();
        let vertices = self.vertices();
        let polygons = self.polygons();
        let materials = self.materials();

        audit.sections = self.sections();
        audit.vertices = vertices.len();
        audit.polygons = polygons.len();
        audit.materials = materials.len();

        if let Some(declared) = self.declared_vertex_count() {
            if declared as usize != vertices.len() {
                audit.claim(format!(
                    "NumOfV declares {declared} vertices but {n} V<n> records read",
                    n = vertices.len()
                ));
            }
        } else {
            audit.claim("no NumOfV record".to_string());
        }
        if let Some(declared) = self.declared_polygon_count() {
            if declared as usize != polygons.len() {
                audit.claim(format!(
                    "NumOfP declares {declared} polygons but {n} [P<n>] sections read",
                    n = polygons.len()
                ));
            }
        } else {
            audit.claim("no NumOfP record".to_string());
        }
        if let Some(declared) = self.declared_material_count() {
            if declared as usize != materials.len() {
                // A claim, never an error: a `.msh` may declare one count and carry another.
                audit.claim(format!(
                    "NumOfM declares {declared} materials but {n} [M<n>] sections read",
                    n = materials.len()
                ));
            }
        }
        if vertices.len() as u64 > u64::from(MAX_VERTICES) {
            audit.note(format!(
                "{} vertices exceeds the {MAX_VERTICES} index cap",
                vertices.len()
            ));
        }

        for (p, polygon) in polygons.iter().enumerate() {
            for &slot in polygon.indices.iter() {
                if slot >= vertices.len() {
                    audit.note(format!(
                        "polygon {p}: vertex index {slot} is past the {n} vertices",
                        n = vertices.len()
                    ));
                }
            }
            if polygon.material >= materials.len() {
                audit.note(format!(
                    "polygon {p}: material {} is past the {n} materials",
                    polygon.material,
                    n = materials.len()
                ));
            }
            for uv in polygon.uvs.iter().flatten() {
                if !uv.is_finite() {
                    audit.note(format!("polygon {p}: a non-finite uv"));
                }
            }
        }
        for v in &vertices {
            if !v.is_finite() {
                audit.note("a non-finite vertex position".to_string());
            }
        }
        audit.untyped_lines = self.untyped_lines();
        audit
    }

    /// The hard invariants.
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let audit = self.audit();
        if audit.errors.is_empty() {
            Ok(())
        } else {
            Err(audit.errors)
        }
    }
}

/// One vertex. A `.msh` carries a position only: the texture coordinates belong to the polygon
/// corners, so there is one set of three per triangle rather than per vertex.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MshVertex {
    /// The `V<n>` record.
    pub position: [f32; 3],
}

impl MshVertex {
    /// Every component finite.
    pub fn is_finite(&self) -> bool {
        self.position.iter().all(|v| v.is_finite())
    }
}

/// One polygon: three vertex indices, one material, and the three corner UVs.
/// `PartialEq` only: the UVs are floats, and `Eq` on floats is a lie the project does not tell
/// (`AGENTS.md`, rule "No panics on input" — no bogus invariants).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MshPolygon {
    /// `V0`, `V1`, `V2`.
    pub indices: [usize; 3],
    /// `M`, the material index.
    pub material: usize,
    /// `G`, the smoothing group the exporter wrote.
    pub group: Option<u32>,
    /// `P0`, `P1`, `P2` — one `(u, v)` pair per corner.
    pub uvs: [[f32; 2]; 3],
}

impl MshPolygon {
    /// Read one `[P<n>]` block. `None` when a corner or the material does not read.
    fn read(block: &DesBlock) -> Option<Self> {
        let indices = [
            block.record("V0")?.as_u32()? as usize,
            block.record("V1")?.as_u32()? as usize,
            block.record("V2")?.as_u32()? as usize,
        ];
        let material = block.record("M")?.as_u32()? as usize;
        let group = block.record("G").and_then(|r| r.as_u32());
        let uvs = [
            uv(block.record("P0")?)?,
            uv(block.record("P1")?)?,
            uv(block.record("P2")?)?,
        ];
        Some(Self {
            indices,
            material,
            group,
            uvs,
        })
    }
}

/// One material and its texture blocks.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MshMaterial {
    /// The `Name` record, quotes removed.
    pub name: Option<String>,
    /// `[Map_Diffuse]` and `[Map_Bump]`, in file order.
    pub maps: Vec<MshTextureMap>,
}

impl MshMaterial {
    fn read(block: &DesBlock) -> Option<Self> {
        // `[Material]` also carries a `[SortOrder] { M0=0 }` block (7 of the 36 files), and the
        // typed material list is the `[M<n>]` blocks alone. Without this filter `[SortOrder]` was
        // counted as material 0, which shifted every polygon's `M` by one on those files and put
        // the material's tiling on a block no polygon used — a measured defect, fixed here and
        // recorded in `evidence/wave-u-11-msh.md`.
        if !is_indexed(&block.name, 'M') {
            return None;
        }
        Some(Self {
            name: block
                .record("Name")
                .and_then(|r| r.as_quoted())
                .map(str::to_string),
            maps: block.children().filter_map(MshTextureMap::read).collect(),
        })
    }
}

/// One `[Map_*]` block.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MshTextureMap {
    /// The block's name, e.g. `Map_Diffuse`.
    pub kind: String,
    /// The `Name` record, quotes removed.
    pub name: Option<String>,
    /// The `Bitmap` record, quotes removed — the texture's stem.
    pub bitmap: Option<String>,
    /// The `MappingType` record, quotes removed.
    pub mapping_type: Option<String>,
    /// The `UserData` record, as written in the text (the engine stores one byte of it at
    /// material-image `+0x54`, RENDER-01-84).
    pub user_data: Option<u32>,
    /// The `Amount` record: the engine reads it as a float, multiplies it by 255 and stores a
    /// byte at material-image `+0x59` (RENDER-01-84).
    pub amount: Option<f32>,
    /// The `TilingU` record — **the same field the `.msb` material block carries at `+0x0E`**, in
    /// the source the `.msb` was exported from.
    ///
    /// The corpus's 438 `[Map_*]` records declare exactly the four values the `.msb` blocks
    /// carry: `1.0` (129), `16.0` (101), `4.0` (201, the `D` detail maps) and `0.0` (7, the
    /// `ui_btn_qs_*_alpha` set). The renderer applies it with the `.msb` route's rule — a positive
    /// finite value is a UV scale, and `0.0` is a recorded unknown that is **not** applied
    /// (`sf_render::Material::uv_scale_from_tiling` states why).
    pub tiling_u: Option<f32>,
    /// The `TilingV` record.
    ///
    /// **Measured**: `1.0` in 431 records and `0.0` in the 7 `ui_btn_qs_*_alpha` records, which
    /// also declare `TilingU = 0`. No record has a `TilingV` that differs from its `TilingU`
    /// *except* the terrain set (`TilingU = 16`/`4`, `TilingV = 1`) — but the `.msb` block has a
    /// single tiling `f32` and no distinguishable V field, so a consumer applying it to both axes
    /// is applying the same rule the `.msb` route applies. The divergence is recorded in
    /// `evidence/wave-u-11-msh.md`, not acted on.
    pub tiling_v: Option<f32>,
}

impl MshTextureMap {
    fn read(block: &DesBlock) -> Option<Self> {
        if !block.name.starts_with("Map_") {
            return None;
        }
        Some(Self {
            kind: block.name.clone(),
            name: block
                .record("Name")
                .and_then(|r| r.as_quoted())
                .map(str::to_string),
            bitmap: block
                .record("Bitmap")
                .and_then(|r| r.as_quoted())
                .map(str::to_string),
            mapping_type: block
                .record("MappingType")
                .and_then(|r| r.as_quoted())
                .map(str::to_string),
            user_data: block.record("UserData").and_then(|r| r.as_u32()),
            amount: block.record("Amount").and_then(|r| r.as_f32()),
            tiling_u: block.record("TilingU").and_then(|r| r.as_f32()),
            tiling_v: block.record("TilingV").and_then(|r| r.as_f32()),
        })
    }
}

/// The `[Dimension]` bounds block.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct MshBounds {
    pub min_box: Option<[f32; 3]>,
    pub max_box: Option<[f32; 3]>,
    pub sphere: Option<[f32; 3]>,
    pub sphere_radius: Option<f32>,
}

/// How one section is counted by [`MshSectionCensus`].
enum SectionKind {
    Vertex,
    Material,
    IndexedMaterial,
    Polygon,
    IndexedPolygon,
    Map,
    Texture,
    Dimension,
    SortOrder,
    Other,
}

fn classify_section(name: &str) -> SectionKind {
    match name {
        SECTION_VERTEX => SectionKind::Vertex,
        SECTION_MATERIAL => SectionKind::Material,
        SECTION_POLYGON => SectionKind::Polygon,
        SECTION_DIMENSION => SectionKind::Dimension,
        "SortOrder" => SectionKind::SortOrder,
        _ if name.starts_with("Map_") => SectionKind::Map,
        _ if is_indexed(name, 'M') => SectionKind::IndexedMaterial,
        _ if is_indexed(name, 'P') => SectionKind::IndexedPolygon,
        _ if name.starts_with("_SED_Texture") => SectionKind::Texture,
        _ => SectionKind::Other,
    }
}

/// `M0`, `M12`, `P107`, `V3`: a letter followed by at least one ASCII digit.
fn is_indexed(name: &str, letter: char) -> bool {
    let Some(rest) = name.strip_prefix(letter) else {
        return false;
    };
    !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit())
}

/// The section census of one file, and of the whole corpus when summed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MshSectionCensus {
    /// Every `[Section]` header in the file. Over the corpus: 1,357.
    pub total: usize,
    /// `[Vertex]`. Corpus: 36.
    pub vertex: usize,
    /// `[Material]`. Corpus: 36.
    pub material: usize,
    /// `[M<n>]`. Corpus: 237.
    pub indexed_material: usize,
    /// `[Polygon]`. Corpus: 36.
    pub polygon: usize,
    /// `[P<n>]`. Corpus: 472.
    pub indexed_polygon: usize,
    /// `[Map_*]`. Corpus: 438.
    pub map: usize,
    /// `[_SED_Texture<n>]`. Corpus: 70.
    pub texture: usize,
    /// `[Dimension]`. Corpus: 25.
    pub dimension: usize,
    /// `[SortOrder]`. Corpus: 7.
    pub sort_order: usize,
    /// Anything unrecognised. Corpus: 0.
    pub other: usize,
}

impl MshSectionCensus {
    /// `total` minus every named kind — a check that nothing fell through.
    pub fn reconciles(&self) -> bool {
        self.total
            == self
                .vertex
                .saturating_add(self.material)
                .saturating_add(self.indexed_material)
                .saturating_add(self.polygon)
                .saturating_add(self.indexed_polygon)
                .saturating_add(self.map)
                .saturating_add(self.texture)
                .saturating_add(self.dimension)
                .saturating_add(self.sort_order)
                .saturating_add(self.other)
    }
}

impl std::ops::Add for MshSectionCensus {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self {
            total: self.total.saturating_add(other.total),
            vertex: self.vertex.saturating_add(other.vertex),
            material: self.material.saturating_add(other.material),
            indexed_material: self.indexed_material.saturating_add(other.indexed_material),
            polygon: self.polygon.saturating_add(other.polygon),
            indexed_polygon: self.indexed_polygon.saturating_add(other.indexed_polygon),
            map: self.map.saturating_add(other.map),
            texture: self.texture.saturating_add(other.texture),
            dimension: self.dimension.saturating_add(other.dimension),
            sort_order: self.sort_order.saturating_add(other.sort_order),
            other: self.other.saturating_add(other.other),
        }
    }
}

/// The measurement surface for one document.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct MshAudit {
    /// The section census.
    pub sections: MshSectionCensus,
    /// Vertices read.
    pub vertices: usize,
    /// Polygons read.
    pub polygons: usize,
    /// Materials read.
    pub materials: usize,
    /// Lines the DES grammar did not type.
    pub untyped_lines: usize,
    /// Where a declared `NumOf*` count disagreed with what was read. These are the exporter's
    /// *claims*, not defects: measured over `mesh\*.msh`, `NumOfV`, `NumOfP` and `NumOfM` all
    /// agree with the typed blocks in **36/36** files. `NumOfM` disagreed in 7 files while the
    /// reader counted `[SortOrder]` as a material; with the material list restricted to
    /// `[M<n>]` the disagreement is gone (evidence/wave-u-11-msh.md), so a count claim is never
    /// an error and today there are none.
    pub count_claims: Vec<String>,
    /// Hard invariant failures; empty means [`MshDocument::validate`] returns `Ok`.
    pub errors: Vec<String>,
}

impl MshAudit {
    fn note(&mut self, msg: String) {
        const CAP: usize = crate::msb::MAX_AUDIT_ERRORS;
        if self.errors.len() < CAP {
            self.errors.push(msg);
        } else if self.errors.len() == CAP {
            self.errors
                .push(format!("… further failures suppressed (cap {CAP})"));
        }
    }

    /// Record a declared-count disagreement: a claim, never an error.
    fn claim(&mut self, msg: String) {
        if self.count_claims.len() < crate::msb::MAX_AUDIT_ERRORS {
            self.count_claims.push(msg);
        }
    }

    /// The audit is clean when no hard invariant failed.
    pub fn is_clean(&self) -> bool {
        self.errors.is_empty()
    }
}

impl std::fmt::Display for MshAudit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "msh audit: {} sections ({} geometry, {} material, {} map), {} vertices, {} polygons, \
             {} materials, {} untyped lines, {} errors",
            self.sections.total,
            self.sections.vertex.saturating_add(self.sections.polygon),
            self.sections
                .material
                .saturating_add(self.sections.indexed_material),
            self.sections.map,
            self.vertices,
            self.polygons,
            self.materials,
            self.untyped_lines,
            self.errors.len()
        )
    }
}

/// Read a `P`-style record as two finite floats.
fn uv(record: &crate::des::DesRecord) -> Option<[f32; 2]> {
    let list = record.as_f32_list()?;
    if list.len() != 2 {
        return None;
    }
    let mut out = [0f32; 2];
    for (dst, src) in out.iter_mut().zip(list) {
        *dst = src;
    }
    Some(out)
}

/// Read a `P`-style record as three finite floats.
fn vec3(record: &crate::des::DesRecord) -> Option<[f32; 3]> {
    let list = record.as_f32_list()?;
    if list.len() != 3 {
        return None;
    }
    let mut out = [0f32; 3];
    for (dst, src) in out.iter_mut().zip(list) {
        *dst = src;
    }
    Some(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// RENDER-01-84: the `[Map_Bump]` stage's `UserData` and `Amount` are typed, not dropped
    /// (the engine stores them at material-image +0x54 and +0x59).
    #[test]
    fn a_bump_map_keeps_its_user_data_and_amount() {
        let text = "[Vertex]\n{\nNumOfV = 0\n}\n[Material]\n{\nNumOfM = 1\n[M0]\n{\nName = \"t\"\n[Map_Bump]\n{\nName = \"b\"\nBitmap = \"bump\"\nUserData = 5\nAmount = 0.5\nTilingU = 4.0\nTilingV = 1.0\n}\n}\n}\n";
        let doc = MshDocument::parse(text.as_bytes()).unwrap();
        let materials = doc.materials();
        let map = materials
            .first()
            .unwrap()
            .maps
            .iter()
            .find(|m| m.kind == "Map_Bump")
            .unwrap();
        assert_eq!(map.user_data, Some(5));
        assert_eq!(map.amount, Some(0.5));
        assert_eq!(map.tiling_u, Some(4.0));
    }
}
