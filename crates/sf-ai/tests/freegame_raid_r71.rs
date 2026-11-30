// SPDX-License-Identifier: GPL-3.0-or-later
//! The free game's computer seat on a shipped map (lane freefix2-final, AI-02-26/27,
//! `docs/spec/AI-02.md`): its raid arm is `script/AiFreeGame.lua` as the multiplayer Agressive
//! goal reads it (AI-01-10, AI-01-29), and its towers stand on the seat's own side of a pass.
//!
//! The playtest (`d:\spellforce_reconstruction\Rust\target\playtest\pt-free3\FINDINGS.md` F3-1,
//! F3-2, F3-8): on Coop_08_light the elf seat built a tower at (263,249), 6 cells from the human
//! start monument, and its soldiers parked by the human's hero, so a human start 13 cells from an
//! enemy seat could not be played. Both were ours (the original's free-game AI builds nothing).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;
use std::sync::Arc;

use sf_ai::{Difficulty, SeatSetup, Skirmish};
use sf_game::footprint::FootprintCatalog;
use sf_game::rts::{RtsCatalog, RtsState};
use sf_game::units::UnitCatalog;
use sf_game::{AvatarChoice, BattleRules, Cell, Figure, JobTable, MapGrid, StarterKit, World};

/// The playtester's human start on Coop_08_light: the seat's cell is its bindstone's anchor, and
/// the Human Monument (object 1465) stands at (264,243).
const HUMAN_SEAT: Cell = Cell::new(269, 245);
const HUMAN_MONUMENT: Cell = Cell::new(264, 243);
/// The elf seat's cell (its bindstone, object 1462): 13 cells from the human's.
const ELF_SEAT: Cell = Cell::new(262, 262);
const TICKS: u32 = 6_000;

// ---- the install's data (skipped when the corpus is absent) ----

fn install_root() -> Option<PathBuf> {
    let path = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(r"D:\spellforce_reconstruction\game_data\gamefiles_shard")
        });
    path.join("pak").is_dir().then_some(path)
}

fn corpus_map(relative: &str) -> Option<PathBuf> {
    let root = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"D:\spellforce_reconstruction\game_data\unpacked"));
    let p = root.join(relative);
    p.is_file().then_some(p)
}

fn vfs_of(install: &std::path::Path) -> Option<sf_io::vfs::Vfs> {
    let mut vfs = sf_io::vfs::Vfs::new();
    let mut paks: Vec<PathBuf> = std::fs::read_dir(install.join("pak"))
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pak")))
        .collect();
    sf_io::pak::sort_mount_order(&mut paks);
    for pak in &paks {
        vfs.add_pak("", pak).ok()?;
    }
    Some(vfs)
}

fn job_table(install: &std::path::Path) -> JobTable {
    let vfs = vfs_of(install).expect("the install's paks");
    let bytes = vfs.read_virtual("data/jobdata.des").expect("JobData.des");
    JobTable::from_des(&sf_assets::DesDocument::parse(&bytes).unwrap()).unwrap()
}

fn hero(vfs: &sf_io::vfs::Vfs, stem: &str) -> Option<(AvatarChoice, StarterKit)> {
    let bytes = vfs
        .read_virtual(&format!("figure_template/predefined/{stem}.des"))
        .or_else(|_| vfs.read_virtual(&format!("figure_templates/predefined/{stem}.des")))
        .ok()?;
    let doc = sf_assets::DesDocument::parse(&bytes).ok()?;
    Some((
        AvatarChoice::from_template(&doc)?,
        StarterKit::from_des(&doc),
    ))
}

/// Coop_08_light as a free game builds it: the map's world, the human's ready-made avatar
/// (owner 1, the lobby's `pdm_01p`) on its seat and the elf seat (owner 2, `pdm_02p`, the
/// computer player's template) with its plan board. The human is not played (the playtest's
/// idle hero and workers).
fn coop08(difficulty: Difficulty) -> Option<(World, Skirmish, u16)> {
    let install = install_root()?;
    let map = corpus_map("map/lanfreegame/Coop_08_light.map")?;
    let vfs = vfs_of(&install)?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let units = Arc::new(UnitCatalog::from_database(&db));
    let doc = sf_map::MapDocument::load(&map).ok()?;
    let feet = Arc::new(FootprintCatalog::from_database(&db));
    let mut world = World::new(
        MapGrid::from_map_with(&doc, Some(&feet)).ok()?,
        job_table(&install),
    );
    world.set_battle_rules(BattleRules::from_database(&db));
    world.units = Some(units.clone());
    world.populate_from_map(&doc, &units);
    world.rts = RtsState::from_map(
        &doc,
        Some(Arc::new(RtsCatalog::from_database(&db))),
        Some(feet),
        60,
    );
    world.set_free_game(true);
    let mut avatar = |stem: &str, owner: u16, at: Cell| -> Option<u16> {
        let (choice, kit) = hero(&vfs, stem)?;
        let mut f = units.build_avatar(&choice, &kit, at);
        f.owner = owner;
        f.cell = at;
        f.destination = at;
        let slot = world.free_slot()?;
        world.insert(slot, f);
        world.start_idle(slot);
        Some(slot)
    };
    let human = avatar("pdm_01p", 1, HUMAN_SEAT)?;
    avatar("pdm_02p", 2, ELF_SEAT)?;
    // The elf seat's multiplayer plan board and its seat record (the free game's start).
    let bytes = vfs
        .read_virtual("figure_template/predefined/pdm_02p.des")
        .ok()?;
    let kit = sf_game::rts::PlanKit::from_des(&sf_assets::DesDocument::parse(&bytes).ok()?);
    world.apply_plan_kit(2, &kit);
    world.add_computer_seat(2, 3, ELF_SEAT, difficulty.level());
    let mut sim = Skirmish::new(1);
    sim.add_seat(
        &world,
        SeatSetup {
            owner: 2,
            race: 3,
            home: ELF_SEAT,
            difficulty,
            control_avatar: true,
        },
        // 1 in the lobby: the human's seat.
        vec![HUMAN_SEAT],
    );
    sim.start(&mut world);
    Some((world, sim, human))
}

fn run(world: &mut World, sim: &mut Skirmish, ticks: u32) {
    let mut planner = sf_game::GridPlanner;
    for _ in 0..ticks {
        sim.before_tick(world);
        world.step(&mut planner);
    }
}

// ---- item 1: the raid arm ----

/// The goal's arm (AI-02-26, corrected by AI-01-36): the first wave cannot leave before
/// `AttackWaitTime` (the MP ctor's 12000 ticks; AI-01-29's 6000 was a log line's text) after the
/// pool first holds a home crew and a scout group (MinimalHomePointCrew 5 + ScoutGroupSize 2), and
/// a wave is the pool above the home crew (`AttackGroupSize` is the ctor's 0), not the whole army.
///
/// Run with the arm disabled (the pre-r71 rule - the difficulty's own `first_attack_after` and a
/// "full army goes anyway" shortcut that fired at a third of it): a `sf-ai` Extreme seat with ten
/// soldiers and no word from the enemy launched at tick ~2,400; the 6000 rule left at 6004; the
/// engine's 12000 leaves at pool-formed + 12000.
#[test]
fn the_free_games_first_wave_waits_for_the_scripts_attack_wait() {
    // A corpus test (AGENTS.md, "Never commit game data"): without the install it skips.
    let Some(install) = install_root() else {
        eprintln!("skipped: SPELLFORCE_INSTALL absent");
        return;
    };
    let mut world = World::new(MapGrid::flat(64), job_table(&install));
    world.set_battle_rules(BattleRules::from_database(
        &sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap(),
    ));
    let home = Cell::new(10, 10);
    let enemy_seat = Cell::new(50, 50);
    for n in 0..10u16 {
        world.insert(
            20 + n,
            Figure {
                owner: 2,
                race: 3,
                cell: Cell::new(10 + n % 3, 10 + n / 3),
                destination: Cell::new(10 + n % 3, 10 + n / 3),
                ..Figure::default()
            },
        );
    }
    let mut sim = Skirmish::new(3);
    sim.add_seat(
        &world,
        SeatSetup {
            owner: 2,
            race: 3,
            home,
            difficulty: Difficulty::Extreme,
            control_avatar: true,
        },
        vec![enemy_seat],
    );
    sim.start(&mut world);
    let mut planner = sf_game::GridPlanner;
    let mut first_wave = None;
    for _ in 0..20_000 {
        sim.before_tick(&mut world);
        world.step(&mut planner);
        if first_wave.is_none() && sim.seat(2).unwrap().brain.waves > 0 {
            first_wave = Some(world.tick);
        }
    }
    let seat = sim.seat(2).unwrap();
    println!(
        "first wave at {first_wave:?}, members {:?}",
        seat.brain.wave
    );
    let tick = first_wave.expect("an army of ten attacks once the script allows it");
    let pool_at = seat.brain.first_pool.expect("the pool formed");
    assert!(
        tick >= pool_at + 12_000,
        "the first wave left at tick {tick}, before the goal's AttackWaitTime of 12000 ticks \
         after the pool formed at {pool_at} (the MP ctor 0x00775AD0, AI-01-36; before it the \
         code used the log text's 6000 and left at tick 6004)"
    );
    assert!(
        tick < pool_at + 12_000 + 600,
        "the seat does attack once the wait has passed: {tick}"
    );
    // `AttackGroupSize` is the ctor's 0: the wave is the pool above the home crew (10 - 5).
    assert_eq!(
        seat.brain.wave.len(),
        5,
        "a wave is the pool above MinimalHomePointCrew (AI-01-36): {:?}",
        seat.brain.wave
    );
    assert!(
        seat.brain
            .notes
            .iter()
            .any(|(_, n)| n.starts_with("attack 1 with 5 of 10")),
        "the note names the wave's size: {:?}",
        seat.brain.notes
    );
}

// ---- item 1: the seat's towers and rally stay home ----

/// F3-2 (AI-02-27): the seat's tower stood at (263,249), 6 cells from the human's start monument,
/// and shot the human's hero at his own monument. The passes round the seat's home include the one
/// next to the human's base (at (259,247): 5 cells from that monument, 15 from the elf seat); a
/// pass nearer an enemy seat than the seat's own home is the enemy's approach, so no tower goes
/// there and the fallback puts the tower by the seat's own base. The human's hero keeps its life.
#[test]
fn the_free_games_towers_stand_by_its_own_base_not_by_the_players_monument() {
    let Some((world, sim, human)) = coop08(Difficulty::Easy) else {
        println!("skip: install or corpus absent");
        return;
    };
    let (mut world, mut sim) = (world, sim);
    let life_before = world
        .figure(human)
        .map(|f| f.stats.life().current())
        .expect("the human's hero");
    run(&mut world, &mut sim, TICKS);
    let towers: Vec<(u16, Cell)> = world
        .buildings
        .iter()
        .filter(|(_, b)| b.owner == 2)
        .filter(|(_, b)| sf_game::rts::construction::tower_unit(b.kind).is_some())
        .map(|(i, b)| (i, b.cell))
        .collect();
    let life_after = world
        .figure(human)
        .map(|f| f.stats.life().current())
        .expect("the human's hero");
    println!("towers {towers:?}; hero life {life_before} -> {life_after}");
    assert!(
        !towers.is_empty(),
        "the seat still builds its defence tower: {towers:?}"
    );
    for (index, cell) in &towers {
        assert!(
            sf_game::buildings::engine_distance(*cell, HUMAN_MONUMENT) >= 12,
            "tower {index} at ({}, {}) stands {} cells from the human's start monument \
             (the pre-r71 site: (263,249), 6 cells)",
            cell.x,
            cell.y,
            sf_game::buildings::engine_distance(*cell, HUMAN_MONUMENT)
        );
    }
    assert_eq!(
        life_after, life_before,
        "the human's idle hero loses no life at his own monument ({life_before} -> {life_after}); \
         the seat's soldiers muster at its own base"
    );
}

// ---- item 2: the home guard answers a lone hero's raid (AI-02-37/-38, owner D8/A1) ----

/// A1/D8 (AI-02-37/-38, ours by the owner's decision of 2026-11-29): one strong enemy hero by a
/// Medium seat's own base is answered by the **home guard** - the preset's soldiers nearest the
/// raider, and only they - inside the first 3000 ticks, and the guard is never sent at the
/// player's own start (AI-02-29's F4-5). A Light seat (Easy) keeps no guard.
#[test]
fn a_medium_seats_home_guard_answers_a_lone_hero_raiding_its_base() {
    // The raid: the playtester's own hero, made a level-25 figure, standing 10 cells from the elf
    // seat's start on the seat's own side of the halfway line (and off its monument, which the
    // avatar must claim before it can build).
    const RAID: Cell = Cell::new(272, 265);
    let Some((world, sim, human)) = coop08(Difficulty::Medium) else {
        println!("skip: install or corpus absent");
        return;
    };
    let (mut world, mut sim) = (world, sim);
    // The seat opens normally: its avatar claims the race monument and the first workers come.
    run(&mut world, &mut sim, 1_500);
    let Some(hero) = world.figure_mut(human) else {
        println!("skip: no human hero");
        return;
    };
    hero.level = 25;
    hero.cell = RAID;
    hero.destination = RAID;
    let workers_before = sf_ai::referee::standing(&world, 2, 3).workers;
    let mut planner = sf_game::GridPlanner;
    let mut first_guard = None;
    let mut wrong: Vec<(u64, u16, Cell)> = Vec::new();
    let mut timeline = Vec::new();
    for _ in 0..3_000 {
        sim.before_tick(&mut world);
        world.step(&mut planner);
        let Some(seat) = sim.seat(2) else { continue };
        if first_guard.is_none() && !seat.brain.guard.is_empty() {
            first_guard = Some((world.tick, seat.brain.guard.clone()));
        }
        // Every figure the guard sent stood by the seat's base, never at the player's start.
        for figure in &seat.brain.guard {
            if let Some(f) = world.figure(*figure) {
                if sf_game::buildings::engine_distance(f.cell, HUMAN_SEAT) < 10 {
                    wrong.push((world.tick, *figure, f.cell));
                }
            }
        }
        if world.tick % 500 == 0 {
            let st = sf_ai::referee::standing(&world, 2, 3);
            timeline.push((
                world.tick,
                st.workers,
                st.soldiers,
                st.buildings,
                st.monuments,
            ));
        }
    }
    let workers_after = sf_ai::referee::standing(&world, 2, 3).workers;
    let seat = sim.seat(2).expect("the elf seat");
    println!(
        "timeline {timeline:?}\nfirst guard {first_guard:?}; workers {workers_before} -> \
         {workers_after}; notes {:?}",
        seat.brain.notes
    );
    let (tick, guard) = first_guard.expect(
        "the Medium seat answers the raid with its home guard in the first 3000 ticks \
         (owner D8: Light is the only preset without one)",
    );
    assert!(tick <= 3_000, "the guard answered at tick {tick}");
    assert!(
        guard.len() <= 2,
        "Choke points holds two soldiers for the alarm: {guard:?}"
    );
    assert!(
        wrong.is_empty(),
        "the guard never marches at the player's own start: {wrong:?}"
    );
    assert!(
        workers_after > 0 || !guard.is_empty(),
        "the seat answers the raid (or keeps its workers): {workers_before} -> {workers_after}"
    );
}
