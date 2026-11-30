// SPDX-License-Identifier: GPL-3.0-or-later
//! The figure scale rule (FIG-STAT-T4 rule 6) over the real install.
//! Skips without `SPELLFORCE_INSTALL`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::Art;
use std::path::PathBuf;

fn art() -> Option<Art> {
    let install = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    Art::open(&install, &db).ok()
}

#[test]
fn unit_scale_is_data_derived() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    // Avatar is not a unit-table figure: defaults to 1.00.
    assert!(
        (art.unit_scale(0) - 1.0).abs() < 1e-6,
        "avatar {}",
        art.unit_scale(0)
    );

    // Goblin (unit 161): creature Scaling 130 -> the record scale 1.30. Its body item (445,
    // goblin undead) registers the race-101 reference 0.75, but the body slot's own factor is
    // body/body = 1 (0x007DADE0 divides each slot's matrix by its object's reference and
    // multiplies by the body's), so the equipmentscaling does not shrink the body. The old
    // rule multiplied it in and drew the goblin at 0.975 (the owner's "enemies seem too
    // small").
    assert!(
        (art.unit_scale(161) - 1.30).abs() < 1e-4,
        "goblin {}",
        art.unit_scale(161)
    );

    // Wolf (unit 349): creature Scaling 130, body item 411 of race 130 (equipmentscaling 100)
    // -> 1.30 either way.
    assert!(
        (art.unit_scale(349) - 1.30).abs() < 1e-4,
        "wolf {}",
        art.unit_scale(349)
    );

    // A human-shaped titan worker (unit 1099): creature Scaling 90, body item 3185 race 0
    // (no registered reference) -> 0.90.
    assert!(
        (art.unit_scale(1099) - 0.90).abs() < 1e-4,
        "worker {}",
        art.unit_scale(1099)
    );

    // A dwarf worker (unit 394): creature Scaling 80, body item 2454 race 0 -> 0.80. The old
    // rule multiplied the creature race's equipmentscaling (race 135: 80 %) in: 0.64.
    assert!(
        (art.unit_scale(394) - 0.80).abs() < 1e-4,
        "dwarf worker {}",
        art.unit_scale(394)
    );

    // A troll (unit 447): creature Scaling 100, body item 2734 race 0 -> 1.00. The old rule
    // multiplied the creature race's equipmentscaling (race 141: 145 %) in: 1.45.
    assert!(
        (art.unit_scale(447) - 1.0).abs() < 1e-4,
        "troll {}",
        art.unit_scale(447)
    );

    // A lava golem (unit 22): creature Scaling 100, body item 446 of race 103 (equipmentscaling
    // 200) -> 1.00. The old rule multiplied it in: 2.0.
    assert!(
        (art.unit_scale(22) - 1.0).abs() < 1e-4,
        "golem {}",
        art.unit_scale(22)
    );

    // A skeleton leader (unit 148): creature Scaling 100, body item 2542 race 0 -> 1.00. The
    // old rule multiplied the creature race's equipmentscaling (race 114: 85 %) in: 0.85.
    assert!(
        (art.unit_scale(148) - 1.0).abs() < 1e-4,
        "skeleton leader {}",
        art.unit_scale(148)
    );
}

#[test]
fn a_hero_rig_npc_is_scaled_by_its_record_alone() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    // The Greyfell messenger (unit 1148, npc 2916) wears the hero rig's chain-cloth chest
    // (`sql_item` 569, race 0). His record scale is the creature row's Scaling (100) -> 1.0.
    // (Before the record-scale rule the whole figure was multiplied by the creature race's
    // equipmentscaling — race 152: 80 % — which the owner saw as "the messenger is far too
    // small"; the anim-r38 fix special-cased hero-rig bodies to the same 1.0.)
    assert!(
        (art.unit_scale(1148) - 1.0).abs() < 1e-4,
        "messenger {}",
        art.unit_scale(1148)
    );
    // Creature Scaling still applies: Gabar (1083) 0.9, Sartarius (1106) 1.1.
    assert!((art.unit_scale(1083) - 0.9).abs() < 1e-4);
    assert!((art.unit_scale(1106) - 1.1).abs() < 1e-4);
}

#[test]
fn equipment_is_normalised_to_the_body_race() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    // The messenger (body item 569, race 0 -> reference 100) wields the skeleton shortsword
    // (item 367, race 114 -> reference 85): the sword draws at 100/85 of its authored size
    // (0x007DADE0's fdivr), so a race's equipment keeps its size on any body.
    let recipe = art.recipe(1148).expect("the messenger has a model");
    assert_eq!(recipe.body_scale, 100, "body_scale {:?}", recipe);
    let sword = recipe
        .attachments
        .iter()
        .find(|a| a.mesh == "equipment_weapon_skeleton_shortsword")
        .expect("the messenger wears the shortsword");
    assert_eq!(sword.item_scale, 85, "item_scale {sword:?}");

    // A goblin (body item 445, race 101 -> reference 75) with a race-0 item would draw it at
    // 75 %; its own weapon slot holds item 391 (race 0 -> reference 100).
    let recipe = art.recipe(161).expect("the goblin has a model");
    assert_eq!(recipe.body_scale, 75, "body_scale {:?}", recipe);
}
