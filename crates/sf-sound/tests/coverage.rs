// SPDX-License-Identifier: GPL-3.0-or-later
//! The sound coverage table of the install (`docs/spec/SOUND-01.md` SOUND-01-5): every cue the
//! game data names, by family, and what the install ships. Skips without `SPELLFORCE_CORPUS`.
//!
//! `OPENFORCE_SOUND_COVERAGE=<file>` writes the table as Markdown for the spec.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};

use sf_audio::{mount_pak_indices, BattleSounds};
use sf_io::vfs::Vfs;
use sf_sound::coverage::{coverage, Family};
use sf_sound::{CueTable, UiCue, WorkCue};

fn corpus_root() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

fn install_root() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

fn mount(corpus: &Path, install: Option<&Path>) -> Vfs {
    let mut vfs = Vfs::new();
    vfs.add_directory("", corpus).unwrap();
    if let Some(root) = install {
        let paks = root.join("pak");
        if paks.is_dir() {
            mount_pak_indices(&mut vfs, &paks).unwrap();
        }
    }
    vfs
}

fn battle_set(vfs: &Vfs) -> BattleSounds {
    let mut battle = BattleSounds::from_mount(vfs);
    if let Ok(bytes) = vfs.read_virtual("sound/speech/battle/sounds.txt") {
        for line in String::from_utf8_lossy(&bytes).lines() {
            battle.insert(line);
        }
    }
    battle
}

fn script(corpus: &Path, name: &str) -> String {
    std::fs::read(corpus.join(name))
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

#[test]
fn every_family_of_the_game_data_is_counted_against_the_install() {
    let Some(corpus) = corpus_root() else {
        eprintln!("SKIP: set SPELLFORCE_CORPUS to the unpacked tree");
        return;
    };
    let install = install_root();
    let vfs = mount(&corpus, install.as_deref());
    let battle = battle_set(&vfs);
    let drw = script(&corpus, "script/drwsound.lua");
    assert!(drw.len() > 10_000, "DrwSound.lua is mounted");
    let ui = script(&corpus, "script/sndtracks.lua");
    let env = script(&corpus, "script/sndenvsounds.lua");
    let report = coverage(&vfs, &battle, &drw, &ui, &env);

    println!("{}", report.table());
    println!("missing:");
    for line in report.missing_lines() {
        println!("  {line}");
    }
    if let Ok(path) = std::env::var("OPENFORCE_SOUND_COVERAGE") {
        let mut text = report.table();
        text.push_str("\nMissing:\n");
        for line in report.missing_lines() {
            text.push_str(&format!("- {line}\n"));
        }
        std::fs::write(path, text).unwrap();
    }

    let (refs, resolved, missing, _silent, _wired) = report.totals();
    assert!(refs > 500, "the data names hundreds of cues: {refs}");
    assert!(
        resolved * 100 >= refs * 95,
        "at least 95% of the named cues resolve: {resolved} of {refs}"
    );
    assert!(missing > 0, "the table names the absent files it found");
    // Every referenced cue is either wired by a rule or explicitly unused with evidence.
    for f in &report.families {
        assert_eq!(
            f.wired + f.unused.len(),
            f.referenced,
            "{}: wired {} + unused {} != referenced {}",
            f.family.label(),
            f.wired,
            f.unused.len(),
            f.referenced
        );
    }
    // Print the rule table.
    println!(
        "wired total: {} of {}",
        report.families.iter().map(|f| f.wired).sum::<usize>(),
        refs
    );
    for f in &report.families {
        println!(
            "  {}: wired={}, unused={}",
            f.family.label(),
            f.wired,
            f.unused.len()
        );
    }

    // The families the lane wires are all present in the table.
    for family in [
        Family::Ui,
        Family::Combat,
        Family::Spell,
        Family::Economy,
        Family::Footsteps,
        Family::Voices,
        Family::Ambience,
        Family::Music,
    ] {
        let f = report
            .family(family)
            .unwrap_or_else(|| panic!("{family:?}"));
        assert!(f.referenced > 0, "{family:?} is empty");
    }

    // The economy and footstep cues the hooks use exist in the shipped script and resolve.
    let table = CueTable::from_script(&drw);
    for cue in WorkCue::ALL {
        let def = table
            .get(cue.cue())
            .unwrap_or_else(|| panic!("{}", cue.cue()));
        assert!(
            def.files.iter().any(|f| sf_audio::resolve_cue(
                &vfs,
                sf_audio::CueKind::Sample,
                f,
                &battle
            )
            .is_ok()),
            "{} resolves",
            cue.cue()
        );
    }

    // The UI table names the script's own files; only the loot window's is absent.
    let samples = sf_sound::coverage::ui_samples(&ui);
    for cue in UiCue::ALL {
        let mapped = samples
            .iter()
            .find(|(event, _)| event == cue.event())
            .map(|(_, file)| file.as_str());
        assert_eq!(mapped, Some(cue.name()), "{} names", cue.event());
        let ships = sf_audio::resolve_cue(&vfs, sf_audio::CueKind::Ui, cue.name(), &battle).is_ok();
        if matches!(cue, UiCue::MenuLootOpen | UiCue::SpellTake) {
            assert!(!ships, "{} should be absent", cue.name());
        } else if cue.name().contains("silence") {
        } else {
            assert!(ships, "{} ships", cue.name());
        }
    }
}
