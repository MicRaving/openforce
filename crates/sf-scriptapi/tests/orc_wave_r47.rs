// SPDX-License-Identifier: GPL-3.0-or-later
//! Round 47 round 4: the cave-orc wave (`OrksTownDead`, `script/p63/n0.lua`) and the Sartarius
//! scene. The event's `FigureDead` conditions are true for the born-dead orcs (`SpawnOnlyWhen`,
//! `script/p63/n3120.lua`), so the engine's guard is the platform machine's state: `NewState`
//! builds `SSS:` states (`GdsStateSystem.lua:27/223`) and those get no global-event transitions
//! (`GdsGlobalEventSystem.lua:2188`), so the event is not evaluated while the Sartarius cutscene
//! runs; `OrcTownAttack` (its step [330]) has spawned the orcs before it returns to `_IDLE`.
//!
//! Skips when the install or the corpus map is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use sf_game::figure::figure_flags;
use sf_game::{GridPlanner, World};
use sf_scriptapi::ScriptApi;

const ORCS: std::ops::RangeInclusive<u32> = 3120..=3143;
const MISSING_ORCS: [u32; 2] = [3132, 3133]; // not in the event's list
const KNIGHTS: [u32; 7] = [3031, 3074, 3075, 3076, 3077, 3078, 3079];

fn orcs() -> Vec<u32> {
    ORCS.filter(|id| !MISSING_ORCS.contains(id)).collect()
}

struct Run {
    world: World,
    api: ScriptApi,
    avatar: u16,
}

impl Run {
    fn start() -> Option<Run> {
        let install = common::install_root()?;
        let grid = common::greyfell_grid(&install)?;
        let doc = sf_map::MapDocument::load(&common::corpus_map("map/campaign/000_Greyfell.map")?)
            .ok()?;
        let units = common::unit_catalog(&install)?;
        let mut world = World::new(grid, common::job_table(&install));
        world.set_battle_rules(common::battle_rules(&install)?);
        world.loot.catalog = common::loot_catalog(&install);
        world.buildings = sf_game::buildings::Buildings::from_map(&doc);
        world.populate_from_map(&doc, &units);
        let at = sf_game::campaign_start_cell(&doc, world.grid.size())?;
        let mut hero = units.build_avatar(
            &sf_game::AvatarChoice::default(),
            &sf_game::StarterKit::default(),
            at,
        );
        hero.cell = at;
        hero.destination = at;
        let avatar = world.free_slot()?;
        world.insert(avatar, hero);
        world.start_idle(avatar);
        world.units = Some(units);
        let api = ScriptApi::new(&install, 63).expect("script host");
        Some(Run { world, api, avatar })
    }

    fn step(&mut self) {
        self.world.step(&mut GridPlanner);
        self.api.pump(&mut self.world);
        self.api.take_cutscene_events();
        self.api.take_dialog();
    }

    fn run_for(&mut self, ticks: u64) {
        let end = self.world.tick + ticks;
        while self.world.tick < end {
            self.step();
        }
    }

    fn put_avatar(&mut self, x: u16, y: u16) {
        if let Some(cell) = self.world.spawn_cell(sf_game::Cell::new(x, y), &[]) {
            if let Some(f) = self.world.figure_mut(self.avatar) {
                f.cell = cell;
                f.destination = cell;
            }
        }
    }

    fn n0_state(&self) -> String {
        let model = self.api.model();
        model
            .machines
            .iter()
            .find(|m| m.npc_id == 0)
            .and_then(|m| m.current)
            .map(|s| model.state_name(s).to_string())
            .unwrap_or_default()
    }

    fn quest(&self, id: u32) -> u8 {
        self.api
            .quest_rows()
            .into_iter()
            .find(|r| r.quest == id)
            .map_or(0, |r| u8::try_from(r.state).unwrap_or(0))
    }

    fn orc_counts(&self) -> (usize, usize, usize) {
        let mut alive = 0;
        let mut dead = 0;
        let mut gone = 0;
        for npc in orcs() {
            match self.world.find_npc(npc) {
                Some(slot) => match self.world.figure(slot) {
                    Some(f) if f.has_flag(figure_flags::DEAD) => dead += 1,
                    Some(f) if !f.is_free() => alive += 1,
                    _ => gone += 1,
                },
                None => gone += 1,
            }
        }
        (alive, dead, gone)
    }

    fn knight_owners(&self) -> Vec<(u32, Option<u16>)> {
        KNIGHTS
            .iter()
            .map(|npc| {
                (
                    *npc,
                    self.world
                        .find_npc(*npc)
                        .and_then(|s| self.world.figure(s))
                        .map(|f| f.owner),
                )
            })
            .collect()
    }

    /// The player's part: every knight he owns that stands idle (job 42 or 1, no order in force)
    /// is sent at the nearest living cave orc (INPUT-01-04's attack order). The seven Order
    /// knights wait at (423,272) after the scene hands them over (`n3031.lua`:
    /// `ChangeOwner{Owner = OwnerPlayer}` under `OrdensritterZuBefehl`); their script has no
    /// fight trigger of its own, their race's sight is 8 cells (`BattleRules`) and the fight is
    /// 45 cells away, so nothing automatic brings them in - the player orders them, as he does
    /// in the original's town defence. Called every few ticks, as a player re-orders.
    fn order_idle_knights_at_the_orcs(&mut self) {
        let orcs: Vec<u16> = orcs()
            .iter()
            .filter_map(|n| self.world.find_npc(*n))
            .filter(|s| {
                self.world
                    .figure(*s)
                    .is_some_and(|f| !f.has_flag(figure_flags::DEAD) && !f.is_free())
            })
            .collect();
        if orcs.is_empty() {
            return;
        }
        for npc in KNIGHTS {
            let Some(slot) = self.world.find_npc(npc) else {
                continue;
            };
            let Some(knight) = self.world.figure(slot) else {
                continue;
            };
            let idle = knight.owner == 1
                && !knight.has_flag(figure_flags::DEAD)
                && matches!(knight.job.id.0, 1 | 42)
                && knight.manual.is_none();
            if !idle {
                continue;
            }
            let at = knight.cell;
            let target = orcs.iter().copied().min_by_key(|o| {
                let there = self.world.figure(*o).map(|f| f.cell).unwrap_or(at);
                (i32::from(there.x) - i32::from(at.x))
                    .abs()
                    .max((i32::from(there.y) - i32::from(at.y)).abs())
            });
            if let Some(target) = target {
                self.world.order_attack(slot, target);
            }
        }
    }
}

#[test]
fn the_town_event_waits_until_the_orcs_are_born_and_dead() {
    let Some(mut run) = Run::start() else {
        return;
    };
    let orc_ids = orcs();
    println!("cave orcs watched: {}", orc_ids.len());
    // The opening scenes play at the start cell.
    run.run_for(1500);
    println!("after load: n0 {}", run.n0_state());
    // The Sartarius scene's begin condition: the avatar within 5 of (418, 279).
    run.put_avatar(418, 279);

    let mut last = String::new();
    let mut scene_ticks = 0u64;
    let mut first_born = None;
    let mut town_tick = None;
    let mut first_dead_flag = None;
    let mut max_dead = 0usize;
    let mut joined = None;
    let mut hand_back = None;
    let mut prev_owner = None;
    let mut fired_in_scene = false;
    let mut fired_tick = 0usize;
    let start = run.world.tick;
    while run.world.tick < start + 7500 {
        run.step();
        let state = run.n0_state();
        let (alive, dead, gone) = run.orc_counts();
        let town = run.api.global_flag("gfOrcTownAttack").unwrap_or(0);
        let dead_flag = run.api.global_flag("gfOrksTownDead").unwrap_or(0);
        let knights = run.knight_owners();
        let owner = knights.first().and_then(|k| k.1);
        let in_scene = state.contains("CutSceneState") || state.contains("SSS:");
        if in_scene {
            scene_ticks += 1;
        }
        if in_scene && dead_flag != 0 {
            fired_in_scene = true;
        }
        if alive > 0 {
            first_born.get_or_insert(run.world.tick);
        }
        if town != 0 && town_tick.is_none() {
            town_tick = Some(run.world.tick);
        }
        if dead > 0 {
            max_dead = max_dead.max(dead);
        }
        if dead_flag != 0 && first_dead_flag.is_none() {
            first_dead_flag = Some((run.world.tick, alive, dead, gone, state.clone()));
        }
        match (prev_owner, owner) {
            (Some(p), Some(1)) if p != 1 => {
                joined = Some(run.world.tick);
                // The player is in the fight, as in the original: the avatar stands at the cave
                // mouth once the knights are his, and the seven Order knights are sent into the
                // orcs (the hand-over above, and `order_idle_knights_at_the_orcs`). Parking the
                // avatar alone - the earlier input - is not enough: with the base point emptied by
                // a script goto (SCRIPT-01-B3) the orcs keep fighting the unkillable figures beside
                // them, which is the engine's own rule (COMBAT-01-31: no give-up without a
                // condition, no fight-duration or "cannot be damaged" rule, the leash measured from
                // the figure's own cell when it has no base point), and before B3 their walk home
                // only hid that.
                run.put_avatar(405, 266);
            }
            (Some(1), Some(0)) => hand_back = Some(run.world.tick),
            _ => {}
        }
        prev_owner = owner;
        if joined.is_some() && hand_back.is_none() && run.world.tick % 20 == 0 {
            run.order_idle_knights_at_the_orcs();
        }
        let line = format!(
            "t{} quest442={} town={} dead_flag={} orcs alive={} dead={} gone={} n0={} knight3031={:?}",
            run.world.tick,
            run.quest(442),
            town,
            dead_flag,
            alive,
            dead,
            gone,
            state,
            owner,
        );
        if line != last {
            println!("{line}");
            last = line;
        }
        // The transitions that fired since the last tick, for n0 and the cave orcs.
        let fired = run.api.fired();
        while fired_tick < fired.len() {
            let f = &fired[fired_tick];
            fired_tick += 1;
            if f.npc == 0 || orc_ids.contains(&f.npc) {
                println!(
                    "  fire t{} npc {} {} -> {}",
                    f.tick, f.npc, f.transition, f.to
                );
            }
        }
    }
    println!(
        "scene ticks {scene_ticks}; town at {:?}; born at {:?}; joined at {:?}; OrksTownDead at {:?}; max dead {max_dead}; hand-back at {:?}",
        town_tick, first_born, joined, first_dead_flag, hand_back
    );
    let born_tick = first_born.expect("the cave orcs never spawned after OrcTownAttack");
    let town_tick = town_tick.expect("OrcTownAttack was never set");
    assert!(
        born_tick > town_tick,
        "the orcs were born (t{born_tick}) before OrcTownAttack (t{town_tick})"
    );
    let (flag_tick, alive, dead, gone, _) = first_dead_flag.expect("OrksTownDead never fired");
    // The rule: the flag waits until all 22 orcs were born and none is alive. How many corpses
    // are still lying at that tick depends on how long the fight took (a script goto in the
    // normal or continuous mode checks for a battle on the way, SCRIPT-01-49), so the split
    // between `dead` and `gone` is not asserted.
    assert_eq!(
        (alive, dead + gone),
        (0, 22),
        "OrksTownDead fired at t{flag_tick} with alive {alive}, dead {dead}, gone {gone}"
    );
    assert!(
        joined.is_some(),
        "the Sartarius scene never handed the knights to the player"
    );
    let hand_back = hand_back.expect("the routine never handed the knights back");
    assert!(
        hand_back > flag_tick,
        "the knights were handed back (t{hand_back}) before OrksTownDead (t{flag_tick})"
    );
    assert!(
        scene_ticks > 0,
        "the Sartarius scene never ran its SSS states"
    );
    assert!(
        !fired_in_scene,
        "OrksTownDead fired while the platform machine was still in a cutscene state"
    );
}
