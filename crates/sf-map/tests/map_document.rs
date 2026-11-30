// SPDX-License-Identifier: GPL-3.0-or-later
//! The M5 acceptance suite for the map reader: the golden map, the corpus census, the two
//! round-trips, and the preservation guarantees.
//!
//! Corpus tests skip when `SPELLFORCE_CORPUS` / `SPELLFORCE_INSTALL` is unset or not a
//! directory — the round-trip tests on the golden map run wherever it is found (env first,
//! then the known installation path).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_map::MapDocument;
use std::path::PathBuf;

fn corpus_root() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

/// `000_Greyfell.map` — the golden header and first descriptor (`docs/FORMATS.md` §6).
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

#[test]
fn golden_map_header_and_chunk_inventory() {
    let Some(path) = golden_map() else {
        println!("skip: golden map absent");
        return;
    };
    let bytes = std::fs::read(&path).unwrap();
    let doc = MapDocument::parse(&bytes).unwrap();
    let h = doc.header.expect("header");
    assert_eq!(h.magic, 0xDD72_DD12);
    assert_eq!(h.version, 3, "header count is informational; version is 3");
    assert_eq!(h.x, 1);
    assert_eq!(h.y, 205, "firstSessionChunkCount");
    assert_eq!(h.pad, 0);
    // The tile layer (chunk 0x2): 512², closure 3 + 512² = 262147.
    let hm = doc.views.tile_layer.as_ref().expect("tile layer view");
    assert_eq!(hm.map_size, 512);
    assert_eq!(hm.tiles.len(), 512 * 512);
    assert_eq!(doc.views.slots.len(), 512);
    // First descriptor, as documented: id 2, flags 1, size 0x9625, version 6.
    let first = doc.chunks.first().expect("a first chunk");
    assert_eq!(first.id, 0x2);
    assert_eq!(first.flags, 1, "compressed");
    assert_eq!(first.version, 6);
    assert!(doc.chunks.len() > 200, "the documented chunk set");
}

/// MAP-01: chunk `0x2` is the tile type and the `(row<<16)|6` rows are the heights. A height
/// field is smooth and takes many values; a tile layer is piecewise constant with few. On
/// Greyfell: 6,018 distinct heights (0..6,896) against 46 tile types.
#[test]
fn the_height_field_is_the_slot_rows_and_chunk_2_is_the_tile_layer() {
    let Some(path) = golden_map() else {
        println!("skip: golden map absent");
        return;
    };
    let doc = MapDocument::load(&path).unwrap();
    let size = doc.map_size().unwrap() as usize;
    let heights = doc.height_field().expect("a height field");
    let tiles = &doc.views.tile_layer.as_ref().unwrap().tiles;
    assert_eq!(heights.len(), size * size);

    let distinct = |v: &mut Vec<u32>| {
        v.sort_unstable();
        v.dedup();
        v.len()
    };
    let height_values = distinct(&mut heights.iter().map(|&h| u32::from(h)).collect());
    let tile_values = distinct(&mut tiles.iter().map(|&t| u32::from(t)).collect());
    assert!(height_values > 1000, "{height_values} distinct heights");
    assert!(
        tile_values < 256 && tile_values < height_values / 20,
        "{tile_values} tile types"
    );

    // Smoothness relative to the value range: the heights change by a small fraction of their
    // span between neighbours; the tile layer jumps between unrelated type ids.
    let rel_step = |get: &dyn Fn(usize) -> f64, span: f64| {
        let mut sum = 0.0;
        for y in 0..size {
            for x in 0..size - 1 {
                sum += (get(y * size + x) - get(y * size + x + 1)).abs();
            }
        }
        sum / (size * (size - 1)) as f64 / span
    };
    let h_span = f64::from(*heights.iter().max().unwrap());
    let t_span = f64::from(*tiles.iter().max().unwrap());
    let h_step = rel_step(&|i| f64::from(heights[i]), h_span);
    let t_step = rel_step(&|i| f64::from(tiles[i]), t_span);
    assert!(
        h_step < t_step,
        "height step {h_step:.4} vs tile step {t_step:.4} (relative)"
    );
}

#[test]
fn encode_from_source_is_byte_identical_and_raw_encode_round_trips() {
    let Some(path) = golden_map() else {
        println!("skip: golden map absent");
        return;
    };
    let bytes = std::fs::read(&path).unwrap();
    let doc = MapDocument::load(&path).unwrap();
    // Byte-identical re-emit (descriptors + original stored payloads).
    assert_eq!(
        MapDocument::encode_from_source(&bytes).unwrap(),
        bytes,
        "encode_from_source must be byte-identical"
    );
    // Raw re-encode re-parses to the same chunk ids and payloads.
    let re = MapDocument::parse(&doc.encode()).unwrap();
    assert_eq!(re.chunks.len(), doc.chunks.len());
    for (a, b) in re.chunks.iter().zip(&doc.chunks) {
        assert_eq!(a.id, b.id);
        assert_eq!(a.payload, b.payload, "chunk 0x{:x} payload differs", a.id);
    }
    // JSON round-trip: reloaded document has the same chunks, and the re-projected views
    // agree with the dumped ones (checked inside from_json).
    let reloaded = MapDocument::from_json(&doc.to_json()).unwrap();
    assert_eq!(reloaded.chunks.len(), doc.chunks.len());
}

/// Chunk `0x38` is `count × {u16 x, u16 y}` and nothing else: over the 181-map corpus every
/// payload closes exactly on a **4-byte** stride, every record's `(x, y)` is inside the map's own
/// side, and no cell repeats. The control is the stride that would be right if the chunk were
/// count-prefixed or 5 bytes like `0x3C`: reading the same bytes 1 off puts four records in five
/// out of grid, so the 4-byte reading is measured, not assumed.
///
/// (`evidence/wave-ab-09-gap.md` §1. Wave AA decoded `0x3C` as `{u32 count}` + `count × 5` and the
/// same mistake here is tempting because both chunks are called "flagged cells"; there is no
/// count prefix: the first `u32` of `AutoTextureExample.map`'s 4-byte payload is the cell
/// `(40, 28)`, not a record count.)
#[test]
fn flagged_cell_payloads_close_on_a_four_byte_stride() {
    let Some(corpus) = corpus_root() else {
        println!("skip: corpus absent");
        return;
    };
    let mut roots = Vec::new();
    for rel in ["map", "Editor\\maps"] {
        let p = corpus.join(rel);
        if p.is_dir() {
            roots.push(p);
        }
    }
    let mut maps = 0usize;
    let mut with_chunk = 0usize;
    let mut chunks = 0usize;
    let mut records = 0usize;
    let mut in_grid = 0usize;
    let mut duplicate_cells = 0usize;
    let mut off_stride_in_grid = 0usize;
    let mut off_stride_total = 0usize;
    let mut count_prefix_matches = 0usize;
    let mut not_multiple_of_8 = 0usize;
    let mut seen_files = std::collections::BTreeSet::new();
    for root in &roots {
        let census = sf_map::census(root).expect("census");
        for row in &census.files {
            if !seen_files.insert(row.path.clone()) {
                continue;
            }
            maps += 1;
            let doc = MapDocument::load(std::path::Path::new(&row.path)).expect("load");
            let Some(heightmap) = doc.views.tile_layer.as_ref() else {
                continue;
            };
            let side = u32::from(heightmap.map_size);
            let mut cells = std::collections::BTreeSet::new();
            let mut chunk_count = 0usize;
            for chunk in &doc.chunks {
                if chunk.id & 0xFFFF != 0x38 {
                    continue;
                }
                chunk_count += 1;
                let payload = &chunk.payload;
                assert_eq!(
                    payload.len() % 4,
                    0,
                    "{}: a 0x38 payload of {} B does not close on 4-byte records",
                    row.path,
                    payload.len()
                );
                for at in (0..payload.len().saturating_sub(3)).step_by(4) {
                    let x = u32::from(u16::from_le_bytes([payload[at], payload[at + 1]]));
                    let y = u32::from(u16::from_le_bytes([payload[at + 2], payload[at + 3]]));
                    records += 1;
                    if x < side && y < side {
                        in_grid += 1;
                    }
                    if !cells.insert((x, y)) {
                        duplicate_cells += 1;
                    }
                }
                // Null 1: if the chunk were count-prefixed like `0x3C` (`{u32 count}` then
                // `count × 4`), the first `u32` would have to equal `(len - 4) / 4`.
                if payload.len() >= 4 {
                    let count =
                        u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]);
                    if u64::from(count) == (payload.len() as u64 - 4) / 4 {
                        count_prefix_matches += 1;
                    }
                }
                // Null 2: an 8-byte record (`{u16 x, u16 y, u16, u16}`) cannot even close on a
                // payload whose length is not a multiple of 8.
                if payload.len() % 8 != 0 {
                    not_multiple_of_8 += 1;
                }
                // Null 3: the same bytes read one byte off, the way a `{u8 value, u16 x, u16 y}`
                // record (0x3C's layout) would.
                for at in (1..payload.len().saturating_sub(4)).step_by(5) {
                    let x = u32::from(u16::from_le_bytes([payload[at + 1], payload[at + 2]]));
                    let y = u32::from(u16::from_le_bytes([payload[at + 3], payload[at + 4]]));
                    off_stride_total += 1;
                    if x < side && y < side {
                        off_stride_in_grid += 1;
                    }
                }
            }
            if chunk_count > 0 {
                with_chunk += 1;
                assert_eq!(chunk_count, 1, "{}: one 0x38 chunk per map", row.path);
            }
            chunks += chunk_count;
        }
    }
    println!(
        "0x38: {maps} maps, {with_chunk} carry the chunk ({chunks} chunks), {records} records, \
         {in_grid} in grid, {duplicate_cells} duplicate cells; nulls: {count_prefix_matches} \
         count-prefix matches, {not_multiple_of_8} payloads not a multiple of 8, the 5-byte/ \
         off-by-one read puts {off_stride_in_grid} of {off_stride_total} in grid"
    );
    assert_eq!(maps, 181, "the documented map census");
    assert_eq!(records, 78_477, "the 0x38 record total");
    assert_eq!(in_grid, records, "every record is a cell of its own map");
    assert_eq!(duplicate_cells, 0, "the list names no cell twice");
    assert_eq!(
        count_prefix_matches, 0,
        "the chunk is not count-prefixed the way 0x3C is"
    );
    assert!(
        not_multiple_of_8 > 0,
        "an 8-byte record reading is structurally impossible for some payload"
    );
    assert!(
        off_stride_in_grid * 5 < off_stride_total * 3,
        "the off-by-one stride must not reproduce the list: {off_stride_in_grid} of \
         {off_stride_total} in grid"
    );
}

/// Both flagged-cell lists are **raster-ordered**: strictly increasing in `(y, x)`.
///
/// (Wave AM, `evidence/wave-am-04-38.md`.) This is the *closure* argument for the 4-byte stride
/// that `flagged_cell_payloads_close_on_a_four_byte_stride` pins: a mis-stride read still lands in
/// the grid, but it cannot land in sorted order. Over the 181-map corpus the `0x38` list is
/// strictly increasing on **181 / 181** maps (78,477 records) and the `0x2A` list on **123**
/// (140,335 records), with **0** inversions in either. That is what lets the two chunks be read
/// as *the map's two raster-scanned per-cell flag lists* — the editor writes the cells of each
/// flag in scan order — and not as arbitrary cell sets.
///
/// The control is run outside the suite and recorded in the evidence file: the same bytes read
/// two bytes off break the order on every map that carries a list, which is why the check can
/// fail rather than only ever confirm.
#[test]
fn the_flagged_cell_lists_are_raster_ordered() {
    let Some(corpus) = corpus_root() else {
        println!("skip: corpus absent");
        return;
    };
    let mut roots = Vec::new();
    for rel in ["map", "Editor\\maps"] {
        let p = corpus.join(rel);
        if p.is_dir() {
            roots.push(p);
        }
    }
    let mut maps = 0usize;
    let mut maps_38 = 0usize;
    let mut maps_38_with_records = 0usize;
    let mut records_38 = 0usize;
    let mut inversions_38 = 0usize;
    let mut maps_2a_with_records = 0usize;
    let mut records_2a = 0usize;
    let mut inversions_2a = 0usize;
    let mut seen_files = std::collections::BTreeSet::new();
    for root in &roots {
        let census = sf_map::census(root).expect("census");
        for row in &census.files {
            if !seen_files.insert(row.path.clone()) {
                continue;
            }
            maps += 1;
            let doc = MapDocument::load(std::path::Path::new(&row.path)).expect("load");
            let carries_38 = doc.chunks.iter().any(|c| c.id & 0xFFFF == 0x38);
            if carries_38 {
                maps_38 += 1;
            }
            for (cells, inversions) in [
                (&doc.views.flagged_cells, &mut inversions_38),
                (&doc.views.bridge_cells, &mut inversions_2a),
            ] {
                for pair in cells.windows(2) {
                    let (a, b) = (pair[0], pair[1]);
                    // Strictly increasing in `(y, x)`: the raster order of the editor's scan.
                    if (a.y, a.x) >= (b.y, b.x) {
                        *inversions += 1;
                    }
                }
            }
            if !doc.views.flagged_cells.is_empty() {
                maps_38_with_records += 1;
            }
            records_38 += doc.views.flagged_cells.len();
            if !doc.views.bridge_cells.is_empty() {
                maps_2a_with_records += 1;
            }
            records_2a += doc.views.bridge_cells.len();
        }
    }
    println!(
        "raster order: {maps} maps, {maps_38} carry a 0x38 chunk ({maps_38_with_records} with \
         records, {records_38} records, {inversions_38} inversions); 0x2A: \
         {maps_2a_with_records} maps with records, {records_2a} records, {inversions_2a} inversions"
    );
    assert_eq!(maps, 181, "the documented map census");
    assert_eq!(maps_38, 181, "one 0x38 chunk per map");
    assert_eq!(maps_38_with_records, 179, "two of the payloads are empty");
    assert_eq!(records_38, 78_477, "the 0x38 record total");
    assert_eq!(
        inversions_38, 0,
        "the 0x38 list is strictly increasing in (y, x)"
    );
    assert_eq!(records_2a, 140_335, "the 0x2A record total");
    assert_eq!(
        inversions_2a, 0,
        "the 0x2A list is strictly increasing in (y, x)"
    );
}

/// `0x3C`'s value byte is a **two-bit cell state**, not a brush mode (Wave AE,
/// `evidence/wave-ae-map.md`): the value equals `((flag_word >> 2) & 3)` of the save lane the map
/// is played with, for **1,274,704 / 1,302,473 = 97.87 %** of cell occurrences over 683 lanes.
///
/// This test is the lane-free half of that finding - the **closure** the decode has to satisfy to
/// be a reading rather than a fit: every one of the corpus's `0x3C` records carries one of the
/// three **non-zero** states (74,494 × `1`, 11,340 × `2`, 77,662 × `3`), so the sparse list never
/// writes the state whose value would be `0`; every record lands in its own map's grid and no cell
/// is named twice; the chunk is version 1 wherever it appears, and no payload fails to close on
/// `4 + 5·count` (a failure would leave the chunk preserved in `undecoded`, which is asserted
/// against here).
///
/// The control is run outside the suite and recorded in the evidence file: with one value byte of
/// one map planted to `7` in a throwaway corpus, this test fails on the planted record - not on a
/// count - which is what makes the three-value assertion a check rather than a tautology.
#[test]
fn cell_patch_values_close_over_three_non_zero_states() {
    let Some(corpus) = corpus_root() else {
        println!("skip: corpus absent");
        return;
    };
    let mut roots = Vec::new();
    for rel in ["map", "Editor\\maps"] {
        let p = corpus.join(rel);
        if p.is_dir() {
            roots.push(p);
        }
    }
    let mut files = 0usize;
    let mut chunks = 0usize;
    let mut records = 0usize;
    let mut hist = [0usize; 4];
    let mut in_grid = 0usize;
    let mut duplicates = 0usize;
    let mut versions: std::collections::BTreeSet<u16> = std::collections::BTreeSet::new();
    let mut seen_files = std::collections::BTreeSet::new();
    for root in &roots {
        let census_map = sf_map::census(root).expect("census");
        for row in &census_map.files {
            if !seen_files.insert(row.path.clone()) {
                continue;
            }
            files += 1;
            let doc = MapDocument::load(std::path::Path::new(&row.path)).expect("load");
            let side = u32::from(doc.map_size().unwrap_or(0));
            for chunk in &doc.chunks {
                if chunk.id & 0xFFFF != 0x3C {
                    continue;
                }
                chunks += 1;
                versions.insert(chunk.version);
            }
            assert!(
                !doc.views
                    .undecoded
                    .iter()
                    .any(|c| c.chunk_id & 0xFFFF == 0x3C),
                "{}: a 0x3C payload did not close on 4 + 5*count",
                row.path
            );
            let mut cells = std::collections::BTreeSet::new();
            for patch in &doc.views.cell_patches {
                records += 1;
                // The closure: three non-zero states only. A value outside them (a mod's, or a
                // planted one) fails *here*, on the record, with the record named.
                let state = patch.state().unwrap_or_else(|| {
                    panic!(
                        "{}: value {} at ({}, {}) is not one of the three measured states",
                        row.path, patch.value, patch.x, patch.y
                    )
                });
                assert!(
                    state.blocked || state.bit3,
                    "{}: value {} at ({}, {}) is the both-clear state, which the chunk never carries",
                    row.path,
                    patch.value,
                    patch.x,
                    patch.y
                );
                // The two bits are the value's own bits, in order.
                assert_eq!(state.blocked, patch.value & 1 == 1);
                assert_eq!(state.bit3, patch.value & 2 == 2);
                hist[(patch.value & 3) as usize] += 1;
                let x = u32::from(patch.x);
                let y = u32::from(patch.y);
                if x < side && y < side {
                    in_grid += 1;
                }
                if !cells.insert((patch.x, patch.y)) {
                    duplicates += 1;
                }
            }
        }
    }
    println!(
        "0x3C: {files} maps, {chunks} chunks (versions {versions:?}), {records} records, \
         {in_grid} in grid, {duplicates} duplicate cells, values 1/2/3 = {}/{}/{}",
        hist[1], hist[2], hist[3]
    );
    assert_eq!(files, 181, "the documented map census");
    assert_eq!(chunks, 67, "one 0x3C chunk per map that carries it");
    assert_eq!(versions.len(), 1, "every 0x3C chunk is version 1");
    assert_eq!(records, 163_496, "the record total Wave AA decoded");
    assert_eq!(in_grid, records, "every record is a cell of its own map");
    assert_eq!(duplicates, 0, "the list names no cell twice");
    assert_eq!(hist[0], 0, "value 0 - the both-clear state - never occurs");
    assert_eq!(hist[1], 74_494, "value 1: blocked, no flag bit 3");
    assert_eq!(hist[2], 11_340, "value 2: flag bit 3, not blocked");
    assert_eq!(hist[3], 77_662, "value 3: both");
}

#[test]
fn corpus_181_maps_decode_with_preserved_remainder_blocks() {
    let Some(corpus) = corpus_root() else {
        println!("skip: corpus absent");
        return;
    };
    // The documented census is 181 files: 158 under `map` + 23 editor samples under
    // `Editor\maps`. Both are game-format maps.
    let mut roots = Vec::new();
    for rel in ["map", "Editor\\maps"] {
        let p = corpus.join(rel);
        if p.is_dir() {
            roots.push(p);
        }
    }
    let mut files = 0usize;
    let mut chunks = 0usize;
    let mut hist = std::collections::BTreeMap::new();
    let mut undecoded = 0usize;
    for root in &roots {
        let c = sf_map::census(root).expect("census");
        assert!(
            c.ok(),
            "corpus failures in {}: {}",
            root.display(),
            c.failures.join("; ")
        );
        files += c.files();
        chunks += c.chunks();
        undecoded += c.files.iter().map(|f| f.undecoded_chunks).sum::<usize>();
        for f in &c.files {
            *hist.entry(f.map_size.unwrap_or(0)).or_insert(0) += 1;
        }
    }
    assert_eq!(
        files, 181,
        "the documented map census (158 map + 23 Editor)"
    );
    assert_eq!(chunks, 90_098, "the documented chunk total");
    // The documented size histogram: 152×512², 27×256², 2×1024².
    assert_eq!(hist.get(&512).copied().unwrap_or(0), 152);
    assert_eq!(hist.get(&256).copied().unwrap_or(0), 27);
    assert_eq!(hist.get(&1024).copied().unwrap_or(0), 2);
    // Older-version `0x1D` payloads are preserved undecoded (counted, never a failure).
    println!(
        "map census: 181 files, 90,098 chunks, histogram {hist:?}, {undecoded} undecoded preserved"
    );
    assert!(undecoded < 200, "old-version 0x1D preservation only");
}

#[test]
fn truncated_and_corrupt_inputs_are_errors_not_panics() {
    let bytes = match golden_map() {
        Some(p) => std::fs::read(p).unwrap(),
        None => return,
    };
    // Truncated at several points: never a panic, always a Parse error.
    for cut in [10usize, 30, 1000, 60_000, bytes.len() - 1] {
        if cut >= bytes.len() {
            continue;
        }
        let r = MapDocument::parse(bytes.get(..cut).unwrap_or(&[]));
        assert!(r.is_err(), "truncation at {cut} must fail");
    }
    // A corrupted height byte (a data bit flip inside a payload) must not panic: the
    // document still decodes — payload corruption is the format's business.
    let mut mutated = bytes.clone();
    let mid = mutated.len() / 2;
    if let Some(b) = mutated.get_mut(mid) {
        *b ^= 0xff;
    }
    let r = MapDocument::parse(&mutated);
    assert!(r.is_ok() || r.is_err(), "no panic on a byte flip");
    // A bad magic is a clean error.
    let mut bad = bytes.clone();
    if bad.len() > 4 {
        bad[0] ^= 0xff;
    }
    assert!(MapDocument::parse(&bad).is_err());
}

#[test]
fn base64_round_trips_and_rejects_junk() {
    use sf_map::base64;
    let data: Vec<u8> = (0..=255u8).collect();
    let enc = base64::encode(&data);
    assert_eq!(base64::decode(&enc).unwrap(), data);
    // Boundary lengths incl. multi-MB payloads (the scatter grid is 1 MB) — the encode loop
    // must not append a phantom group for lengths divisible by 3.
    for len in [0usize, 1, 2, 3, 4, 5, 1023, 1024, 1_048_576, 1_048_579] {
        let mut v = Vec::with_capacity(len);
        let mut s: u64 = 0x1234_5678;
        for _ in 0..len {
            s = s.wrapping_mul(6364136223846793005).wrapping_add(1);
            v.push((s >> 33) as u8);
        }
        assert_eq!(base64::decode(&base64::encode(&v)).unwrap(), v, "len {len}");
    }
    for bad in ["!!!", "abc", "ab==cd"] {
        assert!(base64::decode(bad).is_err(), "{bad} must be rejected");
    }
}
