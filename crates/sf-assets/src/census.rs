// SPDX-License-Identifier: GPL-3.0-or-later
//! The asset censuses: the whole-corpus measurements that make `docs/FORMATS.md` load-bearing.
//!
//! This module carries two censuses.
//!
//! **[`census`] / [`MsbCensus`]** — the mesh family (`docs/FORMATS.md` §8). Read semantics: a file
//! is read from disk, parsed by [`MsbDocument::parse`], measured by [`MsbDocument::audit`], and
//! its documented closure recomputed from the parsed document
//! (`6 + Σ(10 + verts·40 + tris·8 + 206) + 24`). A file whose parse or validation fails is
//! counted as a census failure; nothing is silently skipped, and nothing is re-interpreted to
//! make a number better.
//!
//! **[`animation_census`] / [`AnimationCensus`]** — the animation and skeleton family
//! (`docs/FORMATS.md` §9`): `.bob`, `.bor`, `.bsi`, `.msh`, plus the 781 `.bsi` / `.msb` skin
//! pairs. The read semantics are the same shape and are stated per format below; every number each
//! format reports is *its own measured* number, never a copied one, and the deltas against the
//! knowledge base are recorded in `evidence/wave-e-06-report.md`.

use crate::bob::{BobDocument, BorPairing};
use crate::bor::BorDocument;
use crate::bsi::{BsiDocument, SkinPairing};
use crate::figureclip::{count_rigs, count_skeletons, FigureBinder, FigureRigCensus};
use crate::msb::{MeshAudit, MsbDocument};
use crate::msh::{MshAudit, MshDocument};
use crate::sceneclip::{
    diagnose, figure_clip_naming, FigureClipNaming, PoseClasses, SceneClipDiagnosis,
    SkeletonSummary,
};
use serde::Serialize;
use sf_core::error::R;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// One file's census row.
#[derive(Clone, Debug, Serialize)]
pub struct MsbFileCensus {
    pub path: String,
    pub file_bytes: u64,
    /// The closure arithmetic recomputed from the parsed document.
    pub encoded_bytes: u64,
    /// `encoded_bytes == file_bytes`.
    pub closure_ok: bool,
    /// `write(parse(bytes)) == bytes` — the preservation proof, measured per file.
    pub reencode_identical: bool,
    /// `parse(write(parse(bytes))) == parse(bytes)` — the semantic round-trip proof.
    pub reencode_equal: bool,
    pub audit: MeshAudit,
    /// A validation or closure failure on a file that still parsed; `None` when clean.
    pub failure: Option<String>,
}

impl MsbFileCensus {
    pub fn submeshes(&self) -> usize {
        self.audit.submeshes
    }

    pub fn vertices(&self) -> u64 {
        self.audit.vertices
    }

    pub fn triangles(&self) -> u64 {
        self.audit.triangles
    }

    pub fn material_names(&self) -> usize {
        self.audit.material_names
    }

    pub fn ok(&self) -> bool {
        self.failure.is_none()
    }
}

/// Walk, parse and measure one `.msb` file.
pub fn census_file(path: &Path) -> Result<MsbFileCensus, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let doc = MsbDocument::parse(&bytes).map_err(|e| format!("parse {}: {e}", path.display()))?;
    let audit = doc.audit();
    let encoded_bytes = doc.encoded_len() as u64;
    let file_bytes = bytes.len() as u64;
    let closure_ok = encoded_bytes == file_bytes;
    // The preservation proof and the semantic round-trip, measured on this file.
    let reencoded = doc.write();
    let reencode_identical = reencoded == bytes;
    let reencode_equal = match MsbDocument::parse(&reencoded) {
        Ok(again) => again == doc && again.write() == reencoded,
        Err(_) => false,
    };
    let mut failure: Option<String> = None;
    if !closure_ok {
        failure = Some(format!(
            "closure: parsed document re-encodes to {encoded_bytes} bytes but the file is {file_bytes}"
        ));
    }
    if !reencode_identical {
        let msg = "preservation: write(parse(file)) is not byte-identical".to_string();
        failure = Some(match failure {
            Some(f) => format!("{f}; {msg}"),
            None => msg,
        });
    }
    if !reencode_equal {
        let msg = "round-trip: parse(write(parse(file))) differs".to_string();
        failure = Some(match failure {
            Some(f) => format!("{f}; {msg}"),
            None => msg,
        });
    }
    if !audit.errors.is_empty() {
        let head = audit.errors.first().cloned().unwrap_or_default();
        let msg = format!("{} validation errors ({head})", audit.errors.len());
        failure = Some(match failure {
            Some(f) => format!("{f}; {msg}"),
            None => msg,
        });
    }
    Ok(MsbFileCensus {
        path: path.to_string_lossy().into_owned(),
        file_bytes,
        encoded_bytes,
        closure_ok,
        reencode_identical,
        reencode_equal,
        audit,
        failure,
    })
}

/// Walk a `.msb` file, or a directory of them (recursive, depth-bounded).
pub fn census(path: &Path) -> Result<MsbCensus, String> {
    let mut files: Vec<PathBuf> = Vec::new();
    if path.is_file() {
        files.push(path.to_path_buf());
    } else if path.is_dir() {
        collect_msb(path, &mut files, 0);
    } else {
        return Err(format!(
            "{} is neither a file nor a directory",
            path.display()
        ));
    }
    files.sort();
    let mut rows = Vec::with_capacity(files.len());
    let mut failures = Vec::new();
    for f in &files {
        match census_file(f) {
            Ok(mut row) => {
                if let Some(msg) = row.failure.take() {
                    failures.push(format!("{}: {msg}", row.path));
                }
                rows.push(row);
            }
            Err(e) => failures.push(e),
        }
    }
    Ok(MsbCensus {
        root: path.to_string_lossy().into_owned(),
        files: rows,
        failures,
    })
}

fn collect_msb(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 12 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() {
            collect_msb(&path, out, depth.saturating_add(1));
        } else if ft.is_file()
            && path
                .extension()
                .map(|e| e.eq_ignore_ascii_case("msb"))
                .unwrap_or(false)
        {
            out.push(path);
        }
    }
}

/// The aggregate: every row, plus the whole-corpus audit and every failure.
#[derive(Clone, Debug, Serialize)]
pub struct MsbCensus {
    pub root: String,
    pub files: Vec<MsbFileCensus>,
    /// Parse failures, closure mismatches and validation errors, each naming its file.
    pub failures: Vec<String>,
}

impl MsbCensus {
    pub fn files(&self) -> usize {
        self.files.len()
    }

    pub fn failure_count(&self) -> usize {
        self.failures.len()
    }

    pub fn ok(&self) -> bool {
        self.failures.is_empty()
    }

    pub fn submeshes(&self) -> usize {
        self.files.iter().map(MsbFileCensus::submeshes).sum()
    }

    pub fn vertices(&self) -> u64 {
        self.files.iter().map(MsbFileCensus::vertices).sum()
    }

    pub fn triangles(&self) -> u64 {
        self.files.iter().map(MsbFileCensus::triangles).sum()
    }

    pub fn material_names(&self) -> usize {
        self.files.iter().map(MsbFileCensus::material_names).sum()
    }

    /// Every row's audit summed into one aggregate (errors concatenated, in file order).
    pub fn aggregate(&self) -> MeshAudit {
        let mut total = MeshAudit::default();
        for row in &self.files {
            let a = &row.audit;
            total.submeshes += a.submeshes;
            total.vertices += a.vertices;
            total.triangles += a.triangles;
            total.triangles_left_handed += a.triangles_left_handed;
            total.triangles_inverted += a.triangles_inverted;
            total.triangles_undetermined += a.triangles_undetermined;
            total.vertices_outside_bbox += a.vertices_outside_bbox;
            total.material_names += a.material_names;
            total.material_name_misses += a.material_name_misses;
            total.over_limit_submeshes += a.over_limit_submeshes;
            total.errors.extend(a.errors.iter().cloned());
        }
        total
    }

    /// Files whose re-encode was not byte-identical to the original (the preservation proof).
    pub fn preservation_failures(&self) -> usize {
        self.files
            .iter()
            .filter(|r| !r.reencode_identical || !r.reencode_equal)
            .count()
    }

    /// Submeshes over the 16-bit index cap across the whole census — the documented engine
    /// limit, counted rather than inferred.
    pub fn limit_hits(&self) -> usize {
        self.files
            .iter()
            .map(|r| r.audit.over_limit_submeshes)
            .sum()
    }
}

impl std::fmt::Display for MsbCensus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let a = self.aggregate();
        writeln!(
            f,
            "msb census: {} files, {} submeshes, {} vertices, {} triangles, {} material names \
             ({} misses), {} failures",
            self.files.len(),
            a.submeshes,
            a.vertices,
            a.triangles,
            a.material_names,
            a.material_name_misses,
            self.failures.len()
        )?;
        writeln!(
            f,
            "  winding: {} left-handed, {} inverted, {} undetermined; {} vertices outside bbox",
            a.triangles_left_handed,
            a.triangles_inverted,
            a.triangles_undetermined,
            a.vertices_outside_bbox
        )?;
        writeln!(
            f,
            "  preservation: {} files re-encoded byte-identically, {} round-tripped",
            self.files.len() - self.preservation_failures(),
            self.files.len() - self.preservation_failures()
        )?;
        for fail in self.failures.iter().take(20) {
            writeln!(f, "  FAIL {fail}")?;
        }
        if self.failures.len() > 20 {
            writeln!(f, "  … and {} more", self.failures.len() - 20)?;
        }
        Ok(())
    }
}

// ===========================================================================
// The animation and skeleton family (`docs/FORMATS.md` §9)
// ===========================================================================

/// A format the animation census can walk: it parses, re-encodes byte-stably, reports its own
/// closure arithmetic, and states its own hard invariants.
pub trait CensusFormat: PartialEq {
    /// The numbers this format measures, one row per file.
    type Detail: Serialize;

    /// Parse a file image.
    fn parse(bytes: &[u8]) -> R<Self>
    where
        Self: Sized;

    /// Re-encode. Must be byte-stable for a parsed document.
    fn write(&self) -> Vec<u8>;

    /// The closure arithmetic: the byte length [`CensusFormat::write`] produces.
    fn encoded_len(&self) -> usize;

    /// This format's measured numbers for one file.
    fn detail(&self) -> Self::Detail;

    /// The hard invariant failures for one file.
    fn validation_errors(&self) -> Vec<String>;
}

impl CensusFormat for BobDocument {
    type Detail = BobDetail;

    fn parse(bytes: &[u8]) -> R<Self> {
        BobDocument::parse(bytes)
    }

    fn write(&self) -> Vec<u8> {
        BobDocument::write(self)
    }

    fn encoded_len(&self) -> usize {
        BobDocument::encoded_len(self)
    }

    fn detail(&self) -> BobDetail {
        BobDetail {
            tracks: self.track_count(),
            rotation_keys: self.rotation_key_count(),
            position_keys: self.position_key_count(),
            duration: self.duration(),
        }
    }

    fn validation_errors(&self) -> Vec<String> {
        BobDocument::audit(self)
    }
}

impl CensusFormat for BorDocument {
    type Detail = BorDetail;

    fn parse(bytes: &[u8]) -> R<Self> {
        BorDocument::parse(bytes)
    }

    fn write(&self) -> Vec<u8> {
        BorDocument::write(self)
    }

    fn encoded_len(&self) -> usize {
        self.write().len()
    }

    fn detail(&self) -> BorDetail {
        BorDetail {
            records: self.record_count(),
            bones: self.bones().len(),
            bindings: self.vertex_binding_count(),
            roots: self.forest().map(|f| f.root_count()).unwrap_or(0),
            all_times_zero: self
                .bones()
                .iter()
                .all(|b| b.reference.map(|r| r.time == 0.0).unwrap_or(false)),
        }
    }

    fn validation_errors(&self) -> Vec<String> {
        BorDocument::audit(self)
    }
}

impl CensusFormat for BsiDocument {
    type Detail = BsiDetail;

    fn parse(bytes: &[u8]) -> R<Self> {
        BsiDocument::parse(bytes)
    }

    fn write(&self) -> Vec<u8> {
        BsiDocument::write(self)
    }

    fn encoded_len(&self) -> usize {
        BsiDocument::encoded_len(self)
    }

    fn detail(&self) -> BsiDetail {
        let lengths = self.map_lengths();
        BsiDetail {
            submeshes: self.submesh_count(),
            first_palette_len: self.first_palette.len(),
            map_entries: self.total_map_entries(),
            max_map_len: lengths.iter().copied().max().unwrap_or(0),
        }
    }

    fn validation_errors(&self) -> Vec<String> {
        BsiDocument::audit(self)
    }
}

impl CensusFormat for MshDocument {
    type Detail = MshDetail;

    fn parse(bytes: &[u8]) -> R<Self> {
        MshDocument::parse(bytes)
    }

    fn write(&self) -> Vec<u8> {
        MshDocument::write(self)
    }

    fn encoded_len(&self) -> usize {
        self.write().len()
    }

    fn detail(&self) -> MshDetail {
        MshDetail {
            audit: self.audit(),
            opaque_sections: self.opaque_sections(),
            untouched_sections: self.untouched_sections(),
        }
    }

    fn validation_errors(&self) -> Vec<String> {
        self.audit().errors
    }
}

// ---------------------------------------------------------------------------
// The per-format measured numbers
// ---------------------------------------------------------------------------

/// `.bob`: tracks, keys, and the clip length.
#[derive(Clone, Debug, Serialize)]
pub struct BobDetail {
    pub tracks: usize,
    /// Rotation (four-float) keys.
    pub rotation_keys: usize,
    /// Position (three-float) keys.
    pub position_keys: usize,
    /// Seconds.
    pub duration: f32,
}

/// `.bor`: records, bones and vertex bindings.
#[derive(Clone, Debug, Serialize)]
pub struct BorDetail {
    /// `[SV<n>]` reference-pose records.
    pub records: usize,
    /// `[B<n>]` sections, and `NOB`.
    pub bones: usize,
    /// `[V<n>]` vertex bindings.
    pub bindings: usize,
    /// Trees in the skeleton: 1 for a figure, 2+ for a building or a composite.
    pub roots: usize,
    /// Every record's `T` is `0.000000`.
    pub all_times_zero: bool,
}

/// `.bsi`: submeshes and palette map entries.
#[derive(Clone, Debug, Serialize)]
pub struct BsiDetail {
    pub submeshes: usize,
    /// The header-counted first palette's length.
    pub first_palette_len: usize,
    /// Map entries across every palette.
    pub map_entries: usize,
    /// The longest palette in this file.
    pub max_map_len: usize,
}

/// `.msh`: the section census and the geometry it recovered.
#[derive(Clone, Debug, Serialize)]
pub struct MshDetail {
    pub audit: MshAudit,
    /// Sections typed as neither `[Vertex]`/`[Polygon]` nor `[Map_*]`: the corpus total is 847.
    pub opaque_sections: usize,
    /// Sections no typed field here reads at all: the corpus total is 574.
    pub untouched_sections: usize,
}

/// One family file's row: the preservation proof, the closure, and the format's own numbers.
#[derive(Clone, Debug, Serialize)]
pub struct AnimFileCensus<T> {
    pub path: String,
    pub file_bytes: u64,
    /// `write(parse(file)) == file` — the preservation proof, measured per file.
    pub reencode_identical: bool,
    /// `parse(write(parse(file))) == parse(file)` — the semantic round-trip proof.
    pub reencode_equal: bool,
    /// The documented size arithmetic recomputed from the parsed document.
    pub closure_ok: bool,
    /// This format's measured numbers.
    pub detail: T,
    /// A parse, closure, preservation or validation failure; `None` when clean.
    pub failure: Option<String>,
}

impl<T> AnimFileCensus<T> {
    /// The row is clean when nothing failed.
    pub fn ok(&self) -> bool {
        self.failure.is_none()
    }
}

/// One format's whole-corpus measurement.
#[derive(Clone, Debug, Serialize)]
pub struct FormatCensus<T> {
    /// The root the walk started from, as given.
    pub root: String,
    pub files: Vec<AnimFileCensus<T>>,
    /// Parse failures, closure mismatches and validation errors, each naming its file.
    pub failures: Vec<String>,
}

impl<T> FormatCensus<T> {
    /// The number of files walked.
    pub fn files(&self) -> usize {
        self.files.len()
    }

    /// The number of failures.
    pub fn failure_count(&self) -> usize {
        self.failures.len()
    }

    /// No failure anywhere.
    pub fn ok(&self) -> bool {
        self.failures.is_empty()
    }

    /// Files whose re-encode was not byte-identical, or whose round-trip differed.
    pub fn preservation_failures(&self) -> usize {
        self.files
            .iter()
            .filter(|f| !f.reencode_identical || !f.reencode_equal || !f.closure_ok)
            .count()
    }

    /// Every row's detail.
    pub fn details(&self) -> impl Iterator<Item = &T> {
        self.files.iter().map(|f| &f.detail)
    }
}

/// The whole animation-family census over one corpus root.
///
/// Read semantics: `%SPELLFORCE_CORPUS%` is walked for `.bob` / `.bor` / `.bsi` / `.msh`
/// (case-insensitive extension, recursive, depth-bounded at 12), each file is read, parsed,
/// re-encoded and re-parsed, and its closure arithmetic recomputed from the parsed document.
/// The `.bsi` sidecars are additionally paired with their same-stem `skinning\*.msb` by
/// [`SkinPairing`]. Every number below is measured here, not imported.
#[derive(Clone, Debug, Serialize)]
pub struct AnimationCensus {
    /// The corpus root the walk started from, as given.
    pub root: String,
    /// `.bob` (`animation\*.bob`).
    pub bob: FormatCensus<BobDetail>,
    /// `.bor` (`animation\*.bor`).
    pub bor: FormatCensus<BorDetail>,
    /// `.bsi` (`skinning\*.bsi`).
    pub bsi: FormatCensus<BsiDetail>,
    /// `.msh` (`mesh\*.msh`).
    pub msh: FormatCensus<MshDetail>,
    /// The 781 `.bsi` / `.msb` pairs, measured.
    pub skin_pairing: SkinPairing,
    /// Every failure across every format, in walk order.
    pub failures: Vec<String>,
}

/// The headline numbers of an [`AnimationCensus`], each with its own population.
#[derive(Clone, Debug, Default, Serialize)]
pub struct AnimationTotals {
    pub bob_files: usize,
    pub bob_tracks: usize,
    pub bob_rotation_keys: usize,
    pub bob_position_keys: usize,
    /// Seconds: the longest clip in the population.
    pub bob_duration_max: f32,
    pub bor_files: usize,
    pub bor_records: usize,
    pub bor_bones: usize,
    pub bor_bindings: usize,
    pub bsi_files: usize,
    pub bsi_submeshes: usize,
    pub bsi_map_entries: usize,
    pub bsi_max_map_len: usize,
    pub msh_files: usize,
    pub msh_sections: usize,
    pub msh_opaque_sections: usize,
    pub msh_vertices: usize,
    pub msh_polygons: usize,
    pub msh_materials: usize,
    pub msh_untyped_lines: usize,
    pub skin_pairs: usize,
    pub skin_submeshes: usize,
    pub skin_vertices: usize,
    pub skin_influences: usize,
    pub skin_map_entries: usize,
}

impl AnimationCensus {
    /// The headline numbers, each with its population.
    pub fn totals(&self) -> AnimationTotals {
        let mut t = AnimationTotals {
            bob_files: self.bob.files(),
            ..AnimationTotals::default()
        };
        for d in self.bob.details() {
            t.bob_tracks = t.bob_tracks.saturating_add(d.tracks);
            t.bob_rotation_keys = t.bob_rotation_keys.saturating_add(d.rotation_keys);
            t.bob_position_keys = t.bob_position_keys.saturating_add(d.position_keys);
            if d.duration > t.bob_duration_max {
                t.bob_duration_max = d.duration;
            }
        }
        t.bor_files = self.bor.files();
        for d in self.bor.details() {
            t.bor_records = t.bor_records.saturating_add(d.records);
            t.bor_bones = t.bor_bones.saturating_add(d.bones);
            t.bor_bindings = t.bor_bindings.saturating_add(d.bindings);
        }
        t.bsi_files = self.bsi.files();
        for d in self.bsi.details() {
            t.bsi_submeshes = t.bsi_submeshes.saturating_add(d.submeshes);
            t.bsi_map_entries = t.bsi_map_entries.saturating_add(d.map_entries);
            t.bsi_max_map_len = t.bsi_max_map_len.max(d.max_map_len);
        }
        t.msh_files = self.msh.files();
        for d in self.msh.details() {
            t.msh_sections = t.msh_sections.saturating_add(d.audit.sections.total);
            t.msh_opaque_sections = t.msh_opaque_sections.saturating_add(d.opaque_sections);
            t.msh_vertices = t.msh_vertices.saturating_add(d.audit.vertices);
            t.msh_polygons = t.msh_polygons.saturating_add(d.audit.polygons);
            t.msh_materials = t.msh_materials.saturating_add(d.audit.materials);
            t.msh_untyped_lines = t.msh_untyped_lines.saturating_add(d.audit.untyped_lines);
        }
        t.skin_pairs = self.skin_pairing.paired();
        t.skin_submeshes = self.skin_pairing.submeshes();
        t.skin_vertices = self.skin_pairing.vertices();
        t.skin_influences = self.skin_pairing.influences();
        t.skin_map_entries = self.skin_pairing.map_entries();
        t
    }

    /// Every failure across every format.
    pub fn all_failures(&self) -> Vec<String> {
        let mut out = Vec::new();
        out.extend(self.bob.failures.iter().cloned());
        out.extend(self.bor.failures.iter().cloned());
        out.extend(self.bsi.failures.iter().cloned());
        out.extend(self.msh.failures.iter().cloned());
        out.extend(self.skin_pairing.failures());
        out
    }

    /// The census is clean when nothing failed anywhere.
    pub fn ok(&self) -> bool {
        self.bob.ok() && self.bor.ok() && self.bsi.ok() && self.msh.ok() && self.skin_pairing.ok()
    }
}

/// Walk one format under `root`. `root` may be a directory or a single file; anything else is an
/// error, so a mistyped corpus root is loud rather than silently empty.
pub fn census_format<F: CensusFormat>(root: &Path) -> Result<FormatCensus<F::Detail>, String> {
    let root_display = root.to_string_lossy().into_owned();
    let mut files: Vec<PathBuf> = Vec::new();
    if root.is_file() {
        files.push(root.to_path_buf());
    } else if root.is_dir() {
        collect_extension(root, "", &mut files, 0);
    } else {
        return Err(format!(
            "{} is neither a file nor a directory",
            root.display()
        ));
    }
    files.sort();
    let mut rows = Vec::with_capacity(files.len());
    let mut failures = Vec::new();
    for path in &files {
        match census_one::<F>(path) {
            Ok(mut row) => {
                if let Some(msg) = row.failure.take() {
                    failures.push(format!("{}: {msg}", row.path));
                }
                rows.push(row);
            }
            Err(e) => failures.push(e),
        }
    }
    Ok(FormatCensus {
        root: root_display,
        files: rows,
        failures,
    })
}

/// Measure one file: parse, re-encode, re-parse, closure, validation.
fn census_one<F: CensusFormat>(path: &Path) -> Result<AnimFileCensus<F::Detail>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let doc = F::parse(&bytes).map_err(|e| format!("parse {}: {e}", path.display()))?;
    let written = doc.write();
    let again = F::parse(&written).map_err(|e| format!("reparse {}: {e}", path.display()))?;
    let file_bytes = bytes.len() as u64;
    let closure_ok = doc.encoded_len() == bytes.len();
    let reencode_identical = written == bytes;
    let reencode_equal = again == doc && again.write() == written;

    let mut failure: Option<String> = None;
    if !closure_ok {
        failure = Some(format!(
            "closure: the parsed document re-encodes to {} bytes but the file is {file_bytes}",
            doc.encoded_len()
        ));
    }
    if !reencode_identical {
        let msg = "preservation: write(parse(file)) is not byte-identical".to_string();
        failure = Some(match failure {
            Some(f) => format!("{f}; {msg}"),
            None => msg,
        });
    }
    if !reencode_equal {
        let msg = "round-trip: parse(write(parse(file))) differs".to_string();
        failure = Some(match failure {
            Some(f) => format!("{f}; {msg}"),
            None => msg,
        });
    }
    let errors = doc.validation_errors();
    if !errors.is_empty() {
        let head = errors.first().cloned().unwrap_or_default();
        let msg = format!("{} validation errors ({head})", errors.len());
        failure = Some(match failure {
            Some(f) => format!("{f}; {msg}"),
            None => msg,
        });
    }
    Ok(AnimFileCensus {
        path: path.to_string_lossy().into_owned(),
        file_bytes,
        reencode_identical,
        reencode_equal,
        closure_ok,
        detail: doc.detail(),
        failure,
    })
}

/// The whole animation-family census over one corpus root.
pub fn animation_census(root: &Path) -> AnimationCensus {
    let animation = root.join("animation");
    let skinning = root.join("skinning");
    let mesh = root.join("mesh");
    let bob =
        census_format::<BobDocument>(&animation).unwrap_or_else(|e| empty_format(&animation, e));
    let bor =
        census_format::<BorDocument>(&animation).unwrap_or_else(|e| empty_format(&animation, e));
    let bsi =
        census_format::<BsiDocument>(&skinning).unwrap_or_else(|e| empty_format(&skinning, e));
    let msh = census_format::<MshDocument>(&mesh).unwrap_or_else(|e| empty_format(&mesh, e));
    let skin_pairing = SkinPairing::walk(&skinning);
    let failures: Vec<String> = bob
        .failures
        .iter()
        .chain(bor.failures.iter())
        .chain(bsi.failures.iter())
        .chain(msh.failures.iter())
        .cloned()
        .collect();
    AnimationCensus {
        root: root.to_string_lossy().into_owned(),
        bob,
        bor,
        bsi,
        msh,
        skin_pairing,
        failures,
    }
}

// ---------------------------------------------------------------------------
// The rig file and the mesh's bone palette
// ---------------------------------------------------------------------------

/// A rig file and the mesh's local bone palette that share a stem.
///
/// The two files are independent statements of one skinning: the rig file binds vertices to
/// the bones it names, and the palette names the bone ids the mesh's influences point at.
/// The measurement is the claim that the palette's ids are the **rig's own bone indices** —
/// so the mesh's bone order is the rig file's bone order, and a mesh and its rig can be
/// talked about in one vocabulary.
#[derive(Clone, Debug, Serialize)]
pub struct BonePalettePair {
    /// The stem the two files share.
    pub stem: String,
    /// The rig file's bone count.
    pub bones: usize,
    /// The bone ids the palette names, sorted.
    pub palette_ids: Vec<u32>,
    /// The bones the rig file binds vertices to — the bones the mesh actually skins.
    pub skinned_bones: Vec<usize>,
    /// How many of the palette's ids are outside the rig's bone list.
    pub ids_outside: usize,
    /// Every palette id is an index of the rig's own bone list.
    pub ids_are_rig_bones: bool,
}

impl BonePalettePair {
    /// How many of the rig's bones the mesh skins.
    pub fn skinned(&self) -> usize {
        self.skinned_bones.len()
    }

    /// The rig bones the palette names but the mesh does not skin.
    pub fn palette_only(&self) -> Vec<u32> {
        let skinned: Vec<u32> = self
            .skinned_bones
            .iter()
            .filter_map(|index| u32::try_from(*index).ok())
            .collect();
        self.palette_ids
            .iter()
            .filter(|id| !skinned.contains(id))
            .copied()
            .collect()
    }
}

/// Are the palette's bone ids the **rig's own** bone indices?
///
/// The claim the corpus supports: over the 781 paired `.bor` / `.bsi` files, every id a
/// palette names is an index of the rig file's own bone list — and 776 of the 781 palettes
/// are a *sparse* subset of it, so the claim is not the trivial one that a palette numbers
/// its bones from zero.
///
/// An empty palette does not pass: a palette that names nothing says nothing, and a check
/// that cannot fail is not a check.
pub fn ids_are_rig_bones(ids: &[u32], bones: usize) -> bool {
    !ids.is_empty()
        && ids
            .iter()
            .all(|id| usize::try_from(*id).map(|id| id < bones).unwrap_or(false))
}

/// Pair every `.bor` with the same-stem `.bsi` and measure the palette against the rig's
/// own bone list.
///
/// The pairing is by **stem** — the only identity either file has. A `.bsi` with no
/// same-stem `.bor`, or the reverse, is not paired and is not counted.
pub fn bone_palette_census(root: &Path) -> Vec<BonePalettePair> {
    let animation = root.join("animation");
    let skinning = root.join("skinning");
    let mut rigs: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut rig_paths = Vec::new();
    collect_extension(&animation, "bor", &mut rig_paths, 0);
    for path in &rig_paths {
        if let Some(stem) = path.file_stem() {
            let key = stem.to_string_lossy().to_lowercase();
            rigs.entry(key).or_insert_with(|| path.clone());
        }
    }
    let mut sidecars = Vec::new();
    collect_extension(&skinning, "bsi", &mut sidecars, 0);

    let mut pairs = Vec::new();
    for path in &sidecars {
        let Some(stem) = path.file_stem() else {
            continue;
        };
        let key = stem.to_string_lossy().to_lowercase();
        let Some(rig_path) = rigs.get(&key) else {
            continue;
        };
        let (Ok(document), Ok(sidecar)) = (BorDocument::load(rig_path), BsiDocument::load(path))
        else {
            continue;
        };
        let bones = document.bones();
        let skinned_bones: Vec<usize> = bones
            .iter()
            .enumerate()
            .filter(|(_, bone)| bone.binding_count() > 0)
            .map(|(index, _)| index)
            .collect();
        let palette_ids = sidecar.bone_ids();
        let ids_outside = palette_ids
            .iter()
            .filter(|id| {
                usize::try_from(**id)
                    .map(|i| i >= bones.len())
                    .unwrap_or(true)
            })
            .count();
        let ids_are_rig_bones = ids_are_rig_bones(&palette_ids, bones.len());
        pairs.push(BonePalettePair {
            stem: key,
            bones: bones.len(),
            palette_ids,
            skinned_bones,
            ids_outside,
            ids_are_rig_bones,
        });
    }
    pairs.sort_by(|a, b| a.stem.cmp(&b.stem));
    pairs
}

// ---------------------------------------------------------------------------
// The model loader's coverage: every skeleton, every same-stem animation
// ---------------------------------------------------------------------------

/// One same-stem `.bob`/`.bor` pair as the model loader sees it.
#[derive(Clone, Debug, Serialize)]
pub struct ModelBindingRow {
    /// The file stem the clip and the skeleton share.
    pub stem: String,
    /// The clip's track count.
    pub tracks: usize,
    /// The skeleton's bone count.
    pub bones: usize,
    /// The skeleton's root count. Two or more roots is a forest, not a failure.
    pub roots: usize,
    /// `None` when track `i` animates bone `i`; the refusal's reason otherwise.
    pub refusal: Option<String>,
    /// The measured scene composition, for a refused clip: which sibling skeleton it spans and
    /// whether the arithmetic closes. `None` for a bound pair.
    pub scene_clip: Option<SceneClipRow>,
}

impl ModelBindingRow {
    /// Whether the ordinal binding holds for this pair.
    pub fn is_bound(&self) -> bool {
        self.refusal.is_none()
    }
}

/// The measured scene composition of a refused clip.
///
/// A refused clip is not an error in the loader's accounting: it is a *scene clip*, the
/// animation of a building together with the machines standing in it. This row says which
/// sibling skeleton the clip spans, whether the arithmetic
/// `bones(base) + bones(sibling) - attachment merges` closes on the clip's track count, and
/// how the two models' tracks interleave — which is why there is no split point to recover.
#[derive(Clone, Debug, Serialize)]
pub struct SceneClipRow {
    /// The clip's stem.
    pub clip: String,
    /// The clip's track count.
    pub tracks: usize,
    /// The sibling skeletons whose arithmetic closes on the clip's track count. More than one
    /// means the siblings are pose-identical twins and the clip alone cannot say which it is.
    pub closing: Vec<SceneClipDiagnosis>,
    /// How many skeletons the arithmetic was tried against.
    pub candidates_considered: usize,
}

impl SceneClipRow {
    /// The sibling skeletons the arithmetic selects.
    pub fn siblings(&self) -> Vec<&str> {
        self.closing
            .iter()
            .flat_map(|d| d.members.get(1).map(|m| m.skeleton.as_str()))
            .collect()
    }

    /// Does the arithmetic close for at least one sibling?
    pub fn arithmetic_closes(&self) -> bool {
        !self.closing.is_empty()
    }

    /// The candidates the clip actually reproduces: the ones whose bones its tracks reproduce
    /// most.
    ///
    /// The arithmetic alone does not choose — over the corpus, several skeletons close it for
    /// every scene clip — but the clip reproduces the scene's other model in full (or in all
    /// but the one bone whose first key is an animated pose), while a skeleton that is not in
    /// the scene contributes one bone at most. More than one survivor means the survivors are
    /// pose-identical twins and the clip alone cannot say which of them it is.
    pub fn reproduced_siblings(&self) -> Vec<&SceneClipDiagnosis> {
        let best = self
            .closing
            .iter()
            .map(|d| d.member(1).map(|m| m.bones_reproduced).unwrap_or_default())
            .max()
            .unwrap_or(0);
        self.closing
            .iter()
            .filter(|d| d.member(1).map(|m| m.bones_reproduced).unwrap_or_default() == best)
            .collect()
    }

    /// The sibling the clip reproduces most of — the scene's other model.
    pub fn reproduced_sibling(&self) -> Option<&SceneClipDiagnosis> {
        self.reproduced_siblings().into_iter().next()
    }
}

/// How the `.bob` files with no same-stem `.bor` are named.
///
/// A figure names its clip through its own data, not through the file stem: the clip's stem is
/// the figure's stem plus the action. The census measures how far that naming reaches.
#[derive(Clone, Debug, Default, Serialize)]
pub struct FigureClipCensus {
    /// The clips with no same-stem skeleton.
    pub clips: usize,
    /// Exactly one skeleton stem is a prefix of the clip's stem and its bone count is the
    /// clip's track count: the figure names its clip, and the skeleton is found.
    pub named_by_figure_stem: usize,
    /// More than one such stem: the bone counts cannot choose between them.
    pub ambiguous: usize,
    /// A prefix stem exists, but no bone count matches the clip's track count.
    pub count_mismatch: usize,
    /// No prefix stem at all: the figure's skeleton is not in the corpus.
    pub no_skeleton: usize,
}

/// The model loader's asset-side coverage over one corpus root.
///
/// Read semantics: the corpus's `animation` directory is walked recursively (case-insensitive
/// extension, depth-bounded at 12). Every `.bor` is loaded and its forest validated — the loader
/// has no single-root special case, so a multi-root skeleton is loaded the same way as a figure.
/// Every `.bob` that shares a directory and stem with a `.bor` is then bound by
/// [`BorPairing::binding`]; a clip with no same-stem skeleton is counted, not guessed, because a
/// figure names its clip through its own data rather than through the file stem.
#[derive(Clone, Debug, Serialize)]
pub struct ModelCensus {
    /// The corpus root the walk started from, as given.
    pub root: String,
    /// `.bor` files loaded and forest-validated.
    pub skeletons_loaded: usize,
    /// Every parse or forest failure, each naming its file and its bones.
    pub skeleton_failures: Vec<String>,
    /// Parent links across the loaded skeletons.
    pub roots: usize,
    /// Skeletons with two or more roots.
    pub multi_root_skeletons: usize,
    /// `(root count, skeletons)`, ascending by root count.
    pub root_histogram: Vec<(usize, usize)>,
    /// `.bob` files in the same walk.
    pub animations: usize,
    /// `.bob` files with a same-stem `.bor` beside them — the binding population.
    pub animations_with_skeleton: usize,
    /// `.bob` files with no same-stem `.bor`. Their skeleton is named by figure data, not by
    /// the stem, so this loader neither binds nor refuses them: the count is the honest statement.
    pub animations_without_skeleton: usize,
    /// A `.bob` or `.bor` that failed to load for a pair; empty when every pair was readable.
    pub binding_failures: Vec<String>,
    /// One row per same-stem pair.
    pub bindings: Vec<ModelBindingRow>,
    /// How the clips with no same-stem skeleton are named.
    pub figure_clips: FigureClipCensus,
    /// How the clips with no same-stem skeleton bind to the **figure** they name: the figure's
    /// rig is shipped under the mesh variant's name, so the name relation runs the other way
    /// from the figure-clips rule above.
    pub figure_rigs: FigureRigCensus,
}

impl ModelCensus {
    /// Pairs whose track list binds ordinally to the skeleton.
    pub fn bound(&self) -> usize {
        self.bindings.iter().filter(|b| b.is_bound()).count()
    }

    /// Pairs refused by name; every one carries its measured reason in
    /// [`ModelBindingRow::refusal`].
    pub fn refused(&self) -> usize {
        self.bindings.len().saturating_sub(self.bound())
    }

    /// Every skeleton loaded and every pair either bound or refused: nothing failed to load.
    pub fn ok(&self) -> bool {
        self.skeleton_failures.is_empty() && self.binding_failures.is_empty()
    }
}

/// Every shipped skeleton under `root` (`%SPELLFORCE_CORPUS%\animation`), summarised.
///
/// The summary carries the bone names and the reference poses, so a caller can ask which
/// files carry the same **skeleton** and which carry the same **mesh** without parsing the
/// corpus again.
pub fn skeleton_summaries(root: &Path) -> Vec<SkeletonSummary> {
    let animation = root.join("animation");
    let mut paths = Vec::new();
    collect_extension(&animation, "bor", &mut paths, 0);
    paths.sort();
    let mut summaries: BTreeMap<String, SkeletonSummary> = BTreeMap::new();
    for path in &paths {
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let Ok(document) = BorDocument::load(path) else {
            continue;
        };
        if document.forest().is_err() {
            continue;
        }
        // Two skeletons may share a stem in different directories; the first wins and the
        // second is not a second model of the same scene.
        summaries
            .entry(stem.clone())
            .or_insert_with(|| SkeletonSummary::of(&stem, &document));
    }
    summaries.into_values().collect()
}

/// Load every skeleton and attempt every same-stem animation binding under `root`
/// (`%SPELLFORCE_CORPUS%`).
pub fn model_census(root: &Path) -> ModelCensus {
    let animation = root.join("animation");
    let mut skeletons = Vec::new();
    collect_extension(&animation, "bor", &mut skeletons, 0);
    skeletons.sort();
    let mut animations = Vec::new();
    collect_extension(&animation, "bob", &mut animations, 0);
    animations.sort();

    let mut skeleton_failures = Vec::new();
    let mut skeleton_paths: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut summaries: BTreeMap<String, SkeletonSummary> = BTreeMap::new();
    let mut binding_failures = Vec::new();
    let mut skeletons_loaded = 0usize;
    let mut roots = 0usize;
    let mut multi_root_skeletons = 0usize;
    let mut histogram: BTreeMap<usize, usize> = BTreeMap::new();
    for path in &skeletons {
        let key = pairing_key(path);
        skeleton_paths.insert(key, path.clone());
        match BorDocument::load(path) {
            Ok(document) => match document.forest() {
                Ok(forest) => {
                    skeletons_loaded = skeletons_loaded.saturating_add(1);
                    roots = roots.saturating_add(forest.root_count());
                    if forest.root_count() > 1 {
                        multi_root_skeletons = multi_root_skeletons.saturating_add(1);
                    }
                    *histogram.entry(forest.root_count()).or_insert(0) += 1;
                    let stem = path
                        .file_stem()
                        .map(|s| s.to_string_lossy().to_lowercase())
                        .unwrap_or_default();
                    // Two skeletons may share a stem in different directories; the first wins
                    // and the second is not a second model of the same scene.
                    summaries
                        .entry(stem.clone())
                        .or_insert_with(|| SkeletonSummary::of(&stem, &document));
                }
                Err(errors) => skeleton_failures.push(format!(
                    "{}: the forest does not close: {}",
                    path.display(),
                    errors.join("; ")
                )),
            },
            Err(error) => skeleton_failures.push(format!("{}: {error}", path.display())),
        }
    }

    // Every clip's track count. The `.bob` header declares the count, and the header is the
    // same number a full parse gives; the tracks themselves are the `animation_census`'s
    // business, and this census does not need them. A file whose header is not a `.bob`
    // header is parsed in full, so the failure says why.
    let mut clip_tracks: BTreeMap<String, usize> = BTreeMap::new();
    for path in &animations {
        let key = pairing_key(path);
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) => {
                binding_failures.push(format!("{}: read: {error}", path.display()));
                continue;
            }
        };
        match BobDocument::declared_track_count(&bytes) {
            Some(count) => {
                clip_tracks.insert(key, count);
            }
            None => match BobDocument::parse(&bytes) {
                Ok(document) => {
                    clip_tracks.insert(key, document.track_count());
                }
                Err(error) => binding_failures.push(format!("{}: {error}", path.display())),
            },
        }
    }

    let mut bindings = Vec::new();
    let mut animations_with_skeleton = 0usize;
    for path in &animations {
        let key = pairing_key(path);
        let Some(skeleton) = skeleton_paths.get(&key) else {
            continue;
        };
        animations_with_skeleton = animations_with_skeleton.saturating_add(1);
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let bob = match BobDocument::load(path) {
            Ok(document) => document,
            Err(error) => {
                binding_failures.push(format!("{}: {error}", path.display()));
                continue;
            }
        };
        let bor = match BorDocument::load(skeleton) {
            Ok(document) => document,
            Err(error) => {
                binding_failures.push(format!("{}: {error}", skeleton.display()));
                continue;
            }
        };
        let roots = bor.forest().map(|f| f.root_count()).unwrap_or(0);
        let pairing = BorPairing::new(stem.clone(), bob.clone(), bor);
        let binding = pairing.binding();
        // A refused clip is measured against every shipped skeleton: which one, if any, closes
        // the scene-clip arithmetic on this clip's track count and is reproduced by it.
        let scene_clip = if binding.is_bound() {
            None
        } else {
            Some(scene_clip_row(&stem, &pairing.bob, &summaries))
        };
        let mut refusal = binding.refusal_reason();
        if let Some(row) = &scene_clip {
            if let Some(diagnosis) = row.reproduced_sibling() {
                let note = format!(
                    "; {}; the models' tracks interleave, so there is no split point to recover",
                    diagnosis.summary()
                );
                refusal = Some(match refusal {
                    Some(text) => format!("{text}{note}"),
                    None => note.trim_start_matches("; ").to_string(),
                });
            }
        }
        bindings.push(ModelBindingRow {
            stem,
            tracks: pairing.track_count,
            bones: pairing.bone_count,
            roots,
            refusal,
            scene_clip,
        });
    }

    // The clips with no same-stem skeleton: how does the figure name them?
    let skeleton_index: Vec<(String, usize)> = summaries
        .iter()
        .map(|(stem, summary)| (stem.clone(), summary.bones))
        .collect();
    let mut figure_clips = FigureClipCensus::default();
    let mut namings: BTreeMap<String, FigureClipNaming> = BTreeMap::new();
    for path in &animations {
        let key = pairing_key(path);
        if skeleton_paths.contains_key(&key) {
            continue;
        }
        let Some(tracks) = clip_tracks.get(&key).copied() else {
            continue;
        };
        figure_clips.clips = figure_clips.clips.saturating_add(1);
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let naming = figure_clip_naming(&stem, tracks, &skeleton_index);
        match &naming {
            FigureClipNaming::Named { .. } => {
                figure_clips.named_by_figure_stem =
                    figure_clips.named_by_figure_stem.saturating_add(1);
            }
            FigureClipNaming::Ambiguous { .. } => {
                figure_clips.ambiguous = figure_clips.ambiguous.saturating_add(1);
            }
            FigureClipNaming::CountMismatch { .. } => {
                figure_clips.count_mismatch = figure_clips.count_mismatch.saturating_add(1);
            }
            FigureClipNaming::NoSkeleton => {
                figure_clips.no_skeleton = figure_clips.no_skeleton.saturating_add(1);
            }
        }
        namings.insert(stem.clone(), naming);
    }

    // The figure's rig is shipped under the **mesh variant's** name, so the name relation runs
    // the other way from the figure-clip rule above: the clip names a *figure*, and the
    // figure's rig files are the shipped skeletons whose stem starts with the figure's stem.
    // Every clip with no same-stem skeleton is measured against every shipped rig.
    let skeleton_summaries: Vec<SkeletonSummary> = summaries.values().cloned().collect();
    let binder = FigureBinder::new(&skeleton_summaries);
    let mut figure_rigs = FigureRigCensus::default();
    for path in &animations {
        let key = pairing_key(path);
        if skeleton_paths.contains_key(&key) {
            continue;
        }
        let Some(tracks) = clip_tracks.get(&key).copied() else {
            continue;
        };
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let bob = match BobDocument::load(path) {
            Ok(document) => document,
            Err(error) => {
                binding_failures.push(format!("{}: {error}", path.display()));
                continue;
            }
        };
        if bob.track_count() != tracks {
            binding_failures.push(format!(
                "{}: the header declares {tracks} tracks but the file parses {}",
                path.display(),
                bob.track_count()
            ));
            continue;
        }
        let mut row = binder.bind(&stem, &bob);
        row.naming = namings.get(&stem).cloned();

        // The previous wave's comparison, measured the same way: the named skeleton's own
        // score against the best rival of the same size.
        if let Some(FigureClipNaming::Named { skeleton }) = &row.naming {
            if let Some(named) = summaries.get(skeleton) {
                let named_score = crate::figureclip::ordinal_agreement(&bob, named);
                let mut rival = 0usize;
                for candidate in skeleton_summaries.iter() {
                    if candidate.stem == named.stem || candidate.bones != named.bones {
                        continue;
                    }
                    rival = rival.max(crate::figureclip::ordinal_agreement(&bob, candidate));
                }
                if named_score == 0 {
                    figure_rigs.named_zero = figure_rigs.named_zero.saturating_add(1);
                }
                match named_score.cmp(&rival) {
                    std::cmp::Ordering::Greater => {
                        figure_rigs.named_wins = figure_rigs.named_wins.saturating_add(1)
                    }
                    std::cmp::Ordering::Equal => {
                        figure_rigs.named_ties = figure_rigs.named_ties.saturating_add(1)
                    }
                    std::cmp::Ordering::Less => {
                        figure_rigs.named_losses = figure_rigs.named_losses.saturating_add(1)
                    }
                }

                // The same comparison under the **corrected** rule: the named file's best
                // alignment against the best file of every *other skeleton* of the same size.
                // A file of the named file's own skeleton is not a rival: the reference pose
                // it carries belongs to its mesh, not to the skeleton.
                let alignment = crate::skeleton::best_alignment(&bob, named);
                let mut rival = 0usize;
                for candidate in skeleton_summaries.iter() {
                    if candidate.stem == named.stem || candidate.bones != named.bones {
                        continue;
                    }
                    if crate::skeleton::same_skeleton(named, candidate) {
                        continue;
                    }
                    rival = rival.max(crate::skeleton::agreement_at(
                        &bob,
                        candidate,
                        alignment.shift,
                    ));
                }
                if alignment.score == 0 {
                    figure_rigs.skeleton_zero = figure_rigs.skeleton_zero.saturating_add(1);
                }
                match alignment.score.cmp(&rival) {
                    std::cmp::Ordering::Greater => {
                        figure_rigs.skeleton_wins = figure_rigs.skeleton_wins.saturating_add(1)
                    }
                    std::cmp::Ordering::Equal => {
                        figure_rigs.skeleton_ties = figure_rigs.skeleton_ties.saturating_add(1)
                    }
                    std::cmp::Ordering::Less => {
                        figure_rigs.skeleton_losses = figure_rigs.skeleton_losses.saturating_add(1)
                    }
                }
            }
        }
        figure_rigs.push(row);
    }
    figure_rigs.rigs = count_rigs(&skeleton_summaries);
    figure_rigs.skeletons = count_skeletons(&skeleton_summaries);

    let animations_without_skeleton = animations.len().saturating_sub(animations_with_skeleton);
    ModelCensus {
        root: root.to_string_lossy().into_owned(),
        skeletons_loaded,
        skeleton_failures,
        roots,
        multi_root_skeletons,
        root_histogram: histogram.into_iter().collect(),
        animations: animations.len(),
        animations_with_skeleton,
        animations_without_skeleton,
        binding_failures,
        bindings,
        figure_clips,
        figure_rigs,
    }
}

/// Measure a refused clip against the shipped skeletons.
///
/// The search is over **every** skeleton in the corpus, not over the ones the name suggests:
/// the sibling is found by the arithmetic, `bones(base) + bones(sibling) - attachment merges`
/// closing on the clip's track count, and by the clip reproducing the sibling's bones. The
/// name is a corroboration, not the rule — the corpus's scene clips are named after the scene,
/// and the scene's other model is not always a prefix or a suffix of the clip's stem.
///
/// The search is cheap because the merges can only be between the two skeletons' bones: a
/// candidate whose bone count cannot satisfy `bones(base) + bones(candidate) - merges` with
/// `0 <= merges <= min(bones)` is rejected before any pose is compared.
fn scene_clip_row(
    stem: &str,
    bob: &BobDocument,
    summaries: &BTreeMap<String, SkeletonSummary>,
) -> SceneClipRow {
    let mut closing = Vec::new();
    let key = stem.to_lowercase();
    let Some(base) = summaries.get(&key) else {
        return SceneClipRow {
            clip: stem.to_string(),
            tracks: bob.track_count(),
            closing,
            candidates_considered: 0,
        };
    };
    let tracks = bob.track_count();
    let mut considered = 0usize;
    let base_classes = PoseClasses::of_base(base);
    for (candidate_key, sibling) in summaries {
        if candidate_key == &key {
            continue;
        }
        considered = considered.saturating_add(1);
        // The merge count is bounded by the smaller of the two bone counts, so a candidate
        // outside this window cannot close the arithmetic.
        if sibling.bones > tracks || base.bones + sibling.bones < tracks {
            continue;
        }
        if base.bones + sibling.bones - base_classes.merges_with(sibling) != tracks {
            continue;
        }
        closing.push(diagnose(stem, bob, &[base, sibling]));
    }
    SceneClipRow {
        clip: stem.to_string(),
        tracks,
        closing,
        candidates_considered: considered,
    }
}

/// A `.bob` and a `.bor` pair only when they are in the same directory with the same stem.
fn pairing_key(path: &Path) -> String {
    path.with_extension("").to_string_lossy().to_lowercase()
}

fn empty_format<T>(root: &Path, msg: String) -> FormatCensus<T> {
    FormatCensus {
        root: root.to_string_lossy().into_owned(),
        files: Vec::new(),
        failures: vec![msg],
    }
}

/// Recursively collect files, optionally restricted to one extension (compared case-insensitively).
fn collect_extension(dir: &Path, ext: &str, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 12 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            collect_extension(&path, ext, out, depth.saturating_add(1));
        } else if ft.is_file() && matches_extension(&path, ext) {
            out.push(path);
        }
    }
}

/// `ext` empty means "any extension".
fn matches_extension(path: &Path, ext: &str) -> bool {
    if ext.is_empty() {
        return true;
    }
    path.extension()
        .map(|e| e.eq_ignore_ascii_case(ext))
        .unwrap_or(false)
}

impl std::fmt::Display for AnimationCensus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let t = self.totals();
        writeln!(
            f,
            "animation census ({}): bob {} files / {} tracks / {} rot keys / {} pos keys; \
             bor {} files / {} records / {} bones / {} bindings; bsi {} files / {} submeshes / \
             {} map entries; msh {} files / {} sections / {} vertices / {} polygons",
            self.root,
            t.bob_files,
            t.bob_tracks,
            t.bob_rotation_keys,
            t.bob_position_keys,
            t.bor_files,
            t.bor_records,
            t.bor_bones,
            t.bor_bindings,
            t.bsi_files,
            t.bsi_submeshes,
            t.bsi_map_entries,
            t.msh_files,
            t.msh_sections,
            t.msh_vertices,
            t.msh_polygons
        )?;
        writeln!(
            f,
            "  skin pairs: {} paired / {} closed / {} submeshes / {} vertices / {} influences / \
             {} map entries",
            t.skin_pairs,
            self.skin_pairing.closed(),
            t.skin_submeshes,
            t.skin_vertices,
            t.skin_influences,
            t.skin_map_entries
        )?;
        writeln!(
            f,
            "  preservation: bob {} / {}, bor {} / {}, bsi {} / {}, msh {} / {} byte-identical \
             re-encodes",
            self.bob
                .files()
                .saturating_sub(self.bob.preservation_failures()),
            self.bob.files(),
            self.bor
                .files()
                .saturating_sub(self.bor.preservation_failures()),
            self.bor.files(),
            self.bsi
                .files()
                .saturating_sub(self.bsi.preservation_failures()),
            self.bsi.files(),
            self.msh
                .files()
                .saturating_sub(self.msh.preservation_failures()),
            self.msh.files()
        )?;
        writeln!(f, "  failures: {}", self.failures.len())?;
        for fail in self.failures.iter().take(20) {
            writeln!(f, "  FAIL {fail}")?;
        }
        if self.failures.len() > 20 {
            writeln!(f, "  ... and {} more", self.failures.len() - 20)?;
        }
        Ok(())
    }
}
