// SPDX-License-Identifier: GPL-3.0-or-later
//! The `0x35` prefix: the map's **list of groups of labelled cells**.
//!
//! Chunk `0x35` was the last map chunk whose payload carried an `unknown` sub-layout: the raster's
//! framing closed (Wave AK), but the 40…160 B in front of it did not. This wave closes that
//! prefix and measures what it holds (`evidence/wave-an-04-mapleft.md`):
//!
//! * the prefix closes as `group*` with `group := u32 n, n × {u16 x, u16 y, u16 label_id}` plus two
//!   UTF-16 tags per record in v4 chunks — **121 of 121** payloads, **zero bytes left over**, and
//!   re-encoding the parsed groups reproduces every prefix **byte for byte**;
//! * the third field is a **text id**, and its 19 corpus values name the avatar races and the
//!   maps' sides; the two tags are the map's own variant (`Dark Side` / `Light Side` / `RPG`) and a
//!   free-text section label;
//! * the cells are the map's own: all **460** lie inside their map's corner and on land, and
//!   **97.6 %** of them are in the map's `0x37` point list.
//!
//! Every number below is **measured** on the corpus and pinned with its own null, so a wrong
//! reading cannot pass.
//!
//! The corpus tests skip when `SPELLFORCE_CORPUS` is unset or not a directory.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_map::{LightmapPrefix, MapDocument, Marker};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The 181 documented samples: `map\` (158) plus `Editor\maps\` (23), walked by
/// [`sf_map::census`] — the reader's own recursive traversal.
fn corpus_maps(corpus: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for rel in ["map", "Editor\\maps"] {
        let Ok(c) = sf_map::census(&corpus.join(rel)) else {
            continue;
        };
        for row in &c.files {
            files.push(PathBuf::from(&row.path));
        }
    }
    files.sort();
    files.dedup();
    files
}

fn corpus_root() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

/// One map's prefix facts.
struct Facts {
    name: String,
    version: u16,
    side: usize,
    heights: Vec<u8>,
    /// The chunk's own prefix bytes, kept verbatim by the reader.
    prefix: Vec<u8>,
    /// The decoded prefix (`None` if it did not close).
    markers: Option<LightmapPrefix>,
    /// `(x, y, label)` of the map's own `0x37` point list.
    points: Vec<(u16, u16, u32)>,
}

impl Facts {
    fn height(&self, x: usize, y: usize) -> Option<u8> {
        if x >= self.side || y >= self.side {
            return None;
        }
        self.heights.get(y * self.side + x).copied()
    }
}

fn facts_for(path: &Path) -> Option<Facts> {
    let doc = MapDocument::load(path).expect("a readable map");
    let version = doc
        .chunks
        .iter()
        .find(|c| c.base_id == 0x35)
        .map(|c| c.version)?;
    let lm = doc.views.lightmap.as_ref()?;
    let hm = doc.views.tile_layer.as_ref()?;
    let points = doc
        .views
        .start_points
        .iter()
        .map(|p| (p.w0, p.w1, p.w2))
        .collect();
    Some(Facts {
        name: path.file_name()?.to_string_lossy().into_owned(),
        version,
        side: hm.map_size as usize,
        heights: hm.tiles.clone(),
        prefix: lm.prefix.clone(),
        markers: lm.markers.clone(),
        points,
    })
}

fn all_facts() -> Option<Vec<Facts>> {
    let corpus = corpus_root()?;
    let mut out = Vec::new();
    for p in corpus_maps(&corpus) {
        if let Some(f) = facts_for(&p) {
            out.push(f);
        }
    }
    Some(out)
}

/// The prefix's grammar, written back: `group*` of `u32 n` + `n` records of three `u16` and (v4)
/// two length-prefixed UTF-16 tags. The test's own encoder, so the decode is proved **lossless**
/// and not merely accepting.
fn reencode(prefix: &LightmapPrefix, v4_tags: bool) -> Vec<u8> {
    let mut out = Vec::new();
    for group in &prefix.groups {
        out.extend_from_slice(&(group.len() as u32).to_le_bytes());
        for m in group {
            out.extend_from_slice(&m.x.to_le_bytes());
            out.extend_from_slice(&m.y.to_le_bytes());
            out.extend_from_slice(&m.label_id.to_le_bytes());
            if v4_tags {
                for tag in [&m.variant, &m.section] {
                    let units: Vec<u16> = tag.encode_utf16().collect();
                    out.extend_from_slice(&(units.len() as u32).to_le_bytes());
                    for u in units {
                        out.extend_from_slice(&u.to_le_bytes());
                    }
                }
            }
        }
    }
    out
}

/// A deterministic shuffle (xorshift32 + Fisher-Yates) for the null: the same bytes, permuted.
fn shuffle(bytes: &[u8], seed: u32) -> Vec<u8> {
    let mut out = bytes.to_vec();
    let mut s = seed | 1;
    for i in (1..out.len()).rev() {
        s ^= s << 13;
        s ^= s >> 17;
        s ^= s << 5;
        let j = (s as usize) % (i + 1);
        out.swap(i, j);
    }
    out
}

/// The prefix read as **one** top-level count followed by that many flat records — the reading
/// this wave refutes. Returns whether the payload closes under it.
fn closes_flat(prefix: &[u8], v4_tags: bool) -> bool {
    let Some(bytes) = prefix.get(..4) else {
        return false;
    };
    let count = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    let mut at = 4usize;
    for _ in 0..count {
        at += 6;
        if at > prefix.len() {
            return false;
        }
        if v4_tags {
            for _ in 0..2 {
                let Some(b) = prefix.get(at..at + 4) else {
                    return false;
                };
                let units = u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize;
                at += 4 + units * 2;
                if at > prefix.len() {
                    return false;
                }
            }
        }
    }
    at == prefix.len()
}

#[test]
fn the_prefix_closes_as_groups_of_labelled_cells() {
    let Some(all) = all_facts() else {
        println!("skip: corpus absent");
        return;
    };
    assert_eq!(all.len(), 121, "maps carrying 0x35 — one chunk each");
    let mut closed = 0usize;
    let mut v4 = 0usize;
    let mut v2 = 0usize;
    let mut records = 0usize;
    let mut reencoded = 0usize;
    let mut shapes: BTreeMap<Vec<usize>, (usize, bool)> = BTreeMap::new();
    let mut prefix_len = (usize::MAX, 0usize);
    for f in &all {
        let Some(m) = f.markers.as_ref() else {
            continue;
        };
        closed += 1;
        if f.version >= 4 {
            v4 += 1;
        } else {
            v2 += 1;
        }
        records += m.len();
        prefix_len = (
            prefix_len.0.min(f.prefix.len()),
            prefix_len.1.max(f.prefix.len()),
        );
        let tags = f.version >= 4;
        if reencode(m, tags) == f.prefix {
            reencoded += 1;
        }
        let shape: Vec<usize> = m.groups.iter().map(Vec::len).collect();
        shapes
            .entry(shape)
            .and_modify(|e| e.0 += 1)
            .or_insert((1, tags));
    }
    assert_eq!(
        closed, 121,
        "every corpus prefix closes with zero bytes left over"
    );
    assert_eq!((v4, v2), (109, 12), "v4 carries the two tags, v2 does not");
    assert_eq!(records, 460, "records over the 121 prefixes");
    assert_eq!(
        reencoded, 121,
        "the parsed groups re-encode to the prefix byte for byte"
    );
    assert_eq!(prefix_len, (40, 160), "the prefix length range");

    // The nesting is not a detail: 10 distinct shapes.
    assert_eq!(shapes.len(), 10, "distinct group shapes over the corpus");
    let expect: &[(&[usize], usize, bool)] = &[
        (&[3, 0, 0, 0], 92, true),
        (&[0, 1, 1, 0, 0], 9, true),
        (&[0, 2, 2, 0, 1, 1, 1, 1], 5, true),
        (&[0, 2, 2, 0, 0], 1, true),
        (&[0, 1, 1, 1, 1, 1, 0], 1, true),
        (&[1, 0, 0, 0], 1, true),
        (&[3, 3, 0, 0], 4, false),
        (&[4, 4, 0, 2, 2, 2, 2], 4, false),
        (&[2, 2, 0, 1, 1, 1, 1], 3, false),
        (&[2, 2, 0, 0], 1, false),
    ];
    for (shape, count, tags) in expect {
        let got = shapes
            .get(*shape)
            .unwrap_or_else(|| panic!("shape {shape:?} missing"));
        assert_eq!(got.0, *count, "maps with shape {shape:?}");
        assert_eq!(
            got.1,
            *tags,
            "shape {shape:?} belongs to a v{} chunk",
            if *tags { 4 } else { 2 }
        );
    }
}

#[test]
fn the_prefix_is_not_the_flat_reading_and_is_unique_at_offset_zero() {
    let Some(all) = all_facts() else {
        println!("skip: corpus absent");
        return;
    };
    let mut flat = 0usize;
    let mut offset = [0usize; 8];
    let mut shuffled_closed = 0usize;
    let mut trials = 0usize;
    for f in &all {
        let tags = f.version >= 4;
        // The refuted reading: one count, flat records.
        if closes_flat(&f.prefix, tags) {
            flat += 1;
        }
        // The grammar must start at offset 0. Offset 4 closes only where the first group is
        // empty — the same reading, one leading word later.
        for (i, slot) in offset.iter_mut().enumerate().take(8).skip(1) {
            let Some(rest) = f.prefix.get(i..) else {
                continue;
            };
            if LightmapPrefix::parse(0x35, rest, u8::try_from(f.version).unwrap_or(0)).is_ok() {
                *slot += 1;
            }
        }
        // Null: the same bytes, shuffled.
        for k in 0..10u32 {
            let seed = (0x434F_4F50u32 ^ (f.prefix.len() as u32) << 3) ^ k;
            let s = shuffle(&f.prefix, seed);
            trials += 1;
            if LightmapPrefix::parse(0x35, &s, u8::try_from(f.version).unwrap_or(0)).is_ok() {
                shuffled_closed += 1;
            }
        }
    }
    assert_eq!(flat, 0, "the flat reading closes no corpus prefix");
    assert_eq!(
        &offset[1..],
        &[0, 0, 0, 16, 0, 0, 0],
        "no offset but 0 (and the empty-first-group case at 4) closes"
    );
    assert_eq!(shuffled_closed, 0, "a shuffled prefix never closes");
    assert_eq!(trials, 1210, "10 shuffles over each of the 121 prefixes");
}

#[test]
fn the_label_id_is_a_text_id_and_the_tags_name_the_maps_variant() {
    let Some(all) = all_facts() else {
        println!("skip: corpus absent");
        return;
    };
    let mut v4_ids = BTreeSet::new();
    let mut v2_ids = BTreeSet::new();
    let mut variants: BTreeMap<&str, usize> = BTreeMap::new();
    let mut sections = BTreeSet::new();
    for f in &all {
        let Some(m) = f.markers.as_ref() else {
            continue;
        };
        for marker in m.iter() {
            if f.version >= 4 {
                v4_ids.insert(marker.label_id);
                *variants.entry(marker.variant.as_str()).or_insert(0) += 1;
                sections.insert(marker.section.clone());
            } else {
                v2_ids.insert(marker.label_id);
            }
        }
    }
    // The ids are a **text** vocabulary, not a runtime row id: the six avatar races and three
    // numbered variants dominate, and the paired-side labels ("Elves/Orcs", …) and the four
    // compass-side labels appear where a map offers two races per slot.
    assert_eq!(
        v4_ids.iter().copied().collect::<Vec<_>>(),
        vec![1048u16, 1049, 1050, 1051, 1052, 1053, 1054, 1055, 1056, 27282, 27283, 27284]
    );
    assert_eq!(
        v2_ids.iter().copied().collect::<Vec<_>>(),
        vec![
            1048u16, 1049, 1050, 1051, 1052, 1053, 27279, 27280, 27281, 27282, 27283, 27284, 27516,
            27517, 27518, 27519
        ]
    );
    // The variant tag is one of three strings over the whole corpus, and the section label is
    // free text with 41 values (its meaning stays unknown). Counts are over the 344 v4 records.
    assert_eq!(
        variants,
        BTreeMap::from([
            ("", 67usize),
            ("Dark Side", 120),
            ("Light Side", 114),
            ("RPG", 43),
        ])
    );
    assert_eq!(sections.len(), 41, "distinct section labels");
    assert!(sections.contains("Questgiver Map"));
    assert!(sections.contains("31 - 32"));
}

#[test]
fn the_markers_agree_with_their_own_map() {
    let Some(all) = all_facts() else {
        println!("skip: corpus absent");
        return;
    };
    let mut records = 0usize;
    let mut outside = 0usize;
    let mut on_void = 0usize;
    let mut cells = BTreeSet::new();
    let mut maps_with_a_repeat = 0usize;
    let mut void_cells = 0usize;
    let mut total_cells = 0usize;
    for f in &all {
        let Some(m) = f.markers.as_ref() else {
            continue;
        };
        let mut seen = BTreeSet::new();
        let mut repeated = false;
        for (x, y) in m.cells() {
            records += 1;
            let (xi, yi) = (x as usize, y as usize);
            if xi >= f.side || yi >= f.side {
                outside += 1;
                continue;
            }
            if !seen.insert((x, y)) {
                repeated = true;
            }
            cells.insert((f.name.clone(), x, y));
            if f.height(xi, yi) == Some(0) {
                on_void += 1;
            }
        }
        if repeated {
            maps_with_a_repeat += 1;
        }
        void_cells += f.heights.iter().filter(|b| **b == 0).count();
        total_cells += f.heights.len();
    }
    assert_eq!(records, 460, "marker records over the 121 prefixes");
    assert_eq!(
        outside, 0,
        "not one cell outside its map's [0, side) corner"
    );
    assert_eq!(on_void, 0, "not one cell on a void cell");
    assert_eq!(cells.len(), 394, "distinct (map, cell) pairs");
    assert_eq!(
        records - cells.len(),
        66,
        "records beyond the distinct cells"
    );
    assert_eq!(maps_with_a_repeat, 13, "maps that repeat a cell");
    // The base rate the zero above is measured against: 41.30 % of these maps' cells are void.
    let pct = 100.0 * void_cells as f64 / total_cells as f64;
    assert!(
        (pct - 41.30).abs() < 0.01,
        "void base rate {pct:.2} % on the maps that carry 0x35"
    );
}

#[test]
fn the_prefix_cells_are_the_maps_own_point_list() {
    let Some(all) = all_facts() else {
        println!("skip: corpus absent");
        return;
    };
    let mut both = 0usize;
    let mut set_equal = 0usize;
    let mut subset_all = 0usize;
    let mut cells = 0usize;
    let mut in_any = 0usize;
    let mut in_unlabelled = 0usize;
    let mut rolled_subset = 0usize;
    for f in &all {
        let Some(m) = f.markers.as_ref() else {
            continue;
        };
        if f.points.is_empty() {
            continue;
        }
        both += 1;
        let mine: BTreeSet<(u16, u16)> = m.cells().collect();
        let all_pts: BTreeSet<(u16, u16)> = f.points.iter().map(|p| (p.0, p.1)).collect();
        let unlabelled: BTreeSet<(u16, u16)> = f
            .points
            .iter()
            .filter(|p| p.2 == 0)
            .map(|p| (p.0, p.1))
            .collect();
        if mine == unlabelled {
            set_equal += 1;
        }
        if mine.is_subset(&all_pts) {
            subset_all += 1;
        }
        cells += mine.len();
        in_any += mine.intersection(&all_pts).count();
        in_unlabelled += mine.intersection(&unlabelled).count();
        let rolled: BTreeSet<(u16, u16)> = mine.iter().map(|&(x, y)| (x + 1, y)).collect();
        if rolled.is_subset(&all_pts) {
            rolled_subset += 1;
        }
    }
    assert_eq!(both, 109, "maps carrying both 0x35 and 0x37");
    assert_eq!(cells, 328, "distinct prefix cells on those maps");
    assert_eq!(in_any, 320, "of which the map's own 0x37 list holds 97.6 %");
    assert_eq!(
        in_unlabelled, 273,
        "and 83.2 % among its unlabelled (label 0) points"
    );
    assert_eq!(set_equal, 77, "maps whose cell set IS the unlabelled set");
    assert_eq!(
        subset_all, 105,
        "maps whose cell set is a subset of all points"
    );
    assert_eq!(
        rolled_subset, 0,
        "null: the same cells shifted one cell right are in no map's list"
    );
}

#[test]
fn the_dark_and_light_variants_split_their_labels_and_share_their_cells() {
    let Some(all) = all_facts() else {
        println!("skip: corpus absent");
        return;
    };
    let by: BTreeMap<&str, &Facts> = all.iter().map(|f| (f.name.as_str(), f)).collect();
    let mut pairs = 0usize;
    let mut same_cells = 0usize;
    for (name, f) in &by {
        if !name.contains("_dark") {
            continue;
        }
        let other = name.replace("_dark", "_light");
        let Some(o) = by.get(other.as_str()) else {
            continue;
        };
        let (Some(a), Some(b)) = (f.markers.as_ref(), o.markers.as_ref()) else {
            continue;
        };
        pairs += 1;
        if a.cells().collect::<Vec<_>>() == b.cells().collect::<Vec<_>>() {
            same_cells += 1;
        }
    }
    assert_eq!(pairs, 39, "dark/light pairs");
    assert_eq!(
        same_cells, 37,
        "pairs with the identical cell list (Coop_09 swaps the order, Coop_43_Kathai differs)"
    );

    // The two tags are not decoration: the variant equals the map's own suffix, and the labels
    // beside it are that side's races — in every map that carries both.
    const DARK: [u16; 3] = [1051, 1052, 1053];
    const LIGHT: [u16; 3] = [1048, 1049, 1050];
    const RPG: [u16; 4] = [1048, 1054, 1055, 1056];
    let mut with_variant = 0usize;
    let mut sided = 0usize;
    let mut variant_matches = 0usize;
    let mut side_labels_match = 0usize;
    for f in &all {
        let Some(m) = f.markers.as_ref() else {
            continue;
        };
        let variant = m.iter().map(|x| x.variant.as_str()).next().unwrap_or("");
        if variant.is_empty() {
            continue;
        }
        with_variant += 1;
        let (want, allowed): (&str, &[u16]) = if f.name.contains("_dark") {
            ("Dark Side", &DARK)
        } else if f.name.contains("_light") {
            ("Light Side", &LIGHT)
        } else if f.name.contains("_rpg") {
            ("RPG", &RPG)
        } else {
            ("", &[])
        };
        if want.is_empty() {
            continue;
        }
        sided += 1;
        if variant == want {
            variant_matches += 1;
        }
        if m.iter().all(|x| allowed.contains(&x.label_id)) {
            side_labels_match += 1;
        }
    }
    assert_eq!(with_variant, 93, "maps whose records carry a variant tag");
    assert_eq!(sided, 91, "of which the file name carries a side suffix");
    assert_eq!(
        variant_matches, 90,
        "and the tag equals that suffix — `Coop_20_light` carries `Dark Side` beside light-race labels"
    );
    assert_eq!(
        side_labels_match, 91,
        "while the race labels are the same side's in all 91"
    );
}

#[test]
fn the_prefix_parser_refuses_what_does_not_close() {
    // A well-formed v4 prefix: one group of one record, with two tags.
    let mut good = Vec::new();
    good.extend_from_slice(&1u32.to_le_bytes());
    good.extend_from_slice(&10u16.to_le_bytes());
    good.extend_from_slice(&20u16.to_le_bytes());
    good.extend_from_slice(&1048u16.to_le_bytes());
    for tag in ["Dark Side", "31 - 32"] {
        let units: Vec<u16> = tag.encode_utf16().collect();
        good.extend_from_slice(&(units.len() as u32).to_le_bytes());
        for u in units {
            good.extend_from_slice(&u.to_le_bytes());
        }
    }
    let parsed = LightmapPrefix::parse(0x35, &good, 4).expect("a closed prefix");
    assert_eq!(parsed.groups.len(), 1);
    assert_eq!(parsed.len(), 1);
    let m: &Marker = &parsed.groups[0][0];
    assert_eq!((m.x, m.y, m.label_id), (10, 20, 1048));
    assert_eq!(m.variant, "Dark Side");
    assert_eq!(m.section, "31 - 32");
    assert_eq!(reencode(&parsed, true), good, "the decode is lossless");

    // Every truncation is either an error or a shorter valid prefix (a prefix that ends on a
    // group boundary) — never a read that invents bytes.
    for cut in 0..good.len() {
        if let Ok(p) = LightmapPrefix::parse(0x35, good.get(..cut).unwrap_or(&[]), 4) {
            assert!(
                p.len() < parsed.len(),
                "a cut at {cut} closed with too much"
            );
        }
    }
    // A group count beyond the parser's bound, junk, and a tag longer than its bound.
    assert!(LightmapPrefix::parse(0x35, &[0xFFu8; 8], 4).is_err());
    assert!(LightmapPrefix::parse(0x35, &[0x00, 0x10, 0x00, 0x00], 4).is_err());
    let mut long_tag = Vec::new();
    long_tag.extend_from_slice(&1u32.to_le_bytes());
    long_tag.extend_from_slice(&[0u8; 6]);
    long_tag.extend_from_slice(&999u32.to_le_bytes());
    assert!(LightmapPrefix::parse(0x35, &long_tag, 4).is_err());
    // The empty prefix is the empty list — a legal state, not an error.
    let empty = LightmapPrefix::parse(0x35, &[], 4).expect("empty");
    assert!(empty.is_empty());
    // The v2 reading of a v4 prefix does not close.
    assert!(LightmapPrefix::parse(0x35, &good, 2).is_err());
}
