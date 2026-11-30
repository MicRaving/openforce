// SPDX-License-Identifier: GPL-3.0-or-later
//! The `game.*` commands: the `sf-game` world on the registry.
//!
//! `sf-game` is the world built from `docs/spec` and checked against traces of the original
//! game. These commands expose what exists of it today: build a world from a `.map` (with the
//! install's `GameData.cff` footprints and `JobData.des`), look at its figures, give a walking
//! order and step ticks. They replace the retired `sim.*` vocabulary, whose rules were invented
//! (`archive/sf-sim/README.md`, archived, local only).
//!
//! A figure made by `game.figure.spawn` is a bare engine record (idle, no stats, no equipment):
//! the maps' own figure placements are not read yet, so a tool that wants a figure in a world
//! makes one. That is a tool convenience, not a rule of the engine.

use crate::commands::{env_path, Context};
use serde_json::{json, Value};
use sf_core::error::{Error, ErrorKind, R};
use sf_game::{Cell, Figure, JobId, JobRecord, JobTable, MapGrid, World};
use std::path::{Path, PathBuf};

/// The largest flat grid `game.world.create` will make without a map.
const MAX_FLAT_SIZE: u64 = 1024;
/// The grid side a flat world gets when the caller names none.
const DEFAULT_FLAT_SIZE: u64 = 64;
/// The most figures one `game.figure.list` returns.
const MAX_LIST: u64 = 1000;

fn schema(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Schema).context(message.into())
}

/// A required `{x, y}` cell parameter, checked against the grid.
fn cell_param(params: &Value, key: &str, world: &World) -> R<Cell> {
    let value = params
        .get(key)
        .ok_or_else(|| schema(format!("missing parameter '{key}' ({{x, y}})")))?;
    let axis = |name: &str| -> R<u16> {
        value
            .get(name)
            .and_then(Value::as_u64)
            .and_then(|v| u16::try_from(v).ok())
            .ok_or_else(|| schema(format!("'{key}.{name}' must be an integer cell coordinate")))
    };
    let cell = Cell::new(axis("x")?, axis("y")?);
    if world.grid.cell(cell).is_none() {
        return Err(schema(format!(
            "'{key}' ({}, {}) is outside the {s}x{s} grid",
            cell.x,
            cell.y,
            s = world.grid.size()
        )));
    }
    Ok(cell)
}

fn index_param(params: &Value, key: &str) -> R<u16> {
    params
        .get(key)
        .and_then(Value::as_u64)
        .and_then(|v| u16::try_from(v).ok())
        .ok_or_else(|| schema(format!("'{key}' must be a figure index (0..65535)")))
}

fn cell_json(cell: Cell) -> Value {
    json!({ "x": cell.x, "y": cell.y })
}

fn job_json(job: &JobRecord) -> Value {
    json!({
        "id": job.id.0,
        "flags": job.flags,
        "walking_mode": job.walking_mode,
        "walk_to": { "x": job.walk_to.0, "y": job.walk_to.1 },
    })
}

fn hash_json(world: &World) -> String {
    format!("{:016x}", world.state_hash())
}

/// `JobData.des` out of the install's paks, or the reason it could not be read.
fn job_table_from(install: &Path) -> Result<JobTable, String> {
    let mut paks: Vec<PathBuf> = std::fs::read_dir(install.join("pak"))
        .map_err(|e| format!("read {}: {e}", install.join("pak").display()))?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pak")))
        .collect();
    sf_io::pak::sort_mount_order(&mut paks);
    let mut vfs = sf_io::vfs::Vfs::new();
    for pak in &paks {
        vfs.add_pak("", pak).map_err(|e| e.to_string())?;
    }
    let bytes = vfs
        .read_virtual("data/jobdata.des")
        .map_err(|e| e.to_string())?;
    let doc = sf_assets::DesDocument::parse(&bytes).map_err(|e| e.to_string())?;
    JobTable::from_des(&doc).map_err(|e| e.to_string())
}

/// A map named on the command line: the file itself, else the map by NAME (`Greyfell`, or
/// `map/lanfreegame/Name.map`) from the install's, the corpus's and the active mods' maps -
/// loose files or `map.ofpak` packs (unpacked once into the map cache, `sf_mod::MapSources`).
pub(crate) fn resolve_map_by_name(given: &str, install: Option<&Path>) -> Option<PathBuf> {
    let direct = PathBuf::from(given);
    if direct.is_file() {
        return Some(direct);
    }
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(install) = install {
        roots.extend(sf_mod::ModSet::resolve(&sf_mod::mods_root(install)).map_roots());
        roots.push(install.to_path_buf());
    }
    roots.extend(env_path("SPELLFORCE_INSTALL"));
    roots.extend(env_path("SPELLFORCE_CORPUS"));
    if let Some(gamedata) = sf_assets::GamedataDir::resolve() {
        roots.push(gamedata.root().to_path_buf());
    }
    let slashed = given.replace('\\', "/");
    let name = slashed.trim_start_matches("./");
    let file = if name.to_ascii_lowercase().ends_with(".map") {
        name.to_string()
    } else {
        format!("{name}.map")
    };
    let mut candidates = vec![file.clone()];
    if !file.contains('/') {
        for dir in ["map", "map/lanfreegame", "map/lan", "map/campaign"] {
            candidates.push(format!("{dir}/{file}"));
        }
    }
    let sources = sf_mod::MapSources::new(&roots);
    candidates.iter().find_map(|rel| sources.find(rel))
}
/// `game.world.create`: a world over a map's real grid (or a flat one), figure-free.
pub fn cmd_world_create(ctx: &Context, params: &Value) -> R<Value> {
    let install = params
        .get("install")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .or_else(|| env_path("SPELLFORCE_INSTALL"));
    let want_footprints = params
        .get("footprints")
        .and_then(Value::as_bool)
        .unwrap_or(true);

    let (grid, label, footprints) = match params.get("map").and_then(Value::as_str) {
        Some(path) => {
            let resolved = resolve_map_by_name(path, install.as_deref())
                .ok_or_else(|| schema(format!("no map '{path}' (a file, or a map name)")))?;
            let doc = sf_map::MapDocument::load(&resolved)?;
            let mut note = "skipped: not requested".to_string();
            let mut catalog = None;
            if want_footprints {
                let cff = install
                    .as_ref()
                    .map(|i| sf_install::game_files(i).data().join("GameData.cff"));
                match cff {
                    Some(cff) if cff.is_file() => {
                        let db = sf_data::Database::load(&cff)?;
                        catalog = Some(sf_game::footprint::FootprintCatalog::from_database(&db));
                        note = "applied".to_string();
                    }
                    _ => {
                        note = "skipped: no GameData.cff (pass install or set SPELLFORCE_INSTALL)"
                            .to_string()
                    }
                }
            }
            let grid = MapGrid::from_map_with(&doc, catalog.as_ref()).map_err(|e| {
                Error::new(ErrorKind::Parse)
                    .context(format!("map {path}"))
                    .context(e.to_string())
            })?;
            (grid, path.to_string(), note)
        }
        None => {
            let size = params
                .get("size")
                .and_then(Value::as_u64)
                .unwrap_or(DEFAULT_FLAT_SIZE);
            if size == 0 || size > MAX_FLAT_SIZE {
                return Err(schema(format!(
                    "'size' must be 1..={MAX_FLAT_SIZE}, got {size}"
                )));
            }
            let size = u16::try_from(size).map_err(|_| schema("'size' does not fit u16"))?;
            (
                MapGrid::flat(size),
                "flat".to_string(),
                "not applicable: flat grid".to_string(),
            )
        }
    };

    let (jobs, job_note) = match install.as_deref().map(job_table_from) {
        Some(Ok(table)) => (table, "JobData.des from the install".to_string()),
        Some(Err(reason)) => (JobTable::from_millis(&[]), format!("empty: {reason}")),
        None => (
            JobTable::from_millis(&[]),
            "empty: no install (pass install or set SPELLFORCE_INSTALL)".to_string(),
        ),
    };

    let world = World::new(grid, jobs);
    let report = json!({
        "map": label,
        "size": world.grid.size(),
        "tick": world.tick,
        "figures": 0,
        "footprints": footprints,
        "job_table": job_note,
        "state_hash": hash_json(&world),
    });
    ctx.session.borrow_mut().install(world, label);
    Ok(report)
}

/// `game.figure.spawn`: put a bare idle figure on a cell.
pub fn cmd_figure_spawn(ctx: &Context, params: &Value) -> R<Value> {
    let mut session = ctx.session.borrow_mut();
    let world = session.world_mut()?;
    let cell = cell_param(params, "cell", world)?;
    let index = match params.get("index") {
        Some(_) => index_param(params, "index")?,
        None => world
            .figures()
            .map(|(i, _)| i)
            .max()
            .map_or(1, |i| i.saturating_add(1)),
    };
    if world.figure(index).is_some_and(|f| !f.is_free()) {
        return Err(schema(format!("figure slot {index} is already in use")));
    }
    let owner = match params.get("owner") {
        Some(v) => v
            .as_u64()
            .and_then(|o| u16::try_from(o).ok())
            .filter(|o| *o != 0xFFFF)
            .ok_or_else(|| schema("'owner' must be a player index below 65535"))?,
        None => 0,
    };
    world.insert(
        index,
        Figure {
            cell,
            destination: cell,
            owner,
            job: JobRecord {
                id: JobId::WARRIOR_NOTHING,
                ..JobRecord::default()
            },
            ..Figure::default()
        },
    );
    Ok(json!({
        "index": index,
        "cell": cell_json(cell),
        "owner": owner,
        "state_hash": hash_json(world),
    }))
}

/// `game.figure.list`: the live figures in index order.
pub fn cmd_figure_list(ctx: &Context, params: &Value) -> R<Value> {
    let limit = params
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(100)
        .min(MAX_LIST);
    let session = ctx.session.borrow();
    let world = session.world()?;
    let live: Vec<(u16, &Figure)> = world.figures().filter(|(_, f)| !f.is_free()).collect();
    let rows: Vec<Value> = live
        .iter()
        .take(usize::try_from(limit).unwrap_or(usize::MAX))
        .map(|(index, f)| {
            json!({
                "index": index,
                "cell": cell_json(f.cell),
                "owner": f.owner,
                "job": f.job.id.0,
                "flags": f.flags,
            })
        })
        .collect();
    Ok(json!({
        "tick": world.tick,
        "total": live.len(),
        "returned": rows.len(),
        "figures": rows,
    }))
}

/// `game.figure.inspect`: one figure's record, as far as the world models it.
pub fn cmd_figure_inspect(ctx: &Context, params: &Value) -> R<Value> {
    let index = index_param(params, "index")?;
    let session = ctx.session.borrow();
    let world = session.world()?;
    let figure = world
        .figure(index)
        .filter(|f| !f.is_free())
        .ok_or_else(|| schema(format!("no live figure at index {index}")))?;
    Ok(json!({
        "index": index,
        "cell": cell_json(figure.cell),
        "destination": cell_json(figure.destination),
        "height": world.grid.height(figure.cell),
        "owner": figure.owner,
        "race": figure.race,
        "level": figure.level,
        "unit_id": figure.unit_id,
        "npc_id": figure.npc_id,
        "flags": figure.flags,
        "countdown": figure.countdown,
        "job": job_json(&figure.job),
        "next_job": job_json(&figure.next_job),
        "previous_job": job_json(&figure.previous_job),
        "route_nodes": world.route(index).len(),
    }))
}

/// `game.order.walk`: write a figure's pending walking job (FIG-JOB-04 step 1).
pub fn cmd_order_walk(ctx: &Context, params: &Value) -> R<Value> {
    let index = index_param(params, "index")?;
    let run = params.get("run").and_then(Value::as_bool).unwrap_or(false);
    let mut session = ctx.session.borrow_mut();
    let world = session.world_mut()?;
    if world.figure(index).is_none_or(Figure::is_free) {
        return Err(schema(format!("no live figure at index {index}")));
    }
    let to = cell_param(params, "to", world)?;
    world.order_walk(index, to, run);
    Ok(json!({
        "index": index,
        "to": cell_json(to),
        "run": run,
        "tick": world.tick,
    }))
}

/// `game.step`: advance the world, within the session's tick budget.
pub fn cmd_step(ctx: &Context, params: &Value) -> R<Value> {
    let ticks = params.get("ticks").and_then(Value::as_u64).unwrap_or(1);
    let mut session = ctx.session.borrow_mut();
    let tick = session.step(ticks)?;
    let spent = session.spent();
    let world = session.world()?;
    Ok(json!({
        "tick": tick,
        "stepped": ticks,
        "spent": spent,
        "state_hash": hash_json(world),
    }))
}

/// `game.state`: the world in one summary, with its digest.
pub fn cmd_state(ctx: &Context, _params: &Value) -> R<Value> {
    let session = ctx.session.borrow();
    let world = session.world()?;
    let live = world.figures().filter(|(_, f)| !f.is_free()).count();
    Ok(json!({
        "map": session.map(),
        "size": world.grid.size(),
        "tick": world.tick,
        "figures": live,
        "spent": session.spent(),
        "budget": session.budget(),
        "state_hash": hash_json(world),
    }))
}
