// SPDX-License-Identifier: GPL-3.0-or-later
//! The `0x35` prefix read as the engine's seat sections (MAP-01-15, src `0x0069B720`): keys 0,
//! 1, 2 carry the versus sections for 2, 3 and 4 teams (a section of `t` teams is `t` groups,
//! one per team, its start points); chunk versions 3 and 4 carry the free game's list (key 3,
//! one group) first. A section whose first count is 0 is that one word and offers nothing.
//!
//! Over every map of the install (`SPELLFORCE_INSTALL`, skipped when unset): the sections fill
//! every prefix exactly; a map with a free game list keeps its seats; a versus map seats every
//! start point of its fullest section, team after team (Ankbrand 4 in 2 teams, Ashvale 6 in 2:
//! lane versus226); every seat is one of the map's `0x37` start points.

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

/// Every shipped versus map (`map\lan`, and the editor's example copy of Blistering Vast): its
/// sections by team limit, each the start-point count of every team in team order (the 14
/// SotP/TBoW maps and the 12 version-2 maps of the census, lane versus226).
type SeatSection = (usize, &'static [usize]);
const VERSUS: [(&str, &[SeatSection]); 27] = [
    // Version 4 (SotP / TBoW), no free game list.
    ("DeathmatchExample-Blistering_Vast", &[(2, &[1, 1])]),
    ("SotP-Ankbrand", &[(2, &[2, 2])]),
    ("SotP-Bloodgate_Fortress", &[(2, &[1, 1])]),
    ("SotP-Carmannon_Hill", &[(2, &[1, 1])]),
    ("SotP-Desert_Cross", &[(2, &[2, 2]), (4, &[1, 1, 1, 1])]),
    ("SotP-Emerald_Isle", &[(2, &[1, 1])]),
    ("SotP-Frozen_Wastes", &[(2, &[2, 2]), (4, &[1, 1, 1, 1])]),
    ("SotP-Tearwater_Valley", &[(2, &[2, 2]), (4, &[1, 1, 1, 1])]),
    ("SotP-The_Barrens", &[(2, &[1, 1])]),
    (
        "SotP-The_White_Kingdom",
        &[(2, &[2, 2]), (4, &[1, 1, 1, 1])],
    ),
    ("SotP-Wildfire_Shores", &[(2, &[1, 1])]),
    ("TBoW-Blistering_Vast", &[(2, &[1, 1])]),
    ("TBoW-Dwarven_Plateau", &[(2, &[1, 1])]),
    ("TBoW-Fallfire_Wastes", &[(2, &[1, 1]), (3, &[1, 1, 1])]),
    ("TBoW-Glacier_Alley", &[(2, &[1, 1])]),
    // Version 2 (ceremony maps), keys 0 and 2 only.
    ("Ashvale", &[(2, &[3, 3])]),
    ("Circle_Of_Fate", &[(2, &[4, 4]), (4, &[2, 2, 2, 2])]),
    ("Dunhan_Glades", &[(2, &[2, 2]), (4, &[1, 1, 1, 1])]),
    ("Glitter_Pass", &[(2, &[2, 2])]),
    ("High_Frontier", &[(2, &[2, 2]), (4, &[1, 1, 1, 1])]),
    ("Iron_Fields", &[(2, &[3, 3])]),
    ("The_Green_Sea", &[(2, &[4, 4]), (4, &[2, 2, 2, 2])]),
    ("The_Pit", &[(2, &[4, 4]), (4, &[2, 2, 2, 2])]),
    ("Whisperling_Swamps", &[(2, &[3, 3])]),
    ("Winddancer_Hills", &[(2, &[3, 3])]),
    ("Winterlight_Peak", &[(2, &[4, 4]), (4, &[2, 2, 2, 2])]),
    (
        "Winterlight_Peak_Special",
        &[(2, &[2, 2]), (4, &[1, 1, 1, 1])],
    ),
];

#[test]
fn every_install_map_reads_as_the_engines_sections_and_the_versus_maps_seat_their_players() {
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
        if !sections.free_game.is_empty() {
            assert_eq!(
                seats,
                old_seats(m),
                "{name}: a free game list keeps its seats"
            );
            assert_eq!(m.effective_version(), 4, "{name}: only v4 has tags");
            unchanged += 1;
            continue;
        }
        assert!(
            sections.versus.iter().all(|groups| groups.is_empty()) || m.effective_version() >= 2
        );
        let Some((_, want)) = VERSUS.iter().find(|(stem, _)| *stem == name) else {
            // A version-1..3 or version-4 map without a versus section: nothing to seat.
            assert!(
                sections.versus.iter().all(|groups| groups.is_empty()),
                "{name}: an unexpected versus map"
            );
            continue;
        };
        // Every listed section is present with its team capacities; absent ones offer nothing.
        for teams in 2..=4usize {
            let want_section = want
                .iter()
                .find(|(t, _)| *t == teams)
                .map(|(_, caps)| *caps);
            let got = sections.section(teams);
            match (want_section, got) {
                (Some(caps), Some(groups)) => {
                    let lens: Vec<usize> = groups.iter().map(|g| g.len()).collect();
                    assert_eq!(lens, caps, "{name}: team capacities at {teams} teams");
                    let seated: Vec<(usize, u16, u16)> = sections
                        .section_seats(teams)
                        .unwrap()
                        .iter()
                        .map(|(team, k)| (*team, k.x, k.y))
                        .collect();
                    let mut at = 0usize;
                    for (team, group) in groups.iter().enumerate() {
                        for k in group.iter() {
                            assert_eq!(seated[at], (team, k.x, k.y), "{name}: team order");
                            at += 1;
                        }
                    }
                    assert_eq!(at, seated.len());
                }
                (None, None) => {}
                _ => panic!("{name}: section for {teams} teams differs"),
            }
        }
        // The seat list: every start point of the fullest section, team after team.
        let fullest = want
            .iter()
            .map(|(t, caps)| (caps.iter().sum::<usize>(), *t, *caps))
            .max_by_key(|(seats, teams, _)| (*seats, *teams))
            .expect("a section");
        assert_eq!(seats.len(), fullest.0, "{name}: seat count");
        let (players, teams) = sections.versus_size().expect("a versus size");
        assert_eq!(
            (players, teams),
            (
                want.iter()
                    .map(|(_, caps)| caps.iter().sum::<usize>())
                    .max()
                    .unwrap(),
                want.iter().map(|(t, _)| *t).max().unwrap()
            ),
            "{name}: the map info's numbers (0x009D98A0)"
        );
        let fullest_seats = m
            .sections()
            .and_then(|s| {
                s.fullest()
                    .map(|(_, groups)| groups.iter().map(|g| g.len()).sum::<usize>())
            })
            .unwrap();
        assert_eq!(m.seats().len(), fullest_seats, "{name}: fullest section");
        // The seats come from the 0x35 prefix alone (0x0069B720, 0x0098FD20). Chunk 0x37 is
        // the map's own start-point record list (0x0069CDE0, MAP-01-P2, UI-01-72) and
        // independent of the seat sections: The_Pit and Ashvale have no 0x37, and
        // Dunhan_Glades has one whose points are not its seats (seat (117, 430)).
        versus_seen.push(name);
    }
    versus_seen.sort();
    versus_seen.dedup();
    eprintln!(
        "{} maps with a prefix, {unchanged} free game maps unchanged, {} versus maps",
        with_prefix,
        versus_seen.len()
    );
    assert!(with_prefix > 100, "only {with_prefix} maps carry a prefix");
    assert_eq!(versus_seen.len(), VERSUS.len(), "{versus_seen:?}");
}

#[test]
fn a_prefix_that_does_not_fill_the_sections_is_refused_and_keeps_the_first_group() {
    let marker = |x| sf_map::Marker {
        x,
        y: 1,
        label_id: 0x418,
        ..Default::default()
    };
    // Version 2: the 2-team section is [1, 1], then one empty word: the 4-team section is
    // missing, so the groups do not fill the sections.
    let short = LightmapPrefix {
        groups: vec![vec![marker(1)], vec![marker(2)], vec![]],
        tagged: false,
        version: 2,
    };
    assert!(short.sections().is_none());
    assert_eq!(short.seats().len(), 1);
    // Version 4, no free-game list: key 0 has two teams of one, keys 1 and 2 are absent.
    let versus = LightmapPrefix {
        groups: vec![vec![], vec![marker(1)], vec![marker(2)], vec![], vec![]],
        tagged: true,
        version: 4,
    };
    let s = versus.sections().expect("fills");
    assert!(s.free_game.is_empty());
    assert_eq!(s.section(2).map(<[&[sf_map::Marker]]>::len), Some(2));
    assert!(s.section(3).is_none());
    assert!(s.section(4).is_none());
    assert_eq!(s.largest_versus().map(|(t, _)| t), Some(2));
    assert_eq!(s.versus_size(), Some((2, 2)));
    let seated: Vec<(usize, u16)> = s
        .section_seats(2)
        .unwrap()
        .iter()
        .map(|(team, k)| (*team, k.x))
        .collect();
    assert_eq!(seated, [(0, 1), (1, 2)]);
    let xs: Vec<u16> = versus.seats().iter().map(|k| k.x).collect();
    assert_eq!(xs, [1, 2]);
    // Version 2: key 0 is two teams of three (Ashvale's shape): 6 players in 2 teams.
    let teams = LightmapPrefix {
        groups: vec![
            vec![marker(1), marker(2), marker(3)],
            vec![marker(4), marker(5), marker(6)],
            vec![],
            vec![],
        ],
        tagged: false,
        version: 2,
    };
    let s = teams.sections().expect("fills");
    assert!(
        s.free_game.is_empty(),
        "versions 1 and 2 carry no key 3 list"
    );
    assert_eq!(s.versus_size(), Some((6, 2)));
    assert_eq!(teams.seats().len(), 6);
    // Version 3: the free game's list comes first like version 4, without tags.
    let coop = LightmapPrefix {
        groups: vec![vec![marker(7), marker(8)], vec![], vec![], vec![]],
        tagged: false,
        version: 3,
    };
    let s = coop.sections().expect("fills");
    assert_eq!(s.free_game.len(), 2);
    assert_eq!(coop.seats().len(), 2);
    assert_eq!(coop.seats().iter().map(|k| k.x).collect::<Vec<_>>(), [7, 8]);
    // Version 4 with a free game list: that list, not a versus section.
    let coop4 = LightmapPrefix {
        groups: vec![vec![marker(7), marker(8)], vec![], vec![], vec![]],
        tagged: true,
        version: 4,
    };
    assert_eq!(coop4.seats().len(), 2);
    assert_eq!(coop4.sections().and_then(|s| s.versus_size()), None);
}
