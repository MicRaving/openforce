// SPDX-License-Identifier: GPL-3.0-or-later
//! Workers are drawn in their race's worker body, not as the hero (RTS-01-07). Skips without
//! `SPELLFORCE_INSTALL`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::Figure;
use sf_render::{Art, HeroLook};
use std::path::PathBuf;

fn art() -> Option<Art> {
    let install = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    Art::open(&install, &db).ok()
}

fn worker(kind: u8, race: u8, employed: bool) -> Figure {
    let mut f = Figure {
        race,
        ..Figure::default()
    };
    f.job.task = kind;
    let body = sf_game::rts::workers::worker_body(f.race);
    sf_game::rts::workers::dress_worker(&mut f, body, employed);
    f
}

#[test]
fn a_worker_wears_the_worker_body() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    // The body items name the mesh stem; the files carry the owner colour's suffix (also the
    // recruit's 83, `figure_human_recruit`), variant 0 `_cold` for a recipe with no owner.
    let recruit = art.recipe(543).unwrap();
    assert_eq!(recruit.meshes, ["figure_human_recruit_cold"]);
    let plain = art
        .dress(&worker(2, 1, false), HeroLook::default())
        .unwrap();
    println!("plain human worker: {plain:?}");
    assert!(plain.meshes.iter().all(|m| !m.starts_with("figure_hero")));
    assert!(plain
        .meshes
        .iter()
        .any(|m| m.starts_with("figure_human_worker")));
    assert_eq!(plain.animset, "figure_human");
    let employed = art.dress(&worker(3, 1, true), HeroLook::default()).unwrap();
    println!("woodcutter: {employed:?}");
    assert!(employed
        .meshes
        .iter()
        .any(|m| m.starts_with("figure_human_worker_advanced")));
    for race in 2..=6 {
        let r = art.dress(&worker(2, race, false), HeroLook::default());
        println!("race {race}: {r:?}");
        assert!(r.is_some_and(|r| r.meshes.iter().all(|m| !m.starts_with("figure_hero"))));
    }
    // The owner's colour picks the body variant (RTS-01-139): team 0 `_cold`, 1 `_warm`,
    // 2 `_warm2`, 3 `_cold2` (object_figure_init.lua's SubVar order).
    for (team, suffix) in [(0u8, "_cold"), (1, "_warm"), (2, "_warm2"), (3, "_cold2")] {
        let mut f = worker(2, 1, false);
        f.owner = 1;
        let r = art
            .dress_colour(&f, HeroLook::default(), team)
            .unwrap_or_else(|| panic!("no dressing for team {team}"));
        let body = format!("figure_human_worker{suffix}");
        assert!(
            r.meshes.contains(&body),
            "team {team} should wear {body}: {r:?}"
        );
    }
    // The recolour is not a worker rule: every category-1, sub-category-13 body takes it, here
    // the recruit row's item 83 for owner 2 on team 2.
    let soldier = Figure {
        unit_id: 543,
        owner: 2,
        ..Figure::default()
    };
    let r = art.dress_colour(&soldier, HeroLook::default(), 2).unwrap();
    assert!(
        r.meshes.iter().any(|m| m == "figure_human_recruit_warm2"),
        "an ordinary unit body takes the owner colour: {r:?}"
    );
    // A hero's body is not a sub-category-13 item: it keeps its one mesh whatever the colour.
    let hero = Figure {
        unit_id: 0,
        owner: 1,
        ..Figure::default()
    };
    let r = art.dress_colour(&hero, HeroLook::default(), 3).unwrap();
    assert!(
        r.meshes
            .iter()
            .all(|m| !m.ends_with("_warm") && !m.ends_with("_warm2") && !m.ends_with("_cold2")),
        "a hero body must not take an owner colour: {r:?}"
    );
}
