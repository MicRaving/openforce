// SPDX-License-Identifier: GPL-3.0-or-later
//! The free game's monument fight on the shipped map (Coop_08_light) with the shipped predefined
//! heroes (`figure_template/predefined/pdm_*`), headless.
//!
//! The engine's rules this file exercises (addresses in docs/spec/RTS-01.md, RTS-01-48/-50):
//! - an attack order on a held stone arms job 8 and its blows take the weapon's damage off the
//!   slot's **current power** (0x006B7D70 -> 0x00754CB0);
//! - every slot heals 2 % of its maximum every 60 ticks (0x006BE750), so a stone whose maximum
//!   the claim raised above its current power is drained only as fast as the blows beat the heal;
//! - a stone another player holds is **claimed** from the monument window whatever the owner: the
//!   claim 0xFC9 (0x006B9D30) runs the validator 0x006B8D60, which tests the avatar's range and
//!   the enemy guards and never the owner (its same-race refusal runs only for a free slot,
//!   `0x00755060(...) == 0`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use common::{corpus_map, install_root, job_table};
use sf_game::footprint::FootprintCatalog;
use sf_game::rts::{RtsCatalog, RtsState};
use sf_game::units::UnitCatalog;
use sf_game::{AvatarChoice, BattleRules, Cell, StarterKit, World};

/// The playtester's human monument on Coop_08_light (pt-free2: object 1465 at (264, 243)).
const MONUMENT: u16 = 1465;
const MONUMENT_CELL: Cell = Cell::new(264, 243);

/// The shipped free-game hero `stem` (`figure_template/predefined/<stem>.des`), as the lobby's
/// ready-made avatar and a computer seat's avatar are built.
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

fn vfs_of(install: &std::path::Path) -> Option<sf_io::vfs::Vfs> {
    let mut vfs = sf_io::vfs::Vfs::new();
    let mut paks: Vec<std::path::PathBuf> = std::fs::read_dir(install.join("pak"))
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

/// Coop_08_light with the free game's two avatars: the player's (owner 1, `pdm_01p`, the ready-made
/// L25 hero of the playtest) at `me` and a computer seat's (owner 2, `pdm_02p`, the seat's own
/// template) at `ai`. `None` when the install or the corpus is absent.
fn free_game(me: Cell, ai: Cell) -> Option<(World, u16, u16)> {
    let install = install_root()?;
    let map = corpus_map("map/lanfreegame/Coop_08_light.map")?;
    let vfs = vfs_of(&install)?;
    let (me_choice, me_kit) = hero(&vfs, "pdm_01p")?;
    let (ai_choice, ai_kit) = hero(&vfs, "pdm_02p")?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let units = Arc::new(UnitCatalog::from_database(&db));
    let doc = sf_map::MapDocument::load(&map).ok()?;
    let feet = Arc::new(FootprintCatalog::from_database(&db));
    let mut world = World::new(
        sf_game::MapGrid::from_map_with(&doc, Some(&feet)).ok()?,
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
    let mut avatar = |choice: &AvatarChoice, kit: &StarterKit, owner: u16, at: Cell| {
        let mut f = units.build_avatar(choice, kit, at);
        f.owner = owner;
        f.cell = at;
        f.destination = at;
        let slot = world.free_slot().expect("a free figure slot");
        world.insert(slot, f);
        world.start_idle(slot);
        slot
    };
    let me = avatar(&me_choice, &me_kit, 1, me);
    let ai = avatar(&ai_choice, &ai_kit, 2, ai);
    Some((world, me, ai))
}

fn step(world: &mut World, ticks: u32) {
    let mut planner = sf_game::GridPlanner;
    for _ in 0..ticks {
        world.step(&mut planner);
    }
}

fn power(world: &World) -> (u16, u16, u16) {
    let m = world.rts.monuments.get(&MONUMENT).expect("the monument");
    (m.owner, m.power, m.power_max)
}

/// H4/H4b, headless: the free game's hero attacks a stone the computer player holds. The stone's
/// **maximum** is the headquarters' power scaled by the level table (a L25 claim: 2625, RTS-01-04)
/// and every slot heals 2 % of its maximum every 60 ticks (0x006BE750), while the ready-made
/// hero's fake weapon (`FakeAxe`, 10..15 a blow) takes ~0.25 a tick off the current power: the map
/// slot's 1000 needs ~2700 ticks (four and a half minutes) of **uninterrupted** blows, and a stone
/// healed back to its 2625 maximum about 7000 - any interruption (the playtest's ranger, a new
/// order) restarts it. The engine's way back is the claim, which the second half proves.
#[test]
fn a_held_stone_takes_minutes_of_blows_so_the_claim_is_the_way_back() {
    let Some((mut world, me, ai)) = free_game(Cell::new(260, 248), Cell::new(260, 240)) else {
        println!("skip: install or corpus absent");
        return;
    };
    // The computer seat's avatar claims the human monument, as it does in the playtest (H2).
    world.claim_monument(2, MONUMENT).expect("the AI's claim");
    assert_eq!(power(&world).0, 2, "the stone is the computer player's");
    let (_, start, max) = power(&world);
    assert_eq!(max, 2625, "a level-25 claim's maximum (250 x 1050 / 100)");
    assert_eq!(start, 1000, "an intact map slot keeps its current power");
    // The computer player's hero leaves the stone (H4b: none of its figures stood near).
    world.figure_mut(ai).expect("the AI's avatar").cell = Cell::new(200, 200);
    assert!(world.order_attack_monument(me, MONUMENT));
    // The blows take the current power off at the hero's rate while the slot heals 2 % of 2625
    // every 60 ticks: a minute of fighting empties only a quarter of the slot.
    step(&mut world, 600);
    let (owner_after, after_a_minute, _) = power(&world);
    println!("after 600 ticks: owner {owner_after}, power {after_a_minute} of {start}");
    assert_eq!(owner_after, 2, "a minute of blows does not take the stone");
    assert!(
        after_a_minute < start && after_a_minute > 0,
        "the blows drain the slot slowly: {after_a_minute} of {start}"
    );
    // Emptied at last: the fight runs for minutes, not the seconds a player expects.
    let mut ticks = 600;
    while power(&world).0 != 0 && ticks < 6000 {
        step(&mut world, 1);
        ticks += 1;
    }
    let (owner, freed, _) = power(&world);
    assert_eq!(
        owner, 0,
        "the emptied slot is nobody's, as the reset 0x006BB6E0 leaves it"
    );
    assert_eq!(freed, 0, "the reset keeps the current power at 0");
    assert!(
        ticks > 1000,
        "the free game's hero needs {ticks} ticks of uninterrupted blows"
    );
    // The way back is the claim: the hero stands at the stone, no enemy near.
    assert!(
        world.claim_monument(1, MONUMENT).is_ok(),
        "a stone another player holds is claimed (0x006B8D60 has no owner test)"
    );
    let (owner, current, _) = power(&world);
    assert_eq!(owner, 1, "the player took the stone back");
    assert_eq!(
        current, 0,
        "a claim of an emptied slot moves the maximum only; the current heals from 0"
    );
}

/// The player's claim takes the computer player's stone (H4's answer), and the computer player's
/// claim takes the player's in the other direction (H2/H13, which is the same validator).
#[test]
fn either_side_claims_a_stone_the_other_holds() {
    let Some((mut world, me, ai)) = free_game(Cell::new(260, 248), Cell::new(206, 200)) else {
        println!("skip: install or corpus absent");
        return;
    };
    // The player claims the free stone first (both avatars are in reach of it: the player's is).
    if let Err(e) = world.claim_monument(1, MONUMENT) {
        println!(
            "the player's claim failed: {e:?}; avatar at {:?}",
            world.figure(me).map(|f| f.cell)
        );
        panic!("the player's claim");
    }
    assert_eq!(power(&world).0, 1);
    // The computer player's avatar walks up and claims it: the same command, no owner test.
    world.figure_mut(ai).expect("the AI's avatar").cell = MONUMENT_CELL;
    assert!(world.claim_monument(2, MONUMENT).is_ok());
    assert_eq!(
        power(&world).0,
        2,
        "the computer player took the player's stone"
    );
    // And back: the computer player's avatar is the guard now, so it steps away first (the
    // claim's second test is a guarding enemy, not the owner), then the player claims again.
    world.figure_mut(ai).expect("the AI's avatar").cell = Cell::new(206, 200);
    world.figure_mut(me).expect("the player's avatar").cell = MONUMENT_CELL;
    assert!(world.claim_monument(1, MONUMENT).is_ok());
    assert_eq!(power(&world).0, 1, "the player took it again");
}

/// The claim's guard is the engine's, not the owner's: an enemy figure near the stone refuses the
/// claim (0x006B8D60's second test), whatever the slot's owner.
#[test]
fn a_guard_at_the_stone_refuses_the_claim() {
    let Some((mut world, _me, ai)) = free_game(Cell::new(260, 248), Cell::new(260, 240)) else {
        println!("skip: install or corpus absent");
        return;
    };
    world.claim_monument(2, MONUMENT).expect("the AI's claim");
    assert_eq!(
        world.claim_monument(1, MONUMENT),
        Err(sf_game::rts::monument::ClaimError::EnemiesNear),
        "the computer player's avatar stands at the stone"
    );
    let _ = ai;
}
