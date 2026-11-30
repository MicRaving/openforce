// SPDX-License-Identifier: GPL-3.0-or-later
//! The performance harness — T17.5 (`docs/PLAN.md` §7 WP-17): *"load times, p95 frame time,
//! memory"*.
//!
//! **Frame time needs a renderer, and there is none.** WP-11 owns the renderer and has not
//! landed, so this harness measures what exists and *says* what is deferred, rather than
//! inventing a frame budget for a pipeline that does not run:
//!
//! | plan item | what this measures | status |
//! |---|---|---|
//! | load times | container walk over a bounded corpus sample; `.map` load through `sf-map`/`sf-game` | measured |
//! | game throughput | ticks/second of the `sf-game` figure pass on a real map's grid, with a stated number of idle figures | measured |
//! | p95 frame time | *nothing*: there is no frame; deferred to WP-11 | deferred |
//! | memory | *nothing*: `std` exposes no process-memory figure; deferred | deferred |
//!
//! **Every number is machine-specific** (`docs/PARITY.md` R axis): a load time or a throughput
//! is a property of this machine, this profile and this build, so the report carries the OS, the
//! architecture, the core count, the build profile and the workload, and the status is
//! `measured` — never a budget claim. Timings taken in a debug build are not performance and
//! say so in the report's machine note.
//!
//! Each workload is run `n` times (default 3, best-of-N) and the **best** is reported, along
//! with the first, because for the I/O legs best-of-N means "warm cache" and the first pass is
//! the cold one. Both numbers are stated so neither can be mistaken for the other.

use crate::commands::Context;
use serde_json::{json, Value};
use sf_core::error::{Error, ErrorKind, R};
use sf_game::{Cell, Figure, GridPlanner, JobTable, MapGrid, World};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// How many maps the map-load workload loads when the caller does not choose.
pub const DEFAULT_MAPS: usize = 4;
/// How many ticks the game-throughput workload advances when the caller does not choose.
pub const DEFAULT_TICKS: u64 = 256;
/// How many times each workload runs (best-of-N) when the caller does not choose.
pub const DEFAULT_N: usize = 3;
/// Ceiling on `n`, so the harness cannot be turned into a soak.
pub const MAX_N: usize = 50;
/// Ceiling on the tick count of the throughput workload.
pub const MAX_TICKS: u64 = 1_000_000;
/// Ceiling on the corpus sample the container walk reads.
pub const MAX_WALK_FILES: usize = 256;
/// Container sample size when the caller does not choose one.
pub const DEFAULT_WALK_FILES: usize = 32;

/// The read rule every number in a perf report is measured under (`AGENTS.md` section 3, "Every number comes from the game data or an engine address").
const READ_SEMANTICS: &str = "wall-clock `Instant` around one workload execution, best and first \
    of N executions, in this process on this machine; a workload is stated in full with every \
    number, and no number here is a budget or a cross-machine claim";

fn read_usize(params: &Value, key: &str, default: usize, ceiling: usize) -> R<usize> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(value) => match value.as_u64() {
            Some(n) if n as usize <= ceiling => Ok(n as usize),
            Some(n) => Err(Error::new(ErrorKind::Limit).context(format!(
                "perf.run: '{key}' is {n}; the ceiling is {ceiling}"
            ))),
            None => Err(Error::new(ErrorKind::Schema)
                .context(format!("perf.run: '{key}' must be a non-negative integer"))),
        },
    }
}

fn read_u64(params: &Value, key: &str, default: u64, ceiling: u64) -> R<u64> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(value) => match value.as_u64() {
            Some(n) if n <= ceiling => Ok(n),
            Some(n) => Err(Error::new(ErrorKind::Limit).context(format!(
                "perf.run: '{key}' is {n}; the ceiling is {ceiling}"
            ))),
            None => Err(Error::new(ErrorKind::Schema)
                .context(format!("perf.run: '{key}' must be a non-negative integer"))),
        },
    }
}

fn elapsed_ms(started: Instant) -> f64 {
    started.elapsed().as_secs_f64() * 1000.0
}

/// The machine note every measurement carries: this machine, this profile.
fn machine_note() -> Value {
    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(0);
    json!({
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "cores": cores,
        "profile": if cfg!(debug_assertions) { "debug" } else { "release" },
        "note": "dev machine, this profile: every number below is machine-specific and is not a budget",
    })
}

fn describe_file(path: &Path) -> Value {
    json!({
        "path": path.to_string_lossy(),
        "bytes": std::fs::metadata(path).map(|m| m.len()).unwrap_or(0),
    })
}

fn collect(root: &Path, exts: &[&str], out: &mut Vec<PathBuf>) {
    if root.is_dir() {
        crate::commands::collect_by_ext(root, exts, out, 0);
    }
}

/// The container walk: parse-and-inflate a bounded, deterministic sample of ChunkFiles.
fn measure_containers(files: &[PathBuf], n: usize) -> R<Option<Value>> {
    if files.is_empty() {
        return Ok(None);
    }
    let bytes: u64 = files
        .iter()
        .map(|path| std::fs::metadata(path).map(|m| m.len()).unwrap_or(0))
        .sum();
    let mut first_ms = 0.0f64;
    let mut best_ms = f64::MAX;
    let mut failures = 0usize;
    for iteration in 0..n.max(1) {
        let started = Instant::now();
        let mut failed = 0usize;
        for path in files {
            match sf_io::chunkfile::census(path) {
                Ok(census) => {
                    if !census.is_ok() {
                        failed = failed.saturating_add(1);
                    }
                }
                Err(_) => failed = failed.saturating_add(1),
            }
        }
        let ms = elapsed_ms(started);
        if iteration == 0 {
            first_ms = ms;
            failures = failed;
        }
        if ms < best_ms {
            best_ms = ms;
        }
    }
    let seconds = (best_ms / 1000.0).max(f64::MIN_POSITIVE);
    Ok(Some(json!({
        "name": "containers.walk",
        "unit": "files/second",
        "value": (files.len() as f64) / seconds,
        "n": n.max(1),
        "first_ms": first_ms,
        "best_ms": best_ms,
        "status": "measured",
        "note": "best-of-N means warm cache for an I/O workload; first_ms is the cold pass",
        "workload": {
            "kind": "sf_io::chunkfile::census over a deterministic sample (sorted, first N)",
            "files": files.len(),
            "bytes": bytes,
            "failures": failures,
            "sample": files.iter().map(|p| describe_file(p)).collect::<Vec<Value>>(),
        },
    })))
}

/// The map-load workload: `.map` from disk to a world grid through `sf-map` + `sf-game`.
fn measure_map_load(maps: &[PathBuf], n: usize) -> R<Option<Value>> {
    if maps.is_empty() {
        return Ok(None);
    }
    let mut rows: Vec<Value> = Vec::new();
    let mut total_best = 0.0f64;
    let mut first_ms_total = 0.0f64;
    for (index, path) in maps.iter().enumerate() {
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| format!("map{index}"));
        let mut first_ms = 0.0f64;
        let mut best_ms = f64::MAX;
        let mut cells = 0usize;
        for iteration in 0..n.max(1) {
            let started = Instant::now();
            let world = world_of_map(path)?;
            let ms = elapsed_ms(started);
            cells = usize::from(world.grid.size()) * usize::from(world.grid.size());
            if iteration == 0 {
                first_ms = ms;
            }
            if ms < best_ms {
                best_ms = ms;
            }
        }
        first_ms_total += first_ms;
        total_best += best_ms;
        rows.push(json!({
            "map": stem,
            "file": path.to_string_lossy(),
            "bytes": std::fs::metadata(path).map(|m| m.len()).unwrap_or(0),
            "cells": cells,
            "first_ms": first_ms,
            "best_ms": best_ms,
        }));
    }
    let seconds = (total_best / 1000.0).max(f64::MIN_POSITIVE);
    Ok(Some(json!({
        "name": "map.load",
        "unit": "maps/second",
        "value": (maps.len() as f64) / seconds,
        "n": n.max(1),
        "first_ms": first_ms_total,
        "best_ms": total_best,
        "status": "measured",
        "note": "best-of-N means warm cache; the load is .map parse + the grid (no object footprints)",
        "workload": {
            "kind": "sf_game::MapGrid::from_map over a parsed .map (sf-map parse, grid build)",
            "maps": maps.len(),
            "per_map": rows,
        },
    })))
}

/// The figures the throughput workload stands on the grid: idle, one per cell along a row.
const THROUGHPUT_FIGURES: u16 = 16;

/// A world over a map's real grid with an empty job table (the workload is the step loop).
fn world_of_map(path: &Path) -> R<World> {
    let doc = sf_map::MapDocument::load(path)?;
    let grid = MapGrid::from_map(&doc).map_err(|e| {
        Error::new(ErrorKind::Parse)
            .context(path.display().to_string())
            .context(e.to_string())
    })?;
    Ok(World::new(grid, JobTable::from_millis(&[])))
}

/// The side of the flat grid the corpus-free throughput workload steps.
const FLAT_SIDE: u16 = 64;

/// The game-throughput workload: ticks per second of the figure pass on a real map's grid
/// (`map`), or on a flat grid when no map is given (the leg that always runs).
fn measure_game_throughput(
    name: &str,
    map: Option<&Path>,
    ticks: u64,
    n: usize,
) -> R<Option<Value>> {
    let stem = map
        .and_then(Path::file_stem)
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| format!("flat {FLAT_SIDE}x{FLAT_SIDE}"));
    let mut first_ms = 0.0f64;
    let mut best_ms = f64::MAX;
    for iteration in 0..n.max(1) {
        // A fresh world per iteration: the workload is the same ticks on the same start state.
        let mut world = match map {
            Some(path) => world_of_map(path)?,
            None => World::new(MapGrid::flat(FLAT_SIDE), JobTable::from_millis(&[])),
        };
        for i in 0..THROUGHPUT_FIGURES {
            world.insert(
                i + 1,
                Figure {
                    cell: Cell::new(i + 2, 2),
                    ..Figure::default()
                },
            );
        }
        let mut planner = GridPlanner;
        let started = Instant::now();
        for _ in 0..ticks {
            world.step(&mut planner);
        }
        let ms = elapsed_ms(started);
        if iteration == 0 {
            first_ms = ms;
        }
        if ms < best_ms {
            best_ms = ms;
        }
    }
    let seconds = (best_ms / 1000.0).max(f64::MIN_POSITIVE);
    Ok(Some(json!({
        "name": name,
        "unit": "ticks/second",
        "value": (ticks as f64) / seconds,
        "n": n.max(1),
        "first_ms": first_ms,
        "best_ms": best_ms,
        "status": "measured",
        "note": "idle figures only; no orders are issued, so this is the step loop, not a play-out",
        "workload": {
            "kind": "sf_game::World::step over a grid with idle figures",
            "map": stem,
            "file": map.map(|m| m.to_string_lossy().into_owned()),
            "ticks": ticks,
            "figures": THROUGHPUT_FIGURES,
        },
    })))
}

/// Run the performance harness and return its report.
pub fn run(ctx: &Context, params: &Value) -> R<Value> {
    let install = crate::commands::default_path(
        params.get("install"),
        crate::commands::env_path("SPELLFORCE_INSTALL"),
        |root| root.join("game_data").join("gamefiles_shard"),
    );
    let corpus = crate::commands::default_path(
        params.get("corpus"),
        crate::commands::env_path("SPELLFORCE_CORPUS"),
        |root| root.join("game_data").join("unpacked"),
    );
    let maps_limit = read_usize(params, "maps", DEFAULT_MAPS, MAX_WALK_FILES)?;
    let walk_limit = read_usize(params, "files", DEFAULT_WALK_FILES, MAX_WALK_FILES)?;
    let n = read_usize(params, "n", DEFAULT_N, MAX_N)?;
    let ticks = read_u64(params, "ticks", DEFAULT_TICKS, MAX_TICKS)?;
    let require = params.get("require").and_then(Value::as_bool) == Some(true);

    if require && !install.is_dir() && !corpus.is_dir() {
        return Err(Error::new(ErrorKind::Io).context(format!(
            "perf.run --require: neither {} nor {} is present",
            install.display(),
            corpus.display()
        )));
    }
    // A parameterless probe is a reach, not a job (`crate::probe`): with neither root present
    // there is nothing to measure, so the answer is a stated skip instead of a walk of the
    // tree root's own `game_data` - a multi-gigabyte census in a parameterless call.
    if !install.is_dir() && !corpus.is_dir() {
        return Ok(json!({
            "status": "skipped",
            "read_semantics": READ_SEMANTICS,
            "reason": format!(
                "neither {} nor {} is present; pass install or corpus",
                install.display(),
                corpus.display()
            ),
            "measurements": [],
            "skipped_measurements": [],
        }));
    }
    // A parameterless probe is a reach, not a job (`crate::probe`): with roots present but no
    // sample size named, the walk of the corpus for a sample is the work, so the answer is a
    // refusal that names the parameters instead of a census in a parameterless call.
    if params.get("maps").is_none()
        && params.get("files").is_none()
        && params.get("n").is_none()
        && params.get("ticks").is_none()
    {
        return Err(Error::new(ErrorKind::Schema)
            .context(
                "perf.run: name the sample (maps, files, n, ticks) to measure; a \
                      parameterless call would walk the whole corpus for one",
            )
            .context("see: sfkit command schema perf.run"));
    }

    // The deterministic sample: walk, sort by path, take the first N.
    let mut containers: Vec<PathBuf> = Vec::new();
    collect(&install, CHUNK_EXTS, &mut containers);
    collect(&corpus, CHUNK_EXTS, &mut containers);
    containers.sort();
    containers.dedup();
    containers.truncate(walk_limit);

    let mut maps: Vec<PathBuf> = Vec::new();
    collect(&corpus, &["map"], &mut maps);
    collect(&install, &["map"], &mut maps);
    // A root that keeps its maps in a `map.ofpak` (a packed install): the free-game folder comes
    // out of the pack into the map cache and is read like loose files.
    for root in [&corpus, &install] {
        if root.join(sf_mod::mapsource::MAP_PACK).is_file() {
            if let Some(dir) =
                sf_mod::MapSources::new(std::slice::from_ref(root)).folder_of("map/lanfreegame")
            {
                collect(&dir, &["map"], &mut maps);
            }
        }
    }
    maps.sort();
    maps.dedup();
    maps.truncate(maps_limit);

    let mut measurements: Vec<Value> = Vec::new();
    let mut skipped: Vec<Value> = Vec::new();

    match measure_containers(&containers, n)? {
        Some(value) => measurements.push(value),
        None => skipped.push(json!({
            "name": "containers.walk",
            "reason": format!(
                "no ChunkFile under {} or {}",
                install.display(),
                corpus.display()
            ),
        })),
    }
    match measure_map_load(&maps, n)? {
        Some(value) => measurements.push(value),
        None => skipped.push(json!({
            "name": "map.load",
            "reason": format!(
                "no .map under {} or {}",
                corpus.display(),
                install.display()
            ),
        })),
    }
    if ticks == 0 {
        // A rate with no work in it is not a number worth publishing, whatever the corpus holds.
        for name in ["game.throughput", "game.throughput.flat"] {
            skipped.push(json!({
                "name": name,
                "reason": "ticks is 0: a rate with no work in it would be a meaningless number",
            }));
        }
    } else {
        // The corpus-free leg: it needs nothing from disk, so it always runs.
        match measure_game_throughput("game.throughput.flat", None, ticks, n)? {
            Some(value) => measurements.push(value),
            None => skipped.push(json!({
                "name": "game.throughput.flat",
                "reason": "the flat bench world did not build",
            })),
        }
        match maps.first() {
            Some(map) => match measure_game_throughput("game.throughput", Some(map), ticks, n)? {
                Some(value) => measurements.push(value),
                None => skipped.push(json!({
                    "name": "game.throughput",
                    "reason": "no map was available to step",
                })),
            },
            None => skipped.push(json!({
                "name": "game.throughput",
                "reason": "a real .map is required for a throughput number; none was present",
            })),
        }
    }
    let deferred = json!([
        {
            "name": "render.frame_time",
            "reason": "p95 frame time needs the WP-11 renderer; no frame exists to time",
            "owner": "WP-11 (T11.10 offscreen render path + render.capture)",
        },
        {
            "name": "process.memory",
            "reason": "the standard library exposes no process-memory figure (RSS or peak working \
                       set); reading it needs a platform API, which this project adds only with \
                       the owner's word",
            "owner": "unassigned; a win32 GetProcessMemoryInfo wrapper would need unsafe",
        },
    ]);

    let status = if measurements.is_empty() {
        "skipped"
    } else {
        "ok"
    };
    let report = json!({
        "status": status,
        "read_semantics": READ_SEMANTICS,
        "machine": machine_note(),
        "params": {
            "n": n,
            "ticks": ticks,
            "maps": maps_limit,
            "files": walk_limit,
        },
        "sample": {
            "containers": containers.iter().map(|p| describe_file(p)).collect::<Vec<Value>>(),
            "maps": maps.iter().map(|p| describe_file(p)).collect::<Vec<Value>>(),
        },
        "measurements": measurements,
        "deferred": deferred,
        "skipped": skipped,
    });
    let out = params
        .get("out")
        .and_then(Value::as_str)
        .unwrap_or("reports/perf.json");
    let text = serde_json::to_string_pretty(&report).map_err(|e| {
        Error::new(ErrorKind::Internal)
            .context("serialise perf report")
            .context(e.to_string())
    })?;
    crate::commands::run_dir_for(ctx, params, "perf")?.write(out, text.as_bytes())?;
    Ok(report)
}

/// The ChunkFile extensions the container walk samples.
const CHUNK_EXTS: &[&str] = &["sav", "map", "set", "atm", "bin", "cff"];

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_workload_with_no_sample_is_a_skip_not_a_number() {
        assert!(measure_containers(&[], 3).unwrap().is_none());
        assert!(measure_map_load(&[], 3).unwrap().is_none());
    }

    #[test]
    fn the_machine_note_states_a_profile() {
        let note = machine_note();
        let profile = note.get("profile").and_then(Value::as_str).unwrap_or("");
        assert!(profile == "debug" || profile == "release", "{note}");
    }
}
