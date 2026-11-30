// SPDX-License-Identifier: GPL-3.0-or-later
//! The `0x35` prefix read as the engine's seat sections (MAP-01-15, src `0x0069B720`): version
//! 1-3 chunks carry sections for 2, 3 and 4 players, version 4 a free-game section first; a
//! section for `p` players is `p` groups, a section whose first count is 0 is that one word.
//!
//! Over every map of the install (`SPELLFORCE_INSTALL`, skipped when unset): the sections fill
//! every prefix exactly; every version 1-3 map and every version-4 map with a free-game list keeps
//! the seats it had (the first group, tracker O5-45 "every v2 map unchanged"); the 14 SotP / TBoW
//! versus maps of `map\lan` - 0 seats before - get one seat per player of their largest versus
//! game, each at a point of the map's own `0x37` start-point list.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_map::{LightmapPrefix, MapDocument};
use std::path::{Path, PathBuf};

fn install() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.join("map").is_dir())
}

fn maps(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in read.filter_map(Result::ok) {
        let path = entry.path();
        if path.is_dir() {
            maps(&path, out);
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("map"))
        {
            out.push(path);
        }
    }
}

/// The seat reading before O5-45: the prefix's first group.
fn old_seats(m: &LightmapPrefix) -> Vec<(u16, u16, u16)> {
    m.groups
        .first()
        .map(|g| g.iter().map(|k| (k.x, k.y, k.label_id)).collect())
        .unwrap_or_default()
}

/// The 14 version-4 versus maps of `map\lan` (plus the editor's example copy of Blistering Vast)
/// and the seat count of their largest versus game, read off the engine's sections
/// (`target\mp-v1\logs\seat_sections.txt`).
const VERSUS_V4: [(&str, usize); 15] = [
    ("DeathmatchExample-Blistering_Vast", 2),
    ("SotP-Ankbrand", 2),
    ("SotP-Bloodgate_Fortress", 2),
    ("SotP-Carmannon_Hill", 2),
    ("SotP-Desert_Cross", 4),
    ("SotP-Emerald_Isle", 2),
    ("SotP-Frozen_Wastes", 4),
    ("SotP-Tearwater_Valley", 4),
    ("SotP-The_Barrens", 2),
    ("SotP-The_White_Kingdom", 4),
    ("SotP-Wildfire_Shores", 2),
    ("TBoW-Blistering_Vast", 2),
    ("TBoW-Dwarven_Plateau", 2),
    ("TBoW-Fallfire_Wastes", 3),
    ("TBoW-Glacier_Alley", 2),
];

#[test]
fn every_install_map_reads_as_the_engines_sections_and_the_versus_maps_get_their_seats() {
    let Some(root) = install() else {
        eprintln!("skip: SPELLFORCE_INSTALL not set");
        return;
    };
    let mut files = Vec::new();
    maps(&root.join("map"), &mut files);
    files.sort();
    let mut with_prefix = 0usize;
    let mut unchanged = 0usize;
    let mut versus_seen = Vec::new();
    for path in &files {
        let Ok(doc) = MapDocument::load(path) else {
            continue;
        };
        let Some(m) = doc.views.lightmap.as_ref().and_then(|l| l.markers.as_ref()) else {
            continue;
        };
        with_prefix += 1;
        let name = path.file_stem().unwrap().to_string_lossy().to_string();
        let sections = m
            .sections()
            .unwrap_or_else(|| panic!("{name}: the groups do not fill the engine's sections"));
        let seats: Vec<(u16, u16, u16)> =
            m.seats().iter().map(|k| (k.x, k.y, k.label_id)).collect();
        if !m.tagged || !sections.free_game.is_empty() {
            assert_eq!(seats, old_seats(m), "{name}: seats changed");
            unchanged += 1;
            continue;
        }
        // A version-4 map without a free-game list.
        let Some((_, want)) = VERSUS_V4.iter().find(|(stem, _)| *stem == name) else {
            assert!(
                seats.is_empty(),
                "{name}: an unexpected version-4 versus map with {} seats",
                seats.len()
            );
            continue;
        };
        assert!(old_seats(m).is_empty(), "{name}: read seats before the fix");
        assert_eq!(seats.len(), *want, "{name}: seat count");
        let (players, groups) = sections.largest_versus().unwrap();
        assert_eq!(players, *want, "{name}: largest versus game");
        assert_eq!(groups.len(), players);
        for (x, y, _) in &seats {
            assert!(
                doc.views
                    .start_points
                    .iter()
                    .any(|p| p.w0 == *x && p.w1 == *y),
                "{name}: seat ({x}, {y}) is not one of the map's 0x37 start points"
            );
        }
        versus_seen.push(name);
    }
    versus_seen.sort();
    versus_seen.dedup();
    eprintln!(
        "{} maps with a prefix, {unchanged} unchanged, {} version-4 versus maps",
        with_prefix,
        versus_seen.len()
    );
    assert!(with_prefix > 100, "only {with_prefix} maps carry a prefix");
    assert_eq!(versus_seen.len(), VERSUS_V4.len(), "{versus_seen:?}");
}

#[test]
fn a_prefix_that_does_not_fill_the_sections_is_refused_and_keeps_the_first_group() {
    let marker = |x| sf_map::Marker {
        x,
        y: 1,
        label_id: 0x418,
        ..Default::default()
    };
    // Version 1-3: the 2-player section is [1, 1], then one empty section: the 4-player one
    // is missing, so the groups do not fill the sections.
    let short = LightmapPrefix {
        groups: vec![vec![marker(1)], vec![marker(2)], vec![]],
        tagged: false,
    };
    assert!(short.sections().is_none());
    assert_eq!(short.seats().len(), 1);
    // Version 4, no free-game list, a 3-player section [1, 1, 1].
    let versus = LightmapPrefix {
        groups: vec![
            vec![],
            vec![],
            vec![marker(1)],
            vec![marker(2)],
            vec![marker(3)],
            vec![],
        ],
        tagged: true,
    };
    let s = versus.sections().expect("fills");
    assert_eq!(s.largest_versus().map(|(p, _)| p), Some(3));
    let xs: Vec<u16> = versus.seats().iter().map(|k| k.x).collect();
    assert_eq!(xs, [1, 2, 3]);
    // Version 4 with a free-game list: that list, as before.
    let coop = LightmapPrefix {
        groups: vec![vec![marker(7), marker(8)], vec![], vec![], vec![]],
        tagged: true,
    };
    assert_eq!(coop.seats().len(), 2);
}
