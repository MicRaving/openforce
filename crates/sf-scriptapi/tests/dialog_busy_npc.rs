// SPDX-License-Identifier: GPL-3.0-or-later
//! L4 (pt-lia): a right click on an escort trooper while he fights opened a dialog window that no
//! script step ever filled and nothing closed. Played through the real Liannon scripts: the
//! trooper at the portal keep is made to fight, the avatar is ordered to talk to him.
//!
//! Skips when the install or the corpus is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use sf_game::figure::figure_flags;
use sf_game::{Cell, GridPlanner, World};
use sf_scriptapi::dialog::{DialogEvent, DialogOut};
use sf_scriptapi::ScriptApi;

const ACTIVE: u8 = 3;
const SOLVED: u8 = 4;
const CELEN: u32 = 1392;
const TROOPERS: [u32; 5] = [1406, 1608, 1609, 1610, 1611];
const GOBLINS: [u32; 5] = [2862, 1617, 1695, 1693, 1698];
const ROUTE: [(u16, u16); 13] = [
    (112, 117),
    (108, 122),
    (97, 130),
    (91, 132),
    (88, 135),
    (85, 147),
    (87, 155),
    (85, 161),
    (82, 166),
    (83, 171),
    (82, 177),
    (81, 183),
    (72, 199),
];

struct Run {
    world: World,
    api: ScriptApi,
    avatar: u16,
}

impl Run {
    fn start() -> Option<Run> {
        let install = common::install_root()?;
        let map = common::corpus_map("map/campaign/001_liannon.map")?;
        let doc = sf_map::MapDocument::load(&map).ok()?;
        let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
        let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
        let grid = sf_game::MapGrid::from_map_with(&doc, Some(&footprints)).ok()?;
        let units = Arc::new(sf_game::units::UnitCatalog::from_database(&db));
        let mut world = World::new(grid, common::job_table(&install));
        world.set_battle_rules(common::battle_rules(&install)?);
        world.platform = 1;
        world.place_campaign_objects(&doc);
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
        let api = ScriptApi::new(&install, 1).expect("script host");
        Some(Run { world, api, avatar })
    }

    fn step(&mut self) -> Vec<DialogOut> {
        if let Some(f) = self.world.figure_mut(self.avatar) {
            f.stats.life.used = 0;
            f.flags &= !figure_flags::DEAD;
        }
        self.world.step(&mut GridPlanner);
        self.api.pump(&mut self.world);
        self.api.take_cutscene_events();
        self.api.take_dialog()
    }

    fn run(&mut self, ticks: u64) {
        let end = self.world.tick + ticks;
        while self.world.tick < end {
            self.step();
        }
    }

    fn avatar_near(&mut self, cell: Cell) {
        let near = self.world.spawn_cell(cell, &[cell]);
        if let (Some(to), Some(f)) = (near, self.world.figure_mut(self.avatar)) {
            f.cell = to;
            f.destination = to;
        }
    }

    fn quest(&self, id: u32) -> u8 {
        self.api
            .quest_rows()
            .iter()
            .find(|q| q.quest == id)
            .map_or(0, |q| q.state as u8)
    }

    /// The player right-clicks `npc` as the app does (the talk order), the dialog starts when the
    /// avatar arrives. Returns whether the world raised `DialogStarted`.
    fn click_talk(&mut self, npc: u32) -> bool {
        let slot = self.world.find_npc(npc).expect("npc on the map");
        self.world.order_talk(self.avatar, slot);
        for _ in 0..300 {
            self.step();
            for e in self.world.take_events() {
                if matches!(e, sf_game::handlers::GameEvent::DialogStarted { npc: n, .. } if n == slot)
                {
                    return true;
                }
            }
        }
        false
    }
}

fn big_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap()
}

/// Celen's dialog, the march, the arrival: quest 16 solved, quest 17 active, the troopers at the
/// portal keep with their dialog on.
fn arrive(run: &mut Run) {
    run.run(200);
    run.api
        .eval(
            r#"m = GdsMain:CreateStateMachine("_NPC_1", 1, 1, 0, 0)
        a = m:CreateState("a"); b = m:CreateState("b"); t = a:CreateTransition("t", b)
        t:AddAction(QuestBegin{QuestId = 14, SubQuestActivate = TRUE})
        t:AddAction(SetPlayerFlagTrue{Name = "Q65HasDaggerAndQuest"})"#,
        )
        .unwrap();
    run.run(60);
    let celen = run.world.find_npc(CELEN).unwrap();
    let at = run.world.figure(celen).unwrap().cell;
    run.avatar_near(at);
    assert!(run.click_talk(CELEN), "the avatar reached Celen");
    run.api.dialog_event(CELEN, DialogEvent::Begin);
    let mut answered = false;
    for _ in 0..200 {
        for o in run.step() {
            if let DialogOut::Talk { talk, .. } = o {
                if let Some(a) = talk.answers.iter().find(|a| a.id == 12) {
                    run.api.dialog_event(CELEN, DialogEvent::Answer(a.id));
                    answered = true;
                } else if let Some(a) = talk.answers.iter().find(|a| a.forced) {
                    run.api.dialog_event(CELEN, DialogEvent::Answer(a.id));
                }
            }
        }
    }
    assert!(answered, "Celen offered the dagger answer");
    run.api.dialog_event(CELEN, DialogEvent::End);
    run.step();
    assert_eq!(run.quest(16), ACTIVE);
    // The player fights along the route.
    let foes: Vec<u16> = run
        .world
        .figures()
        .filter(|(i, f)| {
            ROUTE
                .iter()
                .any(|(x, y)| f.cell.x.abs_diff(*x) <= 9 && f.cell.y.abs_diff(*y) <= 9)
                && !f.is_free()
                && *i != run.avatar
                && !f.has_flag(figure_flags::HAS_DIALOG)
                && !TROOPERS.contains(&f.npc_id)
        })
        .map(|(i, _)| i)
        .collect();
    for g in foes {
        run.world.deal_damage(run.avatar, g, 30_000);
    }
    for n in GOBLINS {
        if let Some(g) = run.world.find_npc(n) {
            run.world.deal_damage(run.avatar, g, 30_000);
        }
    }
    run.avatar_near(Cell::new(69, 202));
    let mut waited = 0;
    while run.quest(16) != SOLVED && waited < 6000 {
        run.run(50);
        waited += 50;
    }
    run.run(60);
    assert_eq!(run.quest(16), SOLVED);
}

/// Bring a hostile goblin beside `npc` so that he fights. Returns the goblin's slot.
fn goblin_attacks(run: &mut Run, npc: u32) -> u16 {
    let tslot = run.world.find_npc(npc).unwrap();
    let tcell = run.world.figure(tslot).unwrap().cell;
    // Any hostile figure of the map: a goblin of the Q16 groups is struck down, so take a clone.
    let template = run
        .world
        .figures()
        .filter(|(_, f)| {
            !f.is_free() && f.owner == 0 && f.npc_id != 0 && !f.has_flag(figure_flags::HAS_DIALOG)
        })
        .map(|(i, _)| i)
        .find(|i| {
            let (Some(me), Some(o)) = (run.world.figure(tslot), run.world.figure(*i)) else {
                return false;
            };
            run.world.battle.as_ref().is_some_and(|r| {
                r.hostile(
                    me,
                    o,
                    |m| run.world.master_race(m),
                    |o| run.world.clan_of(o),
                )
            })
        });
    let template = template.expect("a hostile figure to clone");
    let mut g = run.world.figure(template).unwrap().clone();
    let at = run.world.spawn_cell(tcell, &[tcell]).unwrap();
    g.cell = at;
    g.destination = at;
    g.npc_id = 0;
    g.flags &= !figure_flags::DEAD;
    let slot = run.world.free_slot().unwrap();
    run.world.insert(slot, g);
    run.world.start_idle(slot);
    slot
}

/// Step until the trooper is in the fight job (40) or the budget runs out.
fn fight_started(run: &mut Run, npc: u32) -> bool {
    for _ in 0..80 {
        run.step();
        let job = run
            .world
            .find_npc(npc)
            .and_then(|i| run.world.figure(i))
            .map(|f| f.job.id.0);
        if job == Some(40) {
            return true;
        }
    }
    false
}

/// L4: while trooper 1608 fights, the talk order is not given (0x0069A020). With the validator
/// off the avatar walks up and a dialog starts on a figure that fights (the playtest's empty
/// window).
#[test]
fn a_fighting_trooper_cannot_be_talked_to() {
    big_stack(|| {
        let Some(mut run) = Run::start() else {
            eprintln!("skipped: install or corpus map not found");
            return;
        };
        arrive(&mut run);
        let t = 1608;
        goblin_attacks(&mut run, t);
        assert!(fight_started(&mut run, t), "the trooper fights the goblin");
        let slot = run.world.find_npc(t).unwrap();
        // The order is refused.
        assert!(!run.world.talk_target_valid(slot));
        run.world.order_talk(run.avatar, slot);
        assert_ne!(
            run.world.figure(run.avatar).unwrap().next_job.id,
            sf_game::JobId::WALK_TO_NPC,
            "no talk order is given to a fighting figure"
        );
        assert!(
            !run.world.queue_talk(run.avatar, slot),
            "a queued talk order is refused as well"
        );
        // Nothing the avatar does reaches a dialog while he fights: no `DialogStarted`.
        let mut started = false;
        for _ in 0..30 {
            run.step();
            started |= run.world.take_events().iter().any(|e| {
                matches!(e, sf_game::handlers::GameEvent::DialogStarted { npc, .. } if *npc == slot)
            });
            if run.world.figure(slot).is_some_and(|f| f.job.id.0 != 40) {
                break;
            }
        }
        assert!(!started, "no dialog starts with a fighting trooper");
    });
}
