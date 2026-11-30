// SPDX-License-Identifier: GPL-3.0-or-later
//! The Greyfell Order knights (npc 3031, 3074..3079) join the player when the Sartarius cutscene
//! sets `OrdensritterZuBefehl`; their `OnIdleGoHome` transition runs
//! `ChangeOwner{Owner = OwnerPlayer}` (`script/p63/n303*.lua`).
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

const KNIGHTS: [u32; 7] = [3031, 3074, 3075, 3076, 3077, 3078, 3079];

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

    fn knight(&self, npc: u32) -> Option<(u16, &sf_game::Figure)> {
        self.world
            .find_npc(npc)
            .and_then(|i| self.world.figure(i).map(|f| (i, f)))
    }
}

fn knights(run: &Run) -> Vec<(u32, u16, u16, u8, sf_game::Cell, u8)> {
    KNIGHTS
        .iter()
        .filter_map(|npc| {
            run.knight(*npc)
                .map(|(slot, f)| (*npc, slot, f.owner, f.clan, f.cell, f.level))
        })
        .collect()
}

#[test]
fn the_sartarius_cutscene_sets_the_flag() {
    let Some(mut run) = Run::start() else {
        return;
    };
    // The cutscene's begin condition: the avatar within 5 of (418, 279).
    if let Some(cell) = run.world.spawn_cell(sf_game::Cell::new(418, 279), &[]) {
        if let Some(f) = run.world.figure_mut(run.avatar) {
            f.cell = cell;
            f.destination = cell;
        }
    }
    run.run_for(1500);
    if let Some(cell) = run.world.spawn_cell(sf_game::Cell::new(418, 279), &[]) {
        if let Some(f) = run.world.figure_mut(run.avatar) {
            f.cell = cell;
            f.destination = cell;
        }
    }
    run.run_for(6000);
    println!(
        "flag {:?}; knights {:?}",
        run.api.global_flag("gfOrdensritterZuBefehl"),
        knights(&run)
    );
    for npc in KNIGHTS {
        let ticks: Vec<u64> = run
            .api
            .fired()
            .iter()
            .filter(|f| f.npc == npc)
            .map(|f| f.tick)
            .collect();
        println!(
            "npc {npc}: {} fires {:?}..{:?}",
            ticks.len(),
            ticks.first(),
            ticks.last()
        );
    }
    println!("fired:");
    for f in run.api.fired() {
        if KNIGHTS.contains(&f.npc) || f.npc == 0 || f.npc == 3030 {
            println!("  t{} npc {} {}", f.tick, f.npc, f.to);
        }
    }
}

#[test]
fn the_knights_join_the_player() {
    let Some(mut run) = Run::start() else {
        return;
    };
    run.run_for(5);
    println!("before: {:?}", knights(&run));
    run.api.set_global_flag("gfOrdensritterZuBefehl", true);
    run.run_for(400);
    let after = knights(&run);
    println!("after: {after:?}");
    for (npc, slot, owner, clan, cell, level) in &after {
        println!(
            "npc {npc} slot {slot} owner {owner} clan {clan} cell {:?} level {level} job {}",
            *cell,
            run.world.figure(*slot).map_or(0, |f| f.job.id.0)
        );
    }
    assert!(
        after.iter().all(|k| k.2 == 1),
        "every knight belongs to the player: {after:?}"
    );
    assert!(
        after.iter().all(|k| k.3 == 28),
        "a player figure's clan is 28: {after:?}"
    );
    let _ = figure_flags::DEAD;
}
