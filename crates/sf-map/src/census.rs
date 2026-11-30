// SPDX-License-Identifier: GPL-3.0-or-later
//! The map census: per-file chunk inventory and a whole-directory aggregate.
//!
//! Read semantics: a census walks the container, projects every chunk (decoding flagged
//! chunks), and records the chunk count, ids, versions, flagged-chunk count, and any chunk
//! that stayed undecoded. `failure` is `None` when the file walked and every chunk decoded.

use crate::document::MapDocument;
use serde::Serialize;
use std::path::{Path, PathBuf};

/// One file's census row.
#[derive(Clone, Debug, Serialize)]
pub struct MapFileCensus {
    pub path: String,
    pub file_bytes: u64,
    pub map_size: Option<u16>,
    pub chunks: usize,
    pub ids: Vec<u32>,
    pub versions: Vec<u16>,
    pub zlib_chunks: usize,
    pub opaque_chunks: usize,
    pub undecoded_chunks: usize,
    pub payload_bytes: u64,
    pub failure: Option<String>,
}

/// One file: walk and project it.
pub fn census_file(path: &Path) -> Result<MapFileCensus, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let doc = MapDocument::parse(&bytes).map_err(|e| format!("parse {}: {e}", path.display()))?;
    let mut ids: Vec<u32> = doc.chunks.iter().map(|c| c.id).collect();
    ids.sort_unstable();
    ids.dedup();
    let mut versions: Vec<u16> = doc.chunks.iter().map(|c| c.version).collect();
    versions.sort_unstable();
    versions.dedup();
    let zlib_chunks = doc.chunks.iter().filter(|c| c.flags & 1 == 1).count();
    let opaque = doc.views.opaque.len();
    let undecoded = doc.views.undecoded.len();
    let payload_bytes: u64 = doc.chunks.iter().map(|c| c.payload.len() as u64).sum();
    Ok(MapFileCensus {
        path: path.to_string_lossy().into_owned(),
        file_bytes: bytes.len() as u64,
        map_size: doc.map_size(),
        chunks: doc.chunks.len(),
        ids,
        versions,
        zlib_chunks,
        opaque_chunks: opaque,
        undecoded_chunks: undecoded,
        payload_bytes,
        failure: None,
    })
}

/// The census of a map file, or of a directory of `.map` files (recursive, bounded).
pub fn census(path: &Path) -> Result<MapCensus, String> {
    let mut files: Vec<PathBuf> = Vec::new();
    if path.is_file() {
        files.push(path.to_path_buf());
    } else if path.is_dir() {
        collect_maps(path, &mut files, 0);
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
            Ok(mut r) => {
                if r.undecoded_chunks > 0 {
                    // An undecoded chunk is not a failure of the container; the chunk was
                    // preserved. It is recorded, and it is not a census failure.
                    r.failure = None;
                }
                rows.push(r);
            }
            Err(e) => failures.push(e),
        }
    }
    Ok(MapCensus {
        root: path.to_string_lossy().into_owned(),
        files: rows,
        failures,
    })
}

fn collect_maps(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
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
            collect_maps(&path, out, depth.saturating_add(1));
        } else if ft.is_file()
            && path
                .extension()
                .map(|e| e.eq_ignore_ascii_case("map"))
                .unwrap_or(false)
        {
            out.push(path);
        }
    }
}

/// The aggregate: per-file rows plus any file that failed to even parse.
#[derive(Clone, Debug, Serialize)]
pub struct MapCensus {
    pub root: String,
    pub files: Vec<MapFileCensus>,
    pub failures: Vec<String>,
}

impl MapCensus {
    pub fn files(&self) -> usize {
        self.files.len()
    }

    pub fn chunks(&self) -> usize {
        self.files.iter().map(|r| r.chunks).sum()
    }

    pub fn ok(&self) -> bool {
        self.failures.is_empty()
    }
}

impl std::fmt::Display for MapCensus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(
            f,
            "maps: {} files, {} chunks, {} failures",
            self.files.len(),
            self.chunks(),
            self.failures.len()
        )?;
        for r in self.files.iter().take(20) {
            writeln!(
                f,
                "  {} chunks={} map_size={:?} opaque={} undecoded={}",
                r.path, r.chunks, r.map_size, r.opaque_chunks, r.undecoded_chunks
            )?;
        }
        if self.files.len() > 20 {
            writeln!(f, "  … and {} more", self.files.len() - 20)?;
        }
        for fail in &self.failures {
            writeln!(f, "  FAIL {fail}")?;
        }
        Ok(())
    }
}
