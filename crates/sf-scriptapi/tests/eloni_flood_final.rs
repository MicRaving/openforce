// SPDX-License-Identifier: GPL-3.0-or-later
//! OWNER-3 / D4: what an Eloni camp's `Agressive` goal does behind the shut stone gate, and what
//! the gate's opening releases (AI-01-34).
//!
//! The playtest (`target\playtest\pt-ood3`, save `o3_gate_open.sav`, tick ~27630) shows hostiles
//! at the player's base 11 -> 25 -> 44 -> 51 within ~100 s of the gate opening and ~45 standing
//! there for 7 minutes. This file measures both halves of that on the real map, with the shipped
//! scripts and the platform's own `Ai.lua` handed to the world by `sf_scriptapi` (the two calls
//! `shell::loading` makes), and holds the engine's rules.
//!
//! The release (0x00772AE0) is `pool - MinimalHomePointCrew` members (Eloni: `AI.lua` Min 4,
//! `AttackGroupSize` absent, so 0 = the surplus), released only once
//! `(pool - MinCrew) * 100 / MaximalHomePointCrew + elapsed * 100 / AttackFrequency >= 101`. For
//! clan 16 (MaxCrew 10, AttackFrequency 180 s) one new member waits `elapsed >= 1638` ticks. The
//! first wave skips the score (line 22) and waits `AttackWaitTime` (ctor 12000 ticks = 20 min;
//! clan 27: 3000) after the clan's first ready pass (0x007708E0 line 144).
//!
//! The wait (0x0077B200): a wave with no target in its own sector returns 5 (going on) for a
//! player-clan enemy, so the camps' waves stand at home while the gate is shut - one more wave
//! per `AttackFrequency` as the spawner refills. The camps' population is the shipped spawner's:
//! one figure per group per 50-240 s, capped by `Negated(IsClanSize{Clan, MaxClanSize})`
//! (`ClanRtsSpawnP2.lua`: 27:30, 26:25, 25:30, 18:20, 17:30, 16:35), and the cap counts the
//! members that stand in waves (the clan byte, 0x008E78F0).
//!
//! So the rule's answer for the gate-open save is: every standing wave of the four camps whose
//! home is west of the gate leaves at once (16: 34, 17: 30, 18: 20, 26: 25 members, their pools
//! empty; 27 is down to its 3 `Init` figures and 25 has not started - its timer is
//! `EloniGobblinsDestroyedTimer`), i.e. **at most the camps' own members** can reach the base; the
//! count then decays at the spawn rate (one figure per 2-4 min per camp), it never grows. Bounds
//! used below: each of the four camps has at least 10 members away from home within 3 minutes of
//! the opening; at least 40 hostiles stand within 40 cells of the monument by then; the count
//! never exceeds the six camps' live members (115 at the load) and is below 100 ten minutes later;
//! and no clan's live count passes `max(MaxClanSize, Init)` while its waves are away.
//!
//! Heavy: `cargo test -p sf-scriptapi --test eloni_flood_final -- --ignored --nocapture`. Skips
//! when the install, the corpus or the playtest save is absent (`OPENFORCE_ELONI_GATE_SAVE` names
//! another copy).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::path::PathBuf;
use std::sync::Arc;

use sf_game::ai::GoalDetail;
use sf_game::figure::figure_flags;
use sf_game::{Cell, GridPlanner, MapGrid, World};
use sf_scriptapi::ScriptApi;

/// The playtest's gate-open save (game data, never committed): the tick just after `n3162.lua`
/// opened the gate, the key spent, `gfEloniGateOpen = 1`.
const SAVE: &str =
    r"D:\spellforce_reconstruction\Rust\target\playtest\pt-ood3\save\o3_gate_open.sav";
/// The player's monument (`Monumentenclaim`, `p2/ClanRtsSpawnP2.lua:12`).
const BASE: Cell = Cell::new(317, 153);
/// The stone gate (`n3162.lua`).
const GATE: Cell = Cell::new(278, 166);
/// The six clans `p2/Ai.lua` gives `Goal = Agressive`: 27, 26, 25, 18, 17, 16.
const AGGRESSIVE: [u8; 6] = [27, 26, 25, 18, 17, 16];
/// `ClanRtsSpawnP2.lua`'s `MaxClanSize` per aggressive clan.
fn cap(clan: u8) -> u32 {
    match clan {
        27 => 30,
        26 => 25,
        25 => 30,
        18 => 20,
        17 => 30,
        16 => 35,
        _ => 0,
    }
}

/// `Init` figures per aggressive clan (they are placed at the load and check no cap).
fn init(clan: u8) -> u32 {
    match clan {
        27 => 3,
        26 => 3,
        25 => 3,
        18 => 6,
        17 => 3,
        16 => 3,
        _ => 0,
    }
}

fn load() -> Option<(World, ScriptApi)> {
    load_from(
        std::env::var_os("OPENFORCE_ELONI_GATE_SAVE")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(SAVE)),
    )
}

fn load_from(path: PathBuf) -> Option<(World, ScriptApi)> {
    let install = common::install_root()?;
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("save {}: {e}", path.display());
            return None;
        }
    };
    let corpus = common::corpus_root()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let catalog = sf_game::footprint::FootprintCatalog::from_database(&db);
    let read_map = |name: &str| std::fs::read(corpus.join(name.replace('\\', "/"))).ok();
    let ctx = sf_gamesave::LoadContext {
        jobs: common::job_table(&install),
        footprints: Some(&catalog),
        map_bytes: &read_map,
    };
    let (mut world, session) = match sf_gamesave::load(&bytes, &ctx) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("save {} does not load: {e}", path.display());
            return None;
        }
    };
    world.platform = 2;
    world.footprints = Some(Arc::new(catalog.clone()));
    let doc = sf_map::MapDocument::load(&corpus.join("map/campaign/002_eloni.map")).ok()?;
    world.init_rts(
        &doc,
        Some(Arc::new(sf_game::rts::RtsCatalog::from_database(&db))),
        Some(Arc::new(catalog)),
    );
    if let Err(e) = session.apply_rts(&mut world) {
        eprintln!("RTS state: {e}");
    }
    world.units = Some(Arc::new(sf_game::units::UnitCatalog::from_database(&db)));
    if world.battle.is_none() {
        world.set_battle_rules(sf_game::BattleRules::from_database(&db));
        world.enable_creature_ai();
    }
    let mut api = ScriptApi::new(&install, 2).ok()?;
    api.load_with(&[], &[]);
    match session.script_chunks() {
        Ok(chunks) => {
            if let Err(e) = api.import_chunks(&chunks) {
                eprintln!("script chunks: {e}");
            }
        }
        Err(e) => eprintln!("script chunks: {e}"),
    }
    Some((world, api))
}

fn live(f: &sf_game::Figure) -> bool {
    !f.is_free() && f.flags & figure_flags::DEAD == 0 && f.flags & figure_flags::RESERVED_ONLY == 0
}

/// Unowned live figures within 40 cells of the player's monument, per clan.
fn near_base(world: &World) -> Vec<(u8, u32)> {
    let mut out: Vec<(u8, u32)> = Vec::new();
    for (_, f) in world.figures() {
        if !live(f) || f.owner != 0 {
            continue;
        }
        if sf_game::path::heuristic(f.cell, BASE) > 40 {
            continue;
        }
        match out.iter_mut().find(|(c, _)| *c == f.clan) {
            Some((_, n)) => *n += 1,
            None => out.push((f.clan, 1)),
        }
    }
    out.sort_unstable();
    out
}

/// One goal group: its kind, its size and how many members it holds.
type GroupRow = (u8, u8, usize);

/// Per aggressive clan: live members, those more than 15 cells from home, the goal's groups.
fn clans(world: &World) -> Vec<(u8, u32, u32, Vec<GroupRow>)> {
    let mut out = Vec::new();
    for c in AGGRESSIVE {
        let Some(clan) = world.ai.clans.get(&c) else {
            continue;
        };
        let home = clan.home.cell;
        let (mut n, mut away) = (0, 0);
        for (_, f) in world.figures() {
            if !live(f) || f.clan != c {
                continue;
            }
            n += 1;
            if sf_game::path::heuristic(f.cell, home) > 15 {
                away += 1;
            }
        }
        let mut groups: Vec<(u8, u8, usize)> = Vec::new();
        for g in clan.goal.groups.values() {
            groups.push((g.kind, g.size, g.members.len()));
        }
        out.push((c, n, away, groups));
    }
    out
}

fn members(world: &World) -> u32 {
    world
        .figures()
        .filter(|(_, f)| live(f) && f.owner == 0 && f.clan != 0)
        .count() as u32
}

#[test]
#[ignore = "heavy: the Eloni gate-open save, 10 game minutes (~1 min release)"]
fn the_gate_releases_every_standing_wave_and_the_camps_stay_capped() {
    let Some((mut world, mut api)) = load() else {
        eprintln!("skipped: the Eloni gate-open save or the install is absent");
        return;
    };
    let started = members(&world);
    println!(
        "loaded at tick {} with {started} unowned clan figures; gate {:?} base {:?}",
        world.tick, GATE, BASE
    );
    // The engine reads the platform's `Ai.lua` before the platform's first pass (AI-01-19: a load
    // makes each goal anew, reading the script). The host hands it over on the first pump, so
    // pump once first: a first pass on the constructor defaults would take a whole pool as a wave
    // (`MinimalHomePointCrew` 0, `MaximalHomePointCrew` 1).
    world.step(&mut GridPlanner);
    api.pump(&mut world);
    for c in AGGRESSIVE {
        if let Some(clan) = world.ai.clans.get(&c) {
            if let GoalDetail::Agressive(a) = &clan.goal.detail {
                println!(
                    "clan {c}: home {:?} min {} max {} standby {} scout {} wait {} freq {} \
                     size {}",
                    clan.home.cell,
                    a.min_crew,
                    a.max_crew,
                    a.standby_crew,
                    a.scout_size,
                    a.attack_wait,
                    a.attack_frequency,
                    a.attack_size
                );
            }
        }
    }
    for (c, n, away, groups) in clans(&world) {
        println!("start clan {c}: {n} live, {away} away from home; groups {groups:?}");
    }
    assert_eq!(
        world.grid.sector(GATE),
        world.grid.sector(BASE),
        "the save's gate is open: one sector"
    );

    // Every 30 s for ten minutes: the hostiles within 40 cells of the monument, per clan.
    let mut peak = 0;
    let mut last = 0;
    let mut away_max: std::collections::BTreeMap<u8, u32> = std::collections::BTreeMap::new();
    for sample in 1..=20 {
        for _ in 0..300 {
            world.step(&mut GridPlanner);
            api.pump(&mut world);
        }
        let near = near_base(&world);
        last = near.iter().map(|(_, n)| n).sum();
        peak = peak.max(last);
        println!(
            "+{}s: near base {last} {near:?}; all clans {:?}",
            sample * 30,
            members(&world)
        );
        if sample == 6 {
            for (c, n, away, groups) in clans(&world) {
                println!("+180s clan {c}: {n} live, {away} away; groups {groups:?}");
            }
        }
        // The spawner's cap counts the members in the waves (0x008E78F0 reads the clan byte):
        // no clan may grow past `max(MaxClanSize, Init)` while its waves are away.
        for (c, n, away, _) in clans(&world) {
            assert!(
                n <= cap(c).max(init(c)),
                "clan {c} holds {n} live, its cap is {} (Init {}) at +{}s",
                cap(c),
                init(c),
                sample * 30
            );
            let best = away_max.entry(c).or_insert(0);
            *best = (*best).max(away);
        }
    }

    // The rule's numbers: the four camps west of the gate were at 34/30/20/25 members with empty
    // pools, so the opening sends their standing waves (>= 10 of each away from home), the mass
    // reaching the base is the camps' own members (never more), and the spawn rate only replaces
    // the dead.
    let after = clans(&world);
    for (c, n, away, groups) in &after {
        println!("end clan {c}: {n} live, {away} away, groups {groups:?}");
    }
    for c in [16u8, 17, 18, 26] {
        let away = away_max.get(&c).copied().unwrap_or(0);
        assert!(
            away >= 10,
            "clan {c} left only {away} of its standing wave through the opened gate"
        );
    }
    assert!(
        peak >= 40,
        "only {peak} hostiles reached the base; the standing waves did not leave"
    );
    assert!(
        peak <= started.max(115),
        "peak {peak} hostiles at the base is more than the camps held ({started}): a wave layer \
         that re-releases what is already out"
    );
    assert!(
        last < 100,
        "{last} hostiles stand at the base ten minutes after the opening"
    );
}

/// The load order: the engine reads the platform's `Ai.lua` when the platform loads (AI-01-19),
/// ours hands it to the world on the first *pump*, after the first *step*, so that pass runs on
/// the ctor's defaults - `MinimalHomePointCrew` 0, `MaximalHomePointCrew` 1 (0x00770600). Checked
/// on the owner's Eloni save (gate shut, clan 16 at its cap with a pool of 4): the pass does **not**
/// take the pool (4 before, 4 after), so the save's empty pools do not come from the load order;
/// the ordering difference stays a latent one (a clan whose pool leader is alarmed on that pass
/// would wave the whole pool). The test holds the observed behaviour.
#[test]
#[ignore = "heavy: the owner's Eloni save, one pass (~20 s release)"]
fn the_first_pass_after_a_load_keeps_the_home_crew() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install absent");
        return;
    };
    let Some(path) = std::env::var_os("OPENFORCE_ELONI_SAVE")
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
    let Some((mut world, api)) = load_from(path) else {
        return;
    };
    assert!(install.join("pak").is_dir());
    let pool = |world: &World| -> usize {
        world
            .ai
            .clans
            .get(&16)
            .and_then(|c| c.goal.groups.get(&c.goal.pool))
            .map_or(0, |p| p.members.len())
    };
    let before = pool(&world);
    println!("clan 16's pool before the first pass: {before}");
    // Exactly the app's order: one step (the strategy pass runs inside it), then the pump that
    // hands `Ai.lua` over.
    world.step(&mut GridPlanner);
    let after = pool(&world);
    drop(api);
    println!("clan 16's pool after the first pass (no Ai.lua yet): {after}");
    assert_eq!(
        before, 4,
        "the save holds the home crew of `MinimalHomePointCrew`"
    );
    assert_eq!(
        after, before,
        "the first pass after a load took the home crew as a wave"
    );
}

/// D3 (the lake pack): the fishers' own aggro range from the data. The scripted fishers
/// `n1802`-`n1808` (`p2/n180*.lua`: `OnIdleGoHome` only, no aggro of their own) chase the hero when
/// he passes, all together: the range is the battle AI's (the sight pass plus the race's
/// `AggressionRange` share of its sight, FIG-JOB-T5), the "all together" is the clan alarm
/// (AI-01-16). Prints the numbers; nothing here changes the engine's rule.
#[test]
#[ignore = "heavy: reads the install's data (~5 s)"]
fn probe_the_lake_pack_aggro_range() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install absent");
        return;
    };
    let Some(map) = common::corpus_map("map/campaign/002_eloni.map") else {
        eprintln!("skipped: Eloni absent");
        return;
    };
    let Ok(doc) = sf_map::MapDocument::load(&map) else {
        return;
    };
    if sf_data::Database::load(&install.join("data").join("GameData.cff")).is_err() {
        return;
    }
    let Some(rules) = common::battle_rules(&install) else {
        return;
    };
    let Some(units) = common::unit_catalog(&install) else {
        return;
    };
    let placements = sf_scriptapi::loader::npc_placements_of(&doc);
    let mut fishers = 0;
    for p in placements
        .iter()
        .filter(|p| (1798..=1808).contains(&p.npc_id))
    {
        fishers += 1;
        let race = units.unit(p.unit).map_or(0, |u| u.race);
        let r = rules.race(race);
        match r {
            Some(r) => println!(
                "npc {} unit {} race {} cell {:?}: vis {} / {} night, hear {}, aggro {}% -> {:.0} \
                 cells by day, flee {}",
                p.npc_id,
                p.unit,
                race,
                p.cell,
                r.vis_day,
                r.vis_night,
                r.hear_range,
                r.aggro_range,
                f64::from(r.vis_day) * f64::from(r.aggro_range) / 100.0,
                r.flee
            ),
            None => println!("npc {} unit {} race {race}: no race row", p.npc_id, p.unit),
        }
    }
    // D3 saw the pack start ~15 cells away. No fisher engages at 15: race 100 sees 12 and engages
    // at 50 % of it (6), so the pack came from the clan alarm or from a spawn's own sight, not
    // from the fishers' range.
    let goblin = rules.race(100).expect("race 100");
    assert!(fishers >= 7, "the fishers are placed ({fishers})");
    assert!(
        goblin.vis_day < 15,
        "race 100's sight is {} cells by day; a 15-cell chase is not its own range",
        goblin.vis_day
    );
    for unit in [777u16, 779, 783, 784, 262, 266] {
        let Some(u) = units.unit(unit) else {
            continue;
        };
        let race = u.race;
        if let Some(r) = rules.race(race) {
            println!(
                "unit {unit} race {race}: vis {} / {} night, hear {}, aggro {}% -> {:.0} cells \
                 by day",
                r.vis_day,
                r.vis_night,
                r.hear_range,
                r.aggro_range,
                f64::from(r.vis_day) * f64::from(r.aggro_range) / 100.0
            );
        }
    }
}

/// The camps filling *behind the shut gate*, from a fresh Eloni: the rule's own numbers - the
/// pool keeps `MinimalHomePointCrew`, the first wave waits `AttackWaitTime` (clan 27: 5 min; the
/// others: 20 min) after the claim, and one wave leaves per `AttackFrequency` afterwards, of the
/// members the spawner added since the last one.
#[test]
#[ignore = "heavy: Eloni from the map, 40 game minutes (~80 s release)"]
fn the_camps_pile_one_wave_per_attack_frequency_behind_the_shut_gate() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install absent");
        return;
    };
    let Some(map) = common::corpus_map("map/campaign/002_eloni.map") else {
        eprintln!("skipped: Eloni absent");
        return;
    };
    let Ok(doc) = sf_map::MapDocument::load(&map) else {
        eprintln!("skipped: Eloni does not build");
        return;
    };
    let Some(db) = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok() else {
        return;
    };
    let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
    let Ok(grid) = MapGrid::from_map_with(&doc, Some(&footprints)) else {
        return;
    };
    let mut world = World::new(grid, common::job_table(&install));
    world.platform = 2;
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
    world.set_battle_rules(sf_game::BattleRules::from_database(&db));
    world.enable_creature_ai();
    // The platform's `Ai.lua` first, as the engine's load has it; then the map's spawn timer
    // (`EloniMonumentClaimedTimer`, stamped by the claim at (317,153) or (217,237)) and the claim
    // itself, which arms the camps (`enemy_ready`, 0x007708E0 -> 0x006A27A0).
    let mut api = ScriptApi::new(&install, 2).expect("script host");
    api.pump(&mut world);
    for _ in 0..50 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    api.set_global_flag("gtEloniMonumentClaimedTimer", true);
    let claimed = world
        .rts
        .monuments
        .iter()
        .filter(|(_, m)| m.kind != 0x301)
        .min_by_key(|(_, m)| sf_game::path::heuristic(m.cell, BASE))
        .map(|(i, m)| (*i, m.cell));
    let Some((id, cell)) = claimed else {
        eprintln!("skipped: Eloni places no monument");
        return;
    };
    if let Some(m) = world.rts.monuments.get_mut(&id) {
        m.owner = 1;
    }
    world
        .claimed_monuments
        .push(sf_game::ClaimedMonument { cell, player: 1 });
    println!("claimed the monument at {cell:?}");
    let mut seen = std::collections::BTreeMap::new();
    let mut first_wave: std::collections::BTreeMap<u8, u64> = std::collections::BTreeMap::new();
    for minute in 1..=40u64 {
        for _ in 0..600 {
            world.step(&mut GridPlanner);
            api.pump(&mut world);
        }
        for (c, n, _, groups) in clans(&world) {
            let Some(clan) = world.ai.clans.get(&c) else {
                continue;
            };
            let pool = clan
                .goal
                .groups
                .get(&clan.goal.pool)
                .map_or(0, |p| p.members.len());
            let waves: Vec<(u8, usize)> = groups
                .iter()
                .filter(|(kind, _, _)| *kind == 8)
                .map(|(_, size, members)| (*size, *members))
                .collect();
            let last_wave = match &clan.goal.detail {
                GoalDetail::Agressive(a) => a.last_wave,
                _ => 0,
            };
            let key = (pool, waves.clone(), last_wave);
            if seen.get(&c) != Some(&key) {
                println!("minute {minute} clan {c}: {n} live, pool {pool}, waves {waves:?}");
                seen.insert(c, key);
            }
            // The home crew the engine keeps: `MinimalHomePointCrew` of `p2/Ai.lua`.
            assert!(
                pool >= 4 || n < 4,
                "minute {minute}: clan {c} holds {pool} in the pool of {n} live, the rule keeps 4"
            );
            // Every member of the clan stands in exactly one group of its goal: a wave takes
            // them out of the pool, it does not copy them.
            // Every member of the clan stands in one group of its goal: a wave takes them out of
            // the pool, it does not copy them. A figure the scripts spawned in the last pump has
            // not joined yet (the engine joins it at creation, ours at the next pass, AI-01-03).
            let grouped: usize = groups.iter().map(|(_, _, members)| *members).sum();
            assert!(
                grouped <= n as usize && n as usize - grouped <= 1,
                "minute {minute}: clan {c} holds {n} live but {grouped} in its groups"
            );
            if last_wave != 0 {
                let first = first_wave.entry(c).or_insert(last_wave);
                *first = (*first).min(last_wave);
            }
        }
    }
    // `AttackWaitTime` gates the first wave (0x007708E0: `attack_wait < now - scouts_since`), and
    // with `ScoutGroupSize` 0 the start time is the clan's first ready pass (`Ai.lua` gives the
    // five a ctor default of 12000 ticks = 20 min; clan 27 with scouts is checked by the trace).
    for c in [16u8, 17, 18, 25, 26] {
        let Some(&first) = first_wave.get(&c) else {
            continue;
        };
        let wait = world
            .ai
            .clans
            .get(&c)
            .map_or(0, |clan| match &clan.goal.detail {
                GoalDetail::Agressive(a) => u64::from(a.attack_wait),
                _ => 0,
            });
        assert!(
            first >= wait,
            "clan {c} sent its first wave at tick {first}, before its {wait}-tick AttackWaitTime"
        );
    }
}
