// SPDX-License-Identifier: GPL-3.0-or-later
//! The hero's jobs replayed in our World against T-001, tick by tick.
//!
//! Every other figure is set from the trace (where it stood when the hero's turn came: the figures
//! before it in index order have already moved). Orders are injected when the trace shows one
//! pending, or, for an order that took effect in the tick it was given, rebuilt from the job the
//! engine entered (the player's click is not in a figure record). Our World then runs the hero's
//! turn of the per-tick pass, and the hero's record must equal the engine's: cell, countdown,
//! carry, job and target, and life and mana used.
//!
//! What the trace supplies instead of rules we cannot replay from one figure's records:
//!
//! - Plans beyond the 18-cell radius (the coarse node graph is not built): "oracle plans".
//! - Random outcomes (hit roll, weapon damage roll, resist roll): an "oracle roll" built from the
//!   tick's events (`hit_chance` then `reduced_damage` then `deal_damage` is a hit). The chance and
//!   the reduced damage our code computes are compared with the events' values.
//! - What other figures do to the hero: damage events against it, and the stagger (job 111) it
//!   enters; the battle check's choice to start a fight; regeneration.
//!
//! Jobs simulated: 38 walking, 125 attack/cast approach, 40 hit, 39 hunt, 111 stagger, 110 talk,
//! 103/43/7/138 the cast chain. Idle (42) is not simulated (its random extra tick cannot be
//! replayed per figure); the first tick out of idle is, when the order is known.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::BTreeMap;

use common::{greyfell_grid, install_root, job_table, replay_ticks, LOAD_TICK};
use serde_json::Value;
use sf_game::figure::{figure_flags, Cell};
use sf_game::handlers::{GameEvent, ResistContext, RollSource, SwingContext, SwingRoll};
use sf_game::job::{job_flags, JobRecord, JobTarget};
use sf_game::path::{heuristic, Plan, SearchResult};
use sf_game::regen::{apply_regen, regen_due};
use sf_game::world::NEAR_RADIUS;
use sf_game::{BattleOutcome, BattleRules, Figure, GameRng, GridPlanner, JobId, Planner, World};

const HERO: u16 = 167;

/// The jobs other than walking whose ticks are simulated.
const SIM_JOBS: [u16; 9] = [125, 40, 39, 111, 110, 103, 43, 7, 138];

/// Our planner; the engine's own plan (from the trace) only where ours has none.
struct Oracle<'a> {
    engine_after: &'a Figure,
    own: GridPlanner,
    oracle_plans: u32,
    own_plans: u32,
}

impl Planner for Oracle<'_> {
    fn plan(&mut self, world: &World, index: u16, from: Cell, to: Cell) -> Option<SearchResult> {
        if let Some(result) = self.own.plan(world, index, from, to) {
            self.own_plans += 1;
            return Some(result);
        }
        self.oracle_plans += 1;
        Some(SearchResult::Plan(Plan {
            first: self.engine_after.direction,
            code: self.engine_after.path_code,
        }))
    }
}

/// The outcomes the original produced this tick, read from the trace's events.
struct Scripted {
    /// `(raw weapon damage, hit)` of the hero's swing, if the engine swung.
    swing: Option<(u16, bool)>,
    /// Whether the hero's bolt was resisted (no spell damage dealt on the tick job 7 expired).
    resisted: bool,
}

impl RollSource for Scripted {
    fn swing(&mut self, _rng: &mut GameRng, _ctx: &SwingContext) -> SwingRoll {
        match self.swing {
            Some((raw, hit)) => SwingRoll { raw, hit },
            None => SwingRoll { raw: 0, hit: false },
        }
    }

    fn resisted(&mut self, _rng: &mut GameRng, _ctx: &ResistContext) -> bool {
        self.resisted
    }

    /// The trace does not feed the stagger roll (job 111): the engine's own 6 staggers of ~60 hero
    /// hits are not in the tape as rolls, and a draw from the sim's own stream would stagger a
    /// different hit and shift the hero's job sequence. Pinned off for the replay; the chance rule
    /// itself is pinned by `effects`/`handlers` unit tests (SPELL-01-35).
    fn hit_reaction(&mut self, _rng: &mut GameRng, _: u16, _: u16, _: u16, _: u16) -> bool {
        false
    }
}

fn u16_at(event: &Value, i: usize) -> u16 {
    event[i].as_u64().unwrap_or(0) as u16
}

fn name(event: &Value) -> &str {
    event[0].as_str().unwrap_or("")
}

/// The events of the trace tick, as raw JSON arrays (`[name, true, src, tgt, ...]`).
fn tick_events(tick: u64, cache: &BTreeMap<u64, Vec<Value>>) -> Vec<Value> {
    cache.get(&tick).cloned().unwrap_or_default()
}

fn load_events() -> BTreeMap<u64, Vec<Value>> {
    use std::io::BufRead;
    let path = common::traces_dir().join("T-001.jsonl");
    let mut map = BTreeMap::new();
    let Ok(file) = std::fs::File::open(path) else {
        return map;
    };
    for line in std::io::BufReader::new(file).lines() {
        let v: Value = serde_json::from_str(&line.unwrap()).unwrap();
        if v["kind"] == "tick" {
            if let Some(events) = v["events"].as_array() {
                if !events.is_empty() {
                    map.insert(v["tick"].as_u64().unwrap(), events.clone());
                }
            }
        }
    }
    map
}

/// The fields every simulated tick must reproduce.
fn same_core(ours: &Figure, engine: &Figure) -> bool {
    ours.cell == engine.cell
        && ours.countdown == engine.countdown
        && ours.countdown_carry == engine.countdown_carry
        && ours.job.id == engine.job.id
        && ours.job.target.kind == engine.job.target.kind
        && ours.job.target.index == engine.job.target.index
}

fn same_vitals(ours: &Figure, engine: &Figure) -> bool {
    ours.stats.life.used == engine.stats.life.used && ours.stats.mana.used == engine.stats.mana.used
}

/// Everything else we model.
fn same_full(ours: &Figure, engine: &Figure) -> bool {
    same_core(ours, engine)
        && ours.direction == engine.direction
        && ours.last_direction == engine.last_direction
        && ours.path_direction == engine.path_direction
        && ours.path_code == engine.path_code
        && ours.job.walk_to == engine.job.walk_to
        && ours.job.target == engine.job.target
        && ours.job.pathing_mode == engine.job.pathing_mode
        && ours.job.walking_mode == engine.job.walking_mode
        && ours.job.flags == engine.job.flags
        && ours.anim_length == engine.anim_length
}

/// The walking comparison of the first slice (tests/world_t001 before the handlers existed).
fn same_walk(ours: &Figure, engine: &Figure) -> bool {
    ours.cell == engine.cell
        && ours.countdown == engine.countdown
        && ours.countdown_carry == engine.countdown_carry
        && ours.direction == engine.direction
        && ours.last_direction == engine.last_direction
        && ours.path_direction == engine.path_direction
        && ours.path_code == engine.path_code
        && ours.job.id == engine.job.id
        && ours.job.walk_to == engine.job.walk_to
        && ours.job.flags & (job_flags::RUN_MODE | job_flags::SUPERIOR_PATHING)
            == engine.job.flags & (job_flags::RUN_MODE | job_flags::SUPERIOR_PATHING)
}

#[derive(Default, Clone, Copy)]
struct Tally {
    /// Ticks of the class in the trace.
    seen: u32,
    /// Ticks we simulated.
    simulated: u32,
    core: u32,
    vitals: u32,
    full: u32,
}

fn describe(f: &Figure) -> String {
    format!(
        "cell {:?} cd {}/{} job {} tg {}:{} fl {:x} pm {} wm {} wt {:?} dir {}/{} code {:08x} L{} M{}",
        f.cell,
        f.countdown,
        f.countdown_carry,
        f.job.id.0,
        f.job.target.kind,
        f.job.target.index,
        f.job.flags,
        f.job.pathing_mode,
        f.job.walking_mode,
        f.job.walk_to,
        f.direction.index(),
        f.last_direction.index(),
        f.path_code.0,
        f.stats.life.used,
        f.stats.mana.used
    )
}

/// The goal the engine walks toward: the stored cell, or for a cast the target where it stands.
fn walk_goal(job: &JobRecord, others: &World) -> Cell {
    if job.id == JobId::MANUAL_WALK_TO_TARGET && job.target.x == 0 && job.target.y == 0 {
        if let Some(t) = others.figure(job.target.index) {
            return t.cell;
        }
    }
    Cell::new(job.walk_to.0, job.walk_to.1)
}

/// The order that, entered in the tick it was given, produced `after` out of idle.
fn synthesised_order(after: &JobRecord) -> Option<JobRecord> {
    let order = |id: JobId| JobRecord {
        id,
        flags: job_flags::MANUAL_JOB_CHANGE,
        walking_mode: after.walking_mode,
        target: JobTarget {
            kind: after.target.kind,
            index: after.target.index,
            x: 0,
            y: 0,
        },
        action_type: after.action_type,
        action_sub: after.action_sub,
        ..JobRecord::default()
    };
    match after.id.0 {
        125 | 110 => Some(order(after.id)),
        // A cast at a target already in range goes straight to the pre-cast job.
        103 => Some(order(JobId::MANUAL_WALK_TO_TARGET)),
        _ => None,
    }
}

#[test]
fn the_heros_jobs_match_the_engine_tick_by_tick() {
    let (Some(grid), Some(install)) = (greyfell_grid(), install_root()) else {
        println!("skip: map, GameData.cff or install absent");
        return;
    };
    let events_by_tick = load_events();
    let mut world = World::new(grid, job_table(&install));
    let database = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    world.set_battle_rules(BattleRules::from_database(&database));
    // The trace is of the engine's avatar, which answers a fight it is in (mode 1); the world's
    // default is 0 since O3-1 (the app's own setting default), so the mode is set here.
    world.set_auto_attack(1, 2);
    let mut classes: BTreeMap<u16, Tally> = BTreeMap::new();
    let (mut walking, mut matched, mut oracle_plans, mut own_plans) = (0u32, 0u32, 0u32, 0u32);
    let (mut near_walking, mut near_matched) = (0u32, 0u32);
    let mut samples: Vec<String> = Vec::new();
    // Checks inside the handlers.
    let (mut swings_engine, mut swings_ours, mut chance_equal, mut reduced_equal) =
        (0u32, 0u32, 0u32, 0u32);
    let (mut dialogs_ours, mut dialogs_equal) = (0u32, 0u32);
    let (mut reactions, mut ai_entries) = (0u32, 0u32);
    let (mut direct_out_of_range, mut facing_equal, mut facings) = (0u32, 0u32, 0u32);
    // The battle check on the hero's idle turns: [runs, engine starts, ours agree, ours extra].
    let (mut hook_runs, mut engine_starts, mut starts_agree, mut starts_extra) =
        (0u32, 0u32, 0u32, 0u32);
    let mut hook_samples: Vec<String> = Vec::new();

    let found = replay_ticks("T-001", |view| {
        let Some(engine_before) = view.before.get(&HERO) else {
            return;
        };
        let engine_after = view
            .changed
            .iter()
            .find(|(i, _)| *i == HERO)
            .map(|(_, f)| f.clone())
            .unwrap_or_else(|| engine_before.clone());
        let events = tick_events(view.tick, &events_by_tick);
        world.tick = view.tick;
        // The scheduled dialogs run in every tick's spell stage (DIALOG-01-08), also on the ticks
        // the hero is not simulated (an idle hero after its talk walk): the engine's NPC 46 takes
        // CUR_ACTIVE_DIALOG at tick 3572, three ticks after the job-110 walk stopped.
        world.run_scheduled();
        for e in world.take_events() {
            if let GameEvent::DialogStarted { npc, .. } = e {
                dialogs_ours += 1;
                let flags = view
                    .changed
                    .iter()
                    .find(|(i, _)| *i == npc)
                    .map(|(_, f)| f.flags)
                    .unwrap_or(0);
                if flags & figure_flags::CUR_ACTIVE_DIALOG != 0 {
                    dialogs_equal += 1;
                } else {
                    samples.push(format!("dialog with {npc} at tick {}", view.tick));
                }
            }
        }
        // Everyone else, as they stood at the hero's turn.
        for (index, f) in view.before {
            if *index != HERO {
                world.insert(*index, f.clone());
            }
        }
        for (index, f) in view.changed {
            if *index < HERO {
                world.insert(*index, f.clone());
            }
        }
        // The hero's own blows and bolts are already in the lower-indexed victims' records:
        // take them out again so that our handler deals them.
        for e in &events {
            if name(e) == "deal_damage" && u16_at(e, 2) == HERO {
                let victim = u16_at(e, 3);
                if let (Some(before), Some(v)) =
                    (view.before.get(&victim), world.figure_mut(victim))
                {
                    v.stats.life.used = before.stats.life.used;
                    v.flags = (v.flags & !figure_flags::DEAD) | (before.flags & figure_flags::DEAD);
                }
            }
        }

        // The battle check on an idle hero (FIG-JOB-T3): the figures that acted before the hero
        // this tick have already hit or missed it; if its countdown is spent (or was cut to 1 by
        // that attack) the check runs, and either starts a fight or does not.
        if engine_before.job.id == JobId::WARRIOR_NOTHING
            && engine_before.job.flags & job_flags::CHECK_BATTLE != 0
            && !engine_before.has_flag(figure_flags::DEAD)
            && view.tick != LOAD_TICK
        {
            let saved = world.figure(HERO).cloned();
            world.insert(HERO, engine_before.clone());
            for e in &events {
                if u16_at(e, 3) != HERO || u16_at(e, 2) >= HERO {
                    continue;
                }
                let src = u16_at(e, 2);
                match name(e) {
                    "deal_damage" => world.deal_damage(src, HERO, u16_at(e, 4)),
                    "hit_chance" => {
                        let damaged = events.iter().any(|d| {
                            name(d) == "deal_damage" && u16_at(d, 2) == src && u16_at(d, 3) == HERO
                        });
                        if !damaged {
                            world.provoke(src, HERO, 0);
                        }
                    }
                    _ => {}
                }
            }
            let due = world.figure(HERO).is_some_and(|h| h.countdown <= 1);
            let staggered = engine_after.job.id == JobId::CRITICAL_HIT;
            if due && !staggered {
                hook_runs += 1;
                let ours = world.battle_check(HERO);
                let engine_started =
                    engine_after.job.id == JobId::HIT_TARGET && engine_after.job.target.kind == 1;
                let ours_target = match ours {
                    BattleOutcome::Attack(t) | BattleOutcome::Hunt(t) | BattleOutcome::Cast(t) => {
                        Some(t)
                    }
                    // A manual order's continuation is not the AI's choice to start a fight.
                    // A building start is no figure start (RACE-01-10 bit 5).
                    BattleOutcome::None
                    | BattleOutcome::StandDown
                    | BattleOutcome::Retreat
                    | BattleOutcome::Continue(_)
                    | BattleOutcome::AttackBuilding(_)
                    | BattleOutcome::AttackMonument(_) => None,
                };
                if engine_started {
                    engine_starts += 1;
                }
                match (engine_started, ours_target) {
                    (true, Some(t)) if t == engine_after.job.target.index => starts_agree += 1,
                    (false, Some(_)) => starts_extra += 1,
                    _ => {}
                }
                if engine_started != ours_target.is_some() && hook_samples.len() < 20 {
                    hook_samples.push(format!(
                        "tick {}: engine {} ours {:?}; hero hate {:?}",
                        view.tick,
                        if engine_started {
                            format!("starts vs {}", engine_after.job.target.index)
                        } else {
                            "does not start".to_string()
                        },
                        ours,
                        world.figure(HERO).map(|h| h
                            .hate
                            .iter()
                            .filter(|e| e.figure != 0)
                            .collect::<Vec<_>>())
                    ));
                }
            }
            // The probe was a what-if; the replay carries on from its own state.
            if let Some(saved) = saved {
                world.insert(HERO, saved);
            }
            let _ = world.take_events();
        }

        let (job_before, job_after) = (engine_before.job.id.0, engine_after.job.id.0);
        let walk_tick = job_before == JobId::GOTO.0 || job_after == JobId::GOTO.0;
        let class = if SIM_JOBS.contains(&job_after) {
            Some(job_after)
        } else if SIM_JOBS.contains(&job_before) {
            Some(job_before)
        } else if walk_tick {
            Some(38)
        } else {
            None
        };
        let Some(class) = class else {
            world.insert(HERO, engine_after.clone());
            return;
        };
        // Buildings and objects as targets (kinds 2 and 3) are not modelled yet.
        let structure_target = engine_before.job.target.kind >= 2
            || engine_after.job.target.kind >= 2
            || job_before == 141
            || job_after == 141;
        let tally = classes.entry(class).or_default();
        tally.seen += 1;
        if structure_target {
            world.insert(HERO, engine_after.clone());
            return;
        }

        // Which ticks are simulated: those that continue a state we hold (the previous tick was a
        // class tick), plus the first tick out of idle when the order is known.
        let idle_before = job_before == JobId::WARRIOR_NOTHING.0;
        // An order given and taken in the same tick leaves no pending record: rebuild it.
        let orderable_before = matches!(job_before, 42 | 38 | 40 | 39 | 111 | 141);
        let order = if orderable_before
            && job_before != job_after
            && engine_before.next_job.flags & job_flags::MANUAL_JOB_CHANGE == 0
        {
            synthesised_order(&engine_after.job)
        } else {
            None
        };
        let reaction_entry = job_after == JobId::CRITICAL_HIT.0 && job_before != job_after;
        let ai_entry = idle_before && job_after == JobId::HIT_TARGET.0 && order.is_none();
        let continues = !idle_before || order.is_some() || reaction_entry;
        let first_walk = idle_before && walk_tick;
        if view.tick == LOAD_TICK || !continues || first_walk || ai_entry {
            if ai_entry {
                ai_entries += 1;
            }
            world.insert(HERO, engine_after.clone());
            if first_walk && view.tick != LOAD_TICK && job_after == JobId::GOTO.0 {
                // The route the planning of that tick stored is not in the record.
                let to = Cell::new(engine_after.job.walk_to.0, engine_after.job.walk_to.1);
                world.seed_route(HERO, engine_before.cell, to);
            }
            return;
        }
        tally.simulated += 1;

        // The tick's external inputs.
        if let Some(hero) = world.figure_mut(HERO) {
            if engine_before.next_job != hero.next_job {
                hero.next_job = engine_before.next_job;
            }
            if let Some(order) = order {
                hero.next_job = order;
            }
            let phase = if view.tick > LOAD_TICK {
                view.tick - 12
            } else {
                view.tick
            };
            if regen_due(HERO, phase) {
                apply_regen(hero);
            }
        }
        let mut attacker = None;
        for e in &events {
            if name(e) == "deal_damage" && u16_at(e, 3) == HERO && u16_at(e, 2) != HERO {
                world.deal_damage(u16_at(e, 2), HERO, u16_at(e, 4));
                attacker.get_or_insert(u16_at(e, 2));
            }
        }
        if reaction_entry {
            reactions += 1;
            world.hit_reaction(HERO, attacker.unwrap_or(0));
        }
        // Oracle rolls.
        let mut script = Scripted {
            swing: None,
            resisted: true,
        };
        let mut engine_chance = None;
        let mut engine_reduced = None;
        for e in &events {
            if u16_at(e, 2) != HERO {
                continue;
            }
            match name(e) {
                "hit_chance" => {
                    engine_chance = Some(u16_at(e, 4));
                    script.swing = Some((0, false));
                }
                "reduced_damage" => {
                    engine_reduced = Some(u16_at(e, 5));
                    if let Some((_, hit)) = script.swing.as_mut().map(|s| (s.0, s.1)) {
                        script.swing = Some((u16_at(e, 4), hit));
                    }
                }
                "deal_damage" => {
                    if u16_at(e, 5) == 1 {
                        script.resisted = false;
                    } else if let Some((raw, _)) = script.swing {
                        script.swing = Some((raw, true));
                    }
                }
                _ => {}
            }
        }
        if engine_chance.is_some() {
            swings_engine += 1;
        }
        world.handlers.rolls = Box::new(script);

        let goal = walk_goal(&engine_before.job, &world);
        let mut planner = Oracle {
            engine_after: &engine_after,
            own: GridPlanner,
            oracle_plans: 0,
            own_plans: 0,
        };
        world.step_figure(HERO, &mut planner);
        // The hero's spells resolve in the spell pass after the figure pass (SPELL-01-10).
        world.step_spells();
        world.run_scheduled();
        oracle_plans += planner.oracle_plans;
        own_plans += planner.own_plans;
        let ours = world.figure(HERO).unwrap().clone();

        for e in world.take_events() {
            match e {
                GameEvent::Swing { chance, damage, .. } => {
                    swings_ours += 1;
                    if engine_chance == Some(chance) {
                        chance_equal += 1;
                    }
                    if engine_reduced.unwrap_or(0) == damage
                        || engine_reduced.is_none() && damage == 0
                    {
                        reduced_equal += 1;
                    }
                }
                GameEvent::DialogStarted { npc, .. } => {
                    dialogs_ours += 1;
                    let flags = view
                        .changed
                        .iter()
                        .find(|(i, _)| *i == npc)
                        .map(|(_, f)| f.flags)
                        .unwrap_or(0);
                    if flags & figure_flags::CUR_ACTIVE_DIALOG != 0 {
                        dialogs_equal += 1;
                    }
                }
                _ => {}
            }
        }
        if job_after == JobId::PRE_CAST.0 && job_before != job_after {
            facings += 1;
            if ours.direction == engine_after.direction {
                facing_equal += 1;
            }
        }
        if job_after == JobId::PRE_CAST.0 && ours.job.id != JobId::PRE_CAST {
            direct_out_of_range += 1;
        }

        let tally = classes.entry(class).or_default();
        let core = same_core(&ours, &engine_after);
        if core {
            tally.core += 1;
        }
        if same_vitals(&ours, &engine_after) {
            tally.vitals += 1;
        }
        if same_full(&ours, &engine_after) {
            tally.full += 1;
        }
        if walk_tick {
            walking += 1;
            let near = heuristic(engine_before.cell, goal) <= NEAR_RADIUS
                && engine_before.next_job.flags & job_flags::MANUAL_JOB_CHANGE == 0;
            if near {
                near_walking += 1;
            }
            if same_walk(&ours, &engine_after) {
                matched += 1;
                if near {
                    near_matched += 1;
                }
            }
        }
        if (!core || !same_vitals(&ours, &engine_after)) && samples.len() < 40 {
            {
                samples.push(format!(
                    "tick {} class {class}: ours {} | engine {}",
                    view.tick,
                    describe(&ours),
                    describe(&engine_after)
                ));
            }
        }
        // One-step prediction: whatever differs, the next tick starts from the engine's state.
        if !same_full(&ours, &engine_after) || !same_vitals(&ours, &engine_after) {
            world.insert(HERO, engine_after.clone());
        }
    });
    if !found {
        println!("skip: trace T-001 absent");
        return;
    }
    println!(
        "hero walking ticks (original definition): {matched} of {walking} equal ({near_matched} of {near_walking} within the radius); plans: {own_plans} ours, {oracle_plans} from the trace"
    );
    let mut total = Tally::default();
    for (class, t) in &classes {
        println!(
            "job {class:>3}: {:>5} ticks, {:>5} simulated, core {:>5}, vitals {:>5}, full {:>5}",
            t.seen, t.simulated, t.core, t.vitals, t.full
        );
        if *class != 38 {
            total.seen += t.seen;
            total.simulated += t.simulated;
            total.core += t.core;
            total.vitals += t.vitals;
            total.full += t.full;
        }
    }
    println!(
        "handler jobs together: {} ticks, {} simulated, core {}, vitals {}, full {}",
        total.seen, total.simulated, total.core, total.vitals, total.full
    );
    println!(
        "swings: engine {swings_engine}, ours {swings_ours}; hit chance equal {chance_equal}, reduced damage equal {reduced_equal}; dialogs {dialogs_ours} ({dialogs_equal} at the engine's tick); staggers entered {reactions}; battle-check entries resynced {ai_entries}; pre-cast facing {facing_equal} of {facings}; casts that did not reach 103 {direct_out_of_range}"
    );
    println!(
        "battle check on the idle hero: {hook_runs} runs; engine started {engine_starts}, ours agrees on {starts_agree}, ours started where the engine did not {starts_extra}"
    );
    for s in &hook_samples {
        println!("  {s}");
    }
    for s in &samples {
        println!("  {s}");
    }
    assert!(walking > 1800);
    // The walking baseline: 1,878 of 1,888 before the approach modes, 1,879 with them.
    assert!(matched >= 1878, "{matched} of {walking}");
    assert_eq!(oracle_plans, 0, "no plan may come from the trace");
    // The handler jobs: measured 2,499 of 2,526 simulated ticks (core), all vitals, and every
    // swing, hit chance, reduced damage, dialog start and cast facing.
    assert!(total.simulated >= 2500, "{} simulated", total.simulated);
    assert!(
        total.core >= 2499,
        "{} core of {}",
        total.core,
        total.simulated
    );
    assert_eq!(total.vitals, total.simulated, "life and mana used");
    // The battle check: all 7 fight starts the AI made are in the trace; ours finds 6 of them and
    // starts one fight the engine did not, in 1,553 turns of an idle hero that checked.
    assert_eq!(engine_starts, 7);
    assert!(starts_agree >= 6, "{starts_agree} of {engine_starts}");
    assert!(starts_extra <= 1, "{starts_extra} extra starts");
    assert_eq!(swings_ours, swings_engine);
    assert_eq!(chance_equal, swings_engine);
    assert_eq!(reduced_equal, swings_engine);
    assert_eq!((dialogs_ours, dialogs_equal), (1, 1));
    assert_eq!(facing_equal, facings);
}
