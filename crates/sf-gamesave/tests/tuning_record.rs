// SPDX-License-Identifier: GPL-3.0-or-later
//! The save's tuning record (round 47, second pass): the mods and the rules hash ride in the
//! OpenForce extras image; a default world writes none, and a load under other rules can warn.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use sf_game::loot::LootCatalog;
use sf_game::{JobTable, MapGrid, Rules, World};
use std::path::Path;

fn flat_world() -> World {
    World::new(MapGrid::flat(32), JobTable::from_millis(&[]))
}

fn rules(text: &str) -> Rules {
    let resolution = sf_config::resolve(&[sf_config::Layer::of_mod(
        "balance",
        Path::new("mods/balance"),
        text.to_string(),
    )]);
    assert!(
        resolution.diagnostics.is_empty(),
        "{:?}",
        resolution.diagnostics
    );
    Rules::from_config(&resolution.config)
}

#[test]
fn a_default_world_records_nothing() {
    let world = flat_world();
    assert!(sf_gamesave::extras::capture(&world).is_empty());
}

#[test]
fn a_modded_world_records_its_mods_and_rules_hash() {
    let mut world = flat_world();
    let mine = rules("combat.engaged_aggro = 9000\n");
    assert!(!mine.is_default());
    world.apply_tuning(
        mine,
        vec!["balance".to_string()],
        "0123456789abcdef".to_string(),
    );
    let image = sf_gamesave::extras::capture(&world);
    assert!(!image.is_empty());

    // A world with the same rules reads the record back.
    let mut loaded = flat_world();
    loaded.apply_tuning(
        mine,
        vec!["balance".to_string()],
        "0123456789abcdef".to_string(),
    );
    let record = sf_gamesave::extras::apply(&mut loaded, &image).unwrap();
    let record = record.expect("the save recorded its tuning");
    assert_eq!(record.mods, vec!["balance".to_string()]);
    assert_eq!(record.rules_hash, mine.hash());
    assert_eq!(record.mods_hash, "0123456789abcdef");
    assert_eq!(record.mismatch(&loaded), None);

    // Under the shipped rules the same save is reported, not refused.
    let mut plain = flat_world();
    let record = sf_gamesave::extras::apply(&mut plain, &image)
        .unwrap()
        .expect("the save recorded its tuning");
    let warning = record.mismatch(&plain).expect("a mismatch is reported");
    assert!(warning.contains("balance"), "{warning}");
    assert!(warning.contains("no mods"), "{warning}");
}

/// The same mod ids and the same rules, but a mod's files changed: the set hash moves, so the
/// save is reported (round 51; `docs/MODS.md` 1).
#[test]
fn a_changed_mod_set_under_the_same_ids_is_reported() {
    let mut world = flat_world();
    let mine = rules("combat.engaged_aggro = 9000\n");
    world.apply_tuning(
        mine,
        vec!["balance".to_string()],
        "0123456789abcdef".to_string(),
    );
    let image = sf_gamesave::extras::capture(&world);

    let mut edited_mod = flat_world();
    edited_mod.apply_tuning(
        mine,
        vec!["balance".to_string()],
        "fedcba9876543210".to_string(),
    );
    let record = sf_gamesave::extras::apply(&mut edited_mod, &image)
        .unwrap()
        .expect("the save recorded its tuning");
    let warning = record
        .mismatch(&edited_mod)
        .expect("an edited mod set is reported");
    assert!(warning.contains("0123456789abcdef"), "{warning}");
    assert!(warning.contains("fedcba9876543210"), "{warning}");
}

#[test]
fn a_changed_rule_changes_the_hash() {
    let a = rules("loot.max_drop_items = 4\n");
    let b = rules("loot.max_drop_items = 5\n");
    assert_ne!(a.hash(), b.hash());
    assert_eq!(a.max_drop_items, 4);
    // The same file twice hashes the same.
    assert_eq!(a.hash(), rules("loot.max_drop_items = 4\n").hash());
}

/// The image still round-trips the world extras it always carried (the loot catalogue is not
/// needed for an empty one).
#[test]
fn the_extras_image_is_still_readable_without_a_record() {
    let mut world = flat_world();
    world.set_pending_respawns(vec![sf_game::campaign::PendingRespawn {
        player: 1,
        due: 42,
        requested: true,
    }]);
    let image = sf_gamesave::extras::capture(&world);
    let mut loaded = flat_world();
    let record = sf_gamesave::extras::apply(&mut loaded, &image).unwrap();
    assert!(record.is_none(), "no mods, default rules: no record");
    assert_eq!(loaded.pending_respawns(), world.pending_respawns());
    let _ = LootCatalog::default;
}
