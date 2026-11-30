// SPDX-License-Identifier: GPL-3.0-or-later
//! Greyfell after the messenger's death, played on for ten minutes of game time: the casket
//! (item 3197) is taken before `Randolf 1`, after it, or only after `RandolfII` has sent the
//! avatar back to the corpse. Whatever the order, the game goes on: every cutscene that begins
//! ends (the input lock and the letterbox are released), the platform script is back in `_IDLE`,
//! the avatar is free, and Randolf (npc 3112) walks home to (199, 290) by his `OnIdleGoHome`
//! (`script/p63/n3112.lua`: `RandolfGeht` and `PlayerHasItem{3197}`, then `FigureJob{JobIdle}`
//! on every step). [trace T-001] Randolf walks from (133, 247) to (199, 290) after `Randolf 1`.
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
use sf_game::{Cell, GridPlanner, World};
use sf_scriptapi::cutscene::CutsceneEvent;
use sf_scriptapi::ScriptApi;

const MESSENGER: u32 = 2916;
const DARK_ROHEN: u32 = 2994;
const RANDOLF: u32 = 3112;
const CASKET: u16 = 3197;
/// Randolf's home (`OnIdleGoHome{X = 199, Y = 290}`).
const HOME: Cell = Cell { x: 199, y: 290 };
/// Ten minutes of game time after the messenger is struck down.
const PLAY_ON: u64 = 6000;

struct Run {
    world: World,
    api: ScriptApi,
    avatar: u16,
    begins: Vec<u64>,
    ends: Vec<u64>,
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
        Some(Run {
            world,
            api,
            avatar,
            begins: Vec::new(),
            ends: Vec::new(),
        })
    }

    fn step(&mut self) {
        // The fights are not what is tested: the avatar does not die.
        if let Some(f) = self.world.figure_mut(self.avatar) {
            f.stats.life.used = 0;
            f.flags &= !figure_flags::DEAD;
        }
        self.world.step(&mut GridPlanner);
        self.api.pump(&mut self.world);
        for event in self.api.take_cutscene_events() {
            match event {
                CutsceneEvent::Begin { tick } => self.begins.push(tick),
                CutsceneEvent::End { tick } => self.ends.push(tick),
                _ => {}
            }
        }
        self.api.take_dialog();
    }

    fn place_avatar_near(&mut self, cell: Cell) {
        let near = self.world.spawn_cell(cell, &[cell]);
        if let (Some(to), Some(f)) = (near, self.world.figure_mut(self.avatar)) {
            f.cell = to;
            f.destination = to;
        }
    }

    /// Whether a cutscene's last transition (back to `_IDLE`) has fired.
    fn over(&self, name: &str) -> bool {
        let part = format!("CutSceneState_{name}_#");
        self.api
            .fired()
            .iter()
            .any(|f| f.transition.contains(&part) && f.to == "_IDLE")
    }

    fn began(&self, name: &str) -> usize {
        let to = format!("SSS: CutSceneState_{name}_Begin");
        self.api.fired().iter().filter(|f| f.to == to).count()
    }

    fn state_of(&self, npc: u32) -> String {
        let model = self.api.model();
        model
            .machines
            .iter()
            .find(|m| m.npc_id == npc)
            .and_then(|m| m.current)
            .map(|s| model.state_name(s).to_string())
            .unwrap_or_default()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Loot {
    /// As soon as the corpse holds loot (before `Randolf 1` begins).
    Early,
    /// After `Randolf 1` is over.
    AfterRandolfI,
    /// Left on the corpse until `RandolfII` has played once.
    AfterRandolfII,
}

struct Outcome {
    report: String,
    run: Run,
    looted_at: u64,
    randolf_ii_before_loot: usize,
    randolf_ii_after_loot: usize,
    home_at: Option<u64>,
}

fn play(loot: Loot) -> Option<Outcome> {
    let mut run = Run::start()?;
    let mut lines = Vec::new();
    for _ in 0..1400 {
        run.step();
    }
    // Into Rohen's cutscene; at its end the messenger turns on the avatar.
    let rohen = run.world.find_npc(DARK_ROHEN)?;
    let at = run.world.figure(rohen)?.cell;
    run.place_avatar_near(at);
    for _ in 0..1200 {
        run.step();
        if run.over("DarkRohen") {
            break;
        }
    }
    for _ in 0..20 {
        run.step();
    }
    let messenger = run.world.find_npc(MESSENGER)?;
    let cell = run.world.figure(messenger)?.cell;
    run.place_avatar_near(cell);
    run.world.deal_damage(run.avatar, messenger, 10_000);
    let end = run.world.tick + PLAY_ON;
    let mut looted_at = None;
    let mut randolf_ii_before_loot = 0;
    let mut home_at = None;
    while run.world.tick < end {
        run.step();
        let corpse_loot = run
            .world
            .figure(messenger)
            .is_some_and(|f| f.has_flag(figure_flags::HAS_LOOT));
        let take = corpse_loot
            && !run.api.cutscene().active()
            && match loot {
                Loot::Early => true,
                Loot::AfterRandolfI => run.over("Randolf 1"),
                Loot::AfterRandolfII => run.over("RandolfII"),
            };
        if take && looted_at.is_none() {
            let cell = run.world.figure(messenger)?.cell;
            run.place_avatar_near(cell);
            let got = run.world.take_loot(run.avatar, messenger);
            lines.push(format!("t{} took {got:?}", run.world.tick));
            looted_at = Some(run.world.tick);
            randolf_ii_before_loot = run.began("RandolfII");
        }
        // Until the loot is taken the player stands where Randolf waits: near (134, 246) for
        // `Randolf 1`, then near (162, 256) for `RandolfII`. Afterwards the avatar stays put.
        if looted_at.is_none() && run.world.tick % 50 == 0 && !run.api.cutscene().active() {
            let to = if run.over("Randolf 1") {
                Cell::new(160, 256)
            } else {
                Cell::new(134, 246)
            };
            if run
                .world
                .figure(run.avatar)
                .is_some_and(|f| sf_game::path::heuristic(f.cell, to) > 6)
            {
                run.place_avatar_near(to);
            }
        }
        let randolf = run
            .world
            .find_npc(RANDOLF)
            .and_then(|i| run.world.figure(i));
        if home_at.is_none() && randolf.is_some_and(|f| f.cell == HOME) {
            home_at = Some(run.world.tick);
        }
        if run.world.tick % 500 == 0 {
            lines.push(format!(
                "t{} cutscene {:?} platform {:?} randolf {:?} {:?}",
                run.world.tick,
                run.api.cutscene().since,
                run.state_of(0),
                randolf.map(|f| (f.cell, f.job.id.0)),
                run.state_of(RANDOLF),
            ));
        }
    }
    let looted_at = looted_at?;
    let randolf_ii_after_loot = run.began("RandolfII") - randolf_ii_before_loot;
    lines.push(format!(
        "looted t{looted_at}; home t{home_at:?}; cutscenes begin {:?} end {:?}; RandolfII {} + {}",
        run.begins, run.ends, randolf_ii_before_loot, randolf_ii_after_loot
    ));
    for (file, message) in run.api.errors() {
        lines.push(format!("script error {file}: {message}"));
    }
    let casket = run
        .world
        .loot
        .inventory(run.world.figure(run.avatar).map_or(1, |f| f.owner))
        .map_or(0, |b| b.count(CASKET));
    lines.push(format!("casket count {casket}"));
    Some(Outcome {
        report: lines.join("\n"),
        run,
        looted_at,
        randolf_ii_before_loot,
        randolf_ii_after_loot,
        home_at,
    })
}

/// Play `loot` on a thread with room for the script loader and check the outcome there;
/// `false` when the install or the corpus map is absent.
fn in_thread(loot: Loot, check: fn(&Outcome)) -> bool {
    std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(move || {
            let Some(o) = play(loot) else {
                return false;
            };
            println!("{}", o.report);
            check(&o);
            true
        })
        .unwrap()
        .join()
        .unwrap()
}

/// What holds whatever the order: the game is not stuck and Randolf went home.
fn assert_goes_on(o: &Outcome) {
    let r = &o.run;
    let report = &o.report;
    // Every cutscene that began ended: the input lock and the letterbox are released.
    assert_eq!(r.begins.len(), r.ends.len(), "{report}");
    assert!(!r.api.cutscene().active(), "{report}");
    assert_eq!(r.state_of(0), "_IDLE", "platform script stuck\n{report}");
    // The avatar is free: not frozen, not left out of fights.
    let avatar = r.world.figure(r.avatar).unwrap();
    assert!(
        !avatar.has_flag(figure_flags::FREEZED | figure_flags::VIP),
        "avatar flags {:#x}\n{report}",
        avatar.flags
    );
    // The scripts still run after the loot: Randolf's home transitions fire.
    assert!(
        r.api
            .fired()
            .iter()
            .any(|f| f.npc == RANDOLF && f.tick > o.looted_at && f.to == "OnIdleGoHomeState#1"),
        "{report}"
    );
    // Randolf walked home and stays there.
    let home_at = o.home_at.expect("Randolf reaches (199, 290)");
    assert!(home_at > o.looted_at, "{report}");
    let randolf = r.world.find_npc(RANDOLF).and_then(|i| r.world.figure(i));
    assert_eq!(randolf.map(|f| f.cell), Some(HOME), "{report}");
    assert_eq!(r.state_of(RANDOLF), "_IDLE", "{report}");
    assert!(r.api.errors().is_empty(), "{report}");
    // The hint (`PlayOnlyOnce = FALSE`) can start once more right after the loot: its casket
    // condition is a bus poller (one answer per 61 ticks), and a begin that was already due
    // meets the answer from before the loot. After the next answer it must stay away.
    assert!(o.randolf_ii_after_loot <= 1, "{report}");
    let late = r
        .api
        .fired()
        .iter()
        .filter(|f| f.to == "SSS: CutSceneState_RandolfII_Begin" && f.tick > o.looted_at + 70)
        .count();
    assert_eq!(late, 0, "RandolfII played again after the poll: {report}");
}

#[test]
fn randolf_walks_home_when_the_casket_is_taken_early() {
    let ran = in_thread(Loot::Early, |o| {
        assert_eq!(o.run.began("Randolf 1"), 1, "{}", o.report);
        assert_eq!(o.randolf_ii_before_loot, 0, "{}", o.report);
        assert_goes_on(o);
    });
    if !ran {
        eprintln!("skipped: install or corpus map not found");
    }
}

#[test]
fn randolf_walks_home_when_the_casket_is_taken_after_randolf_i() {
    let ran = in_thread(Loot::AfterRandolfI, |o| {
        assert_eq!(o.run.began("Randolf 1"), 1, "{}", o.report);
        assert_goes_on(o);
    });
    if !ran {
        eprintln!("skipped: install or corpus map not found");
    }
}

#[test]
fn randolf_walks_home_when_the_casket_is_taken_after_randolf_ii() {
    let ran = in_thread(Loot::AfterRandolfII, |o| {
        assert!(o.randolf_ii_before_loot >= 1, "{}", o.report);
        assert_goes_on(o);
    });
    if !ran {
        eprintln!("skipped: install or corpus map not found");
    }
}
