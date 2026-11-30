// SPDX-License-Identifier: GPL-3.0-or-later
//! The owner's Eloni save (`Aaargh~002_eloni.sav`, copied under `target\eloni-r70\`; game data,
//! never committed; `OPENFORCE_ELONI_SAVE` names another copy). Loaded the way
//! `saves::load_save` and `play::world` load it (RTS state, footprints, battle rules, AI on).
//!
//! The save holds the player's claimed monuments (317,153) and (323,162) and ten buildings, all in
//! sector 20; the bridge camp clan 16 (home (194,293), `Ai.lua` Agressive, `MinimalHomePointCrew`
//! 4) stands at its `MaxClanSize` 35 in sector 133, behind the closed stone gate (278,166): a pool
//! of 4 and ten formed attack waves (AI-01-10). The waves' targets lie only in their own sector
//! (0x0077AB20, 0x0077AE60, 0x0077AD60), so with the gate shut they wait at home (0x0077B200,
//! result 5); once `EloniGateOpen` opens the gate (`n3162.lua`, the key 3178) the sectors join and
//! the waves leave, leaving the pool at home.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::path::PathBuf;
use std::sync::Arc;

use sf_game::figure::figure_flags;
use sf_game::{Cell, GridPlanner, World};
use sf_scriptapi::ScriptApi;

const SAVE: &str = r"D:\spellforce_reconstruction\Rust\target\eloni-r70\owner_eloni.sav";
const CAMP: u8 = 16;
const HOME: Cell = Cell::new(194, 293);
/// `MinimalHomePointCrew` of `AggressiveDefault` (`script/p2/Ai.lua:13`).
const MIN_CREW: u32 = 4;
const GATE: Cell = Cell::new(278, 166);

fn load() -> Option<(World, ScriptApi)> {
    let install = common::install_root()?;
    let bytes = std::fs::read(
        std::env::var_os("OPENFORCE_ELONI_SAVE")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(SAVE)),
    )
    .ok()?;
    let corpus = common::corpus_root()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let catalog = sf_game::footprint::FootprintCatalog::from_database(&db);
    let read_map = |name: &str| std::fs::read(corpus.join(name.replace('\\', "/"))).ok();
    let ctx = sf_gamesave::LoadContext {
        jobs: common::job_table(&install),
        footprints: Some(&catalog),
        map_bytes: &read_map,
    };
    let (mut world, session) = sf_gamesave::load(&bytes, &ctx).ok()?;
    world.platform = 2;
    world.footprints = Some(Arc::new(catalog.clone()));
    let doc = sf_map::MapDocument::load(&corpus.join("map/campaign/002_eloni.map")).ok()?;
    world.init_rts(
        &doc,
        Some(Arc::new(sf_game::rts::RtsCatalog::from_database(&db))),
        Some(Arc::new(catalog)),
    );
    session.apply_rts(&mut world).unwrap();
    world.units = Some(Arc::new(sf_game::units::UnitCatalog::from_database(&db)));
    if world.battle.is_none() {
        world.set_battle_rules(sf_game::BattleRules::from_database(&db));
        world.enable_creature_ai();
    }
    let mut api = ScriptApi::new(&install, 2).unwrap();
    api.load_with(&[], &[]);
    api.import_chunks(&session.script_chunks().unwrap())
        .unwrap();
    Some((world, api))
}

/// The camp's live members and how many stand more than 15 cells from home.
fn camp(world: &World) -> (u32, u32) {
    world
        .figures()
        .filter(|(_, f)| !f.is_free() && !f.has_flag(figure_flags::DEAD) && f.clan == CAMP)
        .map(|(_, f)| sf_game::path::heuristic(f.cell, HOME))
        .fold((0, 0), |(n, far), d| (n + 1, far + u32::from(d > 15)))
}

fn minutes(world: &mut World, api: &mut ScriptApi, n: u64) {
    for _ in 0..n * 600 {
        world.step(&mut GridPlanner);
        api.pump(world);
    }
}

#[test]
#[ignore = "heavy: the owner's Eloni save, 5 game minutes (~20 s release)"]
fn the_bridge_camp_waits_behind_the_gate_and_attacks_once_it_opens() {
    let Some((mut world, mut api)) = load() else {
        eprintln!("skipped: the owner's Eloni save or the install is absent");
        return;
    };
    // What the save holds: the player's monuments and buildings (the app's load restores them).
    let monuments = world
        .rts
        .monuments
        .values()
        .filter(|m| m.owner == 1)
        .count();
    let buildings = world.rts.records.values().filter(|r| r.owner == 1).count();
    assert_eq!((monuments, buildings), (2, 10), "the player's RTS holdings");
    assert_eq!(camp(&world), (35, 0), "the camp at its cap, all home");

    // The gate shut: no target in the camp's sector, the waves wait at home.
    minutes(&mut world, &mut api, 3);
    let shut = camp(&world);
    assert_eq!(shut.1, 0, "a wave left through the closed gate: {shut:?}");

    // The key opens the gate (`n3162.lua`: `SetGlobalFlagTrue{Name = "EloniGateOpen"}`).
    api.set_global_flag("gfEloniGateOpen", true);
    minutes(&mut world, &mut api, 1);
    assert_ne!(
        world.map_objects.at(GATE).map(|o| o.kind),
        Some(2142),
        "the gate did not open"
    );
    assert_eq!(
        world.grid.sector(HOME),
        world.grid.sector(Cell::new(303, 154))
    );
    // A minute on the waves are out; later the fights and the camp's spawns (SCRIPT-01-46)
    // change the numbers.
    let (members, away) = camp(&world);
    println!("after the gate: {members} members, {away} away from home");
    assert!(
        members - away <= MIN_CREW + 2,
        "the camp keeps {} at home, the pool is {MIN_CREW}",
        members - away
    );
    assert!(away >= 25, "only {away} of {members} left home");
}
