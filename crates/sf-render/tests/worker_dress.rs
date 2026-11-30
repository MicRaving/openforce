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
    let body = f.race;
    sf_game::rts::workers::dress_worker(&mut f, body, employed);
    f
}

#[test]
fn a_worker_wears_the_worker_body() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    // The body items name the mesh stem; the files carry the climate suffix (also the
    // recruit's 83, `figure_human_recruit`).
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
}
