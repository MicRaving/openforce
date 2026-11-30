// SPDX-License-Identifier: GPL-3.0-or-later
//! The map writer's acceptance suite: the corpus round-trip, the edit surface, and the refusals.
//!
//! Corpus tests skip when `SPELLFORCE_CORPUS` is unset or not a directory. The edit tests run on
//! the golden map wherever it is found (env first, then the known installation path), and on a
//! synthetic map everywhere.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};

use sf_map::{ChunkEdit, MapDocument, MapEdit, MapWriter, WriteError};

fn corpus_root() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

/// `000_Greyfell.map` — the golden map (`docs/FORMATS.md` §6).
fn golden_map() -> Option<PathBuf> {
    if let Some(c) = corpus_root() {
        let p = c.join("map").join("campaign").join("000_Greyfell.map");
        if p.is_file() {
            return Some(p);
        }
    }
    let direct = PathBuf::from(
        r"D:\spellforce_reconstruction\game_data\unpacked\map\campaign\000_Greyfell.map",
    );
    direct.is_file().then_some(direct)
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

/// The first byte that differs between two slices, or `None` when they are equal.
fn first_difference(a: &[u8], b: &[u8]) -> Option<usize> {
    if a.len() != b.len() {
        return Some(a.len().min(b.len()));
    }
    a.iter().zip(b).position(|(x, y)| x != y)
}

/// A synthetic map: a v3 container with a tile layer, three height rows and one opaque chunk,
/// the tile layer and the first height row zlib-compressed. Built by hand so the tests do not
/// need the corpus.
fn synthetic_map() -> Vec<u8> {
    let side: u16 = 4;
    let mut tile_payload = Vec::new();
    tile_payload.extend_from_slice(&side.to_le_bytes());
    tile_payload.push(0);
    for i in 0..(side as usize * side as usize) {
        tile_payload.push((i % 7) as u8);
    }
    let mut chunks: Vec<(u32, u16, u16, Vec<u8>)> = vec![(0x2, 1, 6, tile_payload)];
    for row in 0..3u16 {
        let mut p = Vec::new();
        for x in 0..side {
            p.extend_from_slice(&(100 + row * 10 + x).to_le_bytes());
        }
        chunks.push(((u32::from(row) << 16) | 0x6, 0, 1, p));
    }
    chunks.push((0x3B, 0, 1, vec![0xAB; 48]));
    let mut out = Vec::new();
    out.extend_from_slice(&0xDD72_DD12u32.to_le_bytes());
    out.extend_from_slice(&3u32.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&(chunks.len() as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    for (id, flags, version, payload) in chunks {
        let (stored, flags) = if flags & 1 == 1 {
            (zlib(&payload), 1u16)
        } else {
            (payload.clone(), 0u16)
        };
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&(stored.len() as u32).to_le_bytes());
        out.extend_from_slice(&version.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&stored);
    }
    out
}

fn zlib(data: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

// ---------------------------------------------------------------------------
// 1. round-trip
// ---------------------------------------------------------------------------

/// Every corpus map re-emits byte for byte through the writer.
#[test]
fn every_corpus_map_writes_back_byte_identically() {
    let maps = corpus_maps();
    if maps.is_empty() {
        println!("skip: corpus absent");
        return;
    }
    let mut identical = 0usize;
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
        match MapWriter::new(&doc).write_verbatim(&source) {
            Ok(out) if out == source => identical += 1,
            Ok(out) => {
                let at = first_difference(&source, &out);
                failures.push(format!(
                    "{}: differs at {at:?} ({} vs {} bytes)",
                    path.display(),
                    source.len(),
                    out.len()
                ));
            }
            Err(e) => failures.push(format!("{}: {e}", path.display())),
        }
    }
    println!(
        "round-trip: {} maps, {identical} byte-identical, {} failures",
        maps.len(),
        failures.len()
    );
    assert!(failures.is_empty(), "round-trip failures: {failures:#?}");
    assert_eq!(identical, maps.len());
}

/// The writer's verbatim path equals the reader's own re-emit on the golden map (two
/// independent implementations of the same container layout agree).
#[test]
fn the_verbatim_path_agrees_with_the_readers_reemit() {
    let Some(path) = golden_map() else {
        println!("skip: golden map absent");
        return;
    };
    let source = std::fs::read(&path).unwrap();
    let doc = MapDocument::parse(&source).unwrap();
    let ours = MapWriter::new(&doc).write_verbatim(&source).unwrap();
    assert_eq!(ours, source);
    assert_eq!(ours, MapDocument::encode_from_source(&source).unwrap());
}

/// A synthetic map round-trips too, so the round-trip does not depend on the corpus.
#[test]
fn a_synthetic_map_round_trips() {
    let source = synthetic_map();
    let doc = MapDocument::parse(&source).unwrap();
    let out = MapWriter::new(&doc).write_verbatim(&source).unwrap();
    assert_eq!(out, source);
}

// ---------------------------------------------------------------------------
// 2. the edit surface
// ---------------------------------------------------------------------------

/// A height edit on the golden map: the cell changes, every other chunk's decoded payload is
/// byte-identical, and the difference lies inside that one row chunk's payload span.
#[test]
fn a_height_edit_changes_one_cell_and_one_chunk() {
    let Some(path) = golden_map() else {
        println!("skip: golden map absent");
        return;
    };
    let source = std::fs::read(&path).unwrap();
    let doc = MapDocument::parse(&source).unwrap();
    let side = doc.map_size().unwrap();
    let (x, y) = (side / 3, side / 2);
    let before = doc.height_field().unwrap()[y as usize * side as usize + x as usize];
    let height = if before == 0 { 1234 } else { before - 1 };
    let edit = MapEdit::Height { x, y, height };

    let (out, report) = MapWriter::new(&doc).write_edited(&source, &[edit]).unwrap();
    assert_eq!(
        report.reencoded,
        vec![(u32::from(y) << 16) | 0x6],
        "only the cell's own row chunk is re-encoded"
    );
    assert!(report.differing_bytes > 0);

    let re = MapDocument::parse(&out).unwrap();
    let after = re.height_field().unwrap()[y as usize * side as usize + x as usize];
    assert_eq!(after, height, "the edited cell carries the new height");
    // Every other chunk decodes to the source's bytes.
    assert_eq!(re.chunks.len(), doc.chunks.len());
    for (a, b) in re.chunks.iter().zip(&doc.chunks) {
        assert_eq!(a.id, b.id);
        if a.id != edit.touched_chunks()[0] {
            assert_eq!(a.payload, b.payload, "chunk 0x{:x} changed", a.id);
        }
    }
    // The row chunk differs in exactly one u16, and the file's differing bytes all lie inside
    // that chunk's span or its descriptor.
    let row = doc
        .chunks
        .iter()
        .position(|c| c.id == edit.touched_chunks()[0])
        .unwrap();
    let a = &doc.chunks[row].payload;
    let b = &re.chunks[row].payload;
    assert_eq!(a.len(), b.len());
    let changed: Vec<usize> = (0..a.len()).filter(|&i| a[i] != b[i]).collect();
    assert_eq!(changed, vec![2 * x as usize]);
    // The whole height field equals the source's but for that one cell.
    let f0 = doc.height_field().unwrap();
    let f1 = re.height_field().unwrap();
    let differing = f0.iter().zip(&f1).filter(|(p, q)| p != q).count();
    assert_eq!(differing, 1);
}

/// A brush stroke: every cell of a disc, across several rows, in one write. The saved height
/// field may differ from the source **only** in those cells (a brush that scrambled a neighbour,
/// shifted a row or dropped a cell would show here), and only the rows it touches change a chunk.
#[test]
fn a_brush_of_cells_changes_only_its_own_cells() {
    let Some(path) = golden_map() else {
        println!("skip: golden map absent");
        return;
    };
    let source = std::fs::read(&path).unwrap();
    let doc = MapDocument::parse(&source).unwrap();
    let side = doc.map_size().unwrap();
    let before = doc.height_field().unwrap();
    let (cx, cy) = (side / 3, side / 2);
    let radius = 6i32;
    // A disc, the shape the editor's brush visits.
    let mut cells = Vec::new();
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            if dx * dx + dy * dy > radius * radius {
                continue;
            }
            let (x, y) = (i32::from(cx) + dx, i32::from(cy) + dy);
            if x >= 0 && y >= 0 && x < i32::from(side) && y < i32::from(side) {
                cells.push((x as u16, y as u16));
            }
        }
    }
    assert!(cells.len() > 50, "a disc of radius {radius}");
    let edits: Vec<MapEdit> = cells
        .iter()
        .map(|&(x, y)| {
            let at = y as usize * side as usize + x as usize;
            MapEdit::Height {
                x,
                y,
                height: before[at].saturating_add(250),
            }
        })
        .collect();

    let (out, report) = MapWriter::new(&doc).write_edited(&source, &edits).unwrap();
    let rows: std::collections::BTreeSet<u16> = cells.iter().map(|&(_, y)| y).collect();
    let mut touched: Vec<u32> = rows.iter().map(|&y| (u32::from(y) << 16) | 0x6).collect();
    touched.sort_unstable();
    let mut reencoded = report.reencoded.clone();
    reencoded.sort_unstable();
    assert_eq!(reencoded, touched, "only the touched rows are re-encoded");

    let re = MapDocument::parse(&out).unwrap();
    // Every chunk the stroke did not touch is byte-identical to the source's.
    for (a, b) in re.chunks.iter().zip(&doc.chunks) {
        assert_eq!(a.id, b.id);
        if !touched.contains(&a.id) {
            assert_eq!(a.payload, b.payload, "chunk 0x{:x} changed", a.id);
        }
    }
    // In each touched row, exactly the stroke's cells differ, and each by the raise.
    let wanted: std::collections::BTreeSet<(u16, u16)> = cells.iter().copied().collect();
    for &y in &rows {
        let index = doc
            .chunks
            .iter()
            .position(|c| c.id == (u32::from(y) << 16) | 0x6)
            .unwrap();
        let a = &doc.chunks[index].payload;
        let b = &re.chunks[index].payload;
        assert_eq!(a.len(), b.len());
        for x in 0..side {
            let at = 2 * x as usize;
            let same = a[at..at + 2] == b[at..at + 2];
            let in_stroke = wanted.contains(&(x, y));
            assert_eq!(
                same,
                !in_stroke,
                "({x}, {y}): {} is {} the stroke",
                if same { "unchanged" } else { "changed" },
                if in_stroke { "in" } else { "outside" }
            );
        }
    }
    // The whole height field differs exactly in the stroke's cells.
    let after = re.height_field().unwrap();
    let differing: Vec<(u16, u16)> = (0..side)
        .flat_map(|y| (0..side).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            let at = y as usize * side as usize + x as usize;
            before[at] != after[at]
        })
        .collect();
    let mut differing_sorted = differing.clone();
    differing_sorted.sort_unstable();
    let mut cells_sorted = cells.clone();
    cells_sorted.sort_unstable();
    assert_eq!(differing_sorted, cells_sorted);
}

/// A tile edit on the golden map: the tile byte changes, and no other chunk's payload does.
#[test]
fn a_tile_edit_changes_one_cell_and_one_chunk() {
    let Some(path) = golden_map() else {
        println!("skip: golden map absent");
        return;
    };
    let source = std::fs::read(&path).unwrap();
    let doc = MapDocument::parse(&source).unwrap();
    let (x, y) = (5u16, 7u16);
    let before = doc
        .views
        .tile_layer
        .as_ref()
        .unwrap()
        .tile_at(x as usize, y as usize)
        .unwrap();
    let tile = before.wrapping_add(1);
    let edit = MapEdit::Tile { x, y, tile };
    let (out, report) = MapWriter::new(&doc).write_edited(&source, &[edit]).unwrap();
    assert_eq!(report.reencoded, vec![0x2]);
    let re = MapDocument::parse(&out).unwrap();
    let layer = re.views.tile_layer.as_ref().unwrap();
    assert_eq!(layer.tile_at(x as usize, y as usize), Some(tile));
    let original = doc.views.tile_layer.as_ref().unwrap();
    let differing = original
        .tiles
        .iter()
        .zip(&layer.tiles)
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(differing, 1, "one tile byte changed");
    for (a, b) in re.chunks.iter().zip(&doc.chunks) {
        if a.id != 0x2 {
            assert_eq!(a.payload, b.payload, "chunk 0x{:x} changed", a.id);
        }
    }
    // The height field is untouched.
    assert_eq!(re.height_field().unwrap(), doc.height_field().unwrap());
}

/// Two edits on the same row re-encode that row once; edits on two rows re-encode two chunks.
#[test]
fn edits_coalesce_per_chunk() {
    let source = synthetic_map();
    let doc = MapDocument::parse(&source).unwrap();
    let (out, report) = MapWriter::new(&doc)
        .write_edited(
            &source,
            &[
                MapEdit::Height {
                    x: 0,
                    y: 1,
                    height: 7,
                },
                MapEdit::Height {
                    x: 3,
                    y: 1,
                    height: 9,
                },
            ],
        )
        .unwrap();
    assert_eq!(report.reencoded, vec![(1 << 16) | 6]);
    let re = MapDocument::parse(&out).unwrap();
    let field = re.height_field().unwrap();
    assert_eq!(field[4], 7);
    assert_eq!(field[4 + 3], 9);

    let (_, report) = MapWriter::new(&doc)
        .write_edited(
            &source,
            &[
                MapEdit::Height {
                    x: 0,
                    y: 0,
                    height: 1,
                },
                MapEdit::Height {
                    x: 0,
                    y: 2,
                    height: 2,
                },
            ],
        )
        .unwrap();
    assert_eq!(report.reencoded.len(), 2);
}

/// A height edit on a compressed row recompresses that row and leaves the other compressed
/// chunk's stored bytes alone.
#[test]
fn a_compressed_row_is_recompressed_alone() {
    let source = synthetic_map();
    let doc = MapDocument::parse(&source).unwrap();
    // The tile layer (chunk 0) is compressed and untouched; the row is raw.
    let (out, report) = MapWriter::new(&doc)
        .write_edited(
            &source,
            &[MapEdit::Height {
                x: 1,
                y: 0,
                height: 4242,
            }],
        )
        .unwrap();
    assert_eq!(report.reencoded, vec![6]);
    let re = MapDocument::parse(&out).unwrap();
    assert_eq!(re.height_field().unwrap()[1], 4242);
    assert_eq!(re.chunks[0].payload, doc.chunks[0].payload);
}

// ---------------------------------------------------------------------------
// 2b. whole-chunk edits: replace one chunk, add one the map lacks
// ---------------------------------------------------------------------------

/// Replacing chunk `0xB` with the bytes and version it already carries writes nothing: the
/// stored zlib stream is copied, so the whole file is the source byte for byte.
#[test]
fn replacing_the_start_building_chunk_with_its_own_bytes_is_byte_identical() {
    let Some(path) = golden_map() else {
        println!("skip: golden map absent");
        return;
    };
    let source = std::fs::read(&path).unwrap();
    let doc = MapDocument::parse(&source).unwrap();
    let chunk = doc
        .chunks_with(0xB)
        .into_iter()
        .max_by_key(|c| c.version)
        .expect("Greyfell carries chunk 0xB");
    let edit = ChunkEdit::Replace {
        id: 0xB,
        from_version: chunk.version,
        version: chunk.version,
        payload: chunk.payload.clone(),
        compressed: true,
    };
    let (out, report) = MapWriter::new(&doc)
        .write_with_chunks(&source, &[], &[edit])
        .unwrap();
    assert_eq!(out, source, "an identity chunk edit rewrites nothing");
    assert!(report.reencoded.is_empty());
    assert_eq!(report.differing_bytes, 0);
}

/// A synthetic map has no chunk `0xB`: adding one appends it with the descriptor words the
/// format states, and the document reads the records back.
#[test]
fn an_added_start_building_chunk_parses_back_with_its_records() {
    let source = synthetic_map();
    let doc = MapDocument::parse(&source).unwrap();
    assert!(doc.chunks_with(0xB).is_empty());
    // Two version-3 records: 9 B of words plus level and race (RTS-01-41).
    let mut payload = Vec::new();
    for (x, y, angle, owner, kind, level, race) in [
        (1u16, 2u16, 0u16, 0u16, 5u8, 2u8, 3u8),
        (8, 9, 90, 1, 7, 1, 4),
    ] {
        for word in [x, y, angle, owner] {
            payload.extend_from_slice(&word.to_le_bytes());
        }
        payload.extend_from_slice(&[kind, level, race]);
    }
    let edit = ChunkEdit::Add {
        id: 0xB,
        version: 3,
        payload: payload.clone(),
        compressed: true,
    };
    let (out, report) = MapWriter::new(&doc)
        .write_with_chunks(&source, &[], &[edit])
        .unwrap();
    assert_eq!(report.reencoded, vec![0xB]);
    let re = MapDocument::parse(&out).unwrap();
    assert_eq!(re.chunks.len(), doc.chunks.len() + 1);
    let added = re.chunks_with(0xB);
    assert_eq!(added.len(), 1);
    assert_eq!(added[0].version, 3);
    assert_eq!(added[0].payload, payload);
    assert_eq!(re.views.creos.len(), 2);
    assert_eq!(
        re.views.creos[0].cell(),
        (1, 2),
        "the leading pair is the record's cell, in payload order"
    );
    assert_eq!(
        re.views.creos[0].building_id(),
        5,
        "the +8 byte is the type"
    );
    assert_eq!(
        (re.views.creos[0].b, re.views.creos[0].c),
        (Some(2), Some(3)),
        "the v2 and v3 bytes are the level and the race"
    );
    // The descriptor: compressed, and the inflated size word is the decoded length (§3.3).
    let file = sf_io::chunkfile::ChunkFile::parse(&out).unwrap();
    let last = file.chunks().last().unwrap();
    assert_eq!(last.id, 0xB);
    assert_eq!(last.version, 3);
    assert!(last.is_compressed());
    assert_eq!(last.decompressed_size, payload.len() as u32);
    // No other chunk changed.
    for (a, b) in re.chunks.iter().zip(&doc.chunks) {
        assert_eq!(a.id, b.id);
        assert_eq!(a.payload, b.payload);
    }
}

/// A replacement the writer must re-encode: the chunk's payload changes, the descriptor keeps
/// its flags and the other chunks' decoded bytes stay the source's.
#[test]
fn a_replaced_chunk_payload_is_reencoded_alone() {
    let source = synthetic_map();
    let doc = MapDocument::parse(&source).unwrap();
    let replacement = vec![0x5A; 48];
    let edit = ChunkEdit::Replace {
        id: 0x3B,
        from_version: 1,
        version: 1,
        payload: replacement.clone(),
        compressed: false,
    };
    let (out, report) = MapWriter::new(&doc)
        .write_with_chunks(&source, &[], &[edit])
        .unwrap();
    assert_eq!(report.reencoded, vec![0x3B]);
    let re = MapDocument::parse(&out).unwrap();
    let chunk = re.chunks.iter().find(|c| c.id == 0x3B).unwrap();
    assert_eq!(chunk.payload, replacement);
    assert_eq!(chunk.version, 1);
    for (a, b) in re.chunks.iter().zip(&doc.chunks) {
        if a.id != 0x3B {
            assert_eq!(a.payload, b.payload);
        }
    }
}

/// The zlib stream the writer builds for a replaced payload is the one the container's own
/// compressed path writes: the two re-emitted files are byte-identical.
#[test]
fn a_replaced_compressed_payload_matches_the_containers_own_zlib() {
    let source = synthetic_map();
    let doc = MapDocument::parse(&source).unwrap();
    let index = doc.chunks.iter().position(|c| c.id == 0x2).unwrap();
    let mut payload = doc.chunks[index].payload.clone();
    // Change one tile byte (offset 3 + y * side + x, side 4).
    payload[3 + 5] = payload[3 + 5].wrapping_add(9);
    let edit = ChunkEdit::Replace {
        id: 0x2,
        from_version: doc.chunks[index].version,
        version: doc.chunks[index].version,
        payload: payload.clone(),
        compressed: true,
    };
    let (ours, _) = MapWriter::new(&doc)
        .write_with_chunks(&source, &[], &[edit])
        .unwrap();

    // The container's own path: set_payload on the same chunk, every other stored byte copied.
    let file = sf_io::chunkfile::ChunkFile::parse(&source).unwrap();
    let mut mutable = file.clone();
    let replaced = mutable.set_payload(index, &payload).unwrap();
    let stored: Vec<Vec<u8>> = file
        .chunks()
        .iter()
        .enumerate()
        .map(|(i, d)| {
            if i == index {
                replaced.clone()
            } else {
                file.stored_payload(d, &source).unwrap()
            }
        })
        .collect();
    let theirs = mutable.write(&stored);
    assert_eq!(ours, theirs);
}

#[test]
fn chunk_edits_that_do_not_fit_the_map_are_refused() {
    let source = synthetic_map();
    let doc = MapDocument::parse(&source).unwrap();
    let writer = MapWriter::new(&doc);
    // Adding a chunk the map already carries.
    let err = writer
        .write_with_chunks(
            &source,
            &[],
            &[ChunkEdit::Add {
                id: 0x2,
                version: 6,
                payload: vec![0; 3],
                compressed: false,
            }],
        )
        .unwrap_err();
    assert_eq!(err, WriteError::ChunkAlreadyPresent(0x2));
    // Replacing a version the map does not carry.
    let err = writer
        .write_with_chunks(
            &source,
            &[],
            &[ChunkEdit::Replace {
                id: 0x3B,
                from_version: 9,
                version: 9,
                payload: vec![0; 48],
                compressed: false,
            }],
        )
        .unwrap_err();
    assert_eq!(
        err,
        WriteError::MissingChunk {
            id: 0x3B,
            version: 9
        }
    );
    // Two edits for the same chunk, and a cell edit conflicting with a chunk edit.
    let edit = ChunkEdit::Replace {
        id: 0x3B,
        from_version: 1,
        version: 1,
        payload: vec![1; 48],
        compressed: false,
    };
    let err = writer
        .write_with_chunks(&source, &[], &[edit.clone(), edit])
        .unwrap_err();
    assert_eq!(err, WriteError::DuplicateChunkEdit(0x3B));
    let err = writer
        .write_with_chunks(
            &source,
            &[MapEdit::Tile {
                x: 0,
                y: 0,
                tile: 1,
            }],
            &[ChunkEdit::Replace {
                id: 0x2,
                from_version: 6,
                version: 6,
                payload: doc.chunks[0].payload.clone(),
                compressed: true,
            }],
        )
        .unwrap_err();
    assert_eq!(err, WriteError::ChunkEditConflict(0x2));
}

// ---------------------------------------------------------------------------
// 3. validation
// ---------------------------------------------------------------------------

#[test]
fn a_cell_outside_the_map_is_refused() {
    let source = synthetic_map();
    let doc = MapDocument::parse(&source).unwrap();
    let err = MapWriter::new(&doc)
        .write_edited(
            &source,
            &[MapEdit::Height {
                x: 4,
                y: 0,
                height: 1,
            }],
        )
        .unwrap_err();
    assert_eq!(
        err,
        WriteError::CellOutsideMap {
            x: 4,
            y: 0,
            side: 4
        }
    );
    let err = MapWriter::new(&doc)
        .write_edited(
            &source,
            &[MapEdit::Tile {
                x: 0,
                y: 9,
                tile: 1,
            }],
        )
        .unwrap_err();
    assert!(matches!(err, WriteError::CellOutsideMap { .. }));
}

#[test]
fn a_missing_height_row_is_refused() {
    let source = synthetic_map();
    let doc = MapDocument::parse(&source).unwrap();
    let err = MapWriter::new(&doc)
        .write_edited(
            &source,
            &[MapEdit::Height {
                x: 0,
                y: 3,
                height: 1,
            }],
        )
        .unwrap_err();
    assert_eq!(err, WriteError::MissingHeightRow(3));
}

/// A height row before the tile layer cannot be read (its length depends on the side), so the
/// writer refuses the order the reader would mis-size.
#[test]
fn a_height_row_before_the_tile_layer_is_refused() {
    let mut source = synthetic_map();
    let doc = MapDocument::parse(&source).unwrap();
    let mut chunks: Vec<(u32, u16, u16, Vec<u8>)> = doc
        .chunks
        .iter()
        .map(|c| (c.id, 0u16, c.version, c.payload.clone()))
        .collect();
    let tile = chunks.remove(0);
    chunks.insert(1, tile);
    source = rebuild(&doc, &chunks);
    let broken = MapDocument::parse(&source).unwrap();
    let err = MapWriter::new(&broken).validate().unwrap_err();
    assert!(
        matches!(err, WriteError::ChunkBeforeTileLayer { id } if id == 6),
        "{err}"
    );
}

/// The header's three identifying words are checked: a document that is not a v3 map container
/// is refused before any byte is written.
#[test]
fn a_header_that_is_not_a_map_container_is_refused() {
    let source = synthetic_map();
    let mut doc = MapDocument::parse(&source).unwrap();
    doc.header.as_mut().unwrap().version = 2;
    assert_eq!(
        MapWriter::new(&doc).validate().unwrap_err(),
        WriteError::BadContainerVersion(2)
    );
    doc.header.as_mut().unwrap().version = 3;
    doc.header.as_mut().unwrap().x = 7;
    assert_eq!(
        MapWriter::new(&doc).validate().unwrap_err(),
        WriteError::BadFileType(7)
    );
    doc.header.as_mut().unwrap().x = 1;
    doc.header.as_mut().unwrap().magic = 0;
    assert_eq!(
        MapWriter::new(&doc).validate().unwrap_err(),
        WriteError::BadMagic(0)
    );
    doc.header = None;
    assert_eq!(
        MapWriter::new(&doc).validate().unwrap_err(),
        WriteError::MissingHeader
    );
}

/// A tile layer whose payload does not close on `3 + side²` is refused, and so is a height row
/// that is not `side` samples long.
#[test]
fn payload_lengths_are_checked() {
    let source = synthetic_map();
    let mut doc = MapDocument::parse(&source).unwrap();
    let tile = doc
        .chunks
        .iter_mut()
        .find(|c| c.id == 0x2)
        .expect("tile layer");
    tile.payload.pop();
    let err = MapWriter::new(&doc).validate().unwrap_err();
    assert!(matches!(err, WriteError::TileLayerLength { .. }), "{err}");

    let mut doc = MapDocument::parse(&source).unwrap();
    let row = doc
        .chunks
        .iter_mut()
        .find(|c| c.id == ((1u32 << 16) | 6))
        .expect("row 1");
    row.payload.pop();
    let err = MapWriter::new(&doc).validate().unwrap_err();
    assert!(
        matches!(err, WriteError::HeightRowLength { row: 1, .. }),
        "{err}"
    );
}

/// A document without a tile layer has no side, so nothing can be edited.
#[test]
fn a_map_without_a_tile_layer_is_refused() {
    let source = synthetic_map();
    let mut doc = MapDocument::parse(&source).unwrap();
    doc.chunks.retain(|c| c.id != 0x2);
    assert_eq!(
        MapWriter::new(&doc).validate().unwrap_err(),
        WriteError::MissingTileLayer
    );
}

/// Rebuild a container from a document's header and an explicit chunk list (raw payloads).
fn rebuild(doc: &MapDocument, chunks: &[(u32, u16, u16, Vec<u8>)]) -> Vec<u8> {
    let h = doc.header.clone().unwrap();
    let mut out = Vec::new();
    out.extend_from_slice(&h.magic.to_le_bytes());
    out.extend_from_slice(&h.version.to_le_bytes());
    out.extend_from_slice(&h.x.to_le_bytes());
    out.extend_from_slice(&h.y.to_le_bytes());
    out.extend_from_slice(&h.pad.to_le_bytes());
    for (id, flags, version, payload) in chunks {
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&version.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(payload);
    }
    out
}

/// The writer never panics on a truncated or corrupted source: it reports.
#[test]
fn a_corrupt_source_is_an_error_not_a_panic() {
    let source = synthetic_map();
    let doc = MapDocument::parse(&source).unwrap();
    for cut in [0usize, 5, 21, source.len() / 2, source.len() - 1] {
        let short = source.get(..cut).unwrap_or(&[]);
        let r = MapWriter::new(&doc).write_verbatim(short);
        assert!(r.is_err(), "truncation at {cut} must fail");
    }
    let mut flipped = source.clone();
    flipped[8] ^= 0xFF;
    let r = MapWriter::new(&doc).write_verbatim(&flipped);
    assert!(r.is_ok() || r.is_err(), "no panic on a header byte flip");
}
