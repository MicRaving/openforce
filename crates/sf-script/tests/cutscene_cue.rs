// SPDX-License-Identifier: GPL-3.0-or-later
//! The cutscene cue: the trigger -> file mapping, pinned against the shipped data.
//!
//! Two things are checked here, and they are checked differently:
//!
//! * the **mapping** - which trigger names which file - is pinned by an explicit table in this
//!   test, so a change in `sf_script::cutscene_cue` has to be argued for here, not slipped in;
//! * the **population** - which files the installation actually carries, and whether any
//!   shipped script or map names one - is read from the corpus, and **skips** when the corpus
//!   is absent (`AGENTS.md`, rule "Never commit game data").
//!
//! The corpus half carries the measured null of this wave: the shipped scripts name **no**
//! cutscene file, and neither do the maps or the saves. That null is a check, not an absence
//! of one: if a future script or a future map starts naming a cutscene, the test fails and the
//! mapping has to grow.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use sf_script::cutscene_cue::{
    campaign_slot, shipped_stems, shipped_triggers, triggers, CueRefusal, CutsceneTrigger,
    TriggerKind, CAMPAIGN_SLOTS, CAMPAIGN_SLOT_COUNT, SHIPPED_CUTSCENE_FILES,
};

#[path = "../examples/common/mod.rs"]
mod common;

/// The installation: `%SPELLFORCE_INSTALL%` when it is a directory, else the tree this machine
/// carries (the same rule `crates/sf-script/examples/common/mod.rs:27` uses).
fn install_root() -> Option<PathBuf> {
    let root = common::install_root();
    root.is_dir().then_some(root)
}

/// The Lua source corpus: `%SPELLFORCE_LUA%` when it is a directory, else the tree this
/// machine carries.
fn source_root() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("SPELLFORCE_LUA") {
        let path = PathBuf::from(dir);
        if path.is_dir() {
            return Some(path);
        }
    }
    let known = Path::new(r"D:\spellforce_reconstruction\game_data\lua_sources");
    known.is_dir().then(|| known.to_path_buf())
}

/// The binary corpus: `%SPELLFORCE_CORPUS%` when it is a directory, else the tree this machine
/// carries. Read-only; nothing here writes into it.
fn corpus_root() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("SPELLFORCE_CORPUS") {
        let path = PathBuf::from(dir);
        if path.is_dir() {
            return Some(path);
        }
    }
    let known = Path::new(r"D:\spellforce_reconstruction\game_data\unpacked");
    known.is_dir().then(|| known.to_path_buf())
}

/// Every file under `root`, at most `MAX_FILES` of them (bounded, `§4.4`).
fn files_under(root: &Path, max_files: usize) -> Vec<PathBuf> {
    const MAX_DEPTH: usize = 8;
    let mut out: Vec<PathBuf> = Vec::new();
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if depth < MAX_DEPTH {
                    stack.push((path, depth + 1));
                }
            } else if path.is_file() {
                out.push(path);
                if out.len() >= max_files {
                    out.sort();
                    return out;
                }
            }
        }
    }
    out.sort();
    out
}

/// The differences between two file-name sets, named one by one.
///
/// The comparison is a function so it can be shown to *fail* on a seeded wrong list: a check
/// that cannot fail is not a check (`cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8).
fn file_set_differences(actual: &[String], expected: &[String]) -> Vec<String> {
    let actual_set: BTreeSet<&String> = actual.iter().collect();
    let expected_set: BTreeSet<&String> = expected.iter().collect();
    let mut out = Vec::new();
    for missing in expected_set.difference(&actual_set) {
        out.push(format!("missing: {missing}"));
    }
    for extra in actual_set.difference(&expected_set) {
        out.push(format!("unexpected: {extra}"));
    }
    out
}

/// The stems of the `.bik` files in one directory.
fn bik_stems(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("bik") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        out.push(stem.to_ascii_lowercase());
    }
    out.sort();
    out
}

/// Does these bytes name a cutscene file?
///
/// The three forms the engine itself uses: the Bink extension, and the `videos` directory with
/// either separator. A word like `intro` in a comment is **not** a hit - the scripts use
/// `IntroBone` and `ExtroSpawn` as the names of camera cutscenes, and those are a different
/// mechanism (`sf_script::camera_program`).
fn names_a_cutscene_file(bytes: &[u8]) -> bool {
    let text = String::from_utf8_lossy(bytes).to_ascii_lowercase();
    text.contains(".bik") || text.contains("videos\\") || text.contains("videos/")
}

#[test]
fn the_campaign_table_is_pinned() {
    let expected = [
        (0u8, "Campaign", "intro", "extro"),
        (1u8, "Campaign2", "intro2", "extro2"),
        (2u8, "Campaign3", "intro3", "extro3"),
    ];
    assert_eq!(CAMPAIGN_SLOTS.len(), expected.len());
    assert_eq!(CAMPAIGN_SLOT_COUNT as usize, expected.len());
    for (slot, row) in CAMPAIGN_SLOTS.iter().zip(expected.iter()) {
        assert_eq!(
            (slot.slot, slot.directory, slot.intro, slot.outro),
            *row,
            "campaign slot {slot:?}"
        );
        assert_eq!(campaign_slot(slot.slot), Some(*slot));
    }
    assert_eq!(campaign_slot(3), None);
}

#[test]
fn every_shipped_trigger_resolves_to_a_shipped_file_or_is_refused_by_name() {
    let shipped: BTreeSet<&str> = SHIPPED_CUTSCENE_FILES.iter().copied().collect();
    let all = triggers();
    assert_eq!(
        all.len(),
        8,
        "the engine has three campaigns (intro and outro each), the credits and the prelude"
    );
    let mut resolved: Vec<&str> = Vec::new();
    let mut refused: Vec<String> = Vec::new();
    for trigger in &all {
        match trigger.resolve() {
            Ok(file) => {
                assert!(
                    shipped.contains(file.stem),
                    "{} names {:?}, which is not one of the seven shipped files",
                    trigger.identifier(),
                    file.stem
                );
                resolved.push(file.stem);
            }
            Err(refusal) => {
                let message = refusal.message();
                assert!(!message.is_empty(), "a refusal names itself");
                match refusal {
                    CueRefusal::NoSuchCampaignSlot { slot } => {
                        assert!(
                            message.contains(&slot.to_string()),
                            "the refusal must name the slot it refused: {message}"
                        );
                    }
                    CueRefusal::NotShipped { stem, .. } => {
                        assert!(
                            message.contains(stem),
                            "the refusal must name the file it refused: {message}"
                        );
                    }
                }
                for stem in &shipped {
                    assert!(
                        !message.contains(stem),
                        "a refusal must not name a playable file: {message}"
                    );
                }
                refused.push(message);
            }
        }
    }
    assert_eq!(
        resolved.len(),
        7,
        "seven of the eight triggers name one of the seven shipped files"
    );
    assert_eq!(
        refused.len(),
        1,
        "the prelude is the one trigger with no shipped file"
    );
    assert!(
        refused[0].contains("prelude"),
        "the refused trigger names itself: {}",
        refused[0]
    );
}

#[test]
fn the_resolved_stems_are_exactly_the_seven_each_once() {
    let stems = shipped_stems();
    assert_eq!(stems.len(), 7);
    let unique: BTreeSet<&str> = stems.iter().copied().collect();
    assert_eq!(unique.len(), 7, "no file is named by two triggers");
    let shipped: BTreeSet<&str> = SHIPPED_CUTSCENE_FILES.iter().copied().collect();
    assert_eq!(unique, shipped, "the triggers reach every shipped file");
    assert_eq!(shipped_triggers().len(), 7);
}

#[test]
fn an_unknown_campaign_slot_is_refused_by_name_not_defaulted() {
    for slot in [3u8, 7, 255] {
        for trigger in [
            CutsceneTrigger::CampaignIntro { slot },
            CutsceneTrigger::CampaignOutro { slot },
        ] {
            let refusal = trigger
                .resolve()
                .expect_err("an unknown campaign slot must not resolve");
            match refusal {
                CueRefusal::NoSuchCampaignSlot { slot: named } => assert_eq!(named, slot),
                other => panic!("slot {slot} was refused as {other:?}, not as an unknown slot"),
            }
            let message = refusal.message();
            assert!(message.contains(&slot.to_string()));
            assert!(
                !message.contains("intro") && !message.contains("extro"),
                "the refusal must not fall back to a campaign's movie: {message}"
            );
        }
    }
}

#[test]
fn the_engine_path_form_is_pinned() {
    let intro = CutsceneTrigger::CampaignIntro { slot: 1 }
        .resolve()
        .expect("slot 1 resolves");
    assert_eq!(intro.relative_path(), "videos\\intro2");
    assert_eq!(intro.file_name(), "intro2.bik");
    let outro = CutsceneTrigger::CampaignOutro { slot: 2 }
        .resolve()
        .expect("slot 2 resolves");
    assert_eq!(outro.relative_path(), "videos\\extro3");
    assert_eq!(outro.file_name(), "extro3.bik");
    let credits = CutsceneTrigger::Credits
        .resolve()
        .expect("credits resolves");
    assert_eq!(credits.relative_path(), "videos\\credits");
}

#[test]
fn the_trigger_identifier_is_its_own_name() {
    assert_eq!(
        CutsceneTrigger::CampaignIntro { slot: 2 }.identifier(),
        "campaign:2:intro"
    );
    assert_eq!(
        CutsceneTrigger::CampaignOutro { slot: 0 }.identifier(),
        "campaign:0:outro"
    );
    assert_eq!(CutsceneTrigger::Credits.identifier(), "credits");
    assert_eq!(CutsceneTrigger::Prelude.identifier(), "prelude");
}

#[test]
fn the_trigger_kind_says_how_the_file_is_named() {
    assert_eq!(
        CutsceneTrigger::CampaignIntro { slot: 0 }.kind(),
        TriggerKind::CampaignSlot
    );
    assert_eq!(
        CutsceneTrigger::CampaignOutro { slot: 0 }.kind(),
        TriggerKind::CampaignSlot
    );
    assert_eq!(CutsceneTrigger::Credits.kind(), TriggerKind::FileName);
    assert_eq!(CutsceneTrigger::Prelude.kind(), TriggerKind::FileName);
}

#[test]
fn the_prelude_is_refused_by_name() {
    let refusal = CutsceneTrigger::Prelude
        .resolve()
        .expect_err("the shipped installation carries no prelude");
    match refusal {
        CueRefusal::NotShipped { stem, reason } => {
            assert_eq!(stem, "prelude");
            assert!(reason.contains("prelude"), "the reason names the file");
        }
        other => panic!("the prelude was refused as {other:?}"),
    }
}

#[test]
fn the_file_set_comparison_can_fail() {
    let expected: Vec<String> = SHIPPED_CUTSCENE_FILES
        .iter()
        .map(|s| s.to_string())
        .collect();
    assert!(
        file_set_differences(&expected, &expected).is_empty(),
        "an equal set has no differences"
    );
    let mut wrong = expected.clone();
    wrong[0] = "intro9".to_string();
    let differences = file_set_differences(&wrong, &expected);
    assert_eq!(
        differences.len(),
        2,
        "a renamed file is both missing and extra"
    );
    assert!(differences.iter().any(|d| d.contains("intro9")));
    assert!(differences.iter().any(|d| d.contains("intro")));
    let mut short = expected.clone();
    short.pop();
    assert_eq!(file_set_differences(&short, &expected).len(), 1);
}

#[test]
fn the_installation_carries_exactly_the_seven_named_files() {
    let Some(root) = install_root() else {
        println!("skip: the installation is absent (set SPELLFORCE_INSTALL)");
        return;
    };
    let mut stems: BTreeSet<String> = BTreeSet::new();
    let mut directories = 0usize;
    for relative in ["videos", "shard0/videos"] {
        let dir = root.join(relative);
        if !dir.is_dir() {
            continue;
        }
        directories += 1;
        for stem in bik_stems(&dir) {
            stems.insert(stem);
        }
    }
    if directories == 0 {
        println!("skip: the installation carries no videos directory");
        return;
    }
    let expected: BTreeSet<String> = SHIPPED_CUTSCENE_FILES
        .iter()
        .map(|s| s.to_string())
        .collect();
    let actual: Vec<String> = stems.iter().cloned().collect();
    let expected_list: Vec<String> = expected.iter().cloned().collect();
    let differences = file_set_differences(&actual, &expected_list);
    assert!(
        differences.is_empty(),
        "the installation's cutscene files and the pinned seven disagree: {differences:?}"
    );
    assert_eq!(actual.len(), 7, "seven distinct cutscene files");
}

#[test]
fn no_shipped_script_names_a_cutscene_file() {
    let Some(root) = source_root() else {
        println!("skip: the Lua source corpus is absent (set SPELLFORCE_LUA)");
        return;
    };
    let script_dir = root.join("script");
    if !script_dir.is_dir() {
        println!("skip: the Lua source corpus carries no script directory");
        return;
    }
    let files = files_under(&script_dir, 20_000);
    let mut hits: Vec<String> = Vec::new();
    for path in &files {
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        if names_a_cutscene_file(&bytes) {
            hits.push(path.display().to_string());
        }
    }
    assert!(
        hits.is_empty(),
        "{} shipped scripts name a cutscene file: {hits:?}",
        files.len()
    );
    assert!(
        files.len() > 1_000,
        "the corpus read is worth nothing if it found almost nothing: {} files",
        files.len()
    );
}

#[test]
fn no_compiled_chunk_names_a_cutscene_file() {
    let Some(root) = install_root() else {
        println!("skip: the installation is absent (set SPELLFORCE_INSTALL)");
        return;
    };
    let paks = common::collect_paks(&root);
    if paks.is_empty() {
        println!("skip: the installation carries no archives");
        return;
    }
    let mut chunks = 0usize;
    let mut hits: Vec<String> = Vec::new();
    for pak in &paks {
        let Ok(bytes) = std::fs::read(pak) else {
            continue;
        };
        let Ok(archive) = sf_io::pak::PakArchive::parse(&bytes) else {
            continue;
        };
        for entry in archive.entries() {
            let path = entry.full_path();
            if !path.to_ascii_lowercase().ends_with(".lua") {
                continue;
            }
            let Ok(data) = archive.read(&entry) else {
                continue;
            };
            // A Lua 4.0 dump: the chunk the game actually runs, with its string constants in it.
            if data.len() < 5 || data[..5] != [0x1b, 0x4c, 0x75, 0x61, 0x40] {
                continue;
            }
            chunks += 1;
            if names_a_cutscene_file(data) {
                hits.push(path);
            }
        }
    }
    assert!(
        hits.is_empty(),
        "{chunks} compiled chunks name a cutscene file: {hits:?}"
    );
    assert!(
        chunks > 5_000,
        "the compiled corpus read is worth nothing if it found almost nothing: {chunks} chunks"
    );
    println!(
        "compiled chunks read from {} archives: {chunks}; cutscene-file names: {}",
        paks.len(),
        hits.len()
    );
}

#[test]
fn no_map_or_save_names_a_cutscene_file() {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(root) = install_root() {
        for relative in ["map", "save", "shard0/map"] {
            let dir = root.join(relative);
            if dir.is_dir() {
                roots.push(dir);
            }
        }
    }
    if let Some(root) = corpus_root() {
        let dir = root.join("map");
        if dir.is_dir() {
            roots.push(dir);
        }
    }
    if roots.is_empty() {
        println!("skip: neither the installation nor the corpus carries maps");
        return;
    }
    let mut scanned = 0usize;
    let mut hits: Vec<String> = Vec::new();
    for root in roots {
        for path in files_under(&root, 4_000) {
            scanned += 1;
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            if names_a_cutscene_file(&bytes) {
                hits.push(path.display().to_string());
            }
        }
    }
    assert!(
        hits.is_empty(),
        "{scanned} maps and saves name a cutscene file: {hits:?}"
    );
    assert!(
        scanned > 100,
        "the corpus read found almost nothing: {scanned} files"
    );
}
