// SPDX-License-Identifier: GPL-3.0-or-later
//! The strategy AI against T-001 (AI-01): at every pass the figure table is set to the engine's
//! records, the random stream to the engine's state at the end of the previous tick, and the
//! walk orders the pass gives are compared with the walks the engine's figures started in that
//! tick. The AI's own state (clans, groups, counters, scouts) carries over from pass to pass, as
//! in the engine. Greyfell's `Ai.lua` is read from the install. The monument claim at tick 6514
//! (RTS-01: the first worker is queued then) is replayed so the Agressive camp gets ready.
//!
//! Skips when the install, the corpus map or the trace is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};

use sf_game::figure::figure_flags;
use sf_game::{Cell, Figure, GameRng, JobId, World, ENGINE_RECORD_SIZE};

/// The rig tick at which the player loaded a save in T-001.
const LOAD_TICK: u64 = 8924;
/// The tick the player claims Greyfell's monument (RTS-01).
const CLAIM_TICK: u64 = 6514;

struct Tick {
    tick: u64,
    clock: Option<(u16, u16, u16)>,
    changed: Vec<(u16, Figure)>,
}

fn stream(name: &str, mut visit: impl FnMut(&Tick, &BTreeMap<u16, Figure>)) -> bool {
    let dir = common::traces_dir();
    let (Ok(meta), Ok(mut blob)) = (
        std::fs::File::open(dir.join(format!("{name}.jsonl"))),
        std::fs::File::open(dir.join(format!("{name}.bin"))),
    ) else {
        return false;
    };
    let mut known: BTreeMap<u16, Figure> = BTreeMap::new();
    let mut record = vec![0u8; ENGINE_RECORD_SIZE];
    for line in BufReader::new(meta).lines() {
        let v: serde_json::Value = serde_json::from_str(&line.unwrap()).unwrap();
        if v["kind"] != "tick" {
            continue;
        }
        let clock = v["clock"].as_array().and_then(|c| {
            let b: Vec<u8> = c.iter().map(|x| x.as_u64().unwrap_or(0) as u8).collect();
            (b.len() >= 6).then(|| {
                (
                    u16::from_le_bytes([b[0], b[1]]),
                    u16::from_le_bytes([b[2], b[3]]),
                    u16::from_le_bytes([b[4], b[5]]),
                )
            })
        });
        blob.seek(SeekFrom::Start(v["off"].as_u64().unwrap()))
            .unwrap();
        let mut changed = Vec::new();
        for index in v["changed"].as_array().unwrap() {
            blob.read_exact(&mut record).unwrap();
            changed.push((
                index.as_u64().unwrap() as u16,
                Figure::from_engine_record(&record).unwrap(),
            ));
        }
        let t = Tick {
            tick: v["tick"].as_u64().unwrap(),
            clock,
            changed,
        };
        visit(&t, &known);
        for (i, f) in t.changed {
            known.insert(i, f);
        }
    }
    true
}

#[derive(Default)]
struct Tally {
    engine: u32,
    ours: u32,
    agree: u32,
    /// Engine starts with no order of ours, and with an order elsewhere.
    missed: u32,
    elsewhere: u32,
}

#[test]
fn the_strategy_pass_gives_the_engines_walk_orders() {
    let Some(install) = common::install_root() else {
        println!("skip: no install");
        return;
    };
    let Some(grid) = common::greyfell_grid(&install) else {
        println!("skip: no map");
        return;
    };
    let Some(rules) = common::battle_rules(&install) else {
        println!("skip: no GameData");
        return;
    };
    let script = sf_scriptapi::ai::read_ai_script(&install, 63);
    assert!(
        script.clans.contains_key(&27),
        "Greyfell's Ai.lua names clan 27"
    );
    let doc =
        sf_map::MapDocument::load(&common::corpus_map("map/campaign/000_Greyfell.map").unwrap())
            .unwrap();
    let mut world = World::new(grid, common::job_table(&install));
    world.set_battle_rules(rules);
    world.set_ai_script(script);
    world.rts = sf_game::rts::RtsState::from_map(&doc, None, None, 60);
    world.enable_creature_ai();
    let mut by_clan: BTreeMap<u8, Tally> = BTreeMap::new();
    let mut previous: Option<(u16, u16, u16)> = None;
    let mut scouts: Vec<(u64, u16, (u16, u16))> = Vec::new();
    let mut claimed = false;
    let mut classes: BTreeMap<String, u32> = BTreeMap::new();
    let ok = stream("T-001", |t, before| {
        let clock = previous;
        previous = t.clock;
        let tick = t.tick;
        if tick >= LOAD_TICK || !World::is_ai_tick_for(tick, world.rules.ai_period) {
            return;
        }
        let Some((a, b, c)) = clock else {
            return;
        };
        if tick >= CLAIM_TICK && !claimed {
            claimed = true;
            let at = Cell::new(193, 285);
            let near = world
                .rts
                .monuments
                .iter()
                .filter(|(_, m)| m.kind != 0x301)
                .min_by_key(|(_, m)| sf_game::path::heuristic(m.cell, at))
                .map(|(i, _)| *i);
            if let Some(m) = near.and_then(|i| world.rts.monuments.get_mut(&i)) {
                m.owner = 1;
            }
        }
        for (i, f) in before {
            world.insert(*i, f.clone());
        }
        // Figures that first show in this tick were made by the scripts after the previous
        // tick's record and before this pass ([trace T-001: the deer spawned for tick 41 have
        // groups and walk orders in that tick]); their placement draws come between the
        // record and the pass, so such a pass starts off the recorded stream.
        let spawned = t.changed.iter().any(|(i, _)| !before.contains_key(i));
        if spawned && std::env::var_os("STRATEGY_CASES").is_some() {
            println!("spawn pass t{tick}");
        }
        for (i, f) in &t.changed {
            if !before.contains_key(i) {
                world.insert(*i, f.clone());
            }
        }
        world.tick = tick;
        world.rng = GameRng::from_words(a, b, c);
        world.creature_pass();
        let mut ours: BTreeMap<u16, (u16, u16)> = BTreeMap::new();
        for (i, f) in world.figures() {
            if f.next_job.id == JobId::GOTO {
                ours.insert(i, f.next_job.walk_to);
            }
        }
        let ids: Vec<u16> = world.figures().map(|(i, _)| i).collect();
        for i in ids {
            world.figure_mut(i).unwrap().next_job = Default::default();
        }
        let mut engine: BTreeMap<u16, ((u16, u16), u8)> = BTreeMap::new();
        for (i, f) in &t.changed {
            let Some(old) = before.get(i) else {
                continue;
            };
            if f.owner == 0
                && f.npc_id == 0
                && f.job.id == JobId::GOTO
                && (old.job.id != JobId::GOTO || old.job.walk_to != f.job.walk_to)
            {
                engine.insert(*i, (f.job.walk_to, f.clan));
            } else if f.owner == 0
                && f.npc_id == 0
                && f.next_job.id == JobId::GOTO
                && old.next_job != f.next_job
            {
                // An order to a figure on the move waits in its pending record (FIG-JOB-04).
                engine.insert(*i, (f.next_job.walk_to, f.clan));
            }
        }
        // The stroll's offset is the activity's own state: take it from the engine's order so a
        // pass is judged on the engine's state, as the stream is (AI-01-09).
        for (i, ((gx, gy), clan)) in &engine {
            let Some(c) = world.ai.clans.get_mut(clan) else {
                continue;
            };
            let Some(old) = before.get(i) else {
                continue;
            };
            for g in c.goal.groups.values_mut() {
                if g.leader == *i {
                    if let sf_game::ai::Activity::Stroll { last, offset } = &mut g.activity {
                        *last = Cell::new(*gx, *gy);
                        *offset = (
                            i32::from(old.cell.x) - i32::from(*gx),
                            i32::from(old.cell.y) - i32::from(*gy),
                        );
                    }
                }
            }
        }
        for (i, (goal, clan)) in &engine {
            let e = by_clan.entry(*clan).or_default();
            if spawned {
                *classes
                    .entry("(after script spawns)".to_string())
                    .or_default() += 1;
            }
            e.engine += 1;
            let old = &before[i];
            let state = if old.job.id == JobId::GOTO {
                "re-aimed walk"
            } else if old.flags & figure_flags::GOT_AGGRO != 0 {
                "in a fight"
            } else if !world.ai.member_of.contains_key(i) {
                "not a member"
            } else {
                "idle member"
            };
            match ours.get(i) {
                Some(o) if o.0.abs_diff(goal.0) <= 2 && o.1.abs_diff(goal.1) <= 2 => {
                    e.agree += 1;
                    // An AI order clears the base point (0x006FA3CE).
                    let after = t
                        .changed
                        .iter()
                        .find(|(j, _)| j == i)
                        .map(|(_, f)| f.destination);
                    let cleared = after == Some(Cell::default());
                    *classes
                        .entry(format!("(base point cleared by the order: {cleared})"))
                        .or_default() += 1;
                }
                Some(_) => {
                    e.elsewhere += 1;
                    *classes.entry(format!("elsewhere: {state}")).or_default() += 1;
                    if std::env::var_os("STRATEGY_CASES").is_some() {
                        println!("case elsewhere t{tick} fig {i} clan {clan} at ({},{}) ours {:?} engine {:?} leader {} job {}", old.cell.x, old.cell.y, ours.get(i), goal, old.group_leader, old.job.id.0);
                    }
                }
                None => {
                    e.missed += 1;
                    // The prey's flight is the battle check's (0x0075DD11), later in the tick.
                    let fled = world.flee_check(*i) && {
                        let w = world.figure(*i).map_or((0, 0), |f| f.next_job.walk_to);
                        w.0.abs_diff(goal.0) <= 2 && w.1.abs_diff(goal.1) <= 2
                    };
                    if let Some(f) = world.figure_mut(*i) {
                        f.next_job = Default::default();
                    }
                    let state = if fled {
                        "flight in the battle check"
                    } else {
                        state
                    };
                    *classes.entry(format!("missed: {state}")).or_default() += 1;
                    if std::env::var_os("STRATEGY_CASES").is_some() {
                        println!("case missed t{tick} fig {i} clan {clan} at ({},{}) engine {:?} leader {} job {} act {} flags {:x}", old.cell.x, old.cell.y, goal, old.group_leader, old.job.id.0, old.activity, old.flags);
                    }
                }
            }
            if *clan == 27 && tick >= CLAIM_TICK {
                scouts.push((tick, *i, *goal));
            }
        }
        for i in ours.keys() {
            let clan = before.get(i).map_or(0, |f| f.clan);
            by_clan.entry(clan).or_default().ours += 1;
            if !engine.contains_key(i) {
                let after = t.changed.iter().find(|(j, _)| j == i).map(|(_, f)| f);
                let class = match after {
                    None => "extra: engine record unchanged".to_string(),
                    Some(f) => format!(
                        "extra: engine job {} (was {})",
                        f.job.id.0,
                        before.get(i).map_or(0, |o| o.job.id.0)
                    ),
                };
                *classes.entry(class).or_default() += 1;
            }
        }
        if std::env::var_os("STRATEGY_DEBUG").is_some()
            && (tick <= 200 || (6500..6600).contains(&tick))
        {
            let o: Vec<_> = ours.iter().map(|(i, g)| (*i, g.0, g.1)).collect();
            let e: Vec<_> = engine
                .iter()
                .map(|(i, (g, c))| (*i, *c, g.0, g.1))
                .collect();
            println!("t{tick} ours {o:?}\n     eng  {e:?}");
        }
    });
    if !ok {
        println!("skip: no T-001");
        return;
    }
    let mut total = Tally::default();
    for (clan, t) in &by_clan {
        println!(
            "clan {clan:>2}: engine {:>5} ours {:>5} agree {:>5} missed {:>4} elsewhere {:>4}",
            t.engine, t.ours, t.agree, t.missed, t.elsewhere
        );
        total.engine += t.engine;
        total.ours += t.ours;
        total.agree += t.agree;
        total.missed += t.missed;
        total.elsewhere += t.elsewhere;
    }
    println!(
        "all: engine {} ours {} agree {} missed {} elsewhere {}",
        total.engine, total.ours, total.agree, total.missed, total.elsewhere
    );
    for (k, n) in &classes {
        println!("  {k}: {n}");
    }
    println!(
        "clan 27 after the claim: {:?}",
        &scouts[..scouts.len().min(12)]
    );
    assert!(total.agree > 0);
}

/// The engine's tick of `Grarg~000_Greyfell levelup.sav` (its `0x09` step).
const LEVELUP_TICK: u64 = 8911;

/// The AI state the engine saved at tick 8911 (`Grarg~000_Greyfell levelup.sav`, chunk `0x31`,
/// SAVE-01-T7) against the state the replay above holds after its pass of that tick: the same
/// clans, goals, groups, leaders, states, member counts and scout records.
#[test]
fn the_replay_holds_the_ai_state_the_levelup_save_holds() {
    let Some(install) = common::install_root() else {
        println!("skip: no install");
        return;
    };
    let (Some(grid), Some(rules)) = (
        common::greyfell_grid(&install),
        common::battle_rules(&install),
    ) else {
        println!("skip: no map or GameData");
        return;
    };
    let saves = common::traces_dir().join("../saves/T-001");
    let Ok(bytes) = std::fs::read(saves.join("Grarg~000_Greyfell levelup.sav")) else {
        println!("skip: no levelup save");
        return;
    };
    let file = sf_save::SaveFile::parse(&bytes).unwrap();
    let dump = file.dump("000_Greyfell.sav").unwrap();
    let chunk = dump.chunk(sf_game::ai::save::AI_CHUNK_ID, 0).unwrap();
    let (saved, _) = sf_game::ai::save::AiImage::decode(&chunk.payload).unwrap();

    let doc =
        sf_map::MapDocument::load(&common::corpus_map("map/campaign/000_Greyfell.map").unwrap())
            .unwrap();
    let mut world = World::new(grid, common::job_table(&install));
    world.set_battle_rules(rules);
    world.set_ai_script(sf_scriptapi::ai::read_ai_script(&install, 63));
    world.rts = sf_game::rts::RtsState::from_map(&doc, None, None, 60);
    world.enable_creature_ai();
    let mut previous: Option<(u16, u16, u16)> = None;
    let mut claimed = false;
    let ok = stream("T-001", |t, before| {
        let clock = previous;
        previous = t.clock;
        let tick = t.tick;
        if tick > LEVELUP_TICK || !World::is_ai_tick_for(tick, world.rules.ai_period) {
            return;
        }
        let Some((a, b, c)) = clock else {
            return;
        };
        if tick >= CLAIM_TICK && !claimed {
            claimed = true;
            let at = Cell::new(193, 285);
            let near = world
                .rts
                .monuments
                .iter()
                .filter(|(_, m)| m.kind != 0x301)
                .min_by_key(|(_, m)| sf_game::path::heuristic(m.cell, at))
                .map(|(i, _)| *i);
            if let Some(m) = near.and_then(|i| world.rts.monuments.get_mut(&i)) {
                m.owner = 1;
            }
        }
        for (i, f) in before {
            world.insert(*i, f.clone());
        }
        for (i, f) in &t.changed {
            if !before.contains_key(i) {
                world.insert(*i, f.clone());
            }
        }
        world.tick = tick;
        world.rng = GameRng::from_words(a, b, c);
        world.creature_pass();
        let ids: Vec<u16> = world.figures().map(|(i, _)| i).collect();
        for i in ids {
            world.figure_mut(i).unwrap().next_job = Default::default();
        }
        // The stroll offset from the engine's order, as in the test above (AI-01-09).
        for (i, f) in &t.changed {
            let Some(old) = before.get(i) else {
                continue;
            };
            let started = f.owner == 0
                && f.job.id == JobId::GOTO
                && (old.job.id != JobId::GOTO || old.job.walk_to != f.job.walk_to);
            let Some(c) = world.ai.clans.get_mut(&f.clan).filter(|_| started) else {
                continue;
            };
            for g in c.goal.groups.values_mut() {
                if g.leader == *i {
                    if let sf_game::ai::Activity::Stroll { last, offset } = &mut g.activity {
                        *last = Cell::new(f.job.walk_to.0, f.job.walk_to.1);
                        *offset = (
                            i32::from(old.cell.x) - i32::from(f.job.walk_to.0),
                            i32::from(old.cell.y) - i32::from(f.job.walk_to.1),
                        );
                    }
                }
            }
        }
    });
    if !ok {
        println!("skip: no T-001");
        return;
    }
    assert_eq!(world.tick, LEVELUP_TICK);
    let ours = world.ai_image();
    assert_eq!(ours.counter, saved.counter, "the scheduler's counter");
    let ids = |i: &sf_game::ai::save::AiImage| i.clans.iter().map(|c| c.id).collect::<Vec<_>>();
    assert_eq!(ids(&ours), ids(&saved), "the clans");
    let (mut groups, mut same) = (0, 0);
    let mut fields: BTreeMap<String, u32> = BTreeMap::new();
    for (o, s) in ours.clans.iter().zip(&saved.clans) {
        let (Some(og), Some(sg)) = (&o.goal, &s.goal) else {
            panic!("clan {} has no strategy", s.id);
        };
        assert_eq!((o.race, og.kind), (s.race, sg.kind), "clan {}", s.id);
        let (Some(ob), Some(sb)) = (&og.body, &sg.body) else {
            continue;
        };
        let mut diff = |what: &str, equal: bool| {
            if !equal {
                *fields.entry(what.to_string()).or_default() += 1;
                println!("clan {}: {what} differs", s.id);
            }
        };
        diff("pool", ob.pool == sb.pool);
        diff("joins", ob.joins == sb.joins);
        diff("first trigger", ob.initialized == sb.initialized);
        diff("goal words", ob.own == sb.own);
        if ob.own != sb.own {
            println!("  ours {:?}\n  save {:?}", ob.own, sb.own);
        }
        for sgr in &sb.groups {
            groups += 1;
            match ob.groups.iter().find(|g| g.id == sgr.id) {
                Some(ogr) if ogr == sgr => same += 1,
                Some(ogr) => {
                    println!(
                        "clan {} group {}:\n  ours {ogr:?}\n  save {sgr:?}",
                        s.id, sgr.id
                    );
                    diff("a group", false);
                }
                None => {
                    println!("clan {} group {}: not ours {sgr:?}", s.id, sgr.id);
                    diff("a missing group", false);
                }
            }
        }
        for ogr in ob
            .groups
            .iter()
            .filter(|g| !sb.groups.iter().any(|s| s.id == g.id))
        {
            println!("clan {} group {}: not the save's {ogr:?}", s.id, ogr.id);
            diff("an extra group", false);
        }
    }
    println!("groups: {same} of {groups} equal; differences {fields:?}");
    assert!(same * 10 >= groups * 9, "{same} of {groups}");
}
