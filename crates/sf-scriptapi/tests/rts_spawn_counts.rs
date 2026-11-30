// SPDX-License-Identifier: GPL-3.0-or-later
//! The camps of a campaign map grow by the platform's RTS spawn rules and no further
//! (owner 11-18: "Unit spawns are INCREDIBLY off in Eloni").
//!
//! The rules are read from the map's own `script/p<N>/ClanRtsSpawnP<N>.lua`, run through the
//! shipped `GdsRtsSpawnSystem.lua` with `RtsSpawn`/`InitSpawn` captured: per clan the
//! `MaxClanSize`, the `Init` units and every spawn group's `WaitTime`. Each `RtsSpawn` group spawns
//! one figure per `WaitTime` (its `IsNpcTimeElapsed` timer, reset by the spawn and by a refused
//! spawn) while the clan has fewer than `MaxClanSize` live figures (`Negated(IsClanSize)`,
//! 0x008E78F0); `InitSpawn` puts the `Init` list once and ignores the cap. So after `T` seconds of
//! spawning a clan holds at most `placed + Init + sum over its groups of (1 + T / WaitTime)`, and
//! never more than `max(MaxClanSize, placed + Init)` (SCRIPT-01-46).
//!
//! The run stamps every `RtsSpawnNT` timer (the monument claim, `ClanRtsSpawnP2.lua:16`) once the
//! platform's init has cleared them, then runs 30 game minutes. Eloni, Leafshade and the Shiel.
//! Corpus tests: they skip without the install or the corpus. Heavy (30 game minutes per map).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use sf_game::figure::figure_flags;
use sf_game::{Cell, Figure, GridPlanner, MapGrid, World};
use sf_scriptapi::ScriptApi;

/// Game minutes of spawning each map runs.
const MINUTES: u64 = 30;

fn world_of(install: &Path, map: &Path) -> Option<(World, u32)> {
    let doc = sf_map::MapDocument::load(map).ok()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).ok()?;
    let mut world = World::new(grid, common::job_table(install));
    let platform = sf_game::CampaignTables::from_database(&db)
        .platform_of_map(&map.to_string_lossy())
        .unwrap_or(0);
    world.platform = platform;
    world.place_campaign_objects(&doc);
    world.buildings = sf_game::buildings::Buildings::from_map(&doc);
    world.init_rts(
        &doc,
        Some(Arc::new(sf_game::rts::RtsCatalog::from_database(&db))),
        None,
    );
    let units = Arc::new(sf_game::units::UnitCatalog::from_database(&db));
    world.units = Some(units.clone());
    world.populate_from_map(&doc, &units);
    Some((world, platform))
}

fn avatar_at(world: &mut World, at: Cell) {
    let slot = world.free_slot().expect("a free figure slot");
    let mut figure = Figure {
        owner: 1,
        cell: at,
        ..Figure::default()
    };
    figure.job.task = sf_game::figure::KIND_AVATAR;
    world.insert(slot, figure);
}

/// Live non-player figures per clan byte.
fn clans(world: &World) -> BTreeMap<u8, u32> {
    let mut out = BTreeMap::new();
    for (_, f) in world.figures() {
        if !f.is_free() && !f.has_flag(figure_flags::DEAD) && f.owner != 1 {
            *out.entry(f.clan).or_insert(0) += 1;
        }
    }
    out
}

/// One clan's spawn rules as the platform's Lua states them.
#[derive(Debug, Default)]
struct ClanRules {
    /// `MaxClanSize` (0 = no cap).
    cap: u32,
    /// `Init` / `InitSpawn` units.
    init: u32,
    /// `WaitTime` of every `RtsSpawn` group, in seconds.
    waits: Vec<f64>,
}

/// Run the platform's `ClanRtsSpawnP<N>.lua` again with the two builders captured, and read
/// the clans' caps, initial units and group wait times, and the `RtsSpawnNT` timers.
fn spawn_rules(install: &Path, platform: u32) -> (BTreeMap<u8, ClanRules>, Vec<String>) {
    let mut probe = ScriptApi::new(install, platform).expect("script host");
    probe.load(&[]);
    let src = format!(
        r#"
        OnPlatformOneTimeEvent = function(t) end
        OnOneTimeEvent = function(t) end
        PlatformInitAction = function(a) end
        ProbeCaps = {{}}
        ProbeInits = {{}}
        ProbeTimers = {{}}
        RtsSpawn = function(p) tinsert(ProbeCaps, p) end
        InitSpawn = function(p) tinsert(ProbeInits, p) end
        local nt = RtsSpawnNT
        RtsSpawnNT = function(p) tinsert(ProbeTimers, p.Timer) %nt(p) end
        NumRtsSpawnNT = 0
        InitSpawnNTData = {{}}
        RtsSpawnNTData = {{}}
        RtsSpawnUnitList = {{}}
        PositionList = {{}}
        GlobalSpawnDuration = 90
        NpcId = 0
        dofile("script/P{platform}/ClanRtsSpawnP{platform}.lua")
        local s = ""
        for i = 1, getn(ProbeCaps) do
            local p = ProbeCaps[i]
            s = s .. "R" .. p.Clan .. ":" .. (p.MaxClanSize or 0) .. ":"
            for j = 1, getn(p.Groups) do s = s .. p.Groups[j].WaitTime .. "," end
            s = s .. ";"
        end
        for i = 1, getn(ProbeInits) do
            local p = ProbeInits[i]
            local n = 0
            for j = 1, getn(p.Groups) do n = n + getn(p.Groups[j].Units) end
            s = s .. "I" .. p.Clan .. ":" .. n .. ";"
        end
        for i = 1, getn(ProbeTimers) do s = s .. "T" .. ProbeTimers[i] .. ";" end
        return s
        "#
    );
    let out = probe.eval(&src).expect("the spawn file runs");
    let text = match out.first() {
        Some(sf_lua::Value::Str(s)) => String::from_utf8_lossy(s).into_owned(),
        other => panic!("the probe returned {other:?}"),
    };
    let mut rules: BTreeMap<u8, ClanRules> = BTreeMap::new();
    let mut timers = Vec::new();
    for item in text.split(';').filter(|s| !s.is_empty()) {
        let (tag, rest) = item.split_at(1);
        match tag {
            "R" => {
                let mut parts = rest.split(':');
                let clan: u8 = parts.next().unwrap().parse().unwrap();
                let cap: u32 = parts.next().unwrap().parse().unwrap();
                let r = rules.entry(clan).or_default();
                r.cap = r.cap.max(cap);
                for w in parts
                    .next()
                    .unwrap_or("")
                    .split(',')
                    .filter(|s| !s.is_empty())
                {
                    r.waits.push(w.parse().unwrap());
                }
            }
            "I" => {
                let mut parts = rest.split(':');
                let clan: u8 = parts.next().unwrap().parse().unwrap();
                let n: u32 = parts.next().unwrap().parse().unwrap();
                rules.entry(clan).or_default().init += n;
            }
            "T" if !timers.iter().any(|t| t == rest) => timers.push(rest.to_string()),
            _ => {}
        }
    }
    (rules, timers)
}

/// Run one map: its rules, the stamped timers, `MINUTES` of play; check every clan.
fn check_map(relative: &str, start: Cell) -> Option<Vec<String>> {
    let install = common::install_root()?;
    let map = common::corpus_map(relative)?;
    let (mut world, platform) = world_of(&install, &map)?;
    let (rules, timers) = spawn_rules(&install, platform);
    assert!(!rules.is_empty(), "{relative}: no RTS spawn rules read");
    avatar_at(&mut world, start);
    let placed = clans(&world);
    let mut api = ScriptApi::new(&install, platform).expect("script host");
    api.load(&sf_scriptapi::loader::figures_of(&world));
    // The platform init clears the timers about two seconds in (`PlatformInitAction(
    // ClearGlobalTimeStamp)`, GdsRtsSpawnSystem.lua:158); stamp them after it, as a claim does.
    for _ in 0..100 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    for t in &timers {
        api.set_global_flag(&format!("gt{t}"), true);
    }
    let stamped = world.tick;
    let mut faults = Vec::new();
    let mut grew = 0u32;
    for minute in 1..=MINUTES {
        for _ in 0..600 {
            world.step(&mut GridPlanner);
            api.pump(&mut world);
        }
        let seconds = (world.tick - 1) as f64 / 10.0;
        let now = clans(&world);
        for (clan, r) in &rules {
            let have = now.get(clan).copied().unwrap_or(0);
            let base = placed.get(clan).copied().unwrap_or(0) + r.init;
            let schedule: u32 = r
                .waits
                .iter()
                .map(|w| 1 + (seconds / w.max(1.0)).floor() as u32)
                .sum();
            let bound = if r.cap > 0 {
                (base + schedule).min(r.cap.max(base))
            } else {
                base + schedule
            };
            if have > bound {
                faults.push(format!(
                    "{relative} minute {minute}: clan {clan} holds {have}, the rules allow {bound} \
                     (placed+Init {base}, cap {}, schedule {schedule} for waits {:?})",
                    r.cap, r.waits
                ));
            }
            if minute == MINUTES && have > base {
                grew += have - base;
            }
        }
    }
    println!(
        "{relative}: timers {timers:?} stamped at t{stamped}; after {MINUTES} min {:?}; spawned {grew}",
        clans(&world)
    );
    assert!(
        grew > 0,
        "{relative}: no camp grew in {MINUTES} minutes - the stamped timers did not start the waves"
    );
    Some(faults)
}

fn run(relative: &str, start: Cell) {
    let Some(faults) = check_map(relative, start) else {
        eprintln!("skipped: {relative} or the install absent");
        return;
    };
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

#[test]
#[ignore = "heavy: 30 game minutes of Eloni (~40 s release)"]
fn eloni_camps_grow_by_their_spawn_rules() {
    run("map/campaign/002_eloni.map", Cell::new(360, 48));
}

#[test]
#[ignore = "heavy: 30 game minutes of Leafshade (~40 s release)"]
fn leafshade_camps_grow_by_their_spawn_rules() {
    run("map/campaign/003_leafshade.map", Cell::new(91, 142));
}

#[test]
#[ignore = "heavy: 30 game minutes of the Shiel (~40 s release)"]
fn the_shiel_camps_grow_by_their_spawn_rules() {
    run("map/campaign/004_the_shiel.map", Cell::new(153, 418));
}
