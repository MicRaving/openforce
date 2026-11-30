// SPDX-License-Identifier: GPL-3.0-or-later
//! The official `SF1_tool_fbx_io.exe` mesh oracle (`docs/FORMATS.md` §13, the FBX comparison rules).
//!
//! `SF1_tool_fbx_io.exe` (the retail installation's "FBX to SF Converter v. 1.0.0") converts a
//! `.msb` to FBX and back. It is the **independent oracle** for the mesh reader: it was written
//! by the original authors, so if its exported geometry disagrees with `sf-assets`/`sf-convert`
//! on a quantity that survives its own transformation, that is a real defect on one side.
//!
//! **Dev-time only.** Nothing in the shipped game calls this module; it is exercised by
//! `examples/fbx_oracle.rs` (the instrument) and `tests/fbx_oracle.rs` (the census that pins the
//! comparison). It never writes into the installation: the run copies the tool and the sampled
//! `.msb` files into a scratch directory and works there, because the tool writes its `.fbx`
//! **next to its input** and its `log.txt` into the **tool's own directory** — running it in
//! place would write into `game_data\` (`AGENTS.md`, rules "Licence" and "Never commit game data", the `WPN-7` trap).
//!
//! # What is compared, and why
//!
//! The tool **quantises positions to ~0.001 and deduplicates vertices**, so a raw vertex count is
//! never comparable (`docs/FORMATS.md` §13). The four quantities that survive both transforms:
//!
//! * **submeshes** — the tool emits one `Material` object per source submesh.
//! * **triangles** — exact (`PolygonVertexIndex` / 3).
//! * **materials** — one per submesh.
//! * **bounding box** — the min/max of the exported vertices, compared to the min/max of our
//!   vertices with [`BBOX_TOLERANCE`] (the quantisation step).
//!
//! [`MeshOutcome::vertex_count_control_ok`] deliberately compares the **raw vertex counts** — the
//! thing that must *not* agree — and is the positive control: an instrument whose dedup-mismatch
//! count is zero would be vacuous.

use crate::fbx::FbxDocument;
use sf_assets::MsbDocument;
use sf_core::error::{Error, ErrorKind, R};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The absolute tolerance the exported box may differ from ours by. The tool quantises positions
/// to a ~0.001 step (measured: `box.msb`'s `0.5` exports as `0.499`), so this is 10× headroom.
pub const BBOX_TOLERANCE: f32 = 0.01;
/// How long one tool invocation may take before it is killed. The tool converts a mesh in well
/// under a second; a GUI that cannot be driven headlessly would hit this.
pub const TOOL_TIMEOUT: Duration = Duration::from_secs(60);
/// Bound on the `.msb` files one run copies into the scratch directory.
const MAX_SAMPLE: usize = 4096;

/// The four mesh families the sample spans (`docs/FORMATS.md` §8, §10).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
pub enum Family {
    /// `mesh\*.msb` that are neither terrain nor UI.
    Static,
    /// `mesh\landscape*.msb` (terrain, `TilingU` 16/4).
    Terrain,
    /// `mesh\ui_*.msb` and `mesh\font_*.msb` (screen-space, `TilingU` 0).
    Ui,
    /// `skinning\b20\*.msb` (the skin sidecar meshes, paired with `.bsi`).
    Skinning,
}

impl Family {
    /// The label used in the report.
    pub fn label(self) -> &'static str {
        match self {
            Family::Static => "static",
            Family::Terrain => "terrain",
            Family::Ui => "ui",
            Family::Skinning => "skinning",
        }
    }
}

/// Where the tool, the corpus and the scratch directory live, and how big the sample is.
#[derive(Clone, Debug)]
pub struct OracleConfig {
    /// The tool executable (copied into `run_dir` before it is run).
    pub tool: PathBuf,
    /// The unpacked corpus root (`mesh\` and `skinning\` are read from it).
    pub corpus: PathBuf,
    /// The scratch directory the tool runs in and writes its `.fbx` files under.
    pub run_dir: PathBuf,
    /// How many `.msb` files to take from each family.
    pub per_family: usize,
}

impl OracleConfig {
    /// The conventional layout of a development machine: the tool under the install's `modding\`
    /// tree and the corpus under `unpacked\`.
    pub fn from_install(install: &Path, corpus: &Path, run_dir: PathBuf) -> OracleConfig {
        OracleConfig {
            tool: install
                .join("modding")
                .join("SF1 to FBX Converter")
                .join("SF1_tool_fbx_io.exe"),
            corpus: corpus.to_path_buf(),
            run_dir,
            per_family: 12,
        }
    }

    /// The tool and the corpus are both present.
    pub fn is_available(&self) -> bool {
        self.tool.is_file()
            && self.corpus.join("mesh").is_dir()
            && self.corpus.join("skinning").is_dir()
    }
}

/// The scratch directory used when the caller names none (a temp directory, never the repo).
pub fn default_run_dir() -> PathBuf {
    // One folder per process: parallel test runs (several worktrees) must not share the copied
    // tool or its outputs.
    std::env::temp_dir().join(format!("sf-convert-fbx-oracle-{}", std::process::id()))
}

/// Why a mesh did not contribute a comparable FBX.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum MeshStatus {
    /// The tool produced an FBX and the counts were compared.
    Compared,
    /// The tool exited with a failure/crash status and produced no FBX.
    ToolCrashed,
    /// The tool exited cleanly but produced no FBX.
    ToolNoOutput,
    /// The tool produced an FBX we could not parse.
    FbxParseError,
    /// Our reader refused the `.msb`.
    SourceError,
}

/// The comparison for one mesh.
#[derive(Clone, Debug, serde::Serialize)]
pub struct MeshOutcome {
    pub name: String,
    pub family: Family,
    pub status: MeshStatus,
    pub source_submeshes: usize,
    pub source_triangles: usize,
    pub source_materials: usize,
    pub source_vertices: usize,
    pub source_bbox: Option<([f32; 3], [f32; 3])>,
    pub fbx_materials: Option<usize>,
    pub fbx_triangles: Option<usize>,
    pub fbx_vertices: Option<usize>,
    pub fbx_bbox: Option<([f32; 3], [f32; 3])>,
    /// The tool's exit code (Windows crash codes are large negatives).
    pub exit_code: Option<i32>,
    /// Submesh count: ours vs the tool's material-object count.
    pub submesh_ok: bool,
    /// Triangle count: ours vs the tool's.
    pub triangle_ok: bool,
    /// Material count: ours vs the tool's.
    pub material_ok: bool,
    /// Bounding box within tolerance; `None` when the tool's vertex array was not decoded.
    pub bbox_ok: Option<bool>,
    /// The largest per-axis box difference (0 when not compared).
    pub bbox_delta: f32,
    /// The positive control: our raw vertex count vs the tool's declared count. This is expected
    /// to be **false** on deduplicated meshes — the instrument's proof it is not vacuous.
    pub vertex_count_control_ok: bool,
    pub note: Option<String>,
}

impl MeshOutcome {
    /// Every count that was compared agreed.
    pub fn counts_ok(&self) -> bool {
        self.status == MeshStatus::Compared
            && self.submesh_ok
            && self.triangle_ok
            && self.material_ok
    }
}

/// The whole run: one outcome per sampled mesh, plus the tool's own log lines.
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct OracleReport {
    pub run_dir: PathBuf,
    pub outcomes: Vec<MeshOutcome>,
    /// The tool's `log.txt` lines from the last invocation (the invocation evidence).
    pub tool_log: Vec<String>,
}

impl OracleReport {
    /// Meshes whose counts were compared (the tool produced a parseable FBX).
    pub fn meshes_compared(&self) -> usize {
        self.outcomes
            .iter()
            .filter(|o| o.status == MeshStatus::Compared)
            .count()
    }

    /// Total source submeshes over the compared meshes.
    pub fn submeshes_compared(&self) -> usize {
        self.compared().map(|o| o.source_submeshes).sum()
    }

    /// Total source triangles over the compared meshes.
    pub fn triangles_compared(&self) -> usize {
        self.compared().map(|o| o.source_triangles).sum()
    }

    /// Total source materials over the compared meshes.
    pub fn materials_compared(&self) -> usize {
        self.compared().map(|o| o.source_materials).sum()
    }

    pub fn submesh_agreements(&self) -> usize {
        self.compared().filter(|o| o.submesh_ok).count()
    }

    pub fn triangle_agreements(&self) -> usize {
        self.compared().filter(|o| o.triangle_ok).count()
    }

    pub fn material_agreements(&self) -> usize {
        self.compared().filter(|o| o.material_ok).count()
    }

    /// Meshes whose bounding box could be compared (the tool's vertex array was decodable).
    pub fn bbox_checks(&self) -> usize {
        self.compared().filter(|o| o.bbox_ok.is_some()).count()
    }

    pub fn bbox_agreements(&self) -> usize {
        self.compared().filter(|o| o.bbox_ok == Some(true)).count()
    }

    /// Meshes where the tool's vertex array was too large to decode (its corrupt skinned exports).
    pub fn bbox_unusable(&self) -> usize {
        self.compared().filter(|o| o.bbox_ok.is_none()).count()
    }

    /// The largest box difference over every compared mesh.
    pub fn max_bbox_delta(&self) -> f32 {
        self.compared().map(|o| o.bbox_delta).fold(0.0f32, f32::max)
    }

    /// The positive control: compared meshes whose **raw** vertex counts differ (dedup happened).
    pub fn vertex_count_mismatches(&self) -> usize {
        self.compared()
            .filter(|o| !o.vertex_count_control_ok)
            .count()
    }

    pub fn crashed(&self) -> usize {
        self.outcomes
            .iter()
            .filter(|o| o.status == MeshStatus::ToolCrashed)
            .count()
    }

    pub fn no_output(&self) -> usize {
        self.outcomes
            .iter()
            .filter(|o| {
                matches!(
                    o.status,
                    MeshStatus::ToolNoOutput | MeshStatus::FbxParseError
                )
            })
            .count()
    }

    pub fn source_errors(&self) -> usize {
        self.outcomes
            .iter()
            .filter(|o| o.status == MeshStatus::SourceError)
            .count()
    }

    fn compared(&self) -> impl Iterator<Item = &MeshOutcome> {
        self.outcomes
            .iter()
            .filter(|o| o.status == MeshStatus::Compared)
    }

    /// The one-line digest, with its read semantics spelled out.
    pub fn headline(&self) -> String {
        format!(
            "fbx oracle: {} sampled, {} compared, {} crashed, {} unusable bbox; \
             submeshes {}/{}, triangles {}/{}, materials {}/{}, bbox {}/{} (tol {}), max bbox delta {}",
            self.outcomes.len(),
            self.meshes_compared(),
            self.crashed(),
            self.bbox_unusable(),
            self.submesh_agreements(),
            self.meshes_compared(),
            self.triangle_agreements(),
            self.meshes_compared(),
            self.material_agreements(),
            self.meshes_compared(),
            self.bbox_agreements(),
            self.bbox_checks(),
            BBOX_TOLERANCE,
            self.max_bbox_delta(),
        )
    }
}

/// One line describing a mismatch, or `None` when the mesh agreed on everything comparable.
pub fn describe_mismatch(o: &MeshOutcome) -> Option<String> {
    if o.status != MeshStatus::Compared {
        return None;
    }
    let mut parts: Vec<String> = Vec::new();
    if !o.submesh_ok {
        parts.push(format!(
            "submeshes ours {} vs tool {}",
            o.source_submeshes,
            o.fbx_materials.unwrap_or(0)
        ));
    }
    if !o.triangle_ok {
        parts.push(format!(
            "triangles ours {} vs tool {}",
            o.source_triangles,
            o.fbx_triangles.unwrap_or(0)
        ));
    }
    if !o.material_ok {
        parts.push(format!(
            "materials ours {} vs tool {}",
            o.source_materials,
            o.fbx_materials.unwrap_or(0)
        ));
    }
    if o.bbox_ok == Some(false) {
        parts.push(format!(
            "bbox ours {:?}..{:?} vs tool {:?}..{:?} (delta {})",
            o.source_bbox.map(|b| b.0),
            o.source_bbox.map(|b| b.1),
            o.fbx_bbox.map(|b| b.0),
            o.fbx_bbox.map(|b| b.1),
            o.bbox_delta
        ));
    }
    if parts.is_empty() {
        None
    } else {
        Some(format!(
            "{} [{}]: {}",
            o.name,
            o.family.label(),
            parts.join("; ")
        ))
    }
}

/// Run the oracle over a sample of the corpus and return the comparison.
pub fn run(cfg: &OracleConfig) -> R<OracleReport> {
    if !cfg.is_available() {
        return Err(Error::new(ErrorKind::Unsupported).context(format!(
            "the oracle is absent: need {} and {}/mesh",
            cfg.tool.display(),
            cfg.corpus.display()
        )));
    }
    let sample = select_sample(&cfg.corpus, cfg.per_family)?;
    prepare_run_dir(cfg, &sample)?;

    let mut report = OracleReport {
        run_dir: cfg.run_dir.clone(),
        ..OracleReport::default()
    };
    for (family, local_name, source) in &sample {
        let outcome = compare_one(cfg, *family, local_name, source);
        report.outcomes.push(outcome);
    }
    report.tool_log = read_log(&cfg.run_dir.join("log.txt"));
    Ok(report)
}

/// The sample: an evenly-spaced, deterministic slice of each family, plus the two named goldens.
fn select_sample(corpus: &Path, per_family: usize) -> R<Vec<(Family, String, PathBuf)>> {
    let mut mesh_files = Vec::new();
    collect_ext(&corpus.join("mesh"), "msb", &mut mesh_files, 0);
    mesh_files.sort();
    let mut skin_files = Vec::new();
    collect_ext(&corpus.join("skinning"), "msb", &mut skin_files, 0);
    skin_files.sort();

    let is_terrain = |p: &Path| base(p).starts_with("landscape");
    let is_ui = |p: &Path| {
        let b = base(p);
        b.starts_with("ui_") || b.starts_with("font_")
    };
    let terrain: Vec<&PathBuf> = mesh_files.iter().filter(|p| is_terrain(p)).collect();
    let ui: Vec<&PathBuf> = mesh_files.iter().filter(|p| is_ui(p)).collect();
    let stat: Vec<&PathBuf> = mesh_files
        .iter()
        .filter(|p| !is_terrain(p) && !is_ui(p))
        .collect();

    let mut out: Vec<(Family, PathBuf)> = Vec::new();
    for (family, list) in [
        (Family::Static, &stat),
        (Family::Terrain, &terrain),
        (Family::Ui, &ui),
    ] {
        for p in spread(list, per_family) {
            out.push((family, (*p).clone()));
        }
    }
    let skin_refs: Vec<&PathBuf> = skin_files.iter().collect();
    for p in spread(&skin_refs, per_family) {
        out.push((Family::Skinning, (*p).clone()));
    }
    // Always include the two documented goldens (they exercise the 1- and 3-submesh shapes).
    for name in ["box.msb", "building_darkelf_arcanum.msb"] {
        let p = corpus.join("mesh").join(name);
        if p.is_file() {
            out.push((Family::Static, p));
        }
    }
    if out.len() > MAX_SAMPLE {
        out.truncate(MAX_SAMPLE);
    }
    // Flatten to unique local names (mesh\ and skinning\ share basenames).
    let mut seen: Vec<String> = Vec::new();
    let mut flat: Vec<(Family, String, PathBuf)> = Vec::with_capacity(out.len());
    for (i, (family, source)) in out.into_iter().enumerate() {
        let mut local = format!("{i:04}_{}", base(&source));
        while seen.iter().any(|s| s == &local) {
            local.push('_');
        }
        seen.push(local.clone());
        flat.push((family, local, source));
    }
    Ok(flat)
}

fn base(p: &Path) -> String {
    p.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("mesh.msb")
        .to_string()
}

fn spread<'a>(list: &'a [&'a PathBuf], n: usize) -> Vec<&'a PathBuf> {
    if n == 0 || list.is_empty() {
        return Vec::new();
    }
    if list.len() <= n {
        return list.to_vec();
    }
    (0..n)
        .filter_map(|i| list.get(i * list.len() / n).copied())
        .collect()
}

fn collect_ext(dir: &Path, ext: &str, out: &mut Vec<PathBuf>, depth: usize) {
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
            collect_ext(&path, ext, out, depth.saturating_add(1));
        } else if ft.is_file()
            && path
                .extension()
                .map(|e| e.eq_ignore_ascii_case(ext))
                .unwrap_or(false)
        {
            out.push(path);
        }
    }
}

/// Create the scratch directory, copy the tool and the sample into it.
fn prepare_run_dir(cfg: &OracleConfig, sample: &[(Family, String, PathBuf)]) -> R<()> {
    std::fs::create_dir_all(&cfg.run_dir).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("create run dir {}", cfg.run_dir.display()))
            .context(e.to_string())
    })?;
    let exe_name = cfg
        .tool
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| Error::new(ErrorKind::Io).context("the tool path has no file name"))?;
    let local_exe = cfg.run_dir.join(exe_name);
    copy(&cfg.tool, &local_exe)?;
    for (_, local, source) in sample {
        copy(source, &cfg.run_dir.join(local))?;
    }
    Ok(())
}

fn copy(from: &Path, to: &Path) -> R<()> {
    std::fs::copy(from, to).map(|_| ()).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("copy {} -> {}", from.display(), to.display()))
            .context(e.to_string())
    })
}

/// Compare one mesh: run the tool on it, read the FBX, and diff the four quantities.
fn compare_one(cfg: &OracleConfig, family: Family, local: &str, source: &Path) -> MeshOutcome {
    let mut outcome = MeshOutcome {
        name: base(source),
        family,
        status: MeshStatus::SourceError,
        source_submeshes: 0,
        source_triangles: 0,
        source_materials: 0,
        source_vertices: 0,
        source_bbox: None,
        fbx_materials: None,
        fbx_triangles: None,
        fbx_vertices: None,
        fbx_bbox: None,
        exit_code: None,
        submesh_ok: false,
        triangle_ok: false,
        material_ok: false,
        bbox_ok: None,
        bbox_delta: 0.0,
        vertex_count_control_ok: false,
        note: None,
    };

    let Ok(source_bytes) = std::fs::read(source) else {
        outcome.note = Some("could not read the .msb".to_string());
        return outcome;
    };
    let Ok(doc) = MsbDocument::parse(&source_bytes) else {
        outcome.note = Some("our reader refused the .msb".to_string());
        return outcome;
    };
    outcome.source_submeshes = doc.submeshes.len();
    outcome.source_triangles = doc.triangle_count();
    outcome.source_materials = doc.submeshes.len();
    outcome.source_vertices = doc.vertex_count();
    outcome.source_bbox = vertex_extent(&doc);

    let exe = cfg.run_dir.join(
        cfg.tool
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("SF1_tool_fbx_io.exe"),
    );
    let run = run_tool(&exe, &cfg.run_dir, local, TOOL_TIMEOUT);
    outcome.exit_code = run.code;
    if run.timed_out {
        outcome.status = MeshStatus::ToolCrashed;
        outcome.note = Some(format!("the tool did not finish within {TOOL_TIMEOUT:?}"));
        return outcome;
    }

    let fbx_path = cfg
        .run_dir
        .join(format!("{}.fbx", local.trim_end_matches(".msb")));
    if !fbx_path.is_file() {
        outcome.status = if run.code.map(|c| c != 0).unwrap_or(true) {
            MeshStatus::ToolCrashed
        } else {
            MeshStatus::ToolNoOutput
        };
        return outcome;
    }

    let fbx = match FbxDocument::load(&fbx_path) {
        Ok(f) => f,
        Err(e) => {
            outcome.status = MeshStatus::FbxParseError;
            outcome.note = Some(e.to_string());
            return outcome;
        }
    };
    outcome.fbx_materials = Some(fbx.materials);
    outcome.fbx_triangles = Some(fbx.triangles());
    outcome.fbx_vertices = Some(fbx.declared_vertices());
    outcome.fbx_bbox = fbx.bbox();

    // The tool deduplicates, so an export can never declare more vertices than the source (or
    // than three per triangle). Its corrupt skinned-mesh exports declare millions of zero-padded
    // vertices; their box is not a comparison, it is a tool defect, and is reported as unusable.
    let plausible = (3usize.saturating_mul(fbx.triangles()))
        .max(outcome.source_vertices)
        .saturating_add(8);
    if fbx.declared_vertices() > plausible {
        outcome.fbx_bbox = None;
        outcome.note = Some(format!(
            "the tool's vertex array is implausible: {} vertices for {} triangles (our mesh has \
             {})",
            fbx.declared_vertices(),
            fbx.triangles(),
            outcome.source_vertices
        ));
    }

    outcome.status = MeshStatus::Compared;
    outcome.submesh_ok = fbx.materials == outcome.source_submeshes;
    outcome.triangle_ok = fbx.triangles() == outcome.source_triangles;
    outcome.material_ok = fbx.materials == outcome.source_materials;
    outcome.vertex_count_control_ok = fbx.declared_vertices() == outcome.source_vertices;
    outcome.bbox_ok = match (outcome.source_bbox, outcome.fbx_bbox) {
        (Some(s), Some(f)) => {
            let (delta, ok) = bbox_within(s, f, BBOX_TOLERANCE);
            outcome.bbox_delta = delta;
            Some(ok)
        }
        _ => None,
    };
    outcome
}

/// The min/max over every vertex of every submesh (the extent the tool exports, deduplicated).
fn vertex_extent(doc: &MsbDocument) -> Option<([f32; 3], [f32; 3])> {
    let mut mn = [f32::INFINITY; 3];
    let mut mx = [f32::NEG_INFINITY; 3];
    let mut any = false;
    for sm in &doc.submeshes {
        for v in &sm.vertices {
            any = true;
            let [x, y, z] = v.position;
            let p = [x, y, z];
            for (i, c) in p.iter().enumerate() {
                if let Some(slot) = mn.get_mut(i) {
                    *slot = slot.min(*c);
                }
                if let Some(slot) = mx.get_mut(i) {
                    *slot = slot.max(*c);
                }
            }
        }
    }
    if !any {
        return None;
    }
    Some((mn, mx))
}

/// The largest per-axis difference and whether it is within `tol`.
fn bbox_within(a: ([f32; 3], [f32; 3]), b: ([f32; 3], [f32; 3]), tol: f32) -> (f32, bool) {
    let mut delta = 0.0f32;
    for (i, j) in [(0usize, 0usize), (1, 1), (2, 2)] {
        if let (Some(x), Some(y)) = (a.0.get(i), b.0.get(j)) {
            delta = delta.max((x - y).abs());
        }
        if let (Some(x), Some(y)) = (a.1.get(i), b.1.get(j)) {
            delta = delta.max((x - y).abs());
        }
    }
    (delta, delta <= tol)
}

/// The outcome of one tool invocation.
struct ToolRun {
    code: Option<i32>,
    timed_out: bool,
}

/// Run the tool on one file with a timeout, killing it if it hangs.
fn run_tool(exe: &Path, dir: &Path, file: &str, timeout: Duration) -> ToolRun {
    let spawned = Command::new(exe)
        .arg(file)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = spawned else {
        return ToolRun {
            code: None,
            timed_out: false,
        };
    };
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return ToolRun {
                    code: status.code(),
                    timed_out: false,
                }
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return ToolRun {
                        code: None,
                        timed_out: true,
                    };
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => {
                return ToolRun {
                    code: None,
                    timed_out: false,
                }
            }
        }
    }
}

fn read_log(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .map(|t| t.lines().map(|l| l.to_string()).collect())
        .unwrap_or_default()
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

    fn doc_with(points: &[[f32; 3]], tris: usize) -> MsbDocument {
        use sf_assets::{MeshTriangle, MeshVertex, SubMesh};
        let vertices: Vec<MeshVertex> = points
            .iter()
            .map(|p| MeshVertex {
                position: *p,
                normal: [0.0, 1.0, 0.0],
                weights: [0xff; 4],
                uv: [0.0, 0.0],
                bone_indices: [0; 4],
            })
            .collect();
        let triangles: Vec<MeshTriangle> = (0..tris)
            .map(|_| MeshTriangle {
                indices: [0, 0, 0],
                control: 0,
            })
            .collect();
        MsbDocument {
            submeshes: vec![SubMesh {
                vertices,
                triangles,
                material_raw: vec![0u8; 206],
            }],
            bounding_box: ([0.0; 3], [0.0; 3]),
        }
    }

    #[test]
    fn the_vertex_extent_is_the_min_and_max_over_every_submesh() {
        let doc = doc_with(&[[1.0, 2.0, 3.0], [-1.0, 5.0, 0.0], [4.0, 0.0, -2.0]], 1);
        let (mn, mx) = vertex_extent(&doc).unwrap();
        assert_eq!(mn, [-1.0, 0.0, -2.0]);
        assert_eq!(mx, [4.0, 5.0, 3.0]);
    }

    #[test]
    fn a_quantised_box_within_tolerance_agrees_and_a_larger_one_does_not() {
        let ours = ([-0.5, 0.0, -0.5], [0.5, 0.0, 0.5]);
        let quantised = ([-0.5, 0.0, -0.5], [0.499, 0.0, 0.499]);
        let (delta, ok) = bbox_within(ours, quantised, BBOX_TOLERANCE);
        assert!(ok, "delta {delta} must be inside the tolerance");
        let wrong = ([-0.5, 0.0, -0.5], [0.6, 0.0, 0.5]);
        let (_, ok) = bbox_within(ours, wrong, BBOX_TOLERANCE);
        assert!(!ok, "a 0.1 shift must be reported");
    }
}
