// SPDX-License-Identifier: GPL-3.0-or-later
//! The tutorial's goblin attack wave (`script/p78/n3358.lua`, state 12.a): once the door script
//! has opened door 3334 the eight goblins (npcs 3659..=3666) `Goto` the settlement. Playtest
//! finding F9: they stayed idle in job 42.
//!
//! Skips when the install or the corpus map is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use sf_game::{Cell, Figure, GridPlanner, MapGrid, World};
use sf_scriptapi::ScriptApi;

const WAVE: std::ops::RangeInclusive<u32> = 3659..=3666;

fn start() -> Option<(World, ScriptApi)> {
    let install = common::install_root()?;
    common::corpus_root()?;
    let path = common::corpus_map("map/campaign/tutorial.map")?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let doc = sf_map::MapDocument::load(&path).ok()?;
    let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).ok()?;
    let mut world = World::new(grid, common::job_table(&install));
    let platform = sf_game::CampaignTables::from_database(&db)
        .platform_of_map(&path.to_string_lossy())
        .unwrap_or(0);
    assert_eq!(platform, 78, "the tutorial is platform 78");
    world.platform = platform;
    world.footprints = Some(Arc::new(footprints));
    world.place_campaign_objects(&doc);
    world.buildings = sf_game::buildings::Buildings::from_map(&doc);
    world.init_rts(
        &doc,
        Some(Arc::new(sf_game::rts::RtsCatalog::from_database(&db))),
        None,
    );
    world.loot.catalog = Some(sf_game::LootCatalog::from_database(&db));
    let units = Arc::new(sf_game::units::UnitCatalog::from_database(&db));
    world.units = Some(units.clone());
    world.set_battle_rules(sf_game::BattleRules::from_database(&db));
    world.enable_creature_ai();
    world.populate_from_map(&doc, &units);
    let slot = world.free_slot()?;
    let mut avatar = Figure {
        owner: 1,
        cell: Cell::new(300, 300),
        ..Figure::default()
    };
    avatar.job.task = sf_game::figure::KIND_AVATAR;
    avatar.stats.life.base = 1000;
    world.insert(slot, avatar);
    let mut api = ScriptApi::new(&install, platform).ok()?;
    api.load_with(
        &sf_scriptapi::loader::figures_of(&world),
        &sf_scriptapi::loader::object_scripts_of(&world),
    );
    Some((world, api))
}

fn step(world: &mut World, api: &mut ScriptApi, ticks: u64) {
    let end = world.tick + ticks;
    while world.tick < end {
        world.step(&mut GridPlanner);
        api.pump(world);
        api.take_cutscene_events();
        api.take_dialog();
    }
}

fn cells(world: &World) -> Vec<(u32, Option<Cell>)> {
    WAVE.map(|npc| {
        (
            npc,
            world
                .find_npc(npc)
                .and_then(|s| world.figure(s))
                .map(|f| f.cell),
        )
    })
    .collect()
}

/// The playtest's two crossbow towers of state 11.n, on the goblins' road (`rts` placement with
/// the cost given, as a finished build would leave the stock).
fn towers(world: &mut World) {
    for cell in [Cell::new(222, 198), Cell::new(217, 198)] {
        let def = world
            .rts
            .catalog
            .as_ref()
            .and_then(|c| c.buildings.get(&13).cloned())
            .expect("crossbow tower definition");
        let side = sf_game::rts::goods::side_of_race(def.race);
        for (good, amount) in &def.cost {
            world
                .rts
                .stocks
                .get_mut(1)
                .add(side, *good, u32::from(*amount));
        }
        world
            .place_building(1, 13, cell, 0, &[])
            .expect("the tower fits");
    }
}

fn distance(a: Cell, b: Cell) -> u16 {
    a.x.abs_diff(b.x).max(a.y.abs_diff(b.y))
}

/// F9: state 11.n's text flow sets the tip and `OpenDoor3334`; the door script (`n3334.lua`,
/// `OnPortalEvent`) opens the gate and sets `Door3334NowOpen`; state 12.a (needs the info text)
/// then orders the eight `Goto{Range = 15, GotoContinous}`. Every goblin ends within its range of
/// the settlement cell, through the door the chain opened.
#[test]
fn the_goblins_run_for_the_settlement_when_the_door_opens() {
    let Some((mut world, mut api)) = start() else {
        return;
    };
    towers(&mut world);
    step(&mut world, &mut api, 50);
    let before = cells(&world);
    assert!(
        before
            .iter()
            .all(|(_, c)| c.is_some_and(|c| c.y > 220 || c.x > 244)),
        "the wave starts behind the door: {before:?}"
    );
    // The tutorial's flow state in front of 12.a's text flow (door 3334, tip TutInfo135).
    assert!(api.force_state("_NPC_3358", "Tutorial#62"));
    // The screen shows the tip the state sets (the app's `info_text_active`).
    api.client_mut().info_text_active = true;
    step(&mut world, &mut api, 600);
    assert_eq!(
        api.global_flag("gfOpenDoor3334"),
        Some(1),
        "the text flow sets it"
    );
    assert_eq!(
        api.global_flag("gfDoor3334NowOpen"),
        Some(1),
        "the door script answers"
    );
    assert!(
        api.fired()
            .iter()
            .any(|f| f.npc == 3358 && f.to.ends_with("Tutorial#63")),
        "state 12.a never fired"
    );
    let settlement = Cell::new(204, 208);
    for (npc, cell) in cells(&world) {
        let cell = cell.unwrap_or_else(|| panic!("goblin {npc} is gone"));
        assert!(
            distance(cell, settlement) <= 15,
            "goblin {npc} stands at {cell:?}, far from the settlement"
        );
    }
}

fn lev_life(world: &World) -> (u32, u32) {
    let fig = world
        .find_npc(3326)
        .and_then(|s| world.figure(s))
        .expect("Lev stands on the map");
    (
        u32::from(fig.stats.life.current() as u16),
        u32::from(fig.stats.life.max()),
    )
}

/// F4: the intro cutscene (`n0_CutsceneTutIntro.lua:205`) sets Lev to 1 life after raising
/// `TutorialIntroCutSceneIsOver`; `n0.lua`'s bleeding rule (`OnEvent`, every 5 ticks) then sets him
/// back to 2 whenever he is below 10 %, and `StopLevBleeding` needs him at 10 % or more, which the
/// engine's regeneration (`regen`, 0x0070116A: `Sta * level / 150 + 1` per 64 ticks) never gives
/// him between two resets. So he stays at death's door until the player heals him - for 6000
/// ticks here, as in the live app (probe `figure.17.life`: 2 of 81 at tick 5730).
#[test]
fn lev_is_held_at_death_s_door_until_he_is_healed() {
    let Some((mut world, mut api)) = start() else {
        return;
    };
    let mut wounded_since = None;
    let mut highest = 0;
    for _ in 0..120 {
        step(&mut world, &mut api, 50);
        let (life, max) = lev_life(&world);
        if wounded_since.is_none() && life * 10 < max {
            wounded_since = Some(world.tick);
        }
        if wounded_since.is_some() {
            highest = highest.max(life);
        }
    }
    let since = wounded_since.expect("the intro wounds Lev");
    println!("Lev wounded from t{since}, highest life afterwards {highest}");
    let (life, max) = lev_life(&world);
    assert!(
        life * 10 < max,
        "Lev is still below 10 % at t{} ({life}/{max})",
        world.tick
    );
    assert!(
        highest * 10 < max,
        "Lev never rose to 10 % ({highest}/{max})"
    );
}
