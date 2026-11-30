// SPDX-License-Identifier: GPL-3.0-or-later
//! The meshes a hero in chest item `ITEM` (default 578) is dressed with. A tool, not a gate.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
use sf_render::{Art, HeroLook};
use std::path::PathBuf;

fn main() {
    let install = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").unwrap());
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    let item: u16 = std::env::var("ITEM")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(578);
    let mut equipment = [0u16; 16];
    equipment[2] = item;
    let fig = sf_game::Figure {
        owner: 1,
        unit_id: 0,
        equipment,
        ..sf_game::Figure::default()
    };
    println!(
        "{:?}",
        art.dress(&fig, HeroLook::default()).map(|r| r.meshes)
    );
}
