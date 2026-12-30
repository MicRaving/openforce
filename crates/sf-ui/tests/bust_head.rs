// SPDX-License-Identifier: GPL-3.0-or-later
//! A dialog bust of a figure with no face head asset renders exactly as it did before the
//! cornea rule (FACE-02-20, ours): the picture's hash is pinned. Skips without the install and
//! the corpus.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf_render::figure_anim::ClipKind;
use sf_render::{FigureModel, Grip, Recipe};

fn env_path(name: &str, default: &str) -> PathBuf {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

fn art() -> Option<sf_render::Art> {
    let install = env_path(
        "SPELLFORCE_INSTALL",
        r"D:\spellforce_reconstruction\game_data\gamefiles_shard",
    );
    let corpus = env_path(
        "SPELLFORCE_CORPUS",
        r"D:\spellforce_reconstruction\game_data\unpacked",
    );
    if !install.join("pak").is_dir() || !corpus.join("mesh").is_dir() {
        println!("skip: install or corpus absent");
        return None;
    }
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    Some(sf_render::Art::open(&install, &db).unwrap())
}

/// FNV-1a over the picture's RGBA bytes.
fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The hash of the hero's idle bust at 160 x 160 in the engine window, no head asset (the
/// process installs none). Re-pinned in r68 (hud-r68, UI-01-117): the engine window is now
/// drawn through 0x00B07A50's perspective look showing 0.9 of the window (before:
/// 5_318_459_412_543_470_714, the orthographic window of FACE-02-20's time); the head-less
/// picture still takes no face-head path. Re-pinned by hud173 (before:
/// 18_179_439_317_735_323_750): the picture was mirrored (UI-01-338) and lit by our own light
/// instead of the engine's portrait light (UI-01-337).
const GOLDEN: u64 = 13_131_204_630_917_462_956;

/// UI-01-119: the dressing says whether the chest's figure object asks for additional skins
/// (a hero chest, a robe, the naked default): unit 21 wears a hero robe, a figure with no chest
/// on a hero body is the naked default, a dwarf militia and a worker wear their own bodies.
#[test]
fn the_dressing_marks_hero_bodies() {
    let Some(art) = art() else {
        return;
    };
    assert!(art.recipe(21).unwrap().additional_skins, "unit 21's robe");
    assert!(!art.recipe(1035).unwrap().additional_skins, "dwarf militia");
    let naked = sf_game::Figure {
        owner: 1,
        ..sf_game::Figure::default()
    };
    let recipe = art.dress(&naked, sf_render::HeroLook::default()).unwrap();
    assert!(
        recipe.additional_skins,
        "the naked default: {:?}",
        recipe.meshes
    );
    let mut equipment = [0u16; 16];
    equipment[2] = sf_game::rts::workers::worker_body(1).unwrap().0;
    let mut worker = sf_game::Figure {
        owner: 1,
        race: 1,
        equipment,
        ..sf_game::Figure::default()
    };
    worker.job.task = sf_game::rts::task::WORKER;
    let recipe = art.dress(&worker, sf_render::HeroLook::default()).unwrap();
    assert!(!recipe.additional_skins, "a worker: {:?}", recipe.meshes);
}

#[test]
fn a_hero_without_a_head_asset_renders_as_before() {
    let Some(art) = art() else {
        return;
    };
    let recipe = Recipe {
        meshes: vec![
            "figure_hero_male_chest_naked".into(),
            "figure_hero_male_head_bald".into(),
            "figure_hero_male_legs_naked".into(),
        ],
        animset: "figure_hero_male".into(),
        attachments: Vec::new(),
        carry: Vec::new(),
        grip: Grip::default(),
        body_scale: 100,
        select_size: 100, // `hero` in the library's ShadowSize table
        additional_skins: true,
    };
    let model = FigureModel::load(&art, &recipe).unwrap();
    assert!(model.face_head().is_none(), "no provider: no head asset");
    let yaw = std::f32::consts::FRAC_PI_2;
    let bust = sf_ui::Bust::from_pose_art(&model, &art, Some(ClipKind::Idle), 0.0, yaw);
    let view = bust.framing(1.0, sf_ui::bust::ENGINE_WINDOW);
    let pic = bust.render(160, 160, view, false).unwrap();
    let got = fnv(pic.rgba8());
    eprintln!("bust hash {got}");
    assert_eq!(got, GOLDEN);
}

/// UI-01-338: a portrait is not mirrored. The start kit's dagger hangs in the right hand, which
/// stands on the screen's left when the figure looks at the viewer, as the original's doll has it
/// (`Screenshots/characterinfo_original.png`).
#[test]
fn the_dolls_weapon_hand_is_on_the_screens_left() {
    let Some(art) = art() else {
        return;
    };
    let doll = |dagger: u16| {
        let mut equipment = [0u16; 16];
        (equipment[1], equipment[2]) = (dagger, 578);
        let figure = sf_game::Figure {
            equipment,
            ..sf_game::Figure::default()
        };
        let recipe = art.dress(&figure, sf_render::HeroLook::default()).unwrap();
        let model = FigureModel::load(&art, &recipe).unwrap();
        sf_ui::Bust::from_pose_art(
            &model,
            &art,
            Some(ClipKind::Idle),
            0.0,
            std::f32::consts::FRAC_PI_2,
        )
        .with_view(267, 245)
        .render(534, 586, sf_ui::bust::ENGINE_DOLL, false)
        .unwrap()
    };
    let (armed, bare) = (doll(684), doll(0));
    let blade: Vec<u32> = (0..586)
        .flat_map(|y| (0..534).map(move |x| (x, y)))
        .filter(|(x, y)| armed.pixel(*x, *y) != bare.pixel(*x, *y))
        .map(|(x, _)| x)
        .collect();
    if let Some(out) = std::env::var_os("DOLL_OUT") {
        sf_render::write_png(std::path::Path::new(&out), &armed.clone().into_frame()).unwrap();
    }
    assert!(blade.len() > 50, "the dagger shows: {}", blade.len());
    let mean = blade.iter().sum::<u32>() / u32::try_from(blade.len()).unwrap();
    assert!(mean < 230, "the dagger's middle is at x {mean} of 534");
}
