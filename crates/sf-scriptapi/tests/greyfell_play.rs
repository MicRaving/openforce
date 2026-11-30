// SPDX-License-Identifier: GPL-3.0-or-later
//! Greyfell played headless: the script API calls the host does not carry out, listed for three
//! runs from the T-001 start with the world armed as the game arms it (unit table for spawns,
//! battle rules):
//!
//! * `idle`: 6,000 ticks, nobody playing;
//! * `talk`: after the opening cutscene the player talks to every NPC that has a dialog, a few
//!   times, choosing a different answer each time;
//! * `camp`: the goblins of the first camp are struck down and the avatar's monument claim at
//!   (194, 293) is made (the RTS start), then the run goes on.
//!
//! The avatar is moved next to whoever it talks to or fights (the walk is not what is tested).
//! Set `SFSA_VERBOSE` for the quest changes and the fired transitions. Skips when the install,
//! the corpus map or the trace is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::BTreeSet;

use sf_game::figure::figure_flags;
use sf_game::{Cell, ClaimedMonument, GridPlanner, World};
use sf_scriptapi::dialog::{DialogEvent, DialogOut};
use sf_scriptapi::ScriptApi;

/// The tick the opening cutscene is over (CUTSCENE-01: the camera leaves the scripted mode at
/// 1310).
const AFTER_CUTSCENE: u64 = 1400;

struct Run {
    world: World,
    api: ScriptApi,
    avatar: u16,
    talks: usize,
}

impl Run {
    fn start() -> Option<Run> {
        let install = common::install_root()?;
        let ticks = common::read_ticks("T-001", 2)?;
        let grid = common::greyfell_grid(&install)?;
        let tables = common::tables(&ticks);
        let mut world = World::new(grid, common::job_table(&install));
        world.units = Some(common::unit_catalog(&install)?);
        world.set_battle_rules(common::battle_rules(&install)?);
        for (slot, f) in &tables[0] {
            world.insert(*slot, f.clone());
        }
        world.tick = 1;
        let mut api = ScriptApi::new(&install, 63).expect("script host");
        api.pump(&mut world);
        let mut avatar = 0;
        world.step(&mut GridPlanner);
        for (slot, f) in &ticks[1].changed {
            if !tables[0].contains_key(slot) {
                world.insert(*slot, f.clone());
                if f.owner == 1 && f.unit_id == 0 {
                    avatar = *slot;
                }
            }
        }
        api.pump(&mut world);
        Some(Run {
            world,
            api,
            avatar,
            talks: 0,
        })
    }

    /// A new game as the app builds it: the map's placements from the unit table, the avatar
    /// in front of the start monument (SCRIPT-01-14), the battle rules on.
    fn start_fresh() -> Option<Run> {
        let install = common::install_root()?;
        let grid = common::greyfell_grid(&install)?;
        let doc = sf_map::MapDocument::load(&common::corpus_map("map/campaign/000_Greyfell.map")?)
            .ok()?;
        let units = common::unit_catalog(&install)?;
        let mut world = World::new(grid, common::job_table(&install));
        world.set_battle_rules(common::battle_rules(&install)?);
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
        Some(Run {
            world,
            api,
            avatar,
            talks: 0,
        })
    }

    fn step(&mut self) -> Vec<DialogOut> {
        self.world.step(&mut GridPlanner);
        self.api.pump(&mut self.world);
        self.api.take_cutscene_events();
        self.api.take_dialog()
    }

    fn run_to(&mut self, tick: u64) {
        while self.world.tick < tick {
            self.step();
        }
    }

    /// Keep the avatar alive and out of the fights it is not meant to have.
    fn heal_avatar(&mut self) {
        if let Some(f) = self.world.figure_mut(self.avatar) {
            f.stats.life.used = 0;
            f.flags &= !figure_flags::DEAD;
        }
    }

    /// Put the avatar on a free walkable cell next to `cell`.
    fn place_avatar_near(&mut self, cell: Cell) {
        let near = self.world.spawn_cell(cell, &[cell]);
        if let (Some(to), Some(f)) = (near, self.world.figure_mut(self.avatar)) {
            f.cell = to;
            f.destination = to;
        }
    }

    /// One conversation with `npc`, answering with the `pick`-th answer at every turn.
    fn talk(&mut self, npc: u32, pick: usize) {
        let Some(slot) = self.world.find_npc(npc) else {
            return;
        };
        let cell = self.world.figure(slot).map(|f| f.cell).unwrap();
        self.place_avatar_near(cell);
        self.api.dialog_event(npc, DialogEvent::Begin);
        self.talks += 1;
        let mut quiet = 0;
        for _ in 0..200 {
            self.heal_avatar();
            let out = self.step();
            if out.is_empty() {
                quiet += 1;
                if quiet > 40 {
                    self.api.dialog_event(npc, DialogEvent::End);
                    self.step();
                    return;
                }
                continue;
            }
            quiet = 0;
            for o in out {
                match o {
                    DialogOut::End { .. } => {
                        self.api.dialog_event(npc, DialogEvent::End);
                        self.step();
                        return;
                    }
                    DialogOut::Talk { talk, .. } => {
                        if std::env::var_os("SFSA_VERBOSE").is_some() {
                            println!(
                                "t{} npc {npc}: {} ({} answers)",
                                self.world.tick,
                                talk.message.tag,
                                talk.answers.len()
                            );
                        }
                        if talk.answers.is_empty() {
                            continue;
                        }
                        let a = &talk.answers[pick % talk.answers.len()];
                        self.api.dialog_event(npc, DialogEvent::Answer(a.id));
                    }
                }
            }
        }
        self.api.dialog_event(npc, DialogEvent::End);
        self.step();
    }

    /// The npc ids of the live figures that offer a dialog.
    fn dialog_npcs(&self) -> BTreeSet<u32> {
        self.world
            .figures()
            .filter(|(_, f)| {
                !f.is_free() && f.npc_id != 0 && f.flags & figure_flags::HAS_DIALOG != 0
            })
            .map(|(_, f)| f.npc_id)
            .collect()
    }

    fn report(&self, name: &str) -> String {
        let mut lines = vec![format!(
            "== {name}: tick {}, {} transitions fired, {} talks",
            self.world.tick,
            self.api.fired().len(),
            self.talks
        )];
        let quests: Vec<String> = self
            .api
            .quest_rows()
            .iter()
            .map(|r| format!("{}={}", r.quest, r.state))
            .collect();
        lines.push(format!("quests: {}", quests.join(" ")));
        lines.push("bucket\tname\tcount\tfirst tick".to_string());
        for g in self.api.coverage().gaps() {
            lines.push(format!(
                "{}\t{}\t{}\t{}",
                g.bucket, g.name, g.count, g.first_tick
            ));
        }
        lines.join("\n")
    }
}

fn idle() -> Option<String> {
    let mut run = Run::start()?;
    run.run_to(6000);
    Some(run.report("idle"))
}

fn talk() -> Option<String> {
    let mut run = Run::start()?;
    run.run_to(AFTER_CUTSCENE);
    let mut talked = BTreeSet::new();
    for pick in 0..3 {
        for npc in run.dialog_npcs() {
            run.talk(npc, pick);
            talked.insert(npc);
        }
    }
    // New dialogs the first round opened.
    for npc in run
        .dialog_npcs()
        .difference(&talked.clone())
        .copied()
        .collect::<Vec<_>>()
    {
        for pick in 0..2 {
            run.talk(npc, pick);
        }
    }
    let end = run.world.tick + 600;
    run.run_to(end);
    Some(run.report("talk"))
}

/// The places the scripts wait for the avatar at: the centres of the avatar range conditions
/// (`FigureInRange` with npc 0, `PlayerUnitInRange`), in model order, without repeats.
fn avatar_places(api: &ScriptApi) -> Vec<Cell> {
    let model = api.model();
    let mut out = Vec::new();
    for n in &model.nodes {
        let num = |i: usize| n.arg(i).num().unwrap_or(-1.0);
        let at = match n.class.as_str() {
            "CGdsFigureInRangeCircle" if num(0) == 0.0 => (num(1), num(2)),
            "CGdsPlayerFigureInRangeCircle" => (num(0), num(1)),
            _ => continue,
        };
        if at.0 < 0.0 || at.1 < 0.0 {
            continue;
        }
        let cell = Cell::new(at.0 as u16, at.1 as u16);
        if !out.contains(&cell) {
            out.push(cell);
        }
    }
    out
}

/// A player who goes everywhere the scripts wait for them and talks to everyone who has
/// something to say, for a few rounds.
fn explore() -> Option<String> {
    let mut run = Run::start()?;
    run.run_to(AFTER_CUTSCENE);
    let places = avatar_places(&run.api);
    for round in 0..4 {
        for &place in &places {
            run.place_avatar_near(place);
            for _ in 0..25 {
                run.heal_avatar();
                run.step();
            }
            for npc in run.dialog_npcs() {
                run.talk(npc, round);
            }
        }
    }
    let mut out = run.report("explore");
    out.push_str(&format!(
        "
places visited: {}",
        places.len()
    ));
    Some(out)
}

fn camp() -> Option<String> {
    let mut run = Run::start()?;
    run.run_to(AFTER_CUTSCENE);
    // The goblins of `RtsSpawnNT` clan 27 around (194, 164).
    let camp = Cell::new(194, 164);
    run.place_avatar_near(camp);
    let goblins: Vec<u16> = run
        .world
        .figures()
        .filter(|(_, f)| !f.is_free() && f.clan == 27 && !f.has_flag(figure_flags::DEAD))
        .map(|(i, _)| i)
        .collect();
    for g in &goblins {
        run.world.deal_damage(run.avatar, *g, 10_000);
        run.heal_avatar();
        run.step();
    }
    run.world.claimed_monuments.push(ClaimedMonument {
        cell: Cell::new(194, 293),
        player: 1,
    });
    let end = run.world.tick + 3000;
    while run.world.tick < end {
        run.heal_avatar();
        run.step();
    }
    let mut out = run.report("camp");
    out.push_str(&format!("\ngoblins struck down: {}", goblins.len()));
    Some(out)
}

fn in_thread(f: fn() -> Option<String>) -> Option<String> {
    std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap()
}

/// The classes the idle run reached before SCRIPT-01-T4; none of them may be left.
const IDLE_GAPS_BEFORE: [&str; 7] = [
    "CGdsFigureHasHealth",
    "CGdsFigureInRangeNpc",
    "CGdsPlayerFigureInRangeCircle",
    "CGdsMonumentOccupied",
    "CGdsFigureChangeRace",
    "CGdsFigureFollow",
    "CGdsFigureSetVIP",
];

#[test]
fn greyfell_idle_run_reaches_no_unimplemented_condition_or_action() {
    let Some(report) = in_thread(idle) else {
        eprintln!("skipped: install, corpus map or trace T-001 not found");
        return;
    };
    println!("{report}");
    for name in IDLE_GAPS_BEFORE {
        assert!(
            !report.lines().any(|l| l.split('\t').nth(1) == Some(name)),
            "{name} still unimplemented:\n{report}"
        );
    }
}

#[test]
fn greyfell_talk_run_lists_its_gaps() {
    let Some(report) = in_thread(talk) else {
        eprintln!("skipped: install, corpus map or trace T-001 not found");
        return;
    };
    println!("{report}");
    assert!(report.contains("talks"));
}

#[test]
fn greyfell_explore_run_lists_its_gaps() {
    let Some(report) = in_thread(explore) else {
        eprintln!("skipped: install, corpus map or trace T-001 not found");
        return;
    };
    println!("{report}");
    assert!(!report.contains("places visited: 0"), "{report}");
}

#[test]
fn greyfell_camp_run_lists_its_gaps() {
    let Some(report) = in_thread(camp) else {
        eprintln!("skipped: install, corpus map or trace T-001 not found");
        return;
    };
    println!("{report}");
    assert!(!report.contains("goblins struck down: 0"), "{report}");
}

/// The opening cutscene and the minutes after it with the battle AI on: every scripted or
/// spawned figure that dies (a vanish clears the npc id, so it is not counted), and who was
/// fighting it.
fn opening_deaths() -> Option<String> {
    let mut run = Run::start_fresh()?;
    let mut lines = Vec::new();
    let mut seen: BTreeSet<u16> = BTreeSet::new();
    while run.world.tick < AFTER_CUTSCENE + 600 {
        run.step();
        for (slot, f) in run.world.figures() {
            if f.is_free() || !f.has_flag(figure_flags::DEAD) || seen.contains(&slot) {
                continue;
            }
            seen.insert(slot);
            if f.npc_id == 0 {
                continue;
            }
            let attackers: Vec<String> = run
                .world
                .figures()
                .filter(|(_, a)| {
                    !a.is_free() && a.job.target.kind == 1 && a.job.target.index == slot
                })
                .map(|(i, a)| {
                    format!(
                        "{i} (npc {} unit {} race {} job {})",
                        a.npc_id, a.unit_id, a.race, a.job.id.0
                    )
                })
                .collect();
            lines.push(format!(
                "t{} slot {slot} npc {} unit {} race {} at {:?}: attackers {attackers:?}",
                run.world.tick,
                f.npc_id,
                f.unit_id,
                f.race,
                (f.cell.x, f.cell.y)
            ));
        }
    }
    Some(lines.join("\n"))
}

/// After the opening the messenger (npc 2916) follows the avatar (`Follow{Target = 0}` once
/// `FollowSummoner` is set): the avatar walks off and the messenger catches up. Returns the
/// messenger's master and its distance to the avatar after the walk.
fn messenger_follows() -> Option<(u16, u16, u32)> {
    let mut run = Run::start_fresh()?;
    run.run_to(AFTER_CUTSCENE + 300);
    let messenger = run.world.find_npc(2916)?;
    let master = run.world.figure(messenger)?.master;
    let from = run.world.figure(run.avatar)?.cell;
    let to = Cell::new(from.x + 12, from.y);
    run.world.order_walk(run.avatar, to, false);
    for _ in 0..300 {
        run.heal_avatar();
        run.step();
    }
    let (a, m) = (
        run.world.figure(run.avatar)?.cell,
        run.world.figure(messenger)?.cell,
    );
    Some((master, run.avatar, sf_game::path::heuristic(a, m)))
}

#[test]
fn greyfell_messenger_follows_the_avatar_after_the_opening() {
    let Some((master, avatar, distance)) =
        in_thread(|| messenger_follows().map(|(m, a, d)| format!("{m} {a} {d}"))).map(|s| {
            let v: Vec<u32> = s.split(' ').map(|x| x.parse().unwrap()).collect();
            (v[0] as u16, v[1] as u16, v[2])
        })
    else {
        eprintln!("skipped: install, corpus map or trace T-001 not found");
        return;
    };
    println!("messenger master {master}, avatar {avatar}, distance {distance}");
    assert_eq!(master, avatar);
    assert!(distance <= 8, "the messenger stayed behind: {distance}");
}

#[test]
fn greyfell_opening_kills_no_scripted_figure() {
    let Some(report) = in_thread(opening_deaths) else {
        eprintln!("skipped: install, corpus map or trace T-001 not found");
        return;
    };
    println!("deaths of scripted figures:\n{report}");
    assert!(report.is_empty(), "scripted figures died:\n{report}");
}
