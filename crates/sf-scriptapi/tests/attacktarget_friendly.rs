// SPDX-License-Identifier: GPL-3.0-or-later
//! SCRIPT-02-37's acceptance on the shipped P101 football: `AttackTarget`'s `FriendlyFire` is
//! the attack validator's gate (0x006F85B2), a passed order writes its 5000 hate into the
//! attacker's table only (0x006FAF7A), and a blow between friends records nothing (0x006FE953,
//! COMBAT-01-06 step 9). Built on `p101_companions.rs`'s start: the P101 world with its shipped
//! scripts.
//!
//! The football's five figures are born dead (`SpawnOnlyWhen` on `P101_DunkelElfBossKilled`): the
//! `_INIT` transition vanishes them and the engine's spawn system would bring them back when the
//! flag is set, which this host does not model. The fixture therefore puts them back on the first
//! `OnEvent`'s cells itself; the football's own global events do the rest.
//!
//! The four orks (6973, 6976, 6975, 6978) and the goblin ball (7758) are friends (one owner, one
//! faction - the fixture proves it), and the football's four `AttackTarget{...,
//! FriendlyFire = TRUE}` orders are the case: the same order without the flag is refused.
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
use sf_game::handlers::GameEvent;
use sf_game::{Cell, Figure, GridPlanner, JobId, World};
use sf_scriptapi::ScriptApi;

/// The football's four orks and the first `OnEvent`'s cells (`n6973_Ork_Fussball.lua:13-19`).
const ORKS: [(u32, u16, u16); 4] = [
    (6973, 224, 222),
    (6976, 218, 222),
    (6975, 218, 228),
    (6978, 224, 228),
];
/// The ball's first event cell.
const BALL: (u32, u16, u16) = (7758, 221, 225);

struct Run {
    world: World,
    api: ScriptApi,
}

fn start() -> Option<Run> {
    let install = common::install_root()?;
    let map = common::corpus_map("map/campaign2/P101_Mirraw_Thur.map")?;
    let doc = sf_map::MapDocument::load(&map).ok()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
    let grid = sf_game::MapGrid::from_map_with(&doc, Some(&footprints)).ok()?;
    let units = Arc::new(sf_game::units::UnitCatalog::from_database(&db));
    let mut world = World::new(grid, common::job_table(&install));
    world.set_battle_rules(common::battle_rules(&install)?);
    world.platform = 101;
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
    let mut api = ScriptApi::new(&install, 101).expect("script host");
    api.load(&sf_scriptapi::loader::figures_of(&world));
    Some(Run { world, api })
}

impl Run {
    fn tick(&mut self) {
        self.world.step(&mut GridPlanner);
        self.api.pump(&mut self.world);
        self.api.take_cutscene_events();
    }

    fn slot(&self, npc: u32) -> u16 {
        self.world
            .find_npc(npc)
            .unwrap_or_else(|| panic!("npc {npc} is not on the P101 map"))
    }

    fn figure(&self, npc: u32) -> &Figure {
        self.world.figure(self.slot(npc)).expect("the npc's figure")
    }

    fn state(&self, npc: u32) -> (JobId, u16, JobId, u16) {
        let f = self.figure(npc);
        (
            f.job.id,
            f.job.target.index,
            f.next_job.id,
            f.next_job.target.index,
        )
    }
}

/// A scripted `AttackTarget` on a private machine, the way a shipped script builds it: the
/// transition runs the action on the next pumps. Every call needs its own `machine` id - a
/// second state called "a" on a machine already past it would never start.
fn scripted_attack(
    api: &mut ScriptApi,
    world: &mut World,
    machine: u32,
    npc: u32,
    target: u32,
    friendly: bool,
) {
    let code = format!(
        r#"m = GdsMain:CreateStateMachine("_NPC_{machine}", 101, {machine}, 0, 0)
a = m:CreateState(0, "a")
b = m:CreateState(1, "b")
t = a:CreateTransition("go", b)
t:AddAction(AttackTarget{{Target = {target}, NpcId = {npc}, FriendlyFire = {friendly}}})"#,
        friendly = u8::from(friendly),
    );
    api.eval(&code).expect("the script builds the order");
    // The fire queues its actions with the engine's latency; the pump runs them on a later
    // tick, so the world's clock has to move between the pumps.
    for _ in 0..3 {
        world.tick += 1;
        api.pump(world);
    }
}

#[test]
fn the_p101_football_attacks_a_friend_and_a_friendly_blow_records_nothing() {
    let Some(mut run) = start() else {
        eprintln!("skipped: install or corpus not found");
        return;
    };
    // The five figures as the map placed them, and their machines out of the born-dead state:
    // the `_INIT` transition would vanish them and wait for the engine's spawn of
    // `P101_DunkelElfBossKilled`, which this host does not model. Forcing `_IDLE` is the state the
    // spawn would leave them in; the football's own global events then do the rest.
    let mut placed: Vec<(u16, u16, u16, Figure)> = Vec::new();
    for (npc, x, y) in ORKS.iter().copied().chain([BALL]) {
        let slot = run.slot(npc);
        let f = run.world.figure(slot).unwrap().clone();
        assert!(
            run.api.force_state(&format!("_NPC_{npc}"), "_IDLE"),
            "npc {npc} has an _IDLE state"
        );
        placed.push((slot, x, y, f));
    }
    for (slot, x, y, mut f) in placed {
        f.flags &= !(figure_flags::DEAD | figure_flags::RESERVED_ONLY);
        f.cell = Cell::new(x, y);
        f.destination = f.cell;
        f.stats.life.used = 0;
        f.manual = None;
        f.job = sf_game::job::JobRecord::default();
        run.world.insert(slot, f);
        run.world.start_idle(slot);
    }
    let orks: Vec<u16> = ORKS.iter().map(|(npc, _, _)| run.slot(*npc)).collect();
    let ball = run.slot(BALL.0);
    let field: Vec<(u16, Cell)> = ORKS
        .iter()
        .map(|(npc, x, y)| (run.slot(*npc), Cell::new(*x, *y)))
        .chain([(ball, Cell::new(BALL.1, BALL.2))])
        .collect();

    // The fixture proves the pairs are friends, it does not take it on faith.
    for (i, a) in orks.iter().enumerate() {
        for b in &orks[i + 1..] {
            assert!(
                !run.world
                    .enemies(run.world.figure(*a).unwrap(), run.world.figure(*b).unwrap()),
                "the orks share one owner and one faction"
            );
        }
        assert!(
            !run.world.enemies(
                run.world.figure(*a).unwrap(),
                run.world.figure(ball).unwrap()
            ),
            "an ork and the ball are no enemies"
        );
    }

    // The football starts: the event sets P101SpielLaeuft, the toggle sets P101GoblinLos, and
    // the next event orders the four orks at the ball. The five are held on their cells while the
    // event polls (the football's `FigureInRange{..., Range = 0}` reads them).
    let mut started = false;
    for _ in 0..300 {
        run.world.step(&mut GridPlanner);
        for (slot, at) in &field {
            if let Some(f) = run.world.figure_mut(*slot) {
                f.cell = *at;
                f.destination = *at;
            }
        }
        run.api.pump(&mut run.world);
        run.api.take_cutscene_events();
        started = ORKS.iter().all(|(npc, _, _)| {
            let f = run.figure(*npc);
            f.next_job.id == JobId::MANUAL_WALK_TO_TARGET
                || (f.job.id == JobId::MANUAL_WALK_TO_TARGET && f.job.target.index == ball)
        });
        if started {
            break;
        }
    }
    assert!(
        started,
        "the football's event orders the four orks at the ball (flags: {:?})",
        run.api
            .global_vars()
            .into_iter()
            .filter(|(k, _)| k.contains("P101"))
            .collect::<Vec<_>>()
    );
    for (npc, _, _) in ORKS {
        let f = run.figure(npc);
        let order = if f.next_job.id == JobId::MANUAL_WALK_TO_TARGET {
            f.next_job
        } else {
            f.job
        };
        assert_eq!(
            (order.target.kind, order.target.index),
            (1, ball),
            "npc {npc}: job 125 names the ball"
        );
        assert!(
            f.hate
                .iter()
                .any(|e| e.figure == ball && e.aggro == 0 && e.hate == 5000),
            "npc {npc}: the order writes {{ball, 0, 5000}}, table {:?}",
            f.hate
        );
    }

    // The blows: the ball records nothing in its own table, tick by tick.
    let mut blows = 0;
    for _ in 0..600 {
        run.tick();
        assert!(
            run.world
                .figure(ball)
                .unwrap()
                .hate
                .iter()
                .all(|e| e.figure == 0),
            "the ball records no hate (blow {blows}), table {:?}",
            run.world.figure(ball).unwrap().hate
        );
        blows += run
            .world
            .take_events()
            .iter()
            .filter(|e| matches!(e, GameEvent::Swing { target, .. } if *target == ball))
            .count();
        if blows > 0 {
            break;
        }
    }
    assert!(blows > 0, "an ork reaches the ball and swings at it");

    // The ball moves five cells off: the order keeps the orks after it.
    {
        let b = run.world.figure_mut(ball).unwrap();
        b.cell = Cell::new(b.cell.x + 5, b.cell.y);
        b.destination = b.cell;
    }
    let mut hunting = false;
    for _ in 0..60 {
        run.tick();
        hunting = orks
            .iter()
            .any(|s| matches!(run.world.figure(*s).unwrap().job.id.0, 39 | 40 | 125));
        if hunting {
            break;
        }
    }
    assert!(hunting, "the orks keep hunting the moved ball");

    // The gate, on 6973 and 6976 (both unit 2006): with the ball out of the own table's 35
    // cells and the orks stood down, the same scripted order is refused without the flag and
    // taken with it.
    {
        let b = run.world.figure_mut(ball).unwrap();
        b.cell = Cell::new(20, 20);
        b.destination = b.cell;
    }
    for (npc, _, _) in ORKS {
        run.world.order_stop(run.slot(npc));
    }
    for _ in 0..60 {
        run.tick();
    }
    let me = run.slot(6973);
    let friend = run.slot(6976);
    assert!(
        !run.world.enemies(
            run.world.figure(me).unwrap(),
            run.world.figure(friend).unwrap()
        ),
        "6973 and 6976 are no enemies"
    );
    let before = run.state(6973);
    scripted_attack(&mut run.api, &mut run.world, 99_001, 6973, 6976, false);
    let after = run.state(6973);
    assert_eq!(after, before, "a refused order changes no job");
    assert!(
        run.world
            .figure(me)
            .unwrap()
            .hate
            .iter()
            .all(|e| e.figure != friend),
        "a refused order writes no hate"
    );
    scripted_attack(&mut run.api, &mut run.world, 99_002, 6973, 6976, true);
    let f = run.world.figure(me).unwrap();
    assert_eq!(
        (
            f.next_job.id,
            f.next_job.target.kind,
            f.next_job.target.index
        ),
        (JobId::MANUAL_WALK_TO_TARGET, 1, friend),
        "the friendly-fire order arms job 125 at the friend"
    );
    assert!(
        f.hate
            .iter()
            .any(|e| e.figure == friend && e.aggro == 0 && e.hate == 5000),
        "the friendly-fire order writes {{friend, 0, 5000}}, table {:?}",
        f.hate
    );
}
