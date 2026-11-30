// SPDX-License-Identifier: GPL-3.0-or-later
//! The map project format (`docs/EDITOR-FORMATS.md`): split → join is byte-identical, an edit
//! re-encodes only its chunk, the files round-trip, and a broken project is refused.
//!
//! The corpus test skips when `SPELLFORCE_CORPUS` is unset or not a directory.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};

use sf_map::project::{
    join, split, EntityRecords, Home, LayoutEntry, Project, ProjectError, PROJECT_FORMAT_VERSION,
};
use sf_map::MapDocument;

fn zlib(data: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

/// A v3 map container from `(id, compressed, version, payload)` chunks, built by hand.
fn container(chunks: &[(u32, bool, u16, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&0xDD72_DD12u32.to_le_bytes());
    out.extend_from_slice(&3u32.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&(chunks.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    for (id, compressed, version, payload) in chunks {
        let (stored, flags, inflated) = if *compressed {
            (zlib(payload), 1u16, payload.len() as u32)
        } else {
            (payload.clone(), 0u16, 0u32)
        };
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&(stored.len() as u32).to_le_bytes());
        out.extend_from_slice(&version.to_le_bytes());
        out.extend_from_slice(&inflated.to_le_bytes());
        out.extend_from_slice(&stored);
    }
    out
}

/// A synthetic map with every project home and every fallback: terrain chunks (one compressed),
/// placement chunks of each framing (one compressed), an opaque chunk, an undocumented id, and a
/// unit chunk of a version the project does not model.
fn synthetic_map() -> Vec<u8> {
    let side: u16 = 4;
    let mut tiles = side.to_le_bytes().to_vec();
    tiles.push(0);
    tiles.extend((0..16u8).map(|i| i % 7));
    let mut chunks: Vec<(u32, bool, u16, Vec<u8>)> = vec![(0x2, true, 6, tiles)];
    for row in 0..4u16 {
        let p: Vec<u8> = (0..side)
            .flat_map(|x| (100 + row * 10 + x).to_le_bytes())
            .collect();
        chunks.push(((u32::from(row) << 16) | 0x6, false, 1, p));
    }
    // 0xB v3: two starting buildings of 11 bytes.
    chunks.push((0xB, false, 3, (0..22u8).collect()));
    // 0xC v5: two units of 14 bytes, compressed.
    chunks.push((0xC, true, 5, (10..38u8).collect()));
    // 0x1D v6: one world object of 16 bytes.
    chunks.push((0x1D, false, 6, (0..16u8).collect()));
    // 0x1E: one monument (9 bytes); 0x23: one portal (8 bytes).
    chunks.push((0x1E, false, 1, vec![1, 0, 2, 0, 0x01, 0x03, 0, 0, 9]));
    chunks.push((0x23, false, 1, vec![3, 0, 3, 0, 7, 0, 8, 0]));
    // 0x28: u8 count + one 7-byte region; 0x37: u32 count + one 8-byte start point.
    chunks.push((0x28, false, 1, vec![1, 1, 2, 3, 4, 5, 6, 7]));
    let mut starts = 1u32.to_le_bytes().to_vec();
    starts.extend([2, 0, 2, 0, 1, 0, 0, 0]);
    chunks.push((0x37, false, 1, starts));
    // 0x2E: two clan ids.
    chunks.push((0x2E, false, 1, vec![2, 1, 4]));
    // Carried verbatim: an opaque block, an undocumented id, a unit chunk of version 9.
    chunks.push((0x3B, false, 1, vec![0xAB; 48]));
    chunks.push((0x99, true, 2, vec![0x5A; 40]));
    chunks.push((0xC, false, 9, vec![0xEE; 15]));
    container(&chunks)
}

fn split_source(source: &[u8]) -> Project {
    let doc = MapDocument::parse(source).unwrap();
    split(&doc, source).unwrap()
}

#[test]
fn a_synthetic_map_splits_and_joins_byte_identically() {
    let source = synthetic_map();
    let project = split_source(&source);
    let e = &project.entities;
    assert_eq!(e.format_version, PROJECT_FORMAT_VERSION);
    assert_eq!(e.layout.len(), 16);
    let homes = |h: Home| e.layout.iter().filter(|l| l.home == h).count();
    assert_eq!(homes(Home::Terrain), 5);
    assert_eq!(homes(Home::Entities), 8);
    // 0x3B, 0x99 and the version-9 unit chunk; the pristine copy of the compressed unit chunk
    // lives in the extra container but is not a layout entry
    assert_eq!(homes(Home::Extra), 3);
    // the compressed unit chunk keeps its original stored bytes in the extra container
    let units = e
        .chunks
        .iter()
        .find(|c| matches!(c.body, EntityRecords::Units(_)))
        .unwrap();
    assert!(units.pristine.is_some());
    // the version-9 unit chunk is carried verbatim, with its reason
    assert_eq!(e.verbatim_placements.len(), 1);
    assert_eq!(e.verbatim_placements[0].version, 9);
    assert!(project.script.is_none());

    assert_eq!(join(&project).unwrap(), source);
}

#[test]
fn editing_a_unit_reencodes_only_that_chunk() {
    let source = synthetic_map();
    let before = MapDocument::parse(&source).unwrap();
    let mut project = split(&before, &source).unwrap();
    let units = project
        .entities
        .chunks
        .iter_mut()
        .find(|c| matches!(c.body, EntityRecords::Units(_)))
        .unwrap();
    if let EntityRecords::Units(records) = &mut units.body {
        records[0].x = 3;
        records[0].unit = 0x0123;
    }
    let out = join(&project).unwrap();
    assert_ne!(out, source);
    let after = MapDocument::parse(&out).unwrap();
    assert_eq!(after.chunks.len(), before.chunks.len());
    for (a, b) in after.chunks.iter().zip(&before.chunks) {
        assert_eq!((a.id, a.version, a.flags), (b.id, b.version, b.flags));
        if a.base_id == 0xC && a.version == 5 {
            assert_ne!(a.payload, b.payload);
            assert_eq!(a.payload.len(), b.payload.len());
        } else {
            assert_eq!(a.payload, b.payload, "chunk 0x{:08x} changed", a.id);
        }
    }
    let first = &after.views.objects[0];
    assert_eq!((first.w0, first.w3), (3, 0x0123));
}

#[test]
fn a_starting_building_edit_round_trips_through_json() {
    let source = synthetic_map();
    let mut project = split_source(&source);
    let json = project.entities.to_json().unwrap();
    assert!(json.contains("\"kind\": \"starting_buildings\""));
    let mut entities = sf_map::project::Entities::from_json(&json).unwrap();
    assert_eq!(entities, project.entities);
    let buildings = entities
        .chunks
        .iter_mut()
        .find(|c| matches!(c.body, EntityRecords::StartingBuildings(_)))
        .unwrap();
    if let EntityRecords::StartingBuildings(records) = &mut buildings.body {
        records[1].race = Some(4);
    }
    project.entities = entities;
    let out = join(&project).unwrap();
    let doc = MapDocument::parse(&out).unwrap();
    assert_eq!(doc.views.creos[1].c, Some(4));
}

#[test]
fn the_project_files_round_trip_on_disk() {
    let source = synthetic_map();
    let mut project = split_source(&source);
    project.script = Some("-- map script\n".into());
    let dir = std::env::temp_dir().join(format!("sfmap-project-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let stem = dir.join("synthetic");
    project.save(&stem).unwrap();
    let loaded = Project::load(&stem).unwrap();
    assert_eq!(loaded, project);
    assert_eq!(join(&loaded).unwrap(), source);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_broken_project_is_refused() {
    let source = synthetic_map();
    let mut project = split_source(&source);
    project.entities.layout.push(LayoutEntry {
        home: Home::Terrain,
        index: 999,
    });
    assert!(matches!(join(&project), Err(ProjectError::Layout(_))));

    let mut project = split_source(&source);
    project.entities.format_version = PROJECT_FORMAT_VERSION + 1;
    assert!(matches!(join(&project), Err(ProjectError::Version { .. })));

    let mut project = split_source(&source);
    project.extra = vec![1, 2, 3];
    assert!(matches!(join(&project), Err(ProjectError::Container(_))));
}

#[test]
fn a_document_from_other_bytes_is_refused() {
    let source = synthetic_map();
    let doc = MapDocument::parse(&source).unwrap();
    let other = container(&[(0x3B, false, 1, vec![0; 48])]);
    assert!(matches!(
        split(&doc, &other),
        Err(ProjectError::Mismatch(_))
    ));
}

// ---------------------------------------------------------------------------
// corpus
// ---------------------------------------------------------------------------

fn corpus_root() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

/// Every `.map` under the corpus's two map roots (`map`, `Editor\maps`), sorted.
fn corpus_maps() -> Vec<PathBuf> {
    let Some(corpus) = corpus_root() else {
        return Vec::new();
    };
    let mut files = Vec::new();
    for rel in ["map", "Editor\\maps"] {
        let root = corpus.join(rel);
        if root.is_dir() {
            collect(&root, &mut files, 0);
        }
    }
    files.sort();
    files
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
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
            collect(&path, out, depth + 1);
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

/// Every corpus map splits into a project and joins back byte for byte.
#[test]
fn every_corpus_map_splits_and_joins_byte_identically() {
    let maps = corpus_maps();
    if maps.is_empty() {
        println!("skip: corpus absent");
        return;
    }
    let mut identical = 0usize;
    let mut verbatim = 0usize;
    let mut failures = Vec::new();
    for path in &maps {
        let source = std::fs::read(path).unwrap();
        let doc = match MapDocument::parse(&source) {
            Ok(d) => d,
            Err(e) => {
                failures.push(format!("{}: parse: {e}", path.display()));
                continue;
            }
        };
        let project = match split(&doc, &source) {
            Ok(p) => p,
            Err(e) => {
                failures.push(format!("{}: split: {e}", path.display()));
                continue;
            }
        };
        for note in &project.entities.verbatim_placements {
            verbatim += 1;
            println!(
                "{}: chunk 0x{:08x} v{} verbatim: {}",
                path.display(),
                note.id,
                note.version,
                note.reason
            );
        }
        match join(&project) {
            Ok(out) if out == source => identical += 1,
            Ok(out) => failures.push(format!(
                "{}: differs ({} vs {} bytes)",
                path.display(),
                source.len(),
                out.len()
            )),
            Err(e) => failures.push(format!("{}: join: {e}", path.display())),
        }
    }
    println!(
        "project round-trip: {} maps, {identical} byte-identical, {verbatim} placement chunks \
         carried verbatim, {} failures",
        maps.len(),
        failures.len()
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
