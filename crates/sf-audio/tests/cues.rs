// SPDX-License-Identifier: GPL-3.0-or-later
//! Cue resolution through a mount, device-free (`WP-12` T12.2/T12.3, `docs/PARITY.md` §4).
//!
//! The resolution rule is the engine's own, taken from the shipped scripts; these tests pin each
//! of the five rules, the mod-aware mount precedence, the clean refusal, and a census over the
//! real corpus. Every corpus test **skips** when the corpus is absent (`AGENTS.md`, rule "Never commit game data").

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};

use sf_audio::cues::{
    census_cues, cue_candidates, load_cue_mounted, read_cue, resolve_cue, shadowed, BattleSounds,
    CueKind, CueProbe,
};
use sf_io::vfs::Vfs;

/// A fresh scratch directory under the system temp dir (never the repository).
fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sf-audio-cues-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create the scratch dir");
    dir
}

/// Write one file under `root`, creating its parents.
fn write(root: &Path, rel: &str, bytes: &[u8]) {
    let path = root.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent dir");
    }
    std::fs::write(&path, bytes).expect("write the fixture");
}

/// `%SPELLFORCE_CORPUS%` when it is a directory, else the tree this repository carries.
fn corpus_root() -> Option<PathBuf> {
    let env = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir());
    if env.is_some() {
        return env;
    }
    let known = Path::new(r"D:\spellforce_reconstruction\game_data\unpacked");
    known.is_dir().then(|| known.to_path_buf())
}

/// A mount of a scratch tree as the whole virtual root.
fn mount(root: &Path) -> Vfs {
    let mut vfs = Vfs::new();
    vfs.add_directory("", root).expect("mount the scratch tree");
    vfs
}

#[test]
fn each_of_the_five_rules_resolves_through_the_mount() {
    let dir = scratch("five-rules");
    write(&dir, "sound/spell_cast_fire.wav", b"RIFF....WAVE");
    write(
        &dir,
        "sound/speech/battle/battle_hit_1hsword.wav",
        b"RIFF..battle",
    );
    write(&dir, "sound/atmo_snow_loop_wind.wav", b"RIFF..env");
    write(&dir, "sound/ui_default_click.wav", b"RIFF..ui");
    write(&dir, "sound/spellforce.mp3", b"ID3....frames");
    write(&dir, "sound/speech/cs01grimp101_001.mp3", b"ID3..speech");
    let vfs = mount(&dir);

    let mut battle = BattleSounds::empty();
    battle.insert("battle_hit_1hsword");

    let sample = resolve_cue(&vfs, CueKind::Sample, "spell_cast_fire", &battle).expect("sample");
    assert_eq!(sample.virtual_path, "sound/spell_cast_fire.wav");

    let battle_cue =
        resolve_cue(&vfs, CueKind::Sample, "battle_hit_1hsword", &battle).expect("battle sample");
    assert_eq!(
        battle_cue.virtual_path,
        "sound/speech/battle/battle_hit_1hsword.wav"
    );

    let env = resolve_cue(&vfs, CueKind::Environment, "atmo_snow_loop_wind", &battle)
        .expect("environment");
    assert_eq!(env.virtual_path, "sound/atmo_snow_loop_wind.wav");

    let ui = resolve_cue(&vfs, CueKind::Ui, "ui_default_click.wav", &battle).expect("ui");
    assert_eq!(ui.virtual_path, "sound/ui_default_click.wav");

    let stream = resolve_cue(&vfs, CueKind::Stream, "spellforce.mp3", &battle).expect("stream");
    assert_eq!(stream.virtual_path, "sound/spellforce.mp3");

    // The speech tag is folded to lower case, as the shipped files are.
    let speech = resolve_cue(&vfs, CueKind::Speech, "CS01GrimP101_001", &battle).expect("speech");
    assert_eq!(speech.virtual_path, "sound/speech/cs01grimp101_001.mp3");

    let _ = std::fs::remove_dir_all(&dir);
}

/// The negative control: a cue that resolves to nothing is a clean refusal that names the cue and
/// the path it tried — not a panic, and not an empty answer.
#[test]
fn a_cue_that_resolves_to_nothing_is_refused_with_its_name_and_candidates() {
    let dir = scratch("miss");
    write(&dir, "sound/spell_cast_fire.wav", b"RIFF");
    let vfs = mount(&dir);
    let battle = BattleSounds::empty();

    let err = resolve_cue(&vfs, CueKind::Stream, "no_such_music", &battle)
        .expect_err("nothing ships that");
    let text = err.to_string();
    assert!(text.contains("no_such_music"), "names the cue: {text}");
    assert!(
        text.contains("sound/no_such_music.mp3"),
        "names the candidate: {text}"
    );
    assert!(read_cue(&vfs, CueKind::Stream, "no_such_music", &battle).is_err());
    assert!(load_cue_mounted(&vfs, CueKind::Stream, "no_such_music", &battle).is_err());
    // An empty name is refused before any lookup, and still without a panic.
    assert!(resolve_cue(&vfs, CueKind::Sample, "   ", &battle).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

/// The mount is mod-aware: a later mount wins, so a mod that carries the same key shadows the
/// base. The shadow is asserted with `shadowed`, the served bytes, and the serving mount id.
#[test]
fn a_mod_mount_that_shadows_a_cue_wins() {
    let base = scratch("mod-base");
    let mods = scratch("mod-overlay");
    write(&base, "sound/ui_default_click.wav", b"BASE-click");
    write(&mods, "sound/ui_default_click.wav", b"MOD-click");

    let mut vfs = Vfs::new();
    let base_id = vfs.add_directory("", &base).expect("mount base");
    let mod_id = vfs.add_directory("", &mods).expect("mount mod");
    assert!(mod_id > base_id, "the mod mounts later");

    let battle = BattleSounds::empty();
    let resolved = resolve_cue(&vfs, CueKind::Ui, "ui_default_click.wav", &battle).expect("ui");
    assert_eq!(resolved.mount_id, Some(mod_id), "the mod mount serves it");
    assert!(
        shadowed(&vfs, &resolved.virtual_path),
        "two mounts contribute the key, so it is shadowed"
    );
    assert_eq!(
        read_cue(&vfs, CueKind::Ui, "ui_default_click.wav", &battle).expect("read"),
        b"MOD-click",
        "the mod's bytes are what is read"
    );

    let _ = std::fs::remove_dir_all(&base);
    let _ = std::fs::remove_dir_all(&mods);
}

/// `cue_candidates` is pure, so the rule can be checked without a mount — and it is the exact
/// string the engine builds.
#[test]
fn the_candidate_paths_are_the_engines_own_strings() {
    let mut battle = BattleSounds::empty();
    battle.insert("battle_char_m_hit_01.wav");
    assert_eq!(
        cue_candidates(CueKind::Sample, "battle_char_m_hit_01", &battle),
        vec!["sound/speech/battle/battle_char_m_hit_01.wav"]
    );
    assert_eq!(
        cue_candidates(CueKind::Sample, "work_cut_tree", &battle),
        vec!["sound/work_cut_tree.wav"]
    );
    // A path-y or extension-carrying name is reduced to its stem before the rule applies.
    assert_eq!(
        cue_candidates(CueKind::Stream, "SOUND\\Plain_World.MP3", &battle),
        vec!["sound/plain_world.mp3"]
    );
}

/// A census over the shipped corpus: every line of `sound\speech\battle\sounds.txt` (a battle
/// sample) and every `sound\speech\*.mp3` stem (a speech tag) is resolved through the mount. The
/// numbers are printed with their denominator; the assertion is only that the instrument measured
/// something and that its own positive control (the battle directory membership) is live.
#[test]
fn the_shipped_cue_references_resolve_over_the_corpus() {
    let Some(root) = corpus_root() else {
        println!("skip: corpus absent");
        return;
    };
    let vfs = mount(&root);
    let battle_from_dir = BattleSounds::from_mount(&vfs);
    assert!(
        !battle_from_dir.is_empty(),
        "the mount carries sound/speech/battle/*"
    );

    let sounds_txt = match vfs.read_virtual("sound/speech/battle/sounds.txt") {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(_) => {
            println!("skip: no battle sounds.txt in the corpus");
            return;
        }
    };
    let battle = BattleSounds::from_sounds_txt(&sounds_txt);
    // The script's own membership test is the union of the directory and the file; both must be
    // non-empty and the file must add stems the directory alone might not list.
    assert!(battle.len() >= 100, "sounds.txt carries a real list");

    let mut refs: Vec<CueProbe> = sounds_txt
        .lines()
        .filter(|l| !l.trim().is_empty())
        .take(2_000)
        .map(|l| CueProbe::new(CueKind::Sample, l.trim()))
        .collect();
    let mut speech = 0usize;
    for key in vfs.keys() {
        if let Some(rest) = key.strip_prefix("sound/speech/") {
            if !rest.contains('/') && rest.ends_with(".mp3") {
                refs.push(CueProbe::new(CueKind::Speech, rest));
                speech += 1;
                if speech >= 4_000 {
                    break;
                }
            }
        }
    }
    assert!(speech > 0, "the corpus carries speech mp3s");

    let census = census_cues(&vfs, &refs, &battle);
    println!("CUE CENSUS (mount-backed): {}", census.summary());
    println!(
        "  population: {} battle sounds.txt lines + {} speech stems",
        refs.len() - speech,
        speech
    );
    assert_eq!(census.total, refs.len());
    assert!(
        census.resolved > census.total / 2,
        "most shipped references resolve: {}",
        census.summary()
    );
    assert!(
        !census.misses.is_empty(),
        "the census has a real miss population, so it is not an always-yes instrument"
    );
    for (kind, name) in census.misses.iter().take(8) {
        println!("  miss: {} {name}", kind.label());
    }

    // The speech branch, with a positive control that ships and a negative that does not: the
    // `PC` dialogue-answer tag has no `sound/speech/<tag>.mp3` (the suffix is a dialogue-role
    // marker whose file rule is not established), so it is a clean miss.
    let shipped_speech = resolve_cue(&vfs, CueKind::Speech, "aedale105_001", &battle);
    println!(
        "  speech positive (aedale105_001): {}",
        shipped_speech
            .as_ref()
            .map(|c| c.virtual_path.as_str())
            .unwrap_or("<absent from this corpus>")
    );
    assert!(
        resolve_cue(&vfs, CueKind::Speech, "darius001PC", &battle).is_err(),
        "a PC dialogue tag does not resolve to a speech file"
    );
    if let Ok(cue) = shipped_speech {
        assert_eq!(cue.virtual_path, "sound/speech/aedale105_001.mp3");
    }
}
