// SPDX-License-Identifier: GPL-3.0-or-later
//! The messenger's casket (item 3197) on Greyfell: after Rohen's cutscene the messenger (npc
//! 2916) turns on the avatar and dies; his corpse holds the casket. `Randolf 1` plays once the
//! messenger is dead, and `RandolfII` ("Wolltet Ihr nicht den Verraeter durchsuchen?") only while
//! the player does not have the casket (`Negated(PlayerHasItem{ItemId = 3197})`,
//! `script/p63/n3112_CutsceneRandolfII.lua`).
//!
//! Runs a new game as the app builds it, plays the opening, walks into Rohen's cutscene, strikes
//! the messenger down and takes his loot before or after Randolf's first cutscene (or never), and
//! reports which cutscenes began. Skips when the install or the corpus map is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use sf_game::figure::figure_flags;
use sf_game::{Cell, GridPlanner, World};
use sf_scriptapi::ScriptApi;

const MESSENGER: u32 = 2916;
const DARK_ROHEN: u32 = 2994;
const CASKET: u16 = 3197;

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
        if let Some(f) = self.world.figure_mut(self.avatar) {
            f.stats.life.used = 0;
            f.flags &= !figure_flags::DEAD;
        }
        self.world.step(&mut GridPlanner);
        // The fights are not what is tested: an avatar struck down this tick gets up again.
        if self
            .world
            .figure(self.avatar)
            .is_some_and(|f| f.has_flag(figure_flags::DEAD))
        {
            if let Some(f) = self.world.figure_mut(self.avatar) {
                f.stats.life.used = 0;
                f.flags &= !figure_flags::DEAD;
            }
            self.world.start_idle(self.avatar);
        }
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

    fn place_avatar_near(&mut self, cell: Cell) {
        let near = self.world.spawn_cell(cell, &[cell]);
        if let (Some(to), Some(f)) = (near, self.world.figure_mut(self.avatar)) {
            f.cell = to;
            f.destination = to;
        }
    }

    /// The cutscene begin transitions that fired, in order (`CutSceneState_<name>_Begin`).
    fn cutscenes(&self) -> Vec<(u64, String)> {
        self.api
            .fired()
            .iter()
            .filter_map(|f| {
                let name =
                    f.to.strip_prefix("SSS: CutSceneState_")?
                        .strip_suffix("_Begin")?;
                Some((f.tick, name.to_string()))
            })
            .collect()
    }

    fn has_casket(&self) -> u32 {
        self.world
            .loot
            .inventory(self.world.figure(self.avatar).map_or(1, |f| f.owner))
            .map_or(0, |b| b.count(CASKET))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Loot {
    /// As soon as the corpse holds loot (before `Randolf 1` can begin).
    Early,
    /// After `Randolf 1` is over, before `RandolfII` could begin.
    AfterRandolfI,
    Never,
}

/// Play to the messenger's death and on; returns the report and the cutscenes that began.
fn play(loot: Loot) -> Option<(String, Vec<String>)> {
    let mut run = Run::start()?;
    let mut lines = Vec::new();
    run.run_for(1400);
    // Into Rohen's cutscene: the avatar within 20 of the dark Rohen.
    let rohen = run.world.find_npc(DARK_ROHEN)?;
    let at = run.world.figure(rohen)?.cell;
    run.place_avatar_near(at);
    // Rohen's cutscene runs about 650 ticks; at its end the messenger turns on the avatar.
    for _ in 0..1200 {
        run.step();
        if run
            .api
            .fired()
            .iter()
            .any(|f| f.to == "_IDLE" && f.transition.contains("CutSceneState_DarkRohen_#"))
        {
            break;
        }
    }
    run.run_for(20);
    lines.push(format!("after rohen: cutscenes {:?}", run.cutscenes()));
    let messenger = run.world.find_npc(MESSENGER)?;
    lines.push(format!(
        "messenger slot {messenger} unit {} cell {:?} flags {:#x}",
        run.world.figure(messenger)?.unit_id,
        run.world.figure(messenger)?.cell,
        run.world.figure(messenger)?.flags
    ));
    // Strike him down where he stands.
    let cell = run.world.figure(messenger)?.cell;
    run.place_avatar_near(cell);
    run.world.deal_damage(run.avatar, messenger, 10_000);
    let mut looted = false;
    let mut lost = false;
    for _ in 0..1500 {
        run.step();
        if looted && run.has_casket() == 0 && !lost {
            lost = true;
            lines.push(format!("t{} the casket left the backpack", run.world.tick));
            let a = run.world.figure(run.avatar).unwrap();
            lines.push(format!(
                "  avatar slot {} owner {} flags {:#x} job {} unit {} npc {}; world avatar {:?}",
                run.avatar,
                a.owner,
                a.flags,
                a.job.id.0,
                a.unit_id,
                a.npc_id,
                run.world.avatar()
            ));
            for e in run.api.effects().iter().filter(|e| e.slot == run.avatar) {
                lines.push(format!("  effect {e:?}"));
            }
            for f in run
                .api
                .fired()
                .iter()
                .filter(|f| f.tick + 3 >= run.world.tick)
            {
                lines.push(format!(
                    "  fired t{} npc {} {}",
                    f.tick, f.npc, f.transition
                ));
            }
        }
        let corpse_loot = run
            .world
            .figure(messenger)
            .is_some_and(|f| f.has_flag(figure_flags::HAS_LOOT));
        let randolf_i_over = run
            .api
            .fired()
            .iter()
            .any(|f| f.transition.contains("CutSceneState_Randolf 1_#") && f.to == "_IDLE");
        let take = match loot {
            Loot::Early => corpse_loot,
            Loot::AfterRandolfI => corpse_loot && randolf_i_over,
            Loot::Never => false,
        };
        if take && !looted {
            lines.push(format!(
                "t{} corpse items {:?}",
                run.world.tick,
                run.world.loot.corpse_items(messenger)
            ));
            let got = run.world.take_loot(run.avatar, messenger);
            lines.push(format!("t{} took {got:?}", run.world.tick));
            looted = true;
        }
        if run.world.tick % 50 == 0 {
            // Randolf waits for the avatar near (134, 246) and later (162, 256).
            let to = if randolf_i_over {
                Cell::new(160, 256)
            } else {
                Cell::new(134, 246)
            };
            if run
                .world
                .figure(run.avatar)
                .is_some_and(|f| sf_game::path::heuristic(f.cell, to) > 6)
                && !run.api.cutscene().active()
            {
                run.place_avatar_near(to);
            }
        }
    }
    lines.push(format!("casket count {}", run.has_casket()));
    if std::env::var_os("SFSA_VERBOSE").is_some() {
        for f in run.api.fired() {
            lines.push(format!(
                "fired t{} npc {} {} -> {}",
                f.tick, f.npc, f.transition, f.to
            ));
        }
    }
    let cutscenes = run.cutscenes();
    lines.push(format!("cutscenes {cutscenes:?}"));
    for g in run.api.coverage().gaps() {
        lines.push(format!(
            "gap {} {} x{} t{}",
            g.bucket, g.name, g.count, g.first_tick
        ));
    }
    Some((
        lines.join("\n"),
        cutscenes.into_iter().map(|(_, n)| n).collect(),
    ))
}

fn in_thread(loot: Loot) -> Option<(String, Vec<String>)> {
    std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(move || play(loot))
        .unwrap()
        .join()
        .unwrap()
}

#[test]
fn messenger_loot_taken_early_skips_randolf_ii() {
    let Some((report, cutscenes)) = in_thread(Loot::Early) else {
        eprintln!("skipped: install or corpus map not found");
        return;
    };
    println!("{report}");
    assert!(cutscenes.iter().any(|c| c == "Randolf 1"), "{report}");
    assert!(!cutscenes.iter().any(|c| c == "RandolfII"), "{report}");
}

#[test]
fn messenger_loot_taken_after_randolf_i_skips_randolf_ii() {
    let Some((report, cutscenes)) = in_thread(Loot::AfterRandolfI) else {
        eprintln!("skipped: install or corpus map not found");
        return;
    };
    println!("{report}");
    assert!(!cutscenes.iter().any(|c| c == "RandolfII"), "{report}");
}

#[test]
fn messenger_loot_left_plays_randolf_ii() {
    let Some((report, cutscenes)) = in_thread(Loot::Never) else {
        eprintln!("skipped: install or corpus map not found");
        return;
    };
    println!("{report}");
    assert!(cutscenes.iter().any(|c| c == "RandolfII"), "{report}");
}
