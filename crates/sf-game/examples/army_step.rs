// SPDX-License-Identifier: GPL-3.0-or-later
//! The army step rig (ours, simstep16): per-tick worst cases of `World::step` for the owner's
//! scenario - a full army ordered across the whole map with one command, and a wave re-planning
//! when its target dies.
//!
//! It loads a real map (Eloni or a free-game map) with the install's unit table, spawns an army of
//! `--count` figures and issues the one command (`World::order_group_walk`). Every tick the probe
//! hook sums the stages ([`sf_game::probe`]), and the rig keeps the worst tick of the whole run:
//! its wall time, its path stage, its figure count and the tick it happened on.
//!
//! `--mode wave` orders the army onto a handful of enemy figures and kills them part way
//! (`figure_flags::DEAD`, the state a blow leaves), so every attacker's battle check has to pick a
//! new target and plan a new path.
//!
//! Nothing here is a rule of the game: it is a measurement, so it takes paths as arguments and
//! prints what it measured. Run it in release (a debug build is not performance):
//!
//! ```text
//! cargo run --release -p sf-game --example army_step -- --map map/campaign/002_eloni.map \
//!     --count 150 --mode walk --ticks 600
//! ```

#![allow(
    clippy::indexing_slicing,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic
)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use sf_game::figure::figure_flags;
use sf_game::probe::{self, Stage};
use sf_game::{Cell, GridPlanner, MapGrid, World};

struct Args {
    map: PathBuf,
    count: usize,
    ticks: u64,
    warm: u64,
    mode: String,
    kill_tick: u64,
    enemies: usize,
    owner: u16,
    /// `Game.OrderStagger` on: one tick makes at most three start-of-walk plans. Off (the
    /// shipped default) every figure plans in the order's tick, as the engine does.
    stagger: bool,
}

fn parse_args() -> Args {
    let mut args = Args {
        map: PathBuf::from("map/campaign/002_eloni.map"),
        count: 150,
        ticks: 600,
        warm: 30,
        mode: "walk".to_string(),
        kill_tick: 260,
        enemies: 6,
        owner: 1,
        stagger: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(key) = it.next() {
        let mut value = || it.next().unwrap_or_default();
        match key.as_str() {
            "--map" => args.map = PathBuf::from(value()),
            "--count" => args.count = value().parse().unwrap_or(args.count),
            "--ticks" => args.ticks = value().parse().unwrap_or(args.ticks),
            "--warm" => args.warm = value().parse().unwrap_or(args.warm),
            "--mode" => args.mode = value(),
            "--kill-tick" => args.kill_tick = value().parse().unwrap_or(args.kill_tick),
            "--enemies" => args.enemies = value().parse().unwrap_or(args.enemies),
            "--owner" => args.owner = value().parse().unwrap_or(args.owner),
            "--stagger" => args.stagger = true,
            other => panic!("unknown argument {other}"),
        }
    }
    args
}

fn corpus_root() -> PathBuf {
    std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"D:\spellforce_reconstruction\game_data\unpacked"))
}

fn install_root() -> PathBuf {
    std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"D:\spellforce_reconstruction\game_data\gamefiles_shard"))
}

/// The job table from the install's paks (`data\JobData.des`, FIG-JOB-02).
fn job_table(install: &Path) -> sf_game::JobTable {
    let mut vfs = sf_io::vfs::Vfs::new();
    let mut paks: Vec<PathBuf> = std::fs::read_dir(install.join("pak"))
        .map(|d| {
            d.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pak")))
                .collect()
        })
        .unwrap_or_default();
    sf_io::pak::sort_mount_order(&mut paks);
    for pak in &paks {
        let _ = vfs.add_pak("", pak);
    }
    match vfs.read_virtual("data/jobdata.des") {
        Ok(bytes) => match sf_assets::DesDocument::parse(&bytes) {
            Ok(doc) => sf_game::JobTable::from_des(&doc)
                .unwrap_or_else(|_| sf_game::JobTable::from_millis(&[])),
            Err(_) => sf_game::JobTable::from_millis(&[]),
        },
        Err(_) => sf_game::JobTable::from_millis(&[]),
    }
}

/// The highest-level spawnable unit of the owner's race (a free-game army's front line).
fn army_unit(world: &World, owner: u16) -> Option<u16> {
    let units = world.units.as_ref()?;
    let race = 1 + (owner.saturating_sub(1) % 3) as u8;
    let mut best: Option<(u16, u8)> = None;
    for id in units.unit_ids() {
        let Some(def) = units.unit(id) else { continue };
        if def.race != race || !units.is_spawnable(id) || !(4..=20).contains(&def.level) {
            continue;
        }
        if best.is_none_or(|(_, lvl)| def.level > lvl) {
            best = Some((id, def.level));
        }
    }
    best.map(|(id, _)| id)
}

/// A walkable cell of the start's sector as far from `from` as the map allows (the other side of
/// the whole map).
fn far_cell(grid: &MapGrid, from: Cell) -> Cell {
    let sector = grid.sector(from);
    let mut best = (0u32, from);
    let side = grid.size();
    for y in 1..side.saturating_sub(1) {
        for x in 1..side.saturating_sub(1) {
            let cell = Cell::new(x, y);
            let Some(state) = grid.cell(cell) else {
                continue;
            };
            if state.path_bits == 0 || state.sector != sector {
                continue;
            }
            let d = sf_game::path::heuristic(from, cell);
            if d > best.0 {
                best = (d, cell);
            }
        }
    }
    best.1
}

/// The first walkable cell near `centre`, searched outward in square rings.
fn walkable_near(grid: &MapGrid, centre: Cell) -> Cell {
    let side = grid.size();
    for ring in 0..side {
        for dy in -(ring as i32)..=(ring as i32) {
            for dx in -(ring as i32)..=(ring as i32) {
                let (Ok(x), Ok(y)) = (
                    u16::try_from(i32::from(centre.x) + dx),
                    u16::try_from(i32::from(centre.y) + dy),
                ) else {
                    continue;
                };
                let cell = Cell::new(x, y);
                if grid.cell(cell).is_some_and(|c| c.path_bits != 0) {
                    return cell;
                }
            }
        }
    }
    centre
}

/// The first `count` walkable, unfigured cells around `centre`, searched outward in square rings
/// (a parade ground for the army, wider than `spawn_cell`'s four rings).
fn parade_ground(world: &World, centre: Cell, count: usize) -> Vec<Cell> {
    let side = world.grid.size();
    let taken_by_figures = |cell: Cell| {
        world
            .figures()
            .any(|(_, f)| !f.is_free() && !f.has_flag(figure_flags::DEAD) && f.cell == cell)
    };
    let mut cells = Vec::with_capacity(count);
    let mut seen: Vec<Cell> = Vec::with_capacity(count);
    for ring in 0..side {
        for dy in -(ring as i32)..=(ring as i32) {
            for dx in -(ring as i32)..=(ring as i32) {
                if dx.abs().max(dy.abs()) != ring as i32 {
                    continue;
                }
                let (Ok(x), Ok(y)) = (
                    u16::try_from(i32::from(centre.x) + dx),
                    u16::try_from(i32::from(centre.y) + dy),
                ) else {
                    continue;
                };
                if x >= side || y >= side {
                    continue;
                }
                let cell = Cell::new(x, y);
                if !world.grid.cell(cell).is_some_and(|c| c.path_bits != 0)
                    || seen.contains(&cell)
                    || taken_by_figures(cell)
                {
                    continue;
                }
                seen.push(cell);
                cells.push(cell);
                if cells.len() == count {
                    return cells;
                }
            }
        }
    }
    cells
}

#[derive(Default)]
struct TickRecord {
    stages: BTreeMap<&'static str, f64>,
    calls: BTreeMap<&'static str, u32>,
    stack: Vec<(Stage, Instant)>,
}

thread_local! {
    static RECORD: std::cell::RefCell<TickRecord> = std::cell::RefCell::new(TickRecord::default());
}

fn hook(stage: Stage, enter: bool) {
    let now = Instant::now();
    RECORD.with(|r| {
        let mut r = r.borrow_mut();
        if enter {
            if let Some(&(top, since)) = r.stack.last() {
                *r.stages.entry(top.name()).or_insert(0.0) +=
                    now.saturating_duration_since(since).as_secs_f64() * 1000.0;
            }
            *r.calls.entry(stage.name()).or_insert(0) += 1;
            r.stack.push((stage, now));
        } else if let Some((top, since)) = r.stack.pop() {
            *r.stages.entry(top.name()).or_insert(0.0) +=
                now.saturating_duration_since(since).as_secs_f64() * 1000.0;
            if let Some(top) = r.stack.last_mut() {
                top.1 = now;
            }
        }
    });
}

type Stages = BTreeMap<&'static str, f64>;

fn take_tick() -> (Stages, BTreeMap<&'static str, u32>) {
    RECORD.with(|r| {
        let mut r = r.borrow_mut();
        (std::mem::take(&mut r.stages), std::mem::take(&mut r.calls))
    })
}

/// The worst tick of a run: which tick, its step, its path, its figures, its path calls.
struct Worst {
    tick: u64,
    step_ms: f64,
    path_ms: f64,
    figures: usize,
    paths: u32,
    stages: Stages,
}

fn main() {
    let args = parse_args();
    let corpus = corpus_root();
    let install = install_root();
    let map_path = if args.map.is_absolute() {
        args.map.clone()
    } else {
        corpus.join(&args.map)
    };
    let doc = sf_map::MapDocument::load(&map_path).expect("the map loads");
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff"))
        .expect("GameData.cff loads");
    let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).expect("the grid builds");
    let side = grid.size();
    let mut world = World::new(grid, job_table(&install));
    world.set_order_stagger(args.stagger);
    world.platform = sf_game::CampaignTables::from_database(&db)
        .platform_of_map(&map_path.to_string_lossy())
        .unwrap_or(0);
    world.place_campaign_objects(&doc);
    world.buildings = sf_game::buildings::Buildings::from_map(&doc);
    world.init_rts(
        &doc,
        Some(Arc::new(sf_game::rts::RtsCatalog::from_database(&db))),
        Some(Arc::new(footprints)),
    );
    let units = Arc::new(sf_game::units::UnitCatalog::from_database(&db));
    world.units = Some(units.clone());
    world.populate_from_map(&doc, &units);
    world.set_battle_rules(sf_game::BattleRules::from_database(&db));
    world.enable_creature_ai();

    let unit = army_unit(&world, args.owner).expect("a spawnable army unit");
    // The start: a walkable cell near the map's middle, then the far side of the same sector.
    let start = walkable_near(&world.grid, Cell::new(side / 2, side / 2));
    let far = far_cell(&world.grid, start);
    eprintln!(
        "army_step: map {} grid {side} unit {unit} start {start:?} far {far:?} distance {} \
         count {} mode {}",
        args.map.display(),
        sf_game::path::heuristic(start, far),
        args.count,
        args.mode,
    );

    let mut taken: Vec<Cell> = Vec::new();
    let mut army: Vec<u16> = Vec::new();
    for cell in parade_ground(&world, start, args.count) {
        taken.push(cell);
        if let Some(slot) = world.spawn_figure(unit, cell, args.owner) {
            army.push(slot);
        }
    }
    assert!(
        army.len() >= args.count / 2,
        "the army spawned: {}",
        army.len()
    );

    // The wave's targets: enemy figures standing at the far end.
    let mut enemies: Vec<u16> = Vec::new();
    if args.mode == "wave" {
        let mut taken: Vec<Cell> = Vec::new();
        for cell in parade_ground(&world, far, args.enemies) {
            taken.push(cell);
            if let Some(slot) = world.spawn_figure(unit, cell, 0) {
                enemies.push(slot);
            }
        }
        eprintln!("army_step: {} enemy targets at {far:?}", enemies.len());
    }

    // Let the world settle (page the map's own figures in, take their first idle turns) before
    // the measured ticks: the owner's scenario starts mid-game, not on the map's first tick.
    let mut planner = GridPlanner;
    for _ in 0..args.warm {
        world.step(&mut planner);
    }

    // The one command.
    if std::env::var_os("ARMY_STEP_QUAD_PROBE").is_some() {
        let cells: Vec<Cell> = parade_ground(&world, start, args.count);
        eprintln!(
            "quad probe: {} nodes, {} leaves",
            world.quads.nodes().len(),
            world.quads.nodes().iter().filter(|n| n.is_leaf()).count()
        );
        let mut min_cost = u8::MAX;
        let mut costs: BTreeMap<u8, u32> = BTreeMap::new();
        for y in 0..side {
            for x in 0..side {
                if let Some(c) = world.grid.cell(Cell::new(x, y)) {
                    let w = world.grid.tile(c.tile).walk_cost();
                    *costs.entry(w).or_insert(0) += 1;
                    if c.path_bits != 0 {
                        min_cost = min_cost.min(w);
                    }
                }
            }
        }
        eprintln!("grid walk costs {costs:?} min walkable {min_cost}");
        let t = Instant::now();
        let mut n = 0usize;
        for &slot in &army {
            let occ = world.occupancy(slot);
            if occ.get(far).is_some() {
                n += 1;
            }
        }
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        eprintln!(
            "occupancy probe: {} builds in {ms:.2} ms ({:.1} us each), {n} held far",
            army.len(),
            ms * 1000.0 / army.len().max(1) as f64
        );
        let t = Instant::now();
        let mut ok = 0usize;
        let mut total = 0usize;
        for &cell in &cells {
            if let Some(route) = world.quads.route(cell, far) {
                ok += 1;
                total += route.len();
            }
        }
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        eprintln!(
            "quad probe: {} routes in {ms:.2} ms ({:.3} ms each), {} found, {} nodes total",
            cells.len(),
            ms / cells.len().max(1) as f64,
            ok,
            total
        );
    }
    let started = Instant::now();
    if args.mode == "wave" {
        let targets = enemies.clone();
        for (i, &f) in army.iter().enumerate() {
            if let Some(&e) = targets.get(i % targets.len().max(1)) {
                world.order_attack(f, e);
            }
        }
    } else {
        world.order_group_walk(&army, far, true);
    }
    eprintln!(
        "army_step: one command over {} figures took {:.3} ms",
        army.len(),
        started.elapsed().as_secs_f64() * 1000.0
    );

    // Measure every tick.
    RECORD.with(|r| *r.borrow_mut() = TickRecord::default());
    probe::set_hook(Some(hook));
    let mut worst = Worst {
        tick: 0,
        step_ms: 0.0,
        path_ms: 0.0,
        figures: 0,
        paths: 0,
        stages: Stages::new(),
    };
    let mut worst_path: (f64, u64, usize, u32, Stages) = (0.0, 0, 0, 0, Stages::new());
    let mut all: Vec<f64> = Vec::with_capacity(args.ticks as usize);
    let mut max_calls: u32 = 0;
    let mut max_plans: u16 = 0;
    let mut waiting_worst: usize = 0;
    let mut killed = false;
    let mut kill_at: Option<u64> = None;
    let mut tick_fold: u64 = 0;
    let mut kill_window: (u64, f64, f64) = (0, 0.0, 0.0); // tick, step ms, path ms
    for _ in 0..args.ticks {
        let _ = take_tick();
        let t = Instant::now();
        world.step(&mut planner);
        let step_ms = t.elapsed().as_secs_f64() * 1000.0;
        let (stages, calls) = take_tick();
        let path_ms = stages.get("path").copied().unwrap_or(0.0);
        let figures = world.figures().filter(|(_, f)| !f.is_free()).count();
        let paths = calls.get("path").copied().unwrap_or(0);
        let plans = world.plans_this_tick();
        max_plans = max_plans.max(plans);
        waiting_worst = waiting_worst.max(world.plan_queue().len());
        all.push(step_ms);
        // The determinism check: the same run of the same binary must fold to the same number,
        // and a change that keeps every plan must fold to it too.
        tick_fold = tick_fold
            .wrapping_mul(0x0000_0100_0000_01b3)
            .wrapping_add(world.state_hash());
        max_calls = max_calls.max(paths);
        if step_ms > worst.step_ms {
            worst = Worst {
                tick: world.tick,
                step_ms,
                path_ms,
                figures,
                paths,
                stages: stages.clone(),
            };
        }
        if path_ms > worst_path.0 {
            worst_path = (path_ms, world.tick, figures, paths, stages.clone());
        }
        if let Some(at) = kill_at {
            if world.tick >= at && world.tick <= at + 10 && step_ms > kill_window.1 {
                kill_window = (world.tick, step_ms, path_ms);
            }
        }
        if args.mode == "wave" && !killed && world.tick >= args.kill_tick && enemies.len() > 1 {
            killed = true;
            kill_at = Some(world.tick);
            // The blow lands between ticks: the targets are corpses from here on, so every
            // attacker's battle check has to pick a new one.
            for &e in enemies.iter().skip(1) {
                if let Some(f) = world.figure_mut(e) {
                    f.flags |= figure_flags::DEAD;
                    f.stats.life.used = f.stats.life.base;
                }
            }
            eprintln!(
                "army_step: targets killed at tick {} ({} left alive)",
                world.tick,
                enemies.len() - 1
            );
        }
    }
    probe::set_hook(None);

    all.sort_by(f64::total_cmp);
    let pct = |q: f64| all[((all.len() - 1) as f64 * q).round() as usize];
    let mean = all.iter().sum::<f64>() / all.len() as f64;
    println!(
        "army_step result: mode {} count {} ticks {}",
        args.mode,
        army.len(),
        args.ticks
    );
    println!(
        "step ms: mean {mean:.2} p50 {:.2} p95 {:.2} p99 {:.2} max {:.2}",
        pct(0.5),
        pct(0.95),
        pct(0.99),
        pct(1.0),
    );
    println!(
        "worst step: tick {} {:.2} ms (path {:.2}, figures {}, path calls {})",
        worst.tick, worst.step_ms, worst.path_ms, worst.figures, worst.paths
    );
    let mut line = String::from("worst tick stages:");
    for (name, ms) in &worst.stages {
        line.push_str(&format!(" {name} {ms:.2}"));
    }
    println!("{line}");
    println!(
        "worst path: tick {} {:.2} ms (figures {}, path calls {})",
        worst_path.1, worst_path.0, worst_path.2, worst_path.3
    );
    println!("path calls per tick: max {max_calls}");
    println!(
        "plans per tick: max {max_plans} (option {}, budget {}), figures waiting at most {waiting_worst}",
        if args.stagger { "on" } else { "off" },
        sf_game::world::PLAN_BUDGET
    );
    println!(
        "sim hash: end {:016x}, every measured tick folded {:016x}",
        world.state_hash(),
        tick_fold
    );
    if kill_at.is_some() {
        println!(
            "the ten ticks after the kill: worst tick {} {:.2} ms (path {:.2})",
            kill_window.0, kill_window.1, kill_window.2
        );
    }
}
