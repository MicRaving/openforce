// SPDX-License-Identifier: GPL-3.0-or-later
//! SPAWN-004 / SPAWN-009 / SPAWN-011: the RTS camps of a campaign map grow at the rate the map's
//! own Lua states, stop after the global spawn duration, and wait for their goal as the platform's
//! own `Ai.lua` gives it.
//!
//! - SPAWN-004: the spawn-rate test used to assert only an upper bound, so a spawner ten times too
//!   slow passed. The lower bound comes from the engine's own numbers: a group's transition waits
//!   `IsNpcTimeElapsed{WaitTime}` and its poller asks every `WaitTime*10*0.49 + random(0,5)` ticks
//!   (`GdsRtsSpawnSystem.lua:550-553`), so one spawn takes at most `1.49*WaitTime + 0.5` seconds;
//!   a group whose `SpawnData` begins at `B` minutes has spawned at least
//!   `floor((T - 60*B) / (1.49*WaitTime + 0.5))` by `T`. The cap (`MaxClanSize`) and `Init` units
//!   clamp it. Every clan of Eloni is checked every minute over 30 game minutes.
//! - SPAWN-009: `GlobalSpawnDuration = 90` (`p2/ClanRtsSpawnP2.lua:4`): the first spawn wave of a
//!   camp runs on, every later wave's begin conditions include
//!   `Negated(IsGlobalTimeElapsed{timer, 90*60})` (`GdsRtsSpawnSystem.lua:236-242`). The test runs
//!   Eloni past 90 minutes, kills the goblin camp (clan 27) and watches what comes back: only the
//!   first wave's units (`{784,777}`) may, never a unit of the later waves (`262`, `266`, `783`).
//! - SPAWN-011: the Eloni bridge camp (clan 16) with the map's own `Ai.lua` loaded; it waits behind
//!   the shut stone gate and its waves leave once the gate opens. The gate is opened through the
//!   real talk order on `n3162.lua` with the large gate key (3178), not by setting its flag.
//!
//! Heavy: `cargo test -p sf-scriptapi --test spawn_rates_final -- --ignored --nocapture`. Skips
//! when the install or the corpus is absent (the wave test also needs the owner's Eloni save,
//! `OPENFORCE_ELONI_SAVE` names another copy).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sf_game::figure::figure_flags;
use sf_game::{Cell, GridPlanner, MapGrid, World};
use sf_scriptapi::dialog::{DialogEvent, DialogOut};
use sf_scriptapi::ScriptApi;

/// The engine's own worst-case spawn cycle, in seconds (`GdsRtsSpawnSystem.lua:550-553`): the
/// wait plus its poller's `0.49*WaitTime + random(0,5)` tick interval.
fn cycle(wait: f64) -> f64 {
    1.49 * wait + 0.5
}

// --- the map's own spawn rules -----------------------------------------------------------------

#[derive(Debug, Clone)]
struct Group {
    /// `BeginTime` of the `SpawnData` row, in minutes (0 = the first wave).
    begin: f64,
    /// `WaitTime` in seconds.
    wait: f64,
    units: Vec<u16>,
}

#[derive(Debug, Default, Clone)]
struct ClanRules {
    cap: u32,
    init: u32,
    groups: Vec<Group>,
}

/// Run the platform's `ClanRtsSpawnP<N>.lua` again with `RtsSpawnNT` captured, and read per clan
/// the cap, the `Init` units and every spawn group (`BeginTime`, `WaitTime`, units), plus the
/// timers the platform stamps.
fn spawn_rules(install: &Path, platform: u32) -> (BTreeMap<u8, ClanRules>, Vec<String>) {
    let mut probe = ScriptApi::new(install, platform).expect("script host");
    probe.load(&[]);
    let src = format!(
        r#"
        OnPlatformOneTimeEvent = function(t) end
        OnOneTimeEvent = function(t) end
        PlatformInitAction = function(a) end
        InitSpawn = function(p) end
        Probe = {{}}
        ProbeTimers = {{}}
        local nt = RtsSpawnNT
        RtsSpawnNT = function(p) tinsert(Probe, p) return %nt(p) end
        NumRtsSpawnNT = 0
        InitSpawnNTData = {{}}
        RtsSpawnNTData = {{}}
        RtsSpawnUnitList = {{}}
        PositionList = {{}}
        GlobalSpawnDuration = 90
        NpcId = 0
        dofile("script/P{platform}/ClanRtsSpawnP{platform}.lua")
        local s = ""
        for i = 1, getn(Probe) do
            local p = Probe[i]
            local init = 0
            if p.Init and type(p.Init) == "table" then init = getn(p.Init) end
            s = s .. "R" .. p.Clan .. ":" .. p.MaxClanSize .. ":" .. init .. ":"
            local keys = tkeys(p.SpawnData)
            sort(keys)
            for j = 1, getn(keys) do
                local b = keys[j]
                local row = p.SpawnData[b]
                local w = (row.Seconds or 0) + (row.Minutes or 0) * 60
                s = s .. b .. "," .. w .. ","
                for k = 1, getn(row.Units) do s = s .. row.Units[k] .. " " end
                s = s .. ";"
            end
            s = s .. "|"
            s = s .. "T" .. p.Timer .. "|"
        end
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
    for item in text.split('|').filter(|s| !s.is_empty()) {
        if let Some(timer) = item.strip_prefix('T') {
            if !timers.iter().any(|t| t == timer) {
                timers.push(timer.to_string());
            }
            continue;
        }
        let Some(rest) = item.strip_prefix('R') else {
            continue;
        };
        let mut parts = rest.split(':');
        let clan: u8 = parts.next().unwrap().parse().unwrap();
        let cap: u32 = parts.next().unwrap().parse().unwrap();
        let init: u32 = parts.next().unwrap().parse().unwrap();
        let r = rules.entry(clan).or_default();
        r.cap = r.cap.max(cap);
        r.init += init;
        for group in parts
            .next()
            .unwrap_or("")
            .split(';')
            .filter(|s| !s.is_empty())
        {
            let mut f = group.split(',');
            let begin: f64 = f.next().unwrap().parse().unwrap();
            let wait: f64 = f.next().unwrap().parse().unwrap();
            let units: Vec<u16> = f
                .next()
                .unwrap_or("")
                .split_whitespace()
                .filter_map(|u| u.parse().ok())
                .collect();
            r.groups.push(Group { begin, wait, units });
        }
    }
    (rules, timers)
}

// --- the world ---------------------------------------------------------------------------------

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
    world.footprints = Some(Arc::new(footprints.clone()));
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
    Some((world, platform))
}

fn avatar_at(world: &mut World, at: Cell) -> u16 {
    let slot = world.free_slot().expect("a free figure slot");
    let units = world.units.clone().unwrap();
    let mut hero = units.build_avatar(
        &sf_game::AvatarChoice::default(),
        &sf_game::StarterKit::default(),
        at,
    );
    hero.cell = at;
    hero.destination = at;
    hero.owner = 1;
    world.insert(slot, hero);
    world.start_idle(slot);
    slot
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

/// The live non-player figures of one clan: (slot, unit).
fn clan_figures(world: &World, clan: u8) -> Vec<(u16, u16)> {
    world
        .figures()
        .filter(|(_, f)| {
            !f.is_free() && !f.has_flag(figure_flags::DEAD) && f.owner != 1 && f.clan == clan
        })
        .map(|(slot, f)| (slot, f.unit_id))
        .collect()
}

fn step(world: &mut World, api: &mut ScriptApi, ticks: u32) {
    for _ in 0..ticks {
        world.step(&mut GridPlanner);
        api.pump(world);
    }
}

// --- SPAWN-004 ---------------------------------------------------------------------------------

/// The lower and upper bound of a clan's live count at `seconds` after the timers were stamped.
fn bounds(rules: &ClanRules, base: u32, seconds: f64) -> (u32, u32) {
    let mut low = 0u32;
    let mut high = 0u32;
    for g in &rules.groups {
        let begun = seconds - 60.0 * g.begin;
        if begun > 0.0 {
            low += (begun / cycle(g.wait)).floor().max(0.0) as u32;
            high += 1 + (begun / g.wait.max(1.0)).floor().max(0.0) as u32;
        }
    }
    let clamp = |v: u32| {
        if rules.cap > 0 {
            v.min(rules.cap.max(base))
        } else {
            v
        }
    };
    (clamp(base + low), clamp(base + high))
}

#[test]
#[ignore = "heavy: Eloni, 30 game minutes (~45 s release)"]
fn eloni_camps_grow_at_the_rate_their_rules_state_both_ways() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install absent");
        return;
    };
    let Some(map) = common::corpus_map("map/campaign/002_eloni.map") else {
        eprintln!("skipped: Eloni absent");
        return;
    };
    let (mut world, platform) = world_of(&install, &map).expect("Eloni builds");
    let (rules, timers) = spawn_rules(&install, platform);
    assert!(!rules.is_empty(), "Eloni's spawn rules read");
    avatar_at(&mut world, Cell::new(360, 48));
    let placed = clans(&world);
    let mut api = ScriptApi::new(&install, platform).expect("script host");
    api.load(&sf_scriptapi::loader::figures_of(&world));
    assert!(api.errors().is_empty(), "load errors: {:?}", api.errors());
    // The platform init clears the timers about two game seconds in; stamp them as a claim does.
    step(&mut world, &mut api, 100);
    for t in &timers {
        api.set_global_flag(&format!("gt{t}"), true);
    }
    let stamped = world.tick;
    println!("timers {timers:?} stamped at t{stamped}");
    let mut faults = Vec::new();
    for minute in 1..=30u64 {
        step(&mut world, &mut api, 600);
        let seconds = (world.tick - stamped) as f64 / 10.0;
        let now = clans(&world);
        for (clan, r) in &rules {
            let have = now.get(clan).copied().unwrap_or(0);
            let base = placed.get(clan).copied().unwrap_or(0) + r.init;
            let (low, high) = bounds(r, base, seconds);
            println!(
                "minute {minute}: clan {clan} holds {have} (placed+Init {base}, cap {}, \
                 bounds {low}..={high}, groups {:?})",
                r.cap,
                r.groups
                    .iter()
                    .map(|g| (g.begin, g.wait, g.units.len()))
                    .collect::<Vec<_>>()
            );
            if have < low {
                faults.push(format!(
                    "minute {minute}: clan {clan} holds {have}, at least {low} spawns are due \
                     (placed+Init {base}, cap {}, groups {:?})",
                    r.cap, r.groups
                ));
            }
            if have > high {
                faults.push(format!(
                    "minute {minute}: clan {clan} holds {have}, the rules allow {high} \
                     (placed+Init {base}, cap {}, groups {:?})",
                    r.cap, r.groups
                ));
            }
        }
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

// --- SPAWN-009 ---------------------------------------------------------------------------------

/// Every `GlobalSpawnDuration`-governed wave stops after 90 game minutes; the first wave runs on.
#[test]
#[ignore = "heavy: Eloni, 95 game minutes and 10 more (~4 min release)"]
fn the_global_spawn_duration_stops_every_later_wave() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install absent");
        return;
    };
    let Some(map) = common::corpus_map("map/campaign/002_eloni.map") else {
        eprintln!("skipped: Eloni absent");
        return;
    };
    let (mut world, platform) = world_of(&install, &map).expect("Eloni builds");
    let (rules, timers) = spawn_rules(&install, platform);
    // Clan 27, the goblin ruin camp: its first wave is {784,777}; only the later waves spawn
    // 262, 266 and 783 (`p2/ClanRtsSpawnP2.lua:26-38`).
    let r = rules.get(&27).expect("clan 27's rules");
    assert_eq!(r.cap, 30);
    assert!(
        r.groups.len() >= 3,
        "clan 27 has later waves: {:?}",
        r.groups
    );
    let first: BTreeSet<u16> = r.groups[0].units.iter().copied().collect();
    let later: BTreeSet<u16> = r.groups[1..]
        .iter()
        .flat_map(|g| g.units.iter().copied())
        .filter(|u| !first.contains(u))
        .collect();
    assert!(!later.is_empty(), "the later waves have units of their own");
    avatar_at(&mut world, Cell::new(360, 48));
    let mut api = ScriptApi::new(&install, platform).expect("script host");
    api.load(&sf_scriptapi::loader::figures_of(&world));
    step(&mut world, &mut api, 100);
    for t in &timers {
        api.set_global_flag(&format!("gt{t}"), true);
    }
    // A control before the stop: kill the camp at 60 minutes and watch it refill.
    step(&mut world, &mut api, 600 * 60);
    for (slot, _) in clan_figures(&world, 27) {
        world.deal_damage(0, slot, 0x7FFF);
    }
    step(&mut world, &mut api, 10);
    let after_kill = clans(&world).get(&27).copied().unwrap_or(0);
    step(&mut world, &mut api, 600 * 4);
    let refilled = clans(&world).get(&27).copied().unwrap_or(0);
    println!("at 60 min: killed -> {after_kill}, four minutes later {refilled}");
    assert!(
        refilled > after_kill + 2,
        "the camp refills before the stop: {after_kill} -> {refilled}"
    );
    // Past the stop: kill again at 95 minutes and watch which units come back.
    step(&mut world, &mut api, 600 * 31);
    assert!(world.tick > 90 * 600, "past the global spawn duration");
    for (slot, _) in clan_figures(&world, 27) {
        world.deal_damage(0, slot, 0x7FFF);
    }
    step(&mut world, &mut api, 10);
    let fresh: Vec<(u16, u16)> = clan_figures(&world, 27);
    step(&mut world, &mut api, 600 * 10);
    let mut after_stop = Vec::new();
    for (_, unit) in clan_figures(&world, 27) {
        after_stop.push(unit);
    }
    let late: Vec<u16> = after_stop
        .iter()
        .copied()
        .filter(|u| later.contains(u))
        .collect();
    println!(
        "after the stop: {} figures right after the kill, 10 minutes later {:?} (late-wave units \
         {late:?})",
        fresh.len(),
        after_stop
    );
    assert!(
        late.is_empty(),
        "a later spawn wave ran past the 90-minute stop: {late:?} of {after_stop:?}"
    );
}

// --- SPAWN-011 ---------------------------------------------------------------------------------

/// Give the avatar an item (a key the quest chain hands out).
fn give(world: &mut World, item: u16) {
    let mut bag = world
        .loot
        .inventory(sf_game::avatar::HERO_OWNER)
        .cloned()
        .unwrap_or_default();
    bag.add(item, 1, false);
    world.loot.set_inventory(sf_game::avatar::HERO_OWNER, bag);
}

/// Move the hero beside `at` and order the talk to the object there.
fn talk_order(world: &mut World, avatar: u16, at: Cell) -> bool {
    let object = match world.map_objects.iter().find(|o| o.cell == at) {
        Some(o) => o.id,
        None => return false,
    };
    world.map_objects.mark_dialogs(&BTreeSet::from([world
        .map_objects
        .object(object)
        .map(|o| o.script_id)
        .unwrap_or(0)]));
    let mut spots = Vec::new();
    for dy in -8i32..=8 {
        for dx in -8i32..=8 {
            let (Ok(x), Ok(y)) = (
                u16::try_from(i32::from(at.x) + dx),
                u16::try_from(i32::from(at.y) + dy),
            ) else {
                continue;
            };
            let c = Cell::new(x, y);
            let d = sf_game::path::heuristic(c, at);
            if (3..=7).contains(&d) && world.grid.passable(c) && world.grid.sector(c) != 0 {
                spots.push((d, c));
            }
        }
    }
    spots.sort();
    for (_, c) in spots {
        if let Some(f) = world.figure_mut(avatar) {
            f.cell = c;
            f.destination = c;
        }
        if world.standing_place_near(avatar, c, 0) == Some(c) {
            break;
        }
    }
    world.order_talk_object(avatar, object)
}

/// Play the three answers of Eloni's stone gate `n3162.lua` through the real talk order.
fn open_eloni_gate(
    world: &mut World,
    api: &mut ScriptApi,
    avatar: u16,
    gate: Cell,
) -> Result<(), String> {
    if !talk_order(world, avatar, gate) {
        return Err("the talk order on the gate was refused".to_string());
    }
    let script = 3162u32;
    let mut sent = 0usize;
    for _ in 0..1200 {
        world.step(&mut GridPlanner);
        let mut began = false;
        for event in world.take_events() {
            if let sf_game::handlers::GameEvent::ObjectDialogStarted { script_id, .. } = event {
                began = script_id == script;
            }
        }
        if began && !api.dialog_latch(script, DialogEvent::Begin) {
            return Err("the gate's machine has no dialog".to_string());
        }
        api.pump(world);
        for out in api.take_dialog() {
            if let DialogOut::Talk { npc, ref talk, .. } = out {
                if npc != script {
                    continue;
                }
                let want = [1u32, 2, 3][sent.min(2)];
                if talk.answers.iter().any(|a| a.id == want) {
                    api.dialog_latch(script, DialogEvent::Answer(want));
                    sent += 1;
                }
            }
            if let DialogOut::End { npc, .. } = out {
                if npc == script && sent >= 3 {
                    return Ok(());
                }
            }
        }
        if sent >= 3 && world.map_objects.at(gate).map(|o| o.kind) == Some(2163) {
            return Ok(());
        }
    }
    Err(format!("the gate's dialog ended at {sent} of 3 answers"))
}

/// The Eloni bridge camp (clan 16) waits behind the shut gate and leaves when the gate opens; the
/// camp's goal comes from the platform's own `Ai.lua`.
#[test]
#[ignore = "heavy: the owner's Eloni save, 8 game minutes (~40 s release)"]
fn the_bridge_camp_waits_behind_the_shut_gate_and_leaves_when_it_opens() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install absent");
        return;
    };
    let Some(corpus) = common::corpus_root() else {
        eprintln!("skipped: corpus absent");
        return;
    };
    let Some(save) = std::env::var_os("OPENFORCE_ELONI_SAVE")
        .map(PathBuf::from)
        .or_else(|| {
            Some(PathBuf::from(
                r"D:\spellforce_reconstruction\Rust\target\eloni-r70\owner_eloni.sav",
            ))
        })
        .filter(|p| p.is_file())
    else {
        eprintln!("skipped: the owner's Eloni save is absent");
        return;
    };
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let catalog = sf_game::footprint::FootprintCatalog::from_database(&db);
    let read_map = |name: &str| std::fs::read(corpus.join(name.replace('\\', "/"))).ok();
    let ctx = sf_gamesave::LoadContext {
        jobs: common::job_table(&install),
        footprints: Some(&catalog),
        map_bytes: &read_map,
    };
    let bytes = std::fs::read(&save).unwrap();
    let (mut world, session) = sf_gamesave::load(&bytes, &ctx).expect("the save loads");
    world.platform = 2;
    world.footprints = Some(Arc::new(catalog.clone()));
    let doc = sf_map::MapDocument::load(&corpus.join("map/campaign/002_eloni.map")).unwrap();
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
    let gate = Cell::new(278, 166);
    let home = Cell::new(194, 293);
    const CAMP: u8 = 16;
    let camp = |world: &World| -> (u32, u32) {
        world
            .figures()
            .filter(|(_, f)| !f.is_free() && !f.has_flag(figure_flags::DEAD) && f.clan == CAMP)
            .map(|(_, f)| sf_game::path::heuristic(f.cell, home))
            .fold((0, 0), |(n, far), d| (n + 1, far + u32::from(d > 15)))
    };
    // The camp's goal is the map's own Ai.lua (clan 16 = AggressiveDefault, `Goal = Agressive` =
    // 4, `AiHelper.lua:3`); the host hands the Ai.lua tables to the world on the first pump.
    step(&mut world, &mut api, 1);
    let ai = world
        .ai
        .script
        .clans
        .get(&16)
        .expect("Ai.lua names clan 16");
    assert_eq!(
        ai.get("Goal"),
        Some(&sf_game::ai::AiValue::Number(4.0)),
        "the camp is aggressive by the map's Ai.lua"
    );
    // Shut: no target in the camp's sector, the waves wait at home.
    for _ in 0..3 * 600 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    let (members, away) = camp(&world);
    assert_eq!(
        away, 0,
        "a wave left home through the shut gate: {members} members"
    );
    // The key and the gate's own dialog: the gate opens for real.
    let avatar = world.avatar().expect("the save's avatar");
    give(&mut world, 3178);
    open_eloni_gate(&mut world, &mut api, avatar, gate).expect("the gate's dialog runs");
    assert_ne!(
        world.map_objects.at(gate).map(|o| o.kind),
        Some(2142),
        "the gate opened"
    );
    assert_eq!(
        world.grid.sector(home),
        world.grid.sector(Cell::new(303, 154)),
        "the two sides are one sector"
    );
    // The waves leave once the way is open.
    for _ in 0..4 * 600 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    let (members, away) = camp(&world);
    println!("after the gate: {members} camp members, {away} away from home");
    assert!(
        away >= 15,
        "the camp's waves did not leave through the opened gate: {members} members, {away} away"
    );
}
