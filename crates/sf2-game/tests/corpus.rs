// SPDX-License-Identifier: GPL-3.0-or-later
//! Corpus test (`SF2-WORLD-BLOCK`): the blocking grid derived from material, flag and palette equals
//! the world's stored 1-bit grid on the measured share of the 112 Gold maps - 106 exact, the rest
//! within 774 cells of 24.2 M. Heavy: it walks every map. Skips without `SPELLFORCE2_INSTALL`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf2_game::BlockGrid;

#[test]
#[ignore = "heavy: reads all 112 maps of the install and derives their blocking grids, about 5 s plus the PAK mount"]
fn the_derived_blocking_grid_matches_the_stored_one_on_the_measured_share() {
    let Ok(raw) = std::env::var("SPELLFORCE2_INSTALL") else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL");
        return;
    };
    let install = PathBuf::from(raw);
    if !install.is_dir() {
        return;
    }
    let mut mount = sf2_pak::Mount::new();
    for dir in ["base/pak", "addon1/pak", "addon2/pak", "pak"] {
        let path = install.join(dir);
        if path.is_dir() {
            mount.mount_dir(&path).unwrap();
        }
    }
    mount.mount_loose(&install);
    let keys: Vec<&str> = mount
        .keys()
        .into_iter()
        .filter(|key| key.to_ascii_lowercase().ends_with(".map"))
        .collect();
    assert_eq!(keys.len(), 112);
    let mut exact = 0usize;
    let mut disagree = 0usize;
    let mut cells = 0usize;
    for key in keys {
        let image = mount.read(key).unwrap();
        let map = sf2_map::Map::parse(&image).unwrap();
        let record = sf2_map::WorldRecord::parse(map.chunk(1000).unwrap().raw()).unwrap();
        let derived = BlockGrid::from_record(&record).expect("material and flag maps");
        let (same, total) = derived.agreement(&record.grids()[0]);
        cells += total;
        disagree += total - same;
        if same == total {
            exact += 1;
        }
    }
    eprintln!("{exact} of 112 maps exact, {disagree} of {cells} cells differ");
    assert!(exact >= 106, "{exact} maps exact");
    assert!(disagree <= 774, "{disagree} cells differ");
}
