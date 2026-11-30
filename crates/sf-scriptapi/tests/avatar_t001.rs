// SPDX-License-Identifier: GPL-3.0-or-later
//! The avatar of a loaded save (FIG-STAT-T5): the levelup save's hero is figure 167, found by its
//! figure kind (10), not the first owner-1 figure with unit id 0 (a worker of the player).
//!
//! Skips when the install, the corpus or the T-001 levelup save is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    dead_code
)]

mod common;

use std::path::{Path, PathBuf};

use sf_game::figure::KIND_AVATAR;
use sf_game::spawn::FIGURE_SLOTS;
use sf_gamesave::LoadContext;

const HERO_SLOT: u16 = 167;

fn saves_dir() -> PathBuf {
    let local = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/rig/saves/T-001");
    if local.exists() {
        local
    } else {
        Path::new(r"D:\spellforce_reconstruction\Rust\target\rig\saves\T-001").to_path_buf()
    }
}

#[test]
fn the_levelup_saves_avatar_is_the_hero_not_a_worker() {
    let Some(install) = common::install_root() else {
        println!("skip: the install is absent");
        return;
    };
    let path = saves_dir().join("Grarg~000_Greyfell levelup.sav");
    let Ok(bytes) = std::fs::read(&path) else {
        println!("skip: the levelup save is absent");
        return;
    };
    let corpus = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"D:\spellforce_reconstruction\game_data\unpacked"));
    let read_map = |name: &str| std::fs::read(corpus.join(name.replace('\\', "/"))).ok();
    let cff = install.join("data").join("GameData.cff");
    let footprints = sf_game::footprint::FootprintCatalog::from_database(
        &sf_data::Database::load(&cff).unwrap(),
    );
    let ctx = LoadContext {
        jobs: common::job_table(&install),
        footprints: Some(&footprints),
        map_bytes: &read_map,
    };
    let (world, _) = sf_gamesave::load(&bytes, &ctx).unwrap();

    // The first owner-1 figure with unit id 0 is a worker, not the avatar: the rule the kind
    // replaces.
    let first_unit0 = (1..FIGURE_SLOTS).find(|&i| {
        world
            .figure(i)
            .is_some_and(|f| !f.is_free() && f.owner == 1 && f.unit_id == 0)
    });
    assert_ne!(first_unit0, Some(HERO_SLOT));

    let avatar = world.avatar();
    assert_eq!(avatar, Some(HERO_SLOT));
    let hero = world.figure(HERO_SLOT).unwrap();
    assert_eq!(hero.job.task, KIND_AVATAR);
    assert_eq!(hero.level, 2);
}
