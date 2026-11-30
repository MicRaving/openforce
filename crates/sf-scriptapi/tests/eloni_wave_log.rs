// SPDX-License-Identifier: GPL-3.0-or-later
//! D4 (OWNER-3) round 2: the wave layer of Eloni's camps around the gate's opening, logged per
//! clan from the playtest save `lia3_gate_key.sav` (the key in the bag, the gate shut): every wave
//! launch (tick, clan, size), the live members per clan against the cap, the spawner's
//! successful `SpawnUnit` fires per 1000 ticks, and the clan-size refusals.
//!
//! Heavy and ignored: `cargo test --release -p sf-scriptapi --test eloni_wave_log -- --ignored
//! --nocapture`. `OPENFORCE_LIA3_SAVE` names the save (game data, never committed).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use sf_game::figure::figure_flags;
use sf_game::{GridPlanner, World};
use sf_scriptapi::ScriptApi;

/// `kind::ATTACK` of `ai/goals.rs`: a wave group.
const ATTACK_GROUP: u8 = 8;
const SAVE: &str =
    r"D:\spellforce_reconstruction\Rust\target\playtest\pt-lia3\save\lia3_gate_key.sav";

fn load() -> Option<(World, ScriptApi)> {
    let install = common::install_root()?;
    let bytes = std::fs::read(
        std::env::var_os("OPENFORCE_LIA3_SAVE")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(SAVE)),
    )
    .ok()?;
    let corpus = common::corpus_root()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let catalog = sf_game::footprint::FootprintCatalog::from_database(&db);
    let read_map = |name: &str| std::fs::read(corpus.join(name.replace('\\', "/"))).ok();
    let ctx = sf_gamesave::LoadContext {
        jobs: common::job_table(&install),
        footprints: Some(&catalog),
        map_bytes: &read_map,
    };
    let (mut world, session) = sf_gamesave::load(&bytes, &ctx).ok()?;
    world.platform = 2;
    world.footprints = Some(Arc::new(catalog.clone()));
    let doc = sf_map::MapDocument::load(&corpus.join("map/campaign/002_eloni.map")).ok()?;
    world.init_rts(
        &doc,
        Some(Arc::new(sf_game::rts::RtsCatalog::from_database(&db))),
        Some(Arc::new(catalog)),
    );
    session.apply_rts(&mut world).unwrap();
    world.units = Some(Arc::new(sf_game::units::UnitCatalog::from_database(&db)));
    if world.battle.is_none() {
        world.set_battle_rules(sf_game::BattleRules::from_database(&db));
        world.enable_creature_ai();
    }
    let mut api = ScriptApi::new(&install, 2).unwrap();
    api.load_with(&[], &[]);
    api.import_chunks(&session.script_chunks().unwrap())
        .unwrap();
    Some((world, api))
}

fn live_per_clan(world: &World) -> BTreeMap<u8, u32> {
    let mut out = BTreeMap::new();
    for (_, f) in world.figures() {
        if !f.is_free() && f.flags & 0x0A == 0 && !f.has_flag(figure_flags::DEAD) && f.owner != 1 {
            *out.entry(f.clan).or_insert(0) += 1;
        }
    }
    out
}

#[test]
#[ignore = "heavy: the lia3 save, 12000 ticks"]
fn the_waves_of_eloni_around_the_gates_opening() {
    let Some((mut world, mut api)) = load() else {
        eprintln!("skipped: the lia3 save or the install is absent");
        return;
    };
    let before: u32 = std::env::var("WAVE_LOG_BEFORE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(6000);
    let after: u32 = std::env::var("WAVE_LOG_AFTER")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(6000);
    println!("save tick {}", world.tick);
    let mut seen: BTreeSet<(u8, u8)> = BTreeSet::new();
    let mut fires_seen = 0usize;
    let mut spawn_ok: BTreeMap<u8, u32> = BTreeMap::new();
    let mut launches: Vec<(u64, u8, u8)> = Vec::new();
    let total = before + after;
    for t in 0..total {
        if t == before {
            println!("== gate opens at tick {} ==", world.tick);
            api.set_global_flag("gfEloniGateOpen", true);
        }
        world.step(&mut GridPlanner);
        api.pump(&mut world);
        // New attack groups of every clan = launches.
        for (&clan, c) in &world.ai.clans {
            for (&gid, g) in &c.goal.groups {
                if g.kind == ATTACK_GROUP && seen.insert((clan, gid)) {
                    launches.push((world.tick, clan, g.size));
                }
            }
        }
        // The spawner's successes.
        let fired = api.fired();
        for f in &fired[fires_seen..] {
            if f.transition.contains("SpawnGroupSpawnUnit") {
                *spawn_ok.entry(0).or_insert(0) += 1;
            }
        }
        fires_seen = fired.len();
        if (t + 1) % 1000 == 0 {
            let live = live_per_clan(&world);
            let waves: BTreeMap<u8, (usize, u32)> = world
                .ai
                .clans
                .iter()
                .map(|(&id, c)| {
                    let atk: Vec<_> = c
                        .goal
                        .groups
                        .values()
                        .filter(|g| g.kind == ATTACK_GROUP)
                        .collect();
                    (
                        id,
                        (atk.len(), atk.iter().map(|g| g.members.len() as u32).sum()),
                    )
                })
                .filter(|(_, w)| w.0 > 0)
                .collect();
            let hero = world
                .figures()
                .filter(|(_, f)| !f.is_free() && f.owner == 1 && !f.has_flag(figure_flags::DEAD))
                .count();
            println!(
                "t+{:>5} spawn-ok {:?} live {:?} standing waves (n, members) {:?} player figs {}",
                t + 1,
                spawn_ok.get(&0).copied().unwrap_or(0),
                live,
                waves,
                hero
            );
            spawn_ok.clear();
        }
    }
    println!("launches (tick, clan, size):");
    for l in &launches {
        println!("  {l:?}");
    }
}

/// `MaxClanSize` of `p2/ClanRtsSpawnP2.lua` (the NT camps and the scripted ones).
const CAPS: [(u8, u32); 17] = [
    (27, 30),
    (26, 25),
    (25, 30),
    (24, 12),
    (23, 20),
    (22, 20),
    (21, 18),
    (20, 20),
    (19, 12),
    (18, 20),
    (17, 30),
    (16, 35),
    (15, 6),
    (14, 45),
    (13, 20),
    (12, 30),
    (10, 5),
];

/// D4 round 3: the gate-open steady state of the owner's `udo~002_eloni.sav` (the stone gate is
/// already open in it), ours, for `WAVE_TICKS` (default 7350) with the player passive: no order
/// is given, the figures of the save fight what comes by their own auto-battle. Per 600-tick
/// bucket: successful spawns, the clans at their cap at the bucket's end, the wave launches
/// (clan:size) and the live count per clan. The original's table is
/// `wave_decode.py WAVE-D4.jsonl --bucket 600` [trace WAVE-D4].
#[test]
#[ignore = "heavy: the owner's gate-open save, 7350 ticks"]
fn the_camps_in_the_gate_open_steady_state() {
    let Some((mut world, mut api)) = load() else {
        eprintln!("skipped: the save or the install is absent");
        return;
    };
    let total: u32 = std::env::var("WAVE_TICKS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(7350);
    println!("save tick {}", world.tick);
    for (k, v) in api.global_vars() {
        if k.starts_with("gtEloni")
            || k.starts_with("gfEloni")
            || k.starts_with("gfRtsSpawnNT") && k.contains("Destroyed")
        {
            println!("GLOBAL {k} = {v}");
        }
    }
    let mut present: BTreeSet<(u8, u8)> = BTreeSet::new();
    let mut fires_seen = 0usize;
    let mut spawns = 0u32;
    let mut launches: Vec<(u8, u8)> = Vec::new();
    let mut all: Vec<(u32, u8, u8)> = Vec::new();
    let mut per_group: BTreeMap<u32, u32> = BTreeMap::new();
    for t in 0..total {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
        let mut now = BTreeSet::new();
        for (&clan, c) in &world.ai.clans {
            for (&gid, g) in &c.goal.groups {
                if g.kind == ATTACK_GROUP {
                    now.insert((clan, gid));
                    if !present.contains(&(clan, gid)) {
                        launches.push((clan, g.size));
                        all.push((t, clan, g.size));
                    }
                }
            }
        }
        present = now;
        let fired = api.fired();
        for f in &fired[fires_seen..] {
            if let Some(rest) = f.transition.split("SpawnGroupSpawnUnit").nth(1) {
                spawns += 1;
                let idx: u32 = rest
                    .split('_')
                    .next()
                    .and_then(|n| n.parse().ok())
                    .unwrap_or(0);
                *per_group.entry(idx).or_insert(0) += 1;
            }
        }
        fires_seen = fired.len();
        if (t + 1) % 600 == 0 || t + 1 == total {
            let live = live_per_clan(&world);
            let at_cap: Vec<u8> = CAPS
                .iter()
                .filter(|(c, cap)| live.get(c).copied().unwrap_or(0) >= *cap)
                .map(|(c, _)| *c)
                .collect();
            let player = world
                .figures()
                .filter(|(_, f)| !f.is_free() && f.owner == 1 && !f.has_flag(figure_flags::DEAD))
                .count();
            let waves: Vec<String> = launches.iter().map(|(c, s)| format!("{c}:{s}")).collect();
            println!(
                "[{:>5}] spawns {spawns:>2} formations {:>2} {waves:?} at-cap {at_cap:?} live {:?} player {player}",
                (t / 600) * 600,
                launches.len(),
                CAPS.iter()
                    .map(|(c, _)| (*c, live.get(c).copied().unwrap_or(0)))
                    .collect::<Vec<_>>()
            );
            spawns = 0;
            launches.clear();
        }
    }
    println!("launch ticks (t, clan, size): {all:?}");
    println!("SPAWNS per RtsSpawn index (1..12 = clans 27..16, 13 = clan 15, 14 = 14, 15 = 13, 16 = 12, 17 = 10): {per_group:?}");
}
