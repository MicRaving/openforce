// SPDX-License-Identifier: GPL-3.0-or-later
//! HINTS-01-04: which platform solves which quest, read from the install's own compiled scripts.
//! Corpus test: it skips without an install.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::BTreeSet;

use sf_scriptapi::files::ScriptFiles;
use sf_scriptapi::questmaps::solve_maps;
use sf_scriptapi::quests::QuestTree;

#[test]
fn the_shipped_scripts_answer_for_most_quests_on_several_maps() {
    let Some(install) = common::install_root() else {
        eprintln!("skip: no SPELLFORCE_INSTALL");
        return;
    };
    let files = ScriptFiles::open(&install).unwrap();
    let started = std::time::Instant::now();
    let maps = solve_maps(&files);
    eprintln!(
        "{} quests in {} ms",
        maps.len(),
        started.elapsed().as_millis()
    );
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let tree = QuestTree::from_database(&db);
    // Greyfell's "To Greyfell" (424) and its first step are solved on Greyfell (63); the quest of
    // QUEST-01-4's `QuestSolve{247}` is solved by a platform script too, not only by a patch.
    assert_eq!(maps.get(&424), Some(&BTreeSet::from([63])));
    assert_eq!(maps.get(&425), Some(&BTreeSet::from([63])));
    assert_eq!(maps.get(&446), Some(&BTreeSet::from([1, 63])));
    assert_eq!(maps.get(&12), Some(&BTreeSet::from([1, 11])));
    assert_eq!(maps.get(&359), Some(&BTreeSet::from([1])));
    // The brief's gate: of the top-level quests whose steps lie on two or more maps, two thirds
    // at least answer with one to three maps.
    let mut multi = 0;
    let mut answered = 0;
    let tops: Vec<u32> = maps
        .keys()
        .copied()
        .filter(|&q| tree.knows(q) && tree.parent(q).is_none())
        .collect();
    for q in tops {
        let mut steps = vec![q];
        let mut at = 0;
        while let Some(&s) = steps.get(at) {
            steps.extend(
                tree.children(s)
                    .iter()
                    .copied()
                    .filter(|c| !steps.contains(c))
                    .collect::<Vec<_>>(),
            );
            at += 1;
        }
        let all: BTreeSet<u32> = steps
            .iter()
            .filter_map(|s| maps.get(s))
            .flatten()
            .copied()
            .collect();
        if all.len() < 2 {
            continue;
        }
        multi += 1;
        let leaves: Vec<u32> = steps
            .iter()
            .copied()
            .filter(|&s| tree.children(s).iter().all(|c| !maps.contains_key(c)))
            .collect();
        let ok = leaves
            .iter()
            .filter(|s| maps.get(s).is_some_and(|m| m.len() <= 3))
            .count();
        if ok * 3 >= leaves.len() * 2 {
            answered += 1;
        }
    }
    eprintln!("{answered} of {multi} quests on several maps");
    // The translated names: campaign maps with quests that a portal names (HINTS-01-04).
    let tables = sf_game::CampaignTables::from_database(&db);
    let platforms: BTreeSet<u32> = maps.values().flatten().copied().collect();
    let campaign: Vec<u32> = platforms
        .into_iter()
        .filter(|&p| {
            tables
                .map_file(p)
                .is_some_and(|f| f.to_ascii_lowercase().starts_with("campaign"))
        })
        .collect();
    let german = campaign
        .iter()
        .filter(|&&p| {
            tables
                .portal_name_id(p, |id| db.text(id, 1))
                .and_then(|id| db.text(id, 0))
                .is_some()
        })
        .count();
    eprintln!("{german} of {} maps have a German name", campaign.len());
    assert!(
        german + 2 >= campaign.len(),
        "{german} of {}",
        campaign.len()
    );
    assert!(multi >= 60, "{multi}");
    assert!(answered * 3 >= multi * 2, "{answered} of {multi}");
}

#[test]
fn a_mods_own_map_folder_counts() {
    let Some(install) = common::install_root() else {
        eprintln!("skip: no SPELLFORCE_INSTALL");
        return;
    };
    let dir = std::env::temp_dir().join(format!("openforce-questmaps-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("script/p900")).unwrap();
    std::fs::write(dir.join("script/p900/n0.lua"), "QuestSolve{QuestId = 424}").unwrap();
    let mods = dir.clone();
    let files = ScriptFiles::open_mounted(
        &install,
        &move |vfs| {
            vfs.add_directory("", &mods).unwrap();
        },
        None,
    )
    .unwrap();
    let maps = solve_maps(&files);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(maps.get(&424), Some(&BTreeSet::from([63, 900])));
}
