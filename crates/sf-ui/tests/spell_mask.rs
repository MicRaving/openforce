// SPDX-License-Identifier: GPL-3.0-or-later
//! The scroll's spell mask (`ui_item_spellicon_alpha`, a 28 x 28 region of `ui_item4`): a square
//! with cut corners (UI-01-90). Needs `SPELLFORCE_CORPUS`; skips without it.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf_ui::{skin::AlphaMask, AssetLoader, DirSource};

#[test]
fn the_scroll_mask_is_a_square_with_cut_corners() {
    let Some(corpus) = std::env::var_os("SPELLFORCE_CORPUS").map(PathBuf::from) else {
        return;
    };
    let mut loader = AssetLoader::new(DirSource::new(&corpus));
    let mask = AlphaMask::load_region(&mut loader, "ui_item4", (212, 30, 28, 28)).unwrap();
    let tex = loader.texture("ui_item4").unwrap();
    eprintln!(
        "{}x{} {:?} {:?}",
        tex.width(),
        tex.height(),
        tex.texel(226, 43),
        tex.texel(212 + 14, 255 - 212 - 14)
    );
    let at = |x, y| mask.coverage(x, y, 28, 28);
    eprintln!(
        "centre {} corner {} edge {}",
        at(14, 14),
        at(0, 0),
        at(14, 0)
    );
    assert_eq!(at(14, 14), 255);
    assert_eq!(at(0, 0), 0);
    assert_eq!(at(27, 27), 0);
    assert_eq!(at(14, 0), 255);
}
