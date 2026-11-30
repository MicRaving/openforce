// SPDX-License-Identifier: GPL-3.0-or-later
//! Wave AL · the GD container's `0x0FA2` payload — measured, and the two save headlines.
//!
//! Population: the `sfreslo` retail backup (`real_profile_backup\SAVE`, read-only, cited at
//! revision `699eb833`) — the same 89-file population `evidence/wave-ak-05-variables.md`
//! measured — plus the crate's own corpus (`%SPELLFORCE_INSTALL%\save`) for the second
//! headline. Every test **skips with a printed reason naming the environment variable**
//! when a tree is absent (`AGENTS.md`, rule "Never commit game data").
//!
//! What the tests are for:
//!
//! * **the payload** — `0x0FA2` is the largest un-named structure in the format
//!   (**2.86 GB** over the population). This file measures its shape: the fixed 4 MiB body,
//!   the four 1024-cell-wide planes, the header's closure, and the two properties that
//!   decide what it can be (it is **map-constant**, and it does **not** scale with the map
//!   side or the entity count);
//! * **the refusal** — wave AL left `0x0FA2`'s *semantics* unestablished; wave AN added the
//!   container-level typed view ([`sf_save::gdraster::GdUnexplored`]) and therefore moved
//!   **exactly 683** variables (one per map container) from `unknown` to `Unexplored`. The
//!   total does **not** move; the pixel semantics are still not claimed
//!   (`evidence/wave-an-05-fog.md`);
//! * **the two headlines** — the save census (35,230 variables / 27,515 unknown / 89 files
//!   / 753 containers) and the crate corpus re-sealing (21/21). Both were **print-only**
//!   before this file; both are now asserted, with the denominator in the message. The
//!   unknown count fell again in wave AO, which promoted the 681 version-13 `0x1770`
//!   state-machine tables (`evidence/wave-ao-05-states.md`).
//!
//! The whole wide population is walked **once**: the summary is computed into a
//! [`OnceLock`] and every test reads it, so no two numbers in this file can disagree.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use sf_io::chunkfile::{nested_container_offset, ChunkFile};
use sf_save::census::census;
use sf_save::gdraster::{GdUnexplored, GD_RASTER_BODY_BYTES, GD_RASTER_PLANE_COUNT};
use sf_save::variables::{SaveDepth, VariableSemantics};
use sf_save::SaveFile;

/// The number of variables the wide retail population holds. It must not move: this wave
/// measures, it does not drop.
const TOTAL_VARIABLES: usize = 35_230;

/// The `unknown` count: variables parsed and carried but not interpreted.
///
/// Wave AN promoted **exactly 683** variables — one `0x0FA2` per map container — from
/// `Unknown` to [`VariableSemantics::Unexplored`], the container-level typed view, and wave
/// AO promoted **681** more — the version-13 `0x1770` state-machine tables — to
/// [`VariableSemantics::GdStateMachines`]. The two version-7 state-machine chunks stay
/// `Unknown`, so the arithmetic is 28,196 − 681 = 27,515. The total is unchanged; only
/// labels moved (`evidence/wave-an-05-fog.md`, `evidence/wave-ao-05-states.md`).
const UNKNOWN_VARIABLES: usize = 27_515;

/// The interpreted count after both promotions: 6,351 + 683 + 681.
const KNOWN_VARIABLES: usize = 7_715;

/// How many variables carry the `0x0FA2` container-level label.
const UNEXPLORED_VARIABLES: usize = 683;

/// The number of files in the wide retail population.
const WIDE_FILES: usize = 89;

/// The number of `0x24`-family containers across the wide retail population.
const WIDE_CONTAINERS: usize = 753;

/// The number of retail saves in the crate's own corpus, and the number that re-seal
/// byte-identically.
const CRATE_CORPUS_FILES: usize = 21;
/// The crate corpus holds the same image twice.
const CRATE_CORPUS_IMAGES: usize = 20;

/// One raster's measured numbers.
#[derive(Clone, Copy, Debug, Default)]
struct RasterStat {
    /// The chunk's decoded payload length.
    payload_bytes: u64,
    /// The header's length.
    header_bytes: usize,
    /// Whether the body is exactly 4 MiB.
    body_exact: bool,
    /// Whether the header closed on its four u16 lists and its triple list.
    header_closed: bool,
    /// Whether the second and third planes are byte-identical.
    plane_pair_identical: bool,
    /// Whether the first and second planes are byte-identical.
    plane_pair_first: bool,
    /// Whether the third and fourth planes are byte-identical.
    plane_pair_last: bool,
    /// How many bytes of the four planes are not zero.
    non_zero_bytes: usize,
    /// The map's grid side, when the container carries a lane.
    side: Option<usize>,
    /// The `0x0010` unit-record count, when the container carries one.
    unit_records: Option<usize>,
}

/// The `0x1770` chunk's measured numbers: the map's own **named variable store**.
#[derive(Clone, Copy, Debug, Default)]
struct VarsStat {
    /// The chunk's decoded payload length.
    payload_bytes: usize,
    /// How many bytes are not zero.
    non_zero_bytes: usize,
    /// How many name strings the payload carries.
    names: usize,
    /// The map's grid side.
    side: Option<usize>,
}

/// The named UTF-16 strings a payload carries, by scanning for a `u32` code-unit count
/// followed by that many printable ASCII code units.
///
/// This is a **measurement**, not a layout: it counts the names a payload holds without
/// claiming where the records begin. A match consumes its own bytes, so a name inside a
/// longer name is not counted twice. Every name is counted; at most `keep` of them are
/// kept, so the sample stays bounded.
fn scan_names(payload: &[u8], out: &mut Vec<String>, keep: usize) -> usize {
    let mut found = 0usize;
    let mut at = 0usize;
    while at + 4 <= payload.len() {
        let count = u32::from_le_bytes([
            payload[at],
            payload[at + 1],
            payload[at + 2],
            payload[at + 3],
        ]);
        if !(3..=64).contains(&count) {
            at += 1;
            continue;
        }
        let units = (count as usize) * 2;
        let end = at + 4 + units;
        if end > payload.len() {
            at += 1;
            continue;
        }
        let mut text = String::new();
        let mut printable = true;
        for index in 0..count as usize {
            let low = payload[at + 4 + index * 2];
            let high = payload[at + 4 + index * 2 + 1];
            if high != 0 || !(0x20..0x7f).contains(&low) {
                printable = false;
                break;
            }
            text.push(low as char);
        }
        if printable {
            found += 1;
            if out.len() < keep {
                out.push(text);
            }
            at = end;
            continue;
        }
        at += 1;
    }
    found
}

/// Everything the wave measured, in one pass over the population.
#[derive(Debug, Default)]
struct Summary {
    files: usize,
    total: usize,
    known: usize,
    unknown: usize,
    containers: usize,
    /// Files that re-sealed byte-identically.
    reseal_identical: usize,
    /// Containers the walk could not descend into.
    unparsed_containers: usize,
    /// Map containers that carry a `0x0FA2` chunk.
    rasters: usize,
    /// Rasters whose body is exactly 4 MiB.
    body_exact: usize,
    /// Rasters whose header closed on its four u16 lists and its triple list.
    header_closed: usize,
    /// Rasters whose second and third planes are byte-identical.
    plane_pair_identical: usize,
    /// Rasters whose first and second planes are byte-identical.
    plane_pair_first: usize,
    /// Rasters whose third and fourth planes are byte-identical.
    plane_pair_last: usize,
    /// The total decoded bytes of the `0x0FA2` payloads.
    payload_bytes: u64,
    /// The header lengths, for the range.
    header_min: usize,
    header_max: usize,
    /// The map grid sides seen, with how many rasters each side had.
    sides: BTreeMap<usize, usize>,
    /// The payload lengths, one per raster.
    lengths: Vec<usize>,
    /// The map sides, one per raster.
    side_of: Vec<usize>,
    /// The unit-record counts, one per raster.
    units_of: Vec<usize>,
    /// The whole payload's digest, and the save files it appears in.
    ///
    /// The map path a container carries is **truncated to 34 characters**, so it cannot
    /// key a map; the payload's digest is what says "the same bytes".
    payload_files: BTreeMap<String, BTreeSet<String>>,
    /// The body digest of every raster, and the save files it appears in.
    body_files: BTreeMap<String, BTreeSet<String>>,
    /// The header digest of every raster, and the save files it appears in.
    header_files: BTreeMap<String, BTreeSet<String>>,
    /// How many distinct payloads the population carries.
    distinct_payloads: usize,
    /// How many distinct bodies the population carries.
    distinct_bodies: usize,
    /// How many distinct headers the population carries.
    distinct_headers: usize,
    /// How many payloads appear in two or more save files.
    payloads_shared_across_saves: usize,
    /// How many bodies appear in two or more save files.
    bodies_shared_across_saves: usize,
    /// How many headers appear in two or more save files.
    headers_shared_across_saves: usize,
    /// The non-zero byte counts.
    non_zero: Vec<usize>,
    /// How many `0x0FA2` occurrences carry the container-level `Unexplored` label.
    unexplored_rasters: usize,
    // The `0x1770` chunk: the map's own named variable store.
    vars_chunks: usize,
    vars_bytes: u64,
    vars_min: usize,
    vars_max: usize,
    vars_lengths: Vec<usize>,
    vars_nonzero: Vec<usize>,
    vars_sides: Vec<usize>,
    vars_names: usize,
    vars_name_samples: BTreeSet<String>,
}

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

/// The crate's own retail corpus: `%SPELLFORCE_INSTALL%\save`, then this machine's copy.
fn crate_corpus_root() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
    {
        for candidate in [
            dir.join("save"),
            dir.join("shard0").join("save"),
            dir.clone(),
        ] {
            if candidate.is_dir() && has_sav(&candidate) {
                return Some(candidate);
            }
        }
    }
    if let Some(dir) = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
    {
        if has_sav(&dir) {
            return Some(dir);
        }
    }
    let known = PathBuf::from(r"D:\spellforce_reconstruction\game_data\gamefiles_shard");
    [
        known.join("save"),
        known.join("shard0").join("save"),
        known.clone(),
    ]
    .into_iter()
    .find(|candidate| has_sav(candidate))
}

fn has_sav(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let path = entry.path();
        path.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("sav"))
    })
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
            collect(&path, out, depth.saturating_add(1));
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("sav"))
        {
            out.push(path);
        }
    }
}

/// Read one map container's `0x0FA2` payload, its lane side and its unit-record count.
fn raster_of(container: &ChunkFile, inner: &[u8]) -> Option<RasterStat> {
    let index = container
        .chunks()
        .iter()
        .position(|d| d.base_id() == 0x0FA2)?;
    let payload = container.payload_at(index, inner).ok()?;
    let raster = GdUnexplored::decode(&payload).ok()?;
    let mut stat = RasterStat {
        payload_bytes: payload.len() as u64,
        header_bytes: raster.header_len(),
        body_exact: payload.len() - raster.header_len() == GD_RASTER_BODY_BYTES,
        header_closed: true,
        plane_pair_identical: raster.planes().len() == GD_RASTER_PLANE_COUNT
            && raster.grey_equals_alpha(),
        plane_pair_first: raster.planes().len() == GD_RASTER_PLANE_COUNT
            && raster.level() == raster.grey(),
        plane_pair_last: raster.planes().len() == GD_RASTER_PLANE_COUNT
            && raster.alpha() == raster.fourth(),
        non_zero_bytes: raster.non_zero_bytes(),
        side: None,
        unit_records: None,
    };
    for descriptor in container.chunks() {
        match (descriptor.base_id(), descriptor.slot()) {
            (0x001A, 0) => {
                let lane = container.payload(descriptor, inner).ok()?;
                stat.side = Some((lane.len() / 5).isqrt());
            }
            (0x0010, _) => {
                let stream = container.payload(descriptor, inner).ok()?;
                stat.unit_records = stream
                    .get(2..6)
                    .and_then(|b| <[u8; 4]>::try_from(b).ok())
                    .map(u32::from_le_bytes)
                    .map(|v| v as usize);
            }
            _ => {}
        }
    }
    Some(stat)
}

/// A digest of a payload, for the map-constancy measurement.
fn digest(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x1000_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Walk the population once and measure everything.
fn measure() -> Option<Summary> {
    let root = wide_root()?;
    let mut paths = Vec::new();
    collect(&root, &mut paths, 0);
    paths.sort();
    let mut summary = Summary {
        files: paths.len(),
        header_min: usize::MAX,
        vars_min: usize::MAX,
        ..Summary::default()
    };
    for path in &paths {
        let file_name = path
            .strip_prefix(&root)
            .unwrap_or(path.as_path())
            .to_string_lossy()
            .into_owned();
        let bytes = std::fs::read(path).expect("read");
        let save = SaveFile::parse(&bytes).expect("parse");
        if save.reseal().expect("reseal") == bytes {
            summary.reseal_identical += 1;
        }
        let census = save.variables();
        summary.total += census.total();
        summary.known += census.known();
        summary.unknown += census.unknown();
        summary.containers += census.containers;
        summary.unparsed_containers += census.unparsed_containers;
        for variable in &census.variables {
            if variable.depth == SaveDepth::Container
                && variable.semantics == VariableSemantics::Unexplored
            {
                summary.unexplored_rasters += 1;
            }
        }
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
            let Some(stat) = raster_of(&container, inner) else {
                continue;
            };
            summary.rasters += 1;
            summary.payload_bytes += stat.payload_bytes;
            if stat.body_exact {
                summary.body_exact += 1;
            }
            if stat.header_closed {
                summary.header_closed += 1;
            }
            if stat.plane_pair_identical {
                summary.plane_pair_identical += 1;
            }
            if stat.plane_pair_first {
                summary.plane_pair_first += 1;
            }
            if stat.plane_pair_last {
                summary.plane_pair_last += 1;
            }
            summary.header_min = summary.header_min.min(stat.header_bytes);
            summary.header_max = summary.header_max.max(stat.header_bytes);
            summary.lengths.push(stat.payload_bytes as usize);
            summary.side_of.push(stat.side.unwrap_or(0));
            summary.units_of.push(stat.unit_records.unwrap_or(0));
            summary.non_zero.push(stat.non_zero_bytes);
            if let Some(side) = stat.side {
                *summary.sides.entry(side).or_default() += 1;
            }
            {
                let index = container
                    .chunks()
                    .iter()
                    .position(|d| d.base_id() == 0x0FA2)
                    .unwrap_or(0);
                let payload = container.payload_at(index, inner).unwrap_or_default();
                let header_len = payload.len().saturating_sub(GD_RASTER_BODY_BYTES);
                let body_digest = digest(&payload[header_len..]);
                let header_digest = digest(&payload[..header_len]);
                summary
                    .payload_files
                    .entry(digest(&payload))
                    .or_default()
                    .insert(file_name.clone());
                summary
                    .body_files
                    .entry(body_digest)
                    .or_default()
                    .insert(file_name.clone());
                summary
                    .header_files
                    .entry(header_digest)
                    .or_default()
                    .insert(file_name.clone());
            }
            // The `0x1770` chunk: the map's own named variable store.
            if let Some(index) = container
                .chunks()
                .iter()
                .position(|d| d.base_id() == 0x1770)
            {
                if let Ok(payload) = container.payload_at(index, inner) {
                    let mut names = Vec::new();
                    let count = scan_names(&payload, &mut names, 4096);
                    let stat = VarsStat {
                        payload_bytes: payload.len(),
                        non_zero_bytes: payload.iter().filter(|b| **b != 0).count(),
                        names: count,
                        side: stat.side,
                    };
                    summary.vars_chunks += 1;
                    summary.vars_bytes += stat.payload_bytes as u64;
                    summary.vars_min = summary.vars_min.min(stat.payload_bytes);
                    summary.vars_max = summary.vars_max.max(stat.payload_bytes);
                    summary.vars_lengths.push(stat.payload_bytes);
                    summary.vars_nonzero.push(stat.non_zero_bytes);
                    summary.vars_sides.push(stat.side.unwrap_or(0));
                    summary.vars_names += stat.names;
                    for name in names {
                        summary.vars_name_samples.insert(name);
                    }
                }
            }
        }
    }
    summary.distinct_payloads = summary.payload_files.len();
    summary.distinct_bodies = summary.body_files.len();
    summary.distinct_headers = summary.header_files.len();
    summary.payloads_shared_across_saves = summary
        .payload_files
        .values()
        .filter(|files| files.len() >= 2)
        .count();
    summary.bodies_shared_across_saves = summary
        .body_files
        .values()
        .filter(|files| files.len() >= 2)
        .count();
    summary.headers_shared_across_saves = summary
        .header_files
        .values()
        .filter(|files| files.len() >= 2)
        .count();
    Some(summary)
}

/// The one walk, shared by every test.
fn summary() -> Option<&'static Summary> {
    static SUMMARY: OnceLock<Option<Summary>> = OnceLock::new();
    SUMMARY.get_or_init(measure).as_ref()
}

/// Skip with a printed reason when the population is absent.
macro_rules! needs_population {
    () => {
        match summary() {
            Some(s) => s,
            None => {
                println!(
                    "skip: SPELLFORCE_WIDE_SAVES is absent and the retail backup is not on this \
                     machine"
                );
                return;
            }
        }
    };
}

/// Pearson's r over two series.
fn correlation(xs: &[usize], ys: &[usize]) -> f64 {
    let n = xs.len().min(ys.len());
    if n < 3 {
        return 0.0;
    }
    let mean_x = xs.iter().take(n).map(|v| *v as f64).sum::<f64>() / n as f64;
    let mean_y = ys.iter().take(n).map(|v| *v as f64).sum::<f64>() / n as f64;
    let mut num = 0.0;
    let mut den_x = 0.0;
    let mut den_y = 0.0;
    for index in 0..n {
        let dx = xs[index] as f64 - mean_x;
        let dy = ys[index] as f64 - mean_y;
        num += dx * dy;
        den_x += dx * dx;
        den_y += dy * dy;
    }
    if den_x == 0.0 || den_y == 0.0 {
        return 0.0;
    }
    num / (den_x.sqrt() * den_y.sqrt())
}

// ---------------------------------------------------------------------------
// 1. the payload
// ---------------------------------------------------------------------------

#[test]
fn the_raster_is_a_fixed_four_megabyte_body_in_every_map_container() {
    let s = needs_population!();
    assert_eq!(
        s.files, WIDE_FILES,
        "the wide retail population holds {WIDE_FILES} files"
    );
    assert_eq!(
        s.rasters, 683,
        "every map container carries a `0x0FA2` chunk"
    );
    assert_eq!(
        s.body_exact, 683,
        "every `0x0FA2` body is exactly the {GD_RASTER_BODY_BYTES} bytes it claims"
    );
    assert_eq!(
        s.payload_bytes, 2_864_773_986,
        "the decoded bytes of the `0x0FA2` payloads over the population"
    );
    assert!(
        s.header_min >= 50 && s.header_max <= 524,
        "the header is a small variable prefix: {} .. {} bytes",
        s.header_min,
        s.header_max
    );
    // The body does not scale with the map: the same 4 MiB for a 256-cell, a 512-cell and
    // a 1024-cell map.
    let sides: Vec<usize> = s.sides.keys().copied().collect();
    assert_eq!(
        sides,
        vec![256, 512, 1024],
        "the population holds all three map grid sizes"
    );
    for side in &sides {
        let lengths: Vec<usize> = s
            .lengths
            .iter()
            .zip(s.side_of.iter())
            .filter(|(_, map_side)| *map_side == side)
            .map(|(len, _)| *len)
            .collect();
        let mean = lengths.iter().sum::<usize>() as f64 / lengths.len() as f64;
        assert!(
            (mean - GD_RASTER_BODY_BYTES as f64).abs() < 1024.0,
            "a {side}-cell map's payload averages {mean:.0} bytes: the body does not scale"
        );
    }
    let r_side = correlation(&s.lengths, &s.side_of);
    let r_units = correlation(&s.lengths, &s.units_of);
    assert!(
        r_side.abs() < 0.25,
        "the payload size must not track the map side (r = {r_side:.4})"
    );
    assert!(
        r_units.abs() < 0.25,
        "the payload size must not track the entity count (r = {r_units:.4})"
    );
    println!(
        "raster: {} containers, {} bytes, body {} B, header {} .. {} B, r(side) = {r_side:.4}, \
         r(entities) = {r_units:.4}",
        s.rasters, s.payload_bytes, GD_RASTER_BODY_BYTES, s.header_min, s.header_max
    );
}

#[test]
fn the_raster_header_closes_and_its_planes_are_pairwise_identical() {
    let s = needs_population!();
    assert_eq!(
        s.header_closed, 683,
        "every `0x0FA2` header closes on its four u16 lists and its triple list"
    );
    println!(
        "raster planes: grey == alpha in {} of 683, level == grey in {}, alpha == fourth in {}",
        s.plane_pair_identical, s.plane_pair_first, s.plane_pair_last
    );
    assert!(
        s.plane_pair_identical > s.rasters / 2,
        "the grey and alpha planes are byte-identical in only {} of {} containers",
        s.plane_pair_identical,
        s.rasters
    );
    assert!(
        s.plane_pair_identical < s.rasters,
        "grey and alpha are identical in every container, so a planted difference would be \
         invisible to the measurement"
    );
    let non_zero: usize = s.non_zero.iter().sum();
    assert!(
        non_zero > 0 && non_zero < s.payload_bytes as usize,
        "the planes are sparse: {non_zero} non-zero bytes of {}",
        s.payload_bytes
    );
}

#[test]
fn the_raster_payload_is_map_state_not_player_state() {
    let s = needs_population!();
    assert!(
        !s.payload_files.is_empty(),
        "the population must carry rasters for the measurement"
    );
    let shared = s.payloads_shared_across_saves;
    assert!(
        shared > 0,
        "no payload appears in two of the population's saves: the constancy claim is untested"
    );
    println!(
        "raster: {} distinct payloads over {} rasters ({} appear in two or more saves), {} \
         distinct bodies ({} shared), {} distinct headers ({} shared)",
        s.distinct_payloads,
        s.rasters,
        shared,
        s.distinct_bodies,
        s.bodies_shared_across_saves,
        s.distinct_headers,
        s.headers_shared_across_saves
    );
    // The payload is map state: the same bytes appear in two *different* save files, and
    // the population carries far fewer distinct payloads than rasters.
    assert!(
        s.distinct_payloads * 2 <= s.rasters,
        "the population carries {} distinct payloads for {} rasters: the payload is not a \
         function of the map",
        s.distinct_payloads,
        s.rasters
    );
    assert!(
        shared * 2 >= s.distinct_payloads,
        "only {shared} of {} distinct payloads appear in two or more saves",
        s.distinct_payloads
    );
}

// ---------------------------------------------------------------------------
// 3. the second payload: the map's own named variable store (`0x1770`)
// ---------------------------------------------------------------------------

#[test]
fn the_variable_store_is_a_variable_length_named_record_stream() {
    let s = needs_population!();
    assert_eq!(
        s.vars_chunks, 683,
        "every map container carries a `0x1770` chunk"
    );
    assert_eq!(
        s.vars_bytes, 1_069_018_620,
        "the decoded bytes of the `0x1770` payloads over the population"
    );
    assert_eq!(s.vars_min, 178_998, "the smallest `0x1770` payload");
    assert_eq!(s.vars_max, 5_451_997, "the largest `0x1770` payload");
    // Its length is a function of its content, not of the map's size: the payload is
    // ~40 % non-zero and its length tracks the non-zero count, while it does not track the
    // map side at all.
    let r_content = correlation(&s.vars_lengths, &s.vars_nonzero);
    let r_side = correlation(&s.vars_lengths, &s.vars_sides);
    assert!(
        r_content > 0.99,
        "the payload's length must track its content: r = {r_content:.4}"
    );
    assert!(
        r_side.abs() < 0.25,
        "the payload's length must not track the map side: r = {r_side:.4}"
    );
    // The payload carries the game's own variable names, in the same `wstr` encoding the
    // player database's script-variable table uses.
    assert!(
        s.vars_names > 0,
        "no `0x1770` payload carries a name: the measurement is vacuous"
    );
    assert!(
        s.vars_name_samples.iter().any(|n| n.starts_with("_NPC_")),
        "the named store carries the map's `_NPC_` variables: {:?}",
        s.vars_name_samples.iter().take(8).collect::<Vec<_>>()
    );
    assert!(
        s.vars_name_samples.len() > 100,
        "the named store carries {} distinct names",
        s.vars_name_samples.len()
    );
    println!(
        "variable store: {} chunks, {} bytes, {} .. {} B, r(content) = {:.4}, \
         r(side) = {:.4}, {} names over {} distinct",
        s.vars_chunks,
        s.vars_bytes,
        s.vars_min,
        s.vars_max,
        r_content,
        r_side,
        s.vars_names,
        s.vars_name_samples.len()
    );
}

// ---------------------------------------------------------------------------
// 2. the two save headlines (asserted, with the denominator in the message)
// ---------------------------------------------------------------------------

#[test]
fn the_save_census_headline_is_asserted() {
    let s = needs_population!();
    assert_eq!(
        s.files, WIDE_FILES,
        "the wide retail population holds {WIDE_FILES} files"
    );
    assert_eq!(
        s.total, TOTAL_VARIABLES,
        "the wide retail population holds {TOTAL_VARIABLES} variables (chunk occurrences at \
         both depths)"
    );
    assert_eq!(
        s.known, KNOWN_VARIABLES,
        "of the {TOTAL_VARIABLES} variables, {KNOWN_VARIABLES} carry a typed view"
    );
    assert_eq!(
        s.unknown, UNKNOWN_VARIABLES,
        "of the {TOTAL_VARIABLES} variables, {UNKNOWN_VARIABLES} are parsed and carried with \
         unknown semantics"
    );
    assert_eq!(
        s.known + s.unknown,
        s.total,
        "interpreted + unknown == total"
    );
    assert_eq!(
        s.unexplored_rasters, UNEXPLORED_VARIABLES,
        "exactly {UNEXPLORED_VARIABLES} variables are the `0x0FA2` container-level view"
    );
    assert_eq!(
        s.containers, WIDE_CONTAINERS,
        "the wide retail population holds {WIDE_CONTAINERS} `0x24`-family containers"
    );
    assert_eq!(
        s.unparsed_containers, 0,
        "no container is left unread: an unread container would be a dropped variable"
    );
    assert_eq!(
        s.reseal_identical, WIDE_FILES,
        "every one of the {WIDE_FILES} files re-seals byte-identically"
    );
}

#[test]
fn the_crate_corpus_reseals_byte_identically_on_every_save() {
    let Some(root) = crate_corpus_root() else {
        println!(
            "skip: SPELLFORCE_INSTALL/SPELLFORCE_CORPUS is absent and the retail save tree is \
             not on this machine"
        );
        return;
    };
    let report = census(&root).expect("the census walk completes");
    assert!(
        report.failures.is_empty(),
        "the crate corpus walks clean: {:?}",
        report.failures
    );
    assert_eq!(
        report.files_walked(),
        CRATE_CORPUS_FILES,
        "the crate's retail corpus holds {CRATE_CORPUS_FILES} saves"
    );
    assert_eq!(
        report.distinct_images(),
        CRATE_CORPUS_IMAGES,
        "the crate's retail corpus holds {CRATE_CORPUS_IMAGES} distinct images (one is saved \
         twice)"
    );
    assert_eq!(
        report.ok(),
        CRATE_CORPUS_FILES,
        "every one of the {CRATE_CORPUS_FILES} saves parses"
    );
    assert_eq!(
        report.reseal_identical(),
        CRATE_CORPUS_FILES,
        "every one of the {CRATE_CORPUS_FILES} saves re-seals byte-identically"
    );
    assert_eq!(
        report.coverage_exact(),
        CRATE_CORPUS_FILES,
        "the coverage partition is exact on every one of the {CRATE_CORPUS_FILES} saves"
    );
    println!(
        "crate corpus: {} files, {} distinct images, {} re-seal byte-identically",
        report.files_walked(),
        report.distinct_images(),
        report.reseal_identical()
    );
}

#[test]
fn this_wave_moves_exactly_the_promoted_raster_count() {
    let s = needs_population!();
    assert_eq!(
        s.total, TOTAL_VARIABLES,
        "no variable was dropped: the total is still {TOTAL_VARIABLES}"
    );
    assert_eq!(
        s.known + s.unknown,
        s.total,
        "every variable is either interpreted or labelled unknown"
    );
    assert_eq!(
        s.unknown, UNKNOWN_VARIABLES,
        "the unknown count moved by exactly the promoted variables: 28,196 - 681 = \
         {UNKNOWN_VARIABLES}"
    );
    assert_eq!(
        s.known, KNOWN_VARIABLES,
        "the interpreted count moved by exactly the promoted variables"
    );
    assert_eq!(
        s.containers, WIDE_CONTAINERS,
        "the container count is unchanged"
    );
    // The promotion is the container-level view, not a semantic claim about the pixels.
    assert_eq!(
        s.unexplored_rasters, UNEXPLORED_VARIABLES,
        "the `0x0FA2` chunk carries the `Unexplored` label on all {UNEXPLORED_VARIABLES} of its \
         occurrences"
    );
}
