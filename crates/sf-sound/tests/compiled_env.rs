// SPDX-License-Identifier: GPL-3.0-or-later
//! The compiled `SndEnvSounds.lua` (ofpakreads19). A retail install ships the environment-sound
//! script only inside its paks, as Lua 4.0 bytecode (a packed install: inside `base.ofpak`). The map's
//! ambience (the wind loops, the birds, the one-shots) used to scan those bytes as text and found
//! nothing, so the world was silent. [`EnvScript::parse`] must give the same textures and rows from
//! the compiled chunk as from the declarative text.
//!
//! The comparison skips without `SPELLFORCE_INSTALL` / `SPELLFORCE_CORPUS`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_io::vfs::Vfs;
use sf_sound::ambience::EnvScript;
use std::path::PathBuf;

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

#[test]
fn the_compiled_script_gives_the_declarative_scripts_rows() {
    let (Some(install), Some(corpus)) =
        (env_dir("SPELLFORCE_INSTALL"), env_dir("SPELLFORCE_CORPUS"))
    else {
        eprintln!("skip: SPELLFORCE_INSTALL / SPELLFORCE_CORPUS absent");
        return;
    };
    // The install's own bytes: the paks - the compiled copy (a packed install's base pack holds the
    // same entry; the packed-install scenarios check it through the map's ambience).
    let mut vfs = Vfs::new();
    let mut paks: Vec<PathBuf> = std::fs::read_dir(install.join("pak"))
        .expect("the install has a pak folder")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    paks.retain(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pak")));
    sf_io::pak::sort_mount_order(&mut paks);
    for pak in paks {
        vfs.add_pak("", &pak).expect("a pak mounts");
    }
    let compiled_bytes = vfs
        .read_virtual("script/sndenvsounds.lua")
        .expect("the install holds the script");
    assert!(
        compiled_bytes.starts_with(&sf_lua::bytecode::SIGNATURE),
        "the install's copy is expected to be compiled"
    );
    let compiled = EnvScript::parse(&compiled_bytes);
    let text = EnvScript::parse(
        &std::fs::read(corpus.join("script").join("SndEnvSounds.lua"))
            .expect("the corpus holds the text"),
    );
    assert!(
        !compiled.textures.is_empty() && !compiled.sounds.is_empty(),
        "the compiled script gave no ambience: {} textures, {} rows",
        compiled.textures.len(),
        compiled.sounds.len()
    );
    assert_eq!(compiled.textures, text.textures, "texture categories");
    // Both hold the same rows, the add-ons' blocks (`if SndAddonInstalled`) included: the run
    // copy must see the globals the engine sets (SOUND-01-58).
    assert_eq!(compiled.sounds.len(), text.sounds.len(), "every row");
    let missing: Vec<&str> = compiled
        .sounds
        .iter()
        .filter(|row| !text.sounds.contains(row))
        .map(|row| row.stem.as_str())
        .take(5)
        .collect();
    assert!(
        missing.is_empty(),
        "compiled rows the text lacks: {missing:?} ({} compiled, {} text rows)",
        compiled.sounds.len(),
        text.sounds.len()
    );
}

#[test]
fn a_text_script_is_read_as_before() {
    let script = br#"
EnvSoundCol:AttachTexture("landscape_island_002_grassD", "grass")
-- EnvSoundCol:AttachTexture("landscape_island_019_snowD", "snow")
EnvSoundCol:AttachSound("atmo_grass_loop_wind", 0.8, 0.3, 0, "grass")
"#;
    let parsed = EnvScript::parse(script);
    assert_eq!(parsed.textures.len(), 1);
    assert_eq!(parsed.textures.get(&2).map(String::as_str), Some("grass"));
    assert_eq!(parsed.sounds.len(), 1);
    assert_eq!(parsed.sounds[0].stem, "atmo_grass_loop_wind");
}
