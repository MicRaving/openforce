// SPDX-License-Identifier: GPL-3.0-or-later
//! A ready-made HD pack mounted as a patch pack serves its textures (lane hrt24, `docs/HRT.md`).
//!
//! The game's sources mount `<gamedata>/patches/*.ofpak` over the folder packs
//! (`sf_assets::gamedata::source::patch_packs`), so an HRT pack copied there overrides the stems
//! it holds and leaves the rest of the placed HD pack in place. The test proves that path: it
//! hard-links the pack into a scratch folder's `patches/` (same volume, no copy of a multi-GB
//! file), opens the game's own `Sources`, and reads one texture by the name the renderer asks
//! for. `OPENFORCE_HRT_PACK` and `OPENFORCE_HRT_STEM` name the pack and a stem it holds; like a
//! corpus test, it skips (and says so) when they are not set - the pack is lane output, never
//! committed.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use sf_assets::GamedataDir;

#[test]
fn a_patch_pack_serves_a_texture_through_the_game_sources() {
    let Ok(pack) = std::env::var("OPENFORCE_HRT_PACK") else {
        eprintln!("skipped: OPENFORCE_HRT_PACK is not set");
        return;
    };
    let Ok(stem) = std::env::var("OPENFORCE_HRT_STEM") else {
        eprintln!("skipped: OPENFORCE_HRT_STEM is not set");
        return;
    };
    let pack = std::path::PathBuf::from(pack);
    assert!(pack.is_file(), "{} is not a file", pack.display());
    // A scratch game folder beside the pack (same volume, so the hard link needs no privilege).
    let scratch = pack
        .parent()
        .expect("the pack has a parent")
        .join(format!("hrt24-mount-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(scratch.join("patches")).unwrap();
    std::fs::hard_link(&pack, scratch.join("patches").join("hrt.ofpak")).unwrap();
    let dir = GamedataDir::at(&scratch);
    let sources = dir.sources();
    let name = format!("textures_hd/{stem}.ktx2");
    let bytes = sources
        .read(&name)
        .unwrap_or_else(|| panic!("{name} is not served by the mounted patch pack"));
    assert!(bytes.len() > 12, "{name} is {} bytes", bytes.len());
    assert_eq!(&bytes[..7], b"\xabKTX 20", "{name} is not a KTX2 container");
    assert!(
        sf_assets::curated_textures::stems_in_sources(&sources, "textures_hd")
            .contains(stem.as_str()),
        "the pack's stems are not listed"
    );
    assert!(
        sources
            .read("textures_hd/__hrt24_not_in_the_pack__.ktx2")
            .is_none(),
        "a stem the pack does not hold must not resolve"
    );
    // The scratch entry is a hard link to the pack: removing it must not touch the pack.
    std::fs::remove_file(scratch.join("patches").join("hrt.ofpak")).unwrap();
    let _ = std::fs::remove_dir_all(&scratch);
    assert!(pack.is_file());
}
