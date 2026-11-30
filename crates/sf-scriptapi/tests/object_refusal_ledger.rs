// SPDX-License-Identifier: GPL-3.0-or-later
//! STUBS-007: a map-object change the world refuses must reach the error ledger, not vanish.
//! The original's `ChangeObject`/`SetObject` handlers refuse a non-misc or special object, a cell
//! that holds nothing and a cell that is taken (SCRIPT-02-06); a script that meant to open a gate
//! then stays shut, and a playtest must see why. The refusal is a `ScriptApi` warning
//! (`ledger.rs` prints `script_warning`); the pump's own record is tested in
//! `pump::tests::a_refused_object_change_is_kept_for_the_error_ledger`. This file checks the
//! other direction on the real map: Mirraw Thur (p101), whose `n0.lua:290-297` opens the tree
//! blockade with `ChangeObject`, runs its shipped object changes without a refusal - no false
//! positives from the new warning. Skips when the install or the corpus is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use sf_game::{GridPlanner, World};
use sf_scriptapi::ScriptApi;

fn start() -> Option<(World, ScriptApi)> {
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
    Some((world, api))
}

/// The shipped object changes of Mirraw Thur run without a refusal: the new warning names only
/// what the world really refused.
#[test]
fn the_shipped_object_changes_of_mirraw_thur_are_accepted() {
    let Some((mut world, mut api)) = start() else {
        eprintln!("skipped: install or corpus not found");
        return;
    };
    for _ in 0..600u64 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    let refused: Vec<_> = api
        .warnings()
        .iter()
        .filter(|w| w.message.contains("refused"))
        .collect();
    assert!(
        refused.is_empty(),
        "the shipped map's own object changes must be accepted: {refused:?}"
    );
}
