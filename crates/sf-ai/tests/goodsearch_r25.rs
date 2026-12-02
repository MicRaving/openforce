// SPDX-License-Identifier: GPL-3.0-or-later
//! AI-02-39 (ours, owner A3 of 2026-11-29): while the good the seat's first plan needs has no
//! known deposit, the avatar's exploring legs end within 40 cells of its home in the first ten
//! game minutes. The r59 row's seat - Winterlight Peak 3/4's dark elves, whose first plan (kind
//! 88, the quarry) costs stone - is played as a free game through the app's loader path.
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
use sf_game::{AvatarChoice, BattleRules, Cell, JobTable, MapGrid, StarterKit, World};

/// Winterlight Peak's fourth seat (index 3): the dark elves' bindstone, race 6.
const DARK_ELF_SEAT: Cell = Cell::new(443, 372);
/// The first ten game minutes.
const TICKS: u32 = 6_000;
/// The good search's radius (AI-02-39 `GOOD_LOOK`), and the slack a walk to a goal cell may add.
const GOOD_LOOK: u16 = 40;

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

/// Winterlight Peak as a free game builds it: the dark elf seat (owner 2) with the computer
/// player's hero template and its plan board, no other player.
pub(crate) fn winterlight(difficulty: Difficulty) -> Option<(World, Skirmish)> {
    let install = install_root()?;
    let map = corpus_map("map/lan/Winterlight_Peak.map")?;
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
    let bytes = vfs
        .read_virtual("figure_template/predefined/pdm_02p.des")
        .ok()?;
    let hero = sf_assets::DesDocument::parse(&bytes).ok()?;
    let choice = AvatarChoice::from_template(&hero)?;
    let kit = StarterKit::from_des(&hero);
    let offset = sf_game::spells::spiral()
        .iter()
        .take(400)
        .filter_map(|(dx, dy)| {
            let x = u16::try_from(i32::from(DARK_ELF_SEAT.x) + i32::from(*dx)).ok()?;
            let y = u16::try_from(i32::from(DARK_ELF_SEAT.y) + i32::from(*dy)).ok()?;
            Some(Cell::new(x, y))
        })
        .find(|c| world.grid.passable(*c))?;
    let mut avatar = units.build_avatar(&choice, &kit, offset);
    avatar.owner = 2;
    avatar.cell = offset;
    avatar.destination = offset;
    let slot = world.free_slot()?;
    world.insert(slot, avatar);
    world.start_idle(slot);
    let plans = sf_game::rts::PlanKit::from_des(&hero);
    world.apply_plan_kit(2, &plans);
    world.start_rune_board(2, &kit.runeboard);
    let mut sim = Skirmish::new(1);
    sim.add_seat(
        &world,
        SeatSetup {
            owner: 2,
            race: 6,
            home: DARK_ELF_SEAT,
            difficulty,
            control_avatar: true,
        },
        Vec::new(),
    );
    sim.start(&mut world);
    Some((world, sim))
}

/// A3 (AI-02-39): the Easy dark elf's first plan costs stone; while no stone deposit is known,
/// its avatar's exploring legs stay round home instead of reaching the fog's edge at 128 cells.
#[test]
fn the_first_plans_good_is_looked_for_round_home() {
    let Some((mut world, mut sim)) = winterlight(Difficulty::Easy) else {
        println!("skip: install or corpus absent");
        return;
    };
    let mut planner = sf_game::GridPlanner;
    let mut farthest = 0u16;
    let mut stone_at = None;
    let mut avatar_at = None;
    for _ in 0..TICKS {
        sim.before_tick(&mut world);
        world.step(&mut planner);
        // The seat's own knowledge: a stone deposit seen (any kind of stone).
        let stone = sim
            .seat(2)
            .expect("the seat")
            .memory
            .deposits
            .values()
            .any(|d| d.deposit == sf_game::rts::objects::Deposit::Stone);
        if stone && stone_at.is_none() {
            stone_at = Some(world.tick);
        }
        if !stone {
            if let Some(f) = world.avatar_of(2).and_then(|i| world.figure(i)) {
                avatar_at = Some((world.tick, f.cell));
                farthest = farthest.max(sf_game::buildings::engine_distance(f.cell, DARK_ELF_SEAT));
            }
        }
    }
    let seat = sim.seat(2).expect("the seat");
    println!(
        "stone known at {stone_at:?}; farthest avatar cell while unknown {farthest} \
         (last {avatar_at:?}); notes {:?}",
        seat.brain.notes.iter().take(12).collect::<Vec<_>>()
    );
    assert!(
        stone_at.is_some(),
        "the seat finds its stone in the first ten minutes: {:?}",
        seat.brain.notes
    );
    assert!(
        farthest <= GOOD_LOOK + 8,
        "the avatar's search for the first plan's good stays round home: {farthest} cells out \
         (the reach it would otherwise use is 128)"
    );
}
