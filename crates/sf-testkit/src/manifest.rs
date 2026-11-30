// SPDX-License-Identifier: GPL-3.0-or-later
//! Corpus manifest: the pinned identity of the corpora every census counts against
//! (`docs/PARITY.md` B.5).
//!
//! A census number is only meaningful against a named manifest revision: if the corpus
//! changes, this file changes, and every derived number must be re-derived. The manifest
//! is committed; the corpora themselves never are.

use serde_json::{json, Value};
use sf_core::error::{Error, ErrorKind, R};
use sf_core::hash::{fnv1a64, ReplayHash};
use std::collections::BTreeMap;
use std::path::Path;

/// Where this build found each corpus (or that it is absent).
#[derive(Clone, Debug)]
pub struct CorpusLocation {
    pub kind: &'static str,
    pub path: String,
    pub present: bool,
}

/// Counts + a hash chain over a corpus root. `total_files`/`total_bytes` include every
/// regular file; `by_extension` is the per-extension census; `files` is the count actually
/// walked (symlinks and unreadable entries are skipped and reported).
pub struct ManifestSummary {
    pub location: CorpusLocation,
    pub total_files: u64,
    pub total_bytes: u64,
    pub by_extension: BTreeMap<String, u64>,
    pub manifest_hash: ReplayHash,
    pub skipped: u64,
}

impl ManifestSummary {
    pub fn to_json(&self) -> Value {
        json!({
            "kind": self.location.kind,
            "path": self.location.path,
            "present": self.location.present,
            "total_files": self.total_files,
            "total_bytes": self.total_bytes,
            "by_extension": self.by_extension,
            "manifest_hash": self.manifest_hash.to_string(),
            "skipped_entries": self.skipped,
        })
    }
}

/// Walk one corpus root, counting files by extension and hashing
/// `(relative path, length)` in sorted order.
pub fn walk(root: &Path, kind: &'static str) -> ManifestSummary {
    let present = root.is_dir();
    let mut entries: Vec<(String, u64)> = Vec::new();
    let mut skipped: u64 = 0;
    if present {
        collect(root, root, &mut entries, &mut skipped, 0);
    }
    entries.sort();
    let mut by_extension: BTreeMap<String, u64> = BTreeMap::new();
    let mut total_bytes: u64 = 0;
    for (rel, len) in &entries {
        total_bytes = total_bytes.saturating_add(*len);
        let ext = Path::new(rel)
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        *by_extension.entry(ext).or_insert(0) += 1;
    }
    // Hash the sorted listing so any corpus drift changes the manifest hash.
    let mut h = fnv1a64(b"openforce.corpus.v1");
    for (rel, len) in &entries {
        h = h.wrapping_mul(0x0000_0100_0000_01b3) ^ fnv1a64(rel.as_bytes());
        h = h.wrapping_mul(0x0000_0100_0000_01b3) ^ len;
    }
    let display = root.to_string_lossy().into_owned();
    ManifestSummary {
        location: CorpusLocation {
            kind,
            path: display,
            present,
        },
        total_files: entries.len() as u64,
        total_bytes,
        by_extension,
        manifest_hash: ReplayHash(h),
        skipped,
    }
}

fn collect(root: &Path, dir: &Path, out: &mut Vec<(String, u64)>, skipped: &mut u64, depth: usize) {
    let rd = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(_) => {
            *skipped = skipped.saturating_add(1);
            return;
        }
    };
    for entry in rd.flatten() {
        let path = entry.path();
        match entry.file_type() {
            Ok(ft) if ft.is_dir() => {
                if depth >= 12 {
                    *skipped = skipped.saturating_add(1);
                    continue;
                }
                collect(root, &path, out, skipped, depth.saturating_add(1));
            }
            Ok(ft) if ft.is_file() => {
                let len = entry.metadata().map(|m| m.len()).unwrap_or(0);
                let rel = path
                    .strip_prefix(root)
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|_| path.to_string_lossy().into_owned());
                out.push((rel, len));
            }
            _ => {
                *skipped = skipped.saturating_add(1);
            }
        }
    }
}

/// Write the combined manifest JSON (both corpora) to `out`, or return the JSON.
pub fn manifest_json(install: &Path, corpus: &Path) -> Value {
    let install_summary = walk(install, "install");
    let corpus_summary = walk(corpus, "corpus");
    json!({
        "schema": "openforce.corpus-manifest.v1",
        "corpora": [install_summary.to_json(), corpus_summary.to_json()],
    })
}

/// `--require` mode: fail when a corpus is absent.
pub fn require_present(json: &Value) -> R<()> {
    let corpora = json
        .get("corpora")
        .and_then(|c| c.as_array())
        .ok_or_else(|| Error::new(ErrorKind::Internal).context("manifest has no corpora"))?;
    for c in corpora {
        let present = c.get("present").and_then(|p| p.as_bool()).unwrap_or(false);
        let kind = c.get("kind").and_then(|k| k.as_str()).unwrap_or("?");
        let path = c.get("path").and_then(|p| p.as_str()).unwrap_or("?");
        if !present {
            return Err(Error::new(ErrorKind::Io)
                .context(format!("corpus '{kind}' at {path} is not present")));
        }
    }
    Ok(())
}
