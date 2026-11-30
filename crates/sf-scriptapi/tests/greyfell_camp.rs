// SPDX-License-Identifier: GPL-3.0-or-later
//! QUEST-003: Greyfell's goblin camp. Quests 428 / 435 / 436 ("the battle against the mountain
//! goblins", "set up a camp", "destroy the goblins' camp") are solved by razing the camp's
//! buildings: the RTS spawn system's event waits on `Negated(BuildingInRange{X = 192, Y = 166,
//! Range = 3, Owner = OwnerNpc})` and sets `gfGobblinCamp` (`ClanRtsSpawnP63.lua:36`,
//! `GdsRtsSpawnSystem.lua:180`); `P63/n0.lua:81` then begins 437 and solves 435/436/429/428.
//!
//! The test plays it: the avatar's blows bring the camp's buildings down through the world's own
//! fall and teardown (no table row is removed by hand), and the quests are read afterwards.
//! Staged: quests 428/429 active (what the casket quest 427 begins) and the monument claim at
//! (193,292) - the player's own earlier work. Skips when the install or the corpus is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use sf_game::figure::figure_flags;
use sf_game::footprint::FootprintCatalog;
use sf_game::rts::RtsCatalog;
use sf_game::{Cell, ClaimedMonument, GridPlanner, World};
use sf_scriptapi::ScriptApi;

const ACTIVE: u8 = 3;
const SOLVED: u8 = 4;

struct Run {
    world: World,
    api: ScriptApi,
    avatar: u16,
}

impl Run {
    fn start() -> Option<Run> {
        let install = common::install_root()?;
        let doc = sf_map::MapDocument::load(&common::corpus_map("map/campaign/000_Greyfell.map")?)
            .ok()?;
        let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
        let grid = common::greyfell_grid(&install)?;
        let units = common::unit_catalog(&install)?;
        let mut world = World::new(grid, common::job_table(&install));
        world.set_battle_rules(common::battle_rules(&install)?);
        world.buildings = sf_game::buildings::Buildings::from_map(&doc);
        world.populate_from_map(&doc, &units);
        world.init_rts(
            &doc,
            Some(Arc::new(RtsCatalog::from_database(&db))),
            Some(Arc::new(FootprintCatalog::from_database(&db))),
        );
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
        self.api.pump(&mut self.world);
        self.api.take_cutscene_events();
        self.api.take_dialog();
    }

    fn run(&mut self, ticks: u64) {
        let end = self.world.tick + ticks;
        while self.world.tick < end {
            self.step();
        }
    }

    fn quest(&self, id: u32) -> u8 {
        self.api
            .quest_rows()
            .iter()
            .find(|q| q.quest == id)
            .map_or(0, |q| q.state as u8)
    }

    /// The map buildings of the camp: the table rows `BuildingInRange` reads.
    fn camp(&self) -> Vec<u16> {
        self.world
            .buildings
            .iter()
            .filter(|(_, b)| {
                b.owner == 0
                    && sf_game::buildings::engine_distance(b.cell, Cell::new(192, 166)) <= 3
            })
            .map(|(i, _)| i)
            .collect()
    }
}

fn camp_razed() -> Option<()> {
    let mut run = Run::start()?;
    // The opening cutscene is over.
    run.run(1500);
    // Staged: the casket quest's end (428/429 begun) and the camp's monument claim.
    run.api
        .eval(
            r#"m = GdsMain:CreateStateMachine("_NPC_1", 1, 1, 0, 0)
        a = m:CreateState("a"); b = m:CreateState("b"); t = a:CreateTransition("t", b)
        t:AddAction(QuestBegin{QuestId = 428})
        t:AddAction(QuestBegin{QuestId = 429})"#,
        )
        .unwrap();
    run.world.claimed_monuments.push(ClaimedMonument {
        cell: Cell::new(194, 293),
        player: 1,
    });
    run.run(300);
    // `P63/n0.lua:66`: the claim begins 435 and 436 and solves 429.
    assert_eq!(run.quest(435), ACTIVE, "the claim began 435");
    assert_eq!(run.quest(436), ACTIVE, "the claim began 436");
    assert_eq!(run.quest(429), SOLVED, "the claim solved 429");
    assert_eq!(run.quest(428), ACTIVE, "the goblin fight is still open");
    assert_eq!(run.api.global_flag("gfGobblinCamp").unwrap_or(0), 0);

    let camp = run.camp();
    eprintln!("camp buildings: {camp:?}");
    assert!(!camp.is_empty(), "the goblin camp stands at (192,166)");

    // The avatar clears the goblins of the camp and brings the buildings down by its blows.
    let goblins: Vec<u16> = run
        .world
        .figures()
        .filter(|(_, f)| !f.is_free() && f.clan == 27 && !f.has_flag(figure_flags::DEAD))
        .map(|(i, _)| i)
        .collect();
    for g in goblins {
        run.world.deal_damage(run.avatar, g, 30_000);
    }
    for b in &camp {
        // A camp hut's own life is long; one blow of the avatar finishes it.
        if let Some(rec) = run.world.rts.records.get_mut(b) {
            rec.health = rec.health.min(1);
        }
    }
    for b in &camp {
        if let Some(near) = run.world.spawn_cell(run.world.buildings.get(*b)?.cell, &[]) {
            if let Some(f) = run.world.figure_mut(run.avatar) {
                f.cell = near;
                f.destination = near;
            }
        }
        assert!(
            run.world.order_attack_building(run.avatar, *b),
            "the avatar may attack building {b}"
        );
        let mut waited = 0;
        while run.world.buildings.get(*b).is_some() && waited < 1500 {
            run.run(10);
            waited += 10;
        }
        eprintln!(
            "building {b} gone after {waited} ticks: {}",
            run.world.buildings.get(*b).is_none()
        );
    }
    assert!(run.camp().is_empty(), "the camp's buildings are razed");
    // The spawn system's event polls every 15 ticks; the quest event follows.
    run.run(600);
    assert_eq!(
        run.api.global_flag("gfGobblinCamp"),
        Some(1),
        "the camp-destroyed event set gfGobblinCamp"
    );
    for q in [428, 435, 436] {
        assert_eq!(run.quest(q), SOLVED, "quest {q} solved by the razed camp");
    }
    assert_eq!(run.quest(437), ACTIVE, "quest 437 begun");
    Some(())
}

#[test]
fn razing_the_goblin_camp_solves_428_435_436() {
    let done = std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(camp_razed)
        .unwrap()
        .join()
        .unwrap();
    if done.is_none() {
        eprintln!("skipped: install or corpus map not found");
    }
}
