// SPDX-License-Identifier: GPL-3.0-or-later
//! Wave AN · the `0x0FA2` typed view (`GdUnexplored`) and the census move it earns.
//!
//! The view is `CDrwUnexplored`'s payload: a 30-byte fixed header, five count-prefixed lists
//! and four verbatim 1024 × 1024 byte planes. This file proves four things with teeth:
//!
//! * the view **closes on 683 / 683** containers of the wide retail population, every plane
//!   is a `1024 × 1024` grid at the fixed pitch, and a decode re-emits the payload exactly;
//! * `grey` and `alpha` are byte-identical on the **594 / 683** rasters the engine fills with
//!   the same byte (`0x8978BA`) and differ on the other 89 — and a **planted** payload whose
//!   two planes differ is not conflated by the view;
//! * a **planted** header of the wrong size and a **planted** plane of the wrong pitch are
//!   both refused by name, so the checks above can fail;
//! * the census moves by **exactly 683 + 681**: one `0x0FA2` per map container goes from
//!   `Unknown` to [`VariableSemantics::Unexplored`] (28,879 → 28,196 unknown, 6,351 → 7,034
//!   known), and one version-13 `0x1770` per map container goes to `GdStateMachines` in wave
//!   AO (28,196 → 27,515 unknown, 7,034 → 7,715 known); the 35,230 total does not move.
//!
//! Population: the `sfreslo` retail backup (`real_profile_backup\SAVE`, read-only, revision
//! `699eb833`). The tests **skip with a printed reason naming the environment variable** when
//! the tree is absent (`AGENTS.md`, rule "Never commit game data").
//!
//! The semantics claim is deliberately narrow: the *container* is interpreted (its header,
//! planes and lists are read), the *pixels'* meaning for the world is not, and `fourth` is
//! named for its provenance (`u8@+0x18`), not for a role. See `evidence/wave-an-05-fog.md`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use sf_io::chunkfile::{nested_container_offset, ChunkFile};
use sf_save::census::census;
use sf_save::gdraster::{
    GdUnexplored, GdUnexploredHeader, GD_UNEXPLORED_BODY_BYTES, GD_UNEXPLORED_FIXED_BYTES,
    GD_UNEXPLORED_PLANE_BYTES, GD_UNEXPLORED_PLANE_COUNT,
};
use sf_save::variables::VariableSemantics;
use sf_save::SaveFile;

/// The population this wave re-measures.
const WIDE_FILES: usize = 89;
/// Every map container carries a `0x0FA2` chunk.
const WIDE_RASTERS: usize = 683;
/// The census's total; it must not move.
const TOTAL_VARIABLES: usize = 35_230;
/// The unknown count after wave AN's and wave AO's promotions: 28,879 − 683 − 681.
const UNKNOWN_VARIABLES: usize = 27_515;
/// The interpreted count after both promotions: 6,351 + 683 + 681.
const KNOWN_VARIABLES: usize = 7_715;
/// The interpreted count before wave AN, as wave AL published it.
const KNOWN_BEFORE: usize = 6_351;
/// The unknown count before wave AN, as wave AL published it.
const UNKNOWN_BEFORE: usize = 28_879;
/// Wave AO's promotion: the version-13 `0x1770` state-machine tables.
const STATE_MACHINES: usize = 681;
/// The rasters whose grey and alpha planes are byte-identical.
const GREY_EQUALS_ALPHA: usize = 594;

/// `%SPELLFORCE_WIDE_SAVES%`, then the in-tree retail backup, then this machine's copy.
fn wide_root() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("SPELLFORCE_WIDE_SAVES")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
    {
        return Some(dir);
    }
    let in_tree = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../rewrite/build/shard-evidence/fog_shard6_evidence/real_profile_backup/SAVE");
    if in_tree.is_dir() {
        return Some(in_tree);
    }
    let known = PathBuf::from(
        r"D:\spellforce_reconstruction\rewrite\build\shard-evidence\fog_shard6_evidence\real_profile_backup\SAVE",
    );
    known.is_dir().then_some(known)
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 16 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, out, depth + 1);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("sav"))
        {
            out.push(path);
        }
    }
}

macro_rules! needs_population {
    () => {
        match wide_root() {
            Some(root) => root,
            None => {
                println!(
                    "skip: SPELLFORCE_WIDE_SAVES is absent and the retail backup is not on \
                     this machine"
                );
                return;
            }
        }
    };
}

/// A minimal but complete header: the fixed part plus five empty lists.
fn empty_header() -> GdUnexploredHeader {
    GdUnexploredHeader {
        byte_04: 5,
        words: [1_600_000_000, 1_600_000_000, 4, 0],
        byte_18: 150,
        half_1a: 1,
        half_1c: 1,
        word_20: 1,
        word_00: 1,
        lists: [Vec::new(), Vec::new(), Vec::new(), Vec::new()],
        triples: Vec::new(),
    }
}

/// Four zero planes at the fixed pitch.
fn empty_planes() -> [Vec<u8>; GD_UNEXPLORED_PLANE_COUNT] {
    [
        vec![0u8; GD_UNEXPLORED_PLANE_BYTES],
        vec![0u8; GD_UNEXPLORED_PLANE_BYTES],
        vec![0u8; GD_UNEXPLORED_PLANE_BYTES],
        vec![0u8; GD_UNEXPLORED_PLANE_BYTES],
    ]
}

/// A payload made of the header and four planes.
fn payload_of(
    header: &GdUnexploredHeader,
    planes: &[Vec<u8>; GD_UNEXPLORED_PLANE_COUNT],
) -> Vec<u8> {
    let mut out = header.encode();
    for plane in planes {
        out.extend_from_slice(plane);
    }
    out
}

// ---------------------------------------------------------------------------
// 1. the view closes, and re-emits what it read
// ---------------------------------------------------------------------------

#[test]
fn the_typed_view_closes_every_raster_of_the_wide_population() {
    let root = needs_population!();
    let mut paths = Vec::new();
    collect(&root, &mut paths, 0);
    paths.sort();
    let mut rasters = 0usize;
    let mut encoded_identical = 0usize;
    let mut grey_equals_alpha = 0usize;
    let mut level_differs_from_grey = 0usize;
    let mut fourth_differs_from_alpha = 0usize;
    let mut header_min = usize::MAX;
    let mut header_max = 0usize;
    let mut plane_sides: BTreeSet<usize> = BTreeSet::new();
    let mut pitch_checks = 0usize;
    let mut byte_18_values: BTreeSet<u8> = BTreeSet::new();
    let mut word_14_values: BTreeSet<u32> = BTreeSet::new();
    let mut word_20_values: BTreeSet<u32> = BTreeSet::new();
    let mut word_00_values: BTreeSet<u32> = BTreeSet::new();
    let mut first_words_equal = 0usize;

    for path in &paths {
        let bytes = std::fs::read(path).expect("read");
        let save = SaveFile::parse(&bytes).expect("parse");
        for chunk in save.chunks.iter().filter(|c| c.base_id == 0x24) {
            let Some(at) = nested_container_offset(&chunk.payload) else {
                continue;
            };
            let Some(inner) = chunk.payload.get(at..) else {
                continue;
            };
            let Ok(container) = ChunkFile::parse(inner) else {
                continue;
            };
            let Some(index) = container
                .chunks()
                .iter()
                .position(|d| d.base_id() == 0x0FA2)
            else {
                continue;
            };
            let payload = container
                .payload_at(index, inner)
                .expect("the raster payload decodes");
            let view = GdUnexplored::decode(&payload)
                .unwrap_or_else(|e| panic!("{}: the `0x0FA2` view decodes: {e}", path.display()));
            rasters += 1;
            header_min = header_min.min(view.header_len());
            header_max = header_max.max(view.header_len());
            if view.encode() == payload {
                encoded_identical += 1;
            }
            for (plane, bytes) in view.planes().iter().enumerate() {
                assert_eq!(
                    bytes.len(),
                    GD_UNEXPLORED_PLANE_BYTES,
                    "{}: plane {plane} is a {GD_UNEXPLORED_PLANE_BYTES}-byte grid",
                    path.display()
                );
                plane_sides.insert(bytes.len().isqrt());
            }
            if view
                .planes()
                .iter()
                .all(|p| p.len() == GdUnexplored::PITCH * GdUnexplored::PITCH)
                && view.at(0, 0, 0) == Some(view.level()[0])
                && view.at(3, GdUnexplored::PITCH - 1, GdUnexplored::PITCH - 1)
                    == Some(view.fourth()[GD_UNEXPLORED_PLANE_BYTES - 1])
            {
                pitch_checks += 1;
            }
            if view.grey_equals_alpha() {
                grey_equals_alpha += 1;
            }
            if view.level() != view.grey() {
                level_differs_from_grey += 1;
            }
            if view.fourth() != view.alpha() {
                fourth_differs_from_alpha += 1;
            }
            let header = view.header();
            byte_18_values.insert(header.byte_18);
            word_14_values.insert(header.words[3]);
            word_20_values.insert(header.word_20);
            word_00_values.insert(header.word_00);
            if header.words[0] == header.words[1] {
                first_words_equal += 1;
            }
        }
    }

    println!(
        "GdUnexplored: {rasters} rasters, {GD_UNEXPLORED_FIXED_BYTES}-byte fixed header, header \
         {header_min}..{header_max} B, plane sides {plane_sides:?}, {encoded_identical} re-encode \
         byte-identically, grey == alpha in {grey_equals_alpha}"
    );
    assert_eq!(
        paths.len(),
        WIDE_FILES,
        "the wide population holds {WIDE_FILES} files"
    );
    assert_eq!(
        rasters, WIDE_RASTERS,
        "every map container carries a raster"
    );
    assert_eq!(
        encoded_identical, WIDE_RASTERS,
        "the view re-emits every payload byte for byte"
    );
    assert_eq!(
        plane_sides.into_iter().collect::<Vec<_>>(),
        vec![GdUnexplored::PITCH],
        "every plane is a {}-cell grid",
        GdUnexplored::PITCH
    );
    assert_eq!(
        pitch_checks, WIDE_RASTERS,
        "the plane accessors address the same grid at the fixed pitch"
    );
    assert!(
        header_min >= 50 && header_max <= 524,
        "the header is a small variable prefix: {header_min} .. {header_max} bytes"
    );
    assert_eq!(
        grey_equals_alpha, GREY_EQUALS_ALPHA,
        "grey and alpha are identical on the {GREY_EQUALS_ALPHA} rasters the engine fills with \
         the same byte"
    );
    assert!(
        grey_equals_alpha < WIDE_RASTERS,
        "the measurement must see the rasters where the two planes differ"
    );
    assert_eq!(
        level_differs_from_grey, WIDE_RASTERS,
        "the level grid is never the grey plane"
    );
    assert_eq!(
        fourth_differs_from_alpha, WIDE_RASTERS,
        "the fourth plane is never the alpha plane"
    );
    println!(
        "header fields: `u8@+0x18` {byte_18_values:?}, `u32@+0x14` {word_14_values:?}, \
         `u32@+0x20` {word_20_values:?}, `u32@+0x00` {word_00_values:?}, first two words equal \
         on {first_words_equal} of {WIDE_RASTERS}"
    );
    assert_eq!(
        byte_18_values.into_iter().collect::<Vec<_>>(),
        vec![150],
        "`u8@+0x18` is 150 on every raster measured"
    );
    assert_eq!(
        word_14_values.into_iter().collect::<Vec<_>>(),
        vec![0, 1, 2],
        "`u32@+0x14` takes three values, all with a zero most-significant byte"
    );
    assert_eq!(
        word_20_values.into_iter().collect::<Vec<_>>(),
        vec![0, 1],
        "`u32@+0x20` is the 0/1 fade-direction word"
    );
    assert_eq!(
        word_00_values.into_iter().collect::<Vec<_>>(),
        vec![0, 1],
        "`u32@+0x00` is 0 or 1"
    );
    assert_eq!(
        GD_UNEXPLORED_BODY_BYTES,
        4 * 1024 * 1024,
        "the body is four 1024 x 1024 planes"
    );
}

// ---------------------------------------------------------------------------
// 2. planted payloads: the checks can fail
// ---------------------------------------------------------------------------

#[test]
fn a_planted_payload_whose_grey_and_alpha_differ_is_not_conflated() {
    let mut planes = empty_planes();
    planes[1][5] = 7;
    planes[2][5] = 9;
    planes[3][5] = 150;
    let payload = payload_of(&empty_header(), &planes);
    let view = GdUnexplored::decode(&payload).expect("the planted payload closes");
    assert_eq!(view.grey()[5], 7);
    assert_eq!(view.alpha()[5], 9);
    assert_eq!(view.fourth()[5], 150);
    assert!(
        !view.grey_equals_alpha(),
        "the view must not conflate two planes that differ"
    );
    assert_eq!(view.encode(), payload, "the planted payload round-trips");

    // Positive control: make the two planes equal and the same measurement says so.
    planes[2][5] = 7;
    let equal = payload_of(&empty_header(), &planes);
    let view = GdUnexplored::decode(&equal).expect("the equal payload closes");
    assert!(view.grey_equals_alpha());
}

#[test]
fn a_planted_wrong_header_size_is_refused_by_name() {
    let planes = empty_planes();
    let payload = payload_of(&empty_header(), &planes);
    let header_len = payload.len() - GD_UNEXPLORED_BODY_BYTES;

    // One byte short of the fixed part: keep the body, drop a header byte.
    let mut short: Vec<u8> = payload[..GD_UNEXPLORED_FIXED_BYTES - 1].to_vec();
    short.extend_from_slice(&payload[header_len..]);
    let error = GdUnexplored::decode(&short).expect_err("a 29-byte header is not a header");
    let text = error.to_string();
    assert!(
        text.contains("header is 29 bytes") && text.contains("fixed part alone is 30"),
        "the refusal names the length and the fixed part: {text}"
    );

    // A byte added to a closed header: the triple list no longer ends at the last byte.
    let mut long = payload.clone();
    long.insert(header_len, 0);
    let error = GdUnexplored::decode(&long).expect_err("an unclosed header is refused");
    assert!(
        error.to_string().contains("does not close"),
        "the refusal names the closure: {error}"
    );

    // A payload shorter than the body is not a raster at all.
    let error = GdUnexplored::decode(&planes[0]).expect_err("a body alone has no header");
    assert!(
        error.to_string().contains("shorter than the"),
        "the refusal names the body bound: {error}"
    );
}

#[test]
fn a_planted_wrong_pitch_is_refused_by_name() {
    let mut planes = empty_planes();
    planes[0] = vec![0u8; GdUnexplored::PITCH * (GdUnexplored::PITCH - 1)];
    let error = GdUnexplored::from_planes(empty_header(), planes)
        .expect_err("a plane that is not pitch x pitch is refused");
    let text = error.to_string();
    assert!(
        text.contains("plane 0") && text.contains("1024x1024"),
        "the refusal names the plane and the pitch: {text}"
    );
}

// ---------------------------------------------------------------------------
// 3. the census moves by exactly the promoted count
// ---------------------------------------------------------------------------

#[test]
fn the_census_moves_by_exactly_the_promoted_raster_count() {
    let root = needs_population!();
    let report = census(&root).expect("the census walk completes");
    assert!(
        report.failures.is_empty(),
        "failures: {:?}",
        report.failures
    );
    assert_eq!(
        report.variables_total(),
        TOTAL_VARIABLES,
        "the total is unchanged"
    );
    assert_eq!(
        report.unknown_variables_total(),
        UNKNOWN_VARIABLES,
        "the unknown count moved by exactly {WIDE_RASTERS} rasters and {STATE_MACHINES} state \
         machines: {UNKNOWN_BEFORE} - {WIDE_RASTERS} - {STATE_MACHINES} = {UNKNOWN_VARIABLES}"
    );
    let known = report.variables_total() - report.unknown_variables_total();
    assert_eq!(
        known, KNOWN_VARIABLES,
        "the interpreted count after both promotions"
    );
    assert_eq!(
        known - KNOWN_BEFORE,
        WIDE_RASTERS + STATE_MACHINES,
        "exactly {WIDE_RASTERS} rasters and {STATE_MACHINES} state machines were promoted"
    );
    assert_eq!(
        UNKNOWN_BEFORE - UNKNOWN_VARIABLES,
        WIDE_RASTERS + STATE_MACHINES,
        "exactly {WIDE_RASTERS} rasters and {STATE_MACHINES} state machines left the unknown count"
    );

    // The label is on the chunk, and it is the container-level one.
    let mut paths = Vec::new();
    collect(&root, &mut paths, 0);
    paths.sort();
    let mut unexplored = 0usize;
    let mut still_unknown = 0usize;
    for path in &paths {
        let bytes = std::fs::read(path).expect("read");
        let save = SaveFile::parse(&bytes).expect("parse");
        let census = save.variables();
        for variable in &census.variables {
            if variable.base_id == 0x0FA2 {
                if variable.semantics == VariableSemantics::Unexplored {
                    unexplored += 1;
                } else if variable.semantics == VariableSemantics::Unknown {
                    still_unknown += 1;
                }
            }
        }
    }
    println!(
        "census after wave AN: {TOTAL_VARIABLES} variables, {KNOWN_VARIABLES} interpreted, \
         {UNKNOWN_VARIABLES} unknown, {unexplored} `Unexplored`"
    );
    assert_eq!(unexplored, WIDE_RASTERS, "one label per map container");
    assert_eq!(still_unknown, 0, "no `0x0FA2` is left unlabelled");

    assert!(
        VariableSemantics::Unexplored.is_known(),
        "the container-level view makes `is_known()` true"
    );
    assert!(!VariableSemantics::Unknown.is_known());
    assert_eq!(VariableSemantics::Unexplored.label(), "unexplored");
}
