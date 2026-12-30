// SPDX-License-Identifier: GPL-3.0-or-later
//! How a figure is dressed (FIG-STAT-T4) over the real install. Skips without
//! `SPELLFORCE_INSTALL`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::figure::Weapon;
use sf_game::Figure;
use sf_render::{Art, ClipKind, FigureModel, HeroLook, Mount};
use std::path::PathBuf;

fn art() -> Option<Art> {
    let install = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    Art::open(&install, &db).ok()
}

fn avatar(slots: &[(usize, u16)], kind: u16) -> Figure {
    let mut equipment = [0u16; 16];
    for (slot, item) in slots {
        equipment[*slot] = *item;
    }
    Figure {
        equipment,
        melee: Weapon {
            kind,
            ..Weapon::default()
        },
        ..Figure::default()
    }
}

#[test]
fn the_default_hero_wears_its_robe_head_and_dagger() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    // T-001's kit: dagger 684 in slot 1, apprentice robe 578 in slot 2.
    let hero = avatar(&[(1, 684), (2, 578)], 3);
    let recipe = art.dress(&hero, HeroLook::default()).unwrap();
    assert_eq!(recipe.animset, "figure_hero_male");
    assert_eq!(
        recipe.meshes,
        [
            "figure_hero_male_robe_simplelinen_grey",
            "figure_hero_male_head_beard_brown"
        ],
        "a robe adds the head only"
    );
    assert_eq!(recipe.attachments.len(), 1);
    assert_eq!(recipe.attachments[0].mount, Mount::RightHand);
    assert_eq!(
        recipe.attachments[0].mesh,
        "equipment_weapon_darkelf_dagger"
    );
}

#[test]
fn the_creation_head_and_sex_choose_the_meshes() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let naked = avatar(&[], 0);
    let head5 = art
        .dress(
            &naked,
            HeroLook {
                head: 5,
                female: false,
            },
        )
        .unwrap();
    assert_eq!(
        head5.meshes,
        [
            "figure_hero_male_chest_naked",
            "figure_hero_male_legs_naked",
            "figure_hero_male_head_ironheart_brown"
        ]
    );
    let woman = art
        .dress(
            &naked,
            HeroLook {
                head: 5,
                female: true,
            },
        )
        .unwrap();
    assert_eq!(woman.animset, "figure_hero_female");
    assert_eq!(
        woman.meshes,
        [
            "figure_hero_female_chest_naked",
            "figure_hero_female_legs_naked",
            "figure_hero_female_head_whitelonghair"
        ]
    );
}

#[test]
fn a_fighter_hangs_helmet_sword_and_shield_on_their_bones() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    // Helmet 343, hero sword 31, plate chest 385, shield 73, leather legs 528.
    let fighter = avatar(&[(0, 343), (1, 31), (2, 385), (3, 73), (5, 528)], 4);
    let recipe = art.dress(&fighter, HeroLook::default()).unwrap();
    let mounts: Vec<Mount> = recipe.attachments.iter().map(|a| a.mount).collect();
    assert_eq!(mounts, [Mount::Head, Mount::RightHand, Mount::LeftForearm]);
    assert!(recipe.grip.shield);
    assert_eq!(recipe.grip.weapon, 4);
    assert_eq!(recipe.meshes[0], "figure_hero_male_chest_plate_silver");
    assert!(recipe.meshes[1].contains("_legs_leather"));
    // The shield changes the blow: the sword-and-shield movie ships for the hero set.
    let model = FigureModel::load(&art, &recipe).unwrap();
    // The library answers a blow alone: the row it plays is loaded, no clip found by name beside
    // it, and asking for "the attack" gives that row.
    let strike = model.blow_kind(false, false, None).unwrap();
    assert!(matches!(strike, ClipKind::Movie(_)), "{strike:?}");
    assert!(model.clip_kinds().contains(&strike));
    for by_name in [ClipKind::Attack, ClipKind::Aim, ClipKind::Shoot] {
        assert!(!model.clip_kinds().contains(&by_name), "{by_name:?}");
    }
    assert_eq!(model.clip(ClipKind::Attack).unwrap().0, strike);
    let bare = avatar(&[(1, 31), (2, 385), (5, 528)], 4);
    let bare_recipe = art.dress(&bare, HeroLook::default()).unwrap();
    assert!(!bare_recipe.grip.shield);
    let a = model.clip(ClipKind::Attack).unwrap().1.duration;
    let b = FigureModel::load(&art, &bare_recipe)
        .unwrap()
        .clip(ClipKind::Attack)
        .unwrap()
        .1
        .duration;
    assert!(a > 0.0 && b > 0.0);
}

#[test]
fn the_tower_garrison_shooter_wears_the_invisible_body() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    // Unit 833 ("Unit Human TowerCrossbow (DO NOT PLACE)"): a crossbow with no mesh in slot 1
    // and body item 2323, whose mesh is the engine's transparent placeholder. It resolves to a
    // model (nothing shows), not to the owner-coloured marker box a missing recipe falls back to.
    let shooter = Figure {
        unit_id: 833,
        ..Figure::default()
    };
    let recipe = art.dress(&shooter, HeroLook::default()).unwrap();
    assert_eq!(recipe.meshes, ["system_element_invis"]);
    assert!(recipe.attachments.is_empty());
    let model = FigureModel::load(&art, &recipe).unwrap();
    assert_eq!(model.mesh.triangle_count(), 1);
    assert_eq!(model.materials.len(), 1);
    assert_eq!(
        model.materials[0].base_color[3], 0.0,
        "the placeholder's opacity is zero: it draws nothing"
    );
}

/// npc-r41: the creature row's FEMALE flag (2005 `Flags` bit 0) dresses a unit-table unit in the
/// female meshes; before the fix every NPC fell back to the male ones.
#[test]
fn female_creature_units_wear_the_female_meshes() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let mut female_bodies = 0;
    for unit in [
        188u16, 454, 455, 465, 468, 469, 474, 627, 628, 630, 648, 678, 721, 790,
    ] {
        let figure = Figure {
            unit_id: unit,
            ..Figure::default()
        };
        let Some(recipe) = art.dress(&figure, HeroLook::default()) else {
            continue;
        };
        println!("unit {unit}: {} / {:?}", recipe.animset, recipe.meshes);
        if recipe.meshes.iter().any(|m| m.contains("_female_")) {
            female_bodies += 1;
            assert_eq!(recipe.animset, "figure_hero_female", "unit {unit}");
        }
    }
    assert!(female_bodies > 0, "no female unit got a female body");
}

/// FIG-STAT-T12 and RENDER-06-I6: the whole-figure ghost (unit 2725, item 7405) keeps
/// its row's `figure_hero_female` library, whose 88-track clips fit its 88 bones; and no shipped
/// figure's own library is shorter than a part's skeleton, so the new ordinal rule changes no
/// shipped figure's binding.
#[test]
fn the_ghost_body_plays_its_rows_female_library() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let ghost = Figure {
        unit_id: 2725,
        ..Figure::default()
    };
    let recipe = art.dress(&ghost, HeroLook::default()).unwrap();
    assert_eq!(recipe.meshes, ["figure_npc_uru_ghost"]);
    assert_eq!(recipe.animset, "figure_hero_female");
    let model = FigureModel::load(&art, &recipe).unwrap();
    assert!(model.short_clips().is_empty(), "{:?}", model.short_clips());
    let bind = model.pose(None, 0.0, 0.0);
    let walk = model.pose(Some(ClipKind::Walk), 0.3, 0.0);
    let moved = bind
        .iter()
        .zip(&walk)
        .any(|(a, b)| (a.position[0] - b.position[0]).abs() > 0.05);
    assert!(
        moved,
        "the walk poses the body (it stood in the bind pose before)"
    );
}

/// FIG-STAT-T4 rule 8d: the avatar is no exception to the whole-figure rule. Item 2644 (category 1,
/// sub-category 11, the Blade Principal) in the chest slot is the whole figure, in its own library,
/// with no naked parts under it and no creation head over it.
#[test]
fn an_avatar_in_a_whole_figure_body_is_that_body_alone() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    for female in [false, true] {
        let look = HeroLook { head: 1, female };
        let recipe = art.dress(&avatar(&[(2, 2644)], 0), look).unwrap();
        assert_eq!(recipe.meshes, ["figure_npc_blade_principal"]);
        assert_eq!(recipe.animset, "figure_npc_blade_principal");
        let model = FigureModel::load(&art, &recipe).unwrap();
        // The body stands on the ground in its idle (it lay at the hero's feet on the hero's
        // clips, and floated over the hero before that).
        let idle = model.pose(Some(ClipKind::Idle), 0.0, 0.0);
        let low = idle.iter().map(|v| v.position[1]).fold(f32::MAX, f32::min);
        let high = idle.iter().map(|v| v.position[1]).fold(f32::MIN, f32::max);
        assert!((-0.3..0.3).contains(&low), "lowest point {low}");
        assert!(high > 1.5, "highest point {high}");
    }
}

/// FIG-STAT-T4 8d: a garment whose row names no woman's mesh (3310, legs 3314), or the man's again
/// (3390), dresses a woman in the woman's mesh the install ships; a man keeps the row's.
#[test]
fn a_garment_without_a_womans_row_wears_the_womans_mesh() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    for (chest, legs, garment, trousers) in [
        (
            3310,
            3314,
            "chest_chain_plate_dirt_bronze",
            "legs_plate_evil_rusty",
        ),
        (
            3390,
            3389,
            "chest_cloth_padded_lightbrown",
            "legs_cloth_garments_blue",
        ),
    ] {
        let dressed = avatar(&[(2, chest), (5, legs)], 0);
        for (female, sex) in [(true, "female"), (false, "male")] {
            let meshes = art
                .dress(&dressed, HeroLook { head: 1, female })
                .unwrap()
                .meshes;
            assert_eq!(
                meshes[..2],
                [
                    format!("figure_hero_{sex}_{garment}"),
                    format!("figure_hero_{sex}_{trousers}")
                ]
            );
        }
    }
}

/// PICTURE-SMALL / 0x007DADE0: the shipped unit 22 (Merchant Donotbeg, creature 25) wears the
/// orc dagger (item 1128) on its `figure_npc_golem_lava` body (item 446), whose 43-bone rig has
/// no `R Hand weapon` bone. The engine leaves the slot's bone index -1 and draws the dagger in
/// the figure frame raised 3.0 m (the negative-bone branch), not dropped.
#[test]
fn the_lava_golem_merchants_dagger_has_no_hand_bone_and_stands_three_metres_up() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let merchant = Figure {
        unit_id: 22,
        ..Figure::default()
    };
    let recipe = art.dress(&merchant, HeroLook::default()).unwrap();
    assert!(
        recipe
            .attachments
            .iter()
            .any(|a| a.item == 1128 && a.mesh == "equipment_weapon_orc_dagger"),
        "unit 22 wears item 1128: {:?}",
        recipe.attachments
    );
    let model = FigureModel::load(&art, &recipe).unwrap();
    assert!(model.held().iter().any(|h| h.item == 1128));
    let frames = model.held_frames(None, 0.0);
    let (_, origin, rows) = frames
        .iter()
        .find(|f| f.0 == 1128)
        .expect("the dagger's frame");
    assert_eq!(
        origin[2], 3.0,
        "the negative-bone branch lifts the frame 3.0 m"
    );
    assert_eq!(rows[0][0], rows[1][1]);
    assert_eq!(rows[0][0], rows[2][2]);
}
