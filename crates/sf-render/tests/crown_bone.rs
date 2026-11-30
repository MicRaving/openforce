// SPDX-License-Identifier: GPL-3.0-or-later
//! RENDER-02-17 / EFFECT-01-08: `kDrwBoneCrown` (index 4) is **the bone after `Head`** in the
//! figure's own skeleton. The engine's bone-frame lookup 0x008B6930 branches on the index: for
//! index 4 it looks the bone-name table's entry 3 (`Head`, 0x00D7B348) up and takes the bone one
//! entry after the found index; every other index is its own table name. No shipped skeleton
//! carries a bone named `Crown` (0 of 400 sampled `.bor` files; 229 carry `Head`), so a name
//! lookup never resolves and the effect anchors fell back to a share of the model's height.
//! Skips the `.bor` half without `SPELLFORCE_INSTALL`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::figure::Weapon;
use sf_game::Figure;
use sf_render::effects::eval::{BONE_CROWN, BONE_HEAD, BONE_LOOKUPS};
use sf_render::{Art, BoneLookup, FigureModel, HeroLook, Skeleton};
use std::path::PathBuf;

fn art() -> Option<Art> {
    let install = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    Art::open(&install, &db).ok()
}

/// The default hero (dagger 684 in slot 1, apprentice robe 578 in slot 2): a figure body whose
/// skeleton carries `Head`.
fn hero() -> Figure {
    let mut equipment = [0u16; 16];
    equipment[1] = 684;
    equipment[2] = 578;
    Figure {
        equipment,
        melee: Weapon {
            kind: 3,
            ..Weapon::default()
        },
        ..Figure::default()
    }
}

/// Round 25 (UIG-19): the dialog shot's reference listener head is the hero male's `Head` bone,
/// the body the traced dialog's listener wears (`dialog_shot::HERO_HEAD`, 1.685). The shot
/// builder lifts the eye to that bone (0x007E9BA0 -> 0x0086E120 node 3), and the trace's eye
/// height is what the constant encodes; a figure of another head height moves its own end.
#[test]
fn the_hero_males_head_bone_is_the_dialog_shots_reference() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let recipe = art
        .dress(&hero(), HeroLook::default())
        .expect("the hero dresses");
    let model = FigureModel::load(&art, &recipe).expect("the hero model loads");
    let head = model.bone_points(None, 0.0, &[BoneLookup::Name("Head")])[0]
        .expect("the hero's skeleton carries `Head`");
    let reference = sf_render::cutscene_camera::dialog_shot::HERO_HEAD;
    assert!(
        (f64::from(head[2]) - reference).abs() < 0.01,
        "the hero's Head bone stands {:.3} over its feet, the shot's reference is {reference}",
        head[2]
    );
}

#[test]
fn the_crown_bone_is_the_bone_after_head() {
    // The table row 4 is the name `Crown`, but the anchor resolves that index positionally: entry
    // 3 (`Head`) is looked up and the bone after the found index is taken (0x008B6930).
    assert_eq!(BONE_HEAD, 3);
    assert_eq!(BONE_CROWN, 4);
    assert_eq!(
        BONE_LOOKUPS[usize::from(BONE_CROWN)],
        BoneLookup::After("Head")
    );
    assert_eq!(
        BONE_LOOKUPS[usize::from(BONE_HEAD)],
        BoneLookup::Name("Head")
    );

    // A synthetic name table: the bone right after `Head` in file order wins even though another
    // bone is named `Crown` later. The suffix match is the case-insensitive one every row uses
    // (`Bip01 Head` for `Head`).
    let names = [
        "Bip01 Footsteps",
        "Bip01 Pelvis",
        "Bip01 Spine1",
        "Bip01 Head",
        "Bip01 Hair",
        "Bip01 Crown",
    ];
    assert_eq!(
        BONE_LOOKUPS[usize::from(BONE_CROWN)].index_in(names),
        Some(4),
        "the bone after Head (#4), not the bone named Crown (#5)"
    );
    // Every other index keeps its own name rule.
    assert_eq!(
        BONE_LOOKUPS[usize::from(BONE_HEAD)].index_in(names),
        Some(3)
    );
    assert_eq!(BONE_LOOKUPS[0].index_in(names), Some(0));

    // A skeleton without `Head`: the engine's lookup miss, which the anchor answers with its
    // height share.
    let headless = ["Bip01 Pelvis", "Bip01 Spine1", "Bip01 Hair"];
    assert_eq!(
        BONE_LOOKUPS[usize::from(BONE_CROWN)].index_in(headless),
        None
    );
    // `Head` as the last bone: nothing follows it. The engine would read past the skeleton
    // array; ours takes the miss rather than an out-of-range bone.
    let head_last = ["Bip01 Pelvis", "Bip01 Head"];
    assert_eq!(
        BONE_LOOKUPS[usize::from(BONE_CROWN)].index_in(head_last),
        None
    );

    let Some(art) = art() else {
        eprintln!("skipped the .bor half: no install");
        return;
    };
    let recipe = art
        .dress(&hero(), HeroLook::default())
        .expect("the hero dresses");
    // The body part's own skeleton: the `.bor` of the same stem `FigureModel::load` reads for
    // the first part.
    let stem = recipe.meshes.first().expect("a body mesh");
    let bytes = art
        .read(&format!("animation/{stem}.bor"))
        .expect("the body's `.bor`");
    let skeleton =
        Skeleton::from_bor(&sf_assets::BorDocument::parse(&bytes).expect("a skeleton document"));
    let names: Vec<&str> = skeleton.bones.iter().map(|b| b.name.as_str()).collect();
    let head = names
        .iter()
        .position(|n| n.to_ascii_lowercase().ends_with("head"))
        .expect("the hero's skeleton carries `Head`");
    assert!(head + 1 < names.len(), "a bone follows `{}`", names[head]);
    eprintln!(
        "{stem}: `Head` is bone #{head}, the crown is #{} `{}`",
        head + 1,
        names[head + 1]
    );
    assert_eq!(
        BONE_LOOKUPS[usize::from(BONE_CROWN)].index_in(names.iter().copied()),
        Some(head + 1),
        "the crown is `{}`, the bone after `{}`",
        names[head + 1],
        names[head]
    );
    // The name rule alone never found it: this is the defect the positional rule fixes.
    assert_eq!(
        BoneLookup::Name("Crown").index_in(names.iter().copied()),
        None,
        "no shipped skeleton carries a `Crown` bone"
    );

    // The model anchors the crown on that bone's own position, not on the height share the
    // fallback used.
    let model = FigureModel::load(&art, &recipe).expect("the hero model loads");
    let points = model.bone_points(None, 0.0, &BONE_LOOKUPS);
    let crown = points[usize::from(BONE_CROWN)].expect("the crown resolves to a bone");
    let world = skeleton.world_of_bones([head + 1], |b| skeleton.reference_local(b));
    let p = world[head + 1]
        .expect("the bone is posed")
        .transform_point(sf_render::Vec3::ZERO);
    let bone = [
        p.x * model.scale(),
        p.y * model.scale(),
        p.z * model.scale(),
    ];
    for (a, b) in crown.iter().zip(bone) {
        assert!(
            (a - b).abs() < 1e-3,
            "the crown {crown:?} is bone {}'s own {bone:?}",
            head + 1
        );
    }
    let fallback = model.height() * model.scale();
    assert!(
        (crown[2] - fallback).abs() > 1e-3,
        "the crown stands {crown:?} over the feet, not on the box top {fallback}"
    );
    assert!(
        crown[2] > points[usize::from(BONE_HEAD)].expect("the head resolves")[2],
        "the bone after `Head` is above the head bone"
    );
}
