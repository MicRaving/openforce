// SPDX-License-Identifier: GPL-3.0-or-later
//! The glTF **conversion census**: export every `.msb` in a corpus tree and measure the result.
//!
//! This is the `docs/FORMATS.md` §13 acceptance for the MSB row at whole-corpus scale. Read
//! semantics, deliberately the same shape as `sf_assets::census` so the two are directly
//! comparable: `%SPELLFORCE_CORPUS%\mesh` + `\skinning` are walked recursively (case-insensitive
//! `.msb`, depth-bounded), each file is read, parsed by [`sf_assets::MsbDocument::parse`],
//! exported by [`crate::msb_to_gltf`] and measured by [`crate::fidelity`]. A file whose parse or
//! export fails is counted as a failure — nothing is skipped, nothing is re-interpreted.
//!
//! What the aggregate pins against `sf-assets`:
//!
//! * **0 export failures** — the converter accepts exactly what the reader accepts;
//! * total submeshes / triangles / materials equal the mesh census (11,179 / 2,648,027 / 11,179),
//!   because `materials` is one-per-submesh and the four compared quantities are counts, not the
//!   deduped/quantised vertex data the exporter is free to change;
//! * the winding census (left-handed / inverted / undetermined) reproduces the audit's
//!   2,606,090 / 39,777 / 2,160 — winding is preserved, and the inverted minority is counted,
//!   never flipped;
//! * a warnings histogram — how many material blocks the heuristic could not name, how many
//!   submeshes carry live skin.

use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::gltf::dump_json;
use crate::msb::{fidelity, msb_to_gltf};
use sf_assets::MsbDocument;

/// The number of failure messages kept (a pathological corpus must not become a memory bomb);
/// the count in [`ConversionCensus::failures`] is exact regardless.
const MAX_FAILURE_MSGS: usize = 64;
/// Recursion bound for the walk, matching `sf_assets::census`.
const MAX_DEPTH: usize = 12;

/// The whole-corpus conversion measurement.
#[derive(Clone, Debug, Default, Serialize)]
pub struct ConversionCensus {
    /// The root the walk started from, as given.
    pub root: String,
    /// `.msb` files walked.
    pub files: usize,
    /// Summed over every file with [`crate::fidelity`].
    pub submeshes: usize,
    pub triangles: usize,
    pub materials: usize,
    pub vertices: u64,
    pub skinned_submeshes: usize,
    /// Winding census summed over every file.
    pub left_handed: u64,
    pub inverted: u64,
    pub undetermined: u64,
    /// Total exported glTF payload: for each file, the `.bin` bytes plus the pretty JSON.
    pub exported_bytes: u64,
    /// Files whose parse or export failed (exact, uncapped).
    pub failures: usize,
    /// Up to [`MAX_FAILURE_MSGS`] failure messages, each naming its file.
    pub failure_msgs: Vec<String>,
    /// Warning string → occurrence count (the census histogram).
    pub warnings: BTreeMap<String, u64>,
}

impl ConversionCensus {
    /// No parse or export failure anywhere.
    pub fn ok(&self) -> bool {
        self.failures == 0
    }

    /// `warnings` for one message, `0` if it never fired (so a test need not special-case a
    /// missing key).
    pub fn warning_count(&self, msg: &str) -> u64 {
        self.warnings.get(msg).copied().unwrap_or(0)
    }
}

/// Walk `root` (a `.msb` file or a directory of them) and convert every file, accumulating the
/// census. Counts that could not be parsed (so [`crate::fidelity`] cannot run) contribute to
/// `submeshes` as their parse-time audit would; here a parse failure is simply a failure.
pub fn convert_msb_dir(root: &Path) -> ConversionCensus {
    let mut census = ConversionCensus {
        root: root.to_string_lossy().into_owned(),
        ..ConversionCensus::default()
    };
    let mut files: Vec<PathBuf> = Vec::new();
    if root.is_file() {
        files.push(root.to_path_buf());
    } else if root.is_dir() {
        collect_msb(root, &mut files, 0);
    } else {
        census.push_failure(format!(
            "{} is neither a file nor a directory",
            root.display()
        ));
        return census;
    }
    files.sort();
    census.files = files.len();
    for path in &files {
        match convert_one(path) {
            Ok((report, exported, warnings)) => {
                census.submeshes = census.submeshes.saturating_add(report.submeshes);
                census.triangles = census.triangles.saturating_add(report.triangles);
                census.materials = census.materials.saturating_add(report.materials);
                census.vertices = census.vertices.saturating_add(report.vertices);
                census.skinned_submeshes = census
                    .skinned_submeshes
                    .saturating_add(report.skinned_submeshes);
                census.left_handed = census
                    .left_handed
                    .saturating_add(report.left_handed_triangles);
                census.inverted = census.inverted.saturating_add(report.inverted_triangles);
                census.undetermined = census
                    .undetermined
                    .saturating_add(report.undetermined_triangles);
                census.exported_bytes = census.exported_bytes.saturating_add(exported);
                for w in warnings {
                    *census.warnings.entry(w).or_insert(0) += 1;
                }
            }
            Err(msg) => census.push_failure(msg),
        }
    }
    census
}

impl ConversionCensus {
    fn push_failure(&mut self, msg: String) {
        self.failures = self.failures.saturating_add(1);
        if self.failure_msgs.len() < MAX_FAILURE_MSGS {
            self.failure_msgs.push(msg);
        }
    }
}

/// Convert one file: returns its fidelity report, the exported byte total, and its warnings.
fn convert_one(path: &Path) -> Result<(crate::gltf::FidelityReport, u64, Vec<String>), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let doc = MsbDocument::parse(&bytes).map_err(|e| format!("parse {}: {e}", path.display()))?;
    let report = fidelity(&doc);
    let view = msb_to_gltf(&doc).map_err(|e| format!("export {}: {e}", path.display()))?;
    let bin: u64 = view.buffers.iter().map(|b| b.len() as u64).sum();
    let json_len = dump_json(&view.gltf).len() as u64;
    Ok((report, bin.saturating_add(json_len), view.warnings))
}

/// Recursively collect `.msh`-family `.msb` files (matching `sf_assets::census` exactly).
fn collect_msb(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > MAX_DEPTH {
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

impl std::fmt::Display for ConversionCensus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(
            f,
            "conversion census ({}): {} files, {} submeshes, {} triangles, {} materials, {} bytes exported",
            self.root, self.files, self.submeshes, self.triangles, self.materials, self.exported_bytes
        )?;
        writeln!(
            f,
            "  winding: {} left-handed, {} inverted, {} undetermined; {} skinned submeshes",
            self.left_handed, self.inverted, self.undetermined, self.skinned_submeshes
        )?;
        writeln!(f, "  failures: {}", self.failures)?;
        for (msg, n) in &self.warnings {
            writeln!(f, "  warning ×{n}: {msg}")?;
        }
        for fail in self.failure_msgs.iter().take(20) {
            writeln!(f, "  FAIL {fail}")?;
        }
        Ok(())
    }
}
