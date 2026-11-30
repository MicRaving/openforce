// SPDX-License-Identifier: GPL-3.0-or-later
//! The Dark One freezes the avatar (EFFECT-01-13): Greyfell headless from a new game as the app
//! builds it; after the opening the avatar is put near Dark Rohen (npc 2994), whose cutscene
//! (`n2994_CutsceneRohen.lua`, run by the platform script) casts Freeze (spell 280) at the
//! avatar, sets `IcePack` and the freeze flag on it and, at its end, clears both.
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
use sf_game::{Cell, GridPlanner, World};
use sf_scriptapi::ScriptApi;

const DARK_ROHEN: u32 = 2994;

#[test]
fn dark_rohen_freezes_the_avatar_until_he_is_gone() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: no install");
        return;
    };
    let Some(map) = common::corpus_map("map/campaign/000_Greyfell.map") else {
        eprintln!("skipped: no corpus map");
        return;
    };
    let grid = common::greyfell_grid(&install).unwrap();
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let units = common::unit_catalog(&install).unwrap();
    let mut world = World::new(grid, common::job_table(&install));
    world.set_battle_rules(common::battle_rules(&install).unwrap());
    world.handlers.spells = sf_game::spells::SpellCatalog::from_database(&db);
    world.buildings = sf_game::buildings::Buildings::from_map(&doc);
    world.populate_from_map(&doc, &units);
    let at = sf_game::campaign_start_cell(&doc, world.grid.size()).unwrap();
    let mut hero = units.build_avatar(
        &sf_game::AvatarChoice::default(),
        &sf_game::StarterKit::default(),
        at,
    );
    hero.cell = at;
    hero.destination = at;
    let avatar = world.free_slot().unwrap();
    world.insert(avatar, hero);
    world.start_idle(avatar);
    world.units = Some(units);
    let mut api = ScriptApi::new(&install, 63).expect("script host");
    let step = |world: &mut World, api: &mut ScriptApi| {
        world.step(&mut GridPlanner);
        api.pump(world);
        api.take_cutscene_events();
        api.take_dialog();
    };
    // The opening.
    while world.tick < 1400 {
        step(&mut world, &mut api);
    }
    assert!(!api.cutscene().active(), "the opening is over");
    let rohen = world
        .find_npc(DARK_ROHEN)
        .expect("Dark Rohen stands on the map");
    let near = {
        let c = world.figure(rohen).unwrap().cell;
        let sector = world.grid.sector(c);
        (4..=10u16)
            .map(|d| Cell::new(c.x.saturating_sub(d), c.y))
            .find(|n| world.grid.passable(*n) && world.grid.sector(*n) == sector)
            .unwrap()
    };
    if let Some(h) = world.figure_mut(avatar) {
        h.cell = near;
        h.destination = near;
    }
    // Every stretch the avatar is frozen: the spell's hit freezes it for its time (and its thaw
    // clears the flag, as the engine's unfreeze does), the script's flag at step 80 and again at
    // step 125 ("safe") holds it until step 470.
    let mut began = None;
    let mut spans: Vec<(u64, u64)> = Vec::new();
    let mut since: Option<(u64, Cell)> = None;
    let mut icepack = false;
    for _ in 0..1600 {
        step(&mut world, &mut api);
        let t = world.tick;
        let active = api.cutscene().active();
        if active && began.is_none() {
            began = Some(t);
        }
        let f = world.figure(avatar).unwrap();
        let cold = f.has_flag(figure_flags::FREEZED);
        let cell = f.cell;
        match (cold, since) {
            (true, None) => {
                since = Some((t, cell));
                // A walk order while frozen: nothing moves.
                world.order_walk(avatar, Cell::new(near.x + 3, near.y), true);
            }
            (true, Some((_, at))) => assert_eq!(cell, at, "frozen in place at {t}"),
            (false, Some((from, _))) => {
                spans.push((from, t));
                since = None;
            }
            (false, None) => {}
        }
        if cold {
            icepack |= api.cutscene().has_effect(avatar, "IcePack", t);
        }
        if began.is_some() && !active {
            break;
        }
    }
    let began = began.unwrap();
    eprintln!("Rohen's cutscene from {began}, the avatar frozen {spans:?}");
    assert!(!spans.is_empty(), "the avatar was frozen");
    let longest = spans.iter().map(|(a, b)| b - a).max().unwrap();
    assert!(
        longest > 200,
        "the script holds the avatar for the dialogue: {spans:?}"
    );
    assert!(
        spans[0].0 < began + 100,
        "frozen soon after the begin: {spans:?}"
    );
    assert!(since.is_none(), "thawed at the end");
    assert!(
        icepack,
        "the IcePack effect is on the avatar while it is frozen"
    );
    // Dark Rohen is gone.
    assert!(world
        .find_npc(DARK_ROHEN)
        .is_none_or(|s| World::is_released(world.figure(s).unwrap())));
}
