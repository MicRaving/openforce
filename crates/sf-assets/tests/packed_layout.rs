// SPDX-License-Identifier: GPL-3.0-or-later
//! A fully packed install (the setup's "Pack data folders", `docs/spec/ASSETS-04-PACK.md`): the
//! folders `textures`, `textures_hd`, `models_hd`, `faces` and `audio` exist only as
//! `<folder>.ofpak`, the loose folders are gone. The owner's 2026-11-24 install is this layout, and
//! a reader that opens `<root>/<folder>/...` with `std::fs` finds nothing there (faces: every rig
//! came back empty).
//!
//! - `every_family_resolves_from_an_install_with_only_packs` builds that layout and resolves one
//!   file of each family through the shared sources, the layers and the audio mount.
//! - `the_base_and_video_packs_serve_a_packed_install_with_no_pak_or_videos_folder` builds that
//!   layout and resolves the base, video and patch packs.
//! - `a_pruned_base_pack_still_serves_what_the_readers_open` applies the setup's prune
//!   (`sf_assets::gamedata::prune`, ASSETS-04-PACK-9) to a small base pack and resolves the kept
//!   entries through the mount that a packed install uses.
//! - `the_prune_keeps_every_name_a_reader_states` scans the readers' sources: every install path
//!   a reader names literally, and every texture stem a direct-reader constant declares, must be
//!   kept even when **every** texture and MP3 is claimed to have a converted twin.
//! - `install_folders_are_read_through_the_sources` scans the game crates' sources: a direct
//!   filesystem read within three lines of an install folder's name fails unless it is one of the
//!   known probes or fallbacks below (each sits behind the sources or only asks whether a folder
//!   exists). A new direct read must go through [`Sources`] or be added here with its reason.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::io::{Read, Seek};
use std::path::{Path, PathBuf};

use sf_assets::gamedata::{mount_folder_pack, GamedataDir, Sources, FOLDER_PACKS};
use sf_pack::{EntryInput, PackWriter};

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("of-packed-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("scratch folder");
    root
}

/// `<root>/<folder>.ofpak` holding `names` (entry names start with the folder).
fn write_pack(dir: &GamedataDir, folder: &str, names: &[&str]) {
    let mut writer = PackWriter::new();
    for name in names {
        // Long enough that the packer compresses it: the read must inflate and verify.
        writer.add(EntryInput::new(
            *name,
            format!("{name}|").repeat(40).into_bytes(),
        ));
    }
    std::fs::write(
        dir.folder_pack_path(folder),
        writer.finish().expect("pack bytes"),
    )
    .expect("write pack");
}

#[test]
fn every_family_resolves_from_an_install_with_only_packs() {
    let root = scratch("families");
    let dir = GamedataDir::at(&root);
    let wanted = [
        ("textures", "textures/effect_flame.ktx2"),
        ("textures_hd", "textures_hd/effect_flame.ktx2"),
        ("models_hd", "models_hd/building_human_house.glb"),
        (
            "models_hd_extreme",
            "models_hd_extreme/figure_human_body.glb",
        ),
        ("faces", "faces/heads/figure_elf_ranger_cold2.glb"),
        ("audio", "audio/sound/boom.opus"),
    ];
    for (folder, name) in wanted {
        write_pack(&dir, folder, &[name]);
    }
    // The layout under test: not one loose folder.
    for folder in FOLDER_PACKS {
        assert!(!root.join(folder).exists(), "{folder} must not be loose");
    }
    assert!(dir.has_archive());
    assert_eq!(dir.folder_packs().len(), FOLDER_PACKS.len());

    let sources = Sources::for_dir(&dir);
    for (_, name) in wanted {
        let bytes = sources
            .read(name)
            .unwrap_or_else(|| panic!("{name} is not served from its pack"));
        assert_eq!(bytes, format!("{name}|").repeat(40).into_bytes(), "{name}");
        assert!(sources.contains(name), "{name}");
    }
    assert_eq!(
        sources.names_under("textures_hd/"),
        vec!["textures_hd/effect_flame.ktx2".to_string()]
    );
    assert!(sources.read("textures_hd/absent.ktx2").is_none());

    // The audio pack mounts where the loose folder did.
    let mut vfs = sf_io::vfs::Vfs::new();
    assert!(mount_folder_pack(&mut vfs, &dir, "audio", "")
        .expect("the audio pack is there")
        .is_ok());
    assert!(vfs.read_virtual("sound/boom.opus").is_ok());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn the_base_and_video_packs_serve_a_packed_install_with_no_pak_or_videos_folder() {
    let root = scratch("base-video");
    let dir = GamedataDir::at(&root);
    // The original PAKs' entries: the stream library (only ever shipped inside the paks) and a
    // WAV one-shot the audio converter leaves uncompressed.
    let mut base = PackWriter::new();
    for (name, bytes) in [
        ("script/sndtracks.lua", b"the stream library".to_vec()),
        (
            "sound/battle_fire_arrow_01.wav",
            b"RIFF a one-shot".repeat(20),
        ),
        ("mesh/figure_elf_ranger.msb", b"a mesh".repeat(40)),
    ] {
        base.add(EntryInput::new(name, bytes));
    }
    std::fs::write(
        sf_assets::gamedata::base_pack_path(&root),
        base.finish().unwrap(),
    )
    .unwrap();
    // The converted cutscene pair: stored, so a reader seeks in it.
    let mut videos = PackWriter::new();
    for (name, bytes) in [
        ("videos/intro.av1", vec![1u8; 4096]),
        ("videos/intro.opus", vec![2u8; 2048]),
        ("videos/intro.crop", b"0 0\n".to_vec()),
        ("videos/intro.meta", b"openforce.video.meta.v1\nfps_numerator=25\nfps_denominator=1\nduration_milliseconds=1000\naudio=1\n".to_vec()),
    ] {
        videos.add(EntryInput::stored(name, bytes));
    }
    std::fs::write(
        sf_assets::gamedata::videos_pack_path(&root),
        videos.finish().unwrap(),
    )
    .unwrap();
    // The layout under test: no pak/, no videos/.
    assert!(!root.join("pak").exists());
    assert!(!root.join("videos").exists());

    let mut vfs = sf_io::vfs::Vfs::new();
    let mounted = sf_assets::gamedata::mount_install_base(&mut vfs, &root, "").unwrap();
    assert!(mounted.packed, "base.ofpak is mounted");
    assert_eq!(mounted.paks, 0);
    assert_eq!(
        vfs.read_virtual("script/sndtracks.lua").unwrap(),
        b"the stream library"
    );
    assert!(vfs.read_virtual("sound/battle_fire_arrow_01.wav").is_ok());
    assert!(vfs.read_virtual("mesh/figure_elf_ranger.msb").is_ok());

    // A cutscene stream opens straight out of the pack, seekably.
    let archive = sf_pack::Archive::open(sf_assets::gamedata::videos_pack_path(&root)).unwrap();
    let mut stream = archive.open_stored("videos/intro.av1").unwrap();
    assert_eq!(stream.len(), 4096);
    stream.seek(std::io::SeekFrom::End(-8)).unwrap();
    let mut tail = Vec::new();
    stream.read_to_end(&mut tail).unwrap();
    assert_eq!(tail, vec![1u8; 8]);

    // A patch pack wins over the base and the folder packs by load order.
    let patches = root.join(sf_assets::gamedata::PATCH_DIR);
    std::fs::create_dir_all(&patches).unwrap();
    let mut patch = PackWriter::new();
    patch.add(EntryInput::new(
        "script/sndtracks.lua",
        b"the fixed stream library".to_vec(),
    ));
    std::fs::write(patches.join("fix1.ofpak"), patch.finish().unwrap()).unwrap();
    let sources = Sources::for_dir(&dir);
    assert_eq!(
        sources.read("script/sndtracks.lua").as_deref(),
        Some(&b"the fixed stream library"[..])
    );
    let mut vfs = sf_io::vfs::Vfs::new();
    sf_assets::gamedata::mount_install_base(&mut vfs, &root, "").unwrap();
    assert_eq!(
        vfs.read_virtual("script/sndtracks.lua").unwrap(),
        b"the fixed stream library"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// A direct read the scan accepts: the file (suffix) and the text of the line.
const KNOWN: &[(&str, &str, &str)] = &[
    (
        "openforce/src/install.rs",
        "gamedata.join(\"textures_hd\").is_dir()",
        "the old-ground-plan note's cheap gate only asks whether an HD folder or pack exists; the stems are then read through the sources",
    ),
    (
        "sf-assets/src/curated_textures.rs",
        "manifest.json",
        "the stale-converter warning reads the loose manifest; a packed folder has none: no warning",
    ),
    (
        "sf-assets/src/gamedata/mod.rs",
        "exact.is_file()",
        "the loose HD model's case-insensitive probe, behind the sources",
    ),
    (
        "sf-assets/src/gamedata/mod.rs",
        "if !dir.is_dir()",
        "whether a shard/curated root exists before it is probed as a conversion (chooses the root)",
    ),
    (
        "sf-assets/src/gamedata/mod.rs",
        ".any(|f| dir.join(f).is_dir()",
        "holds_conversion: whether a shard carries a converted folder or its .ofpak (the family \
         reads still go through Sources)",
    ),
    (
        "sf-assets/src/gamedata/source.rs",
        "dir.textures_dir().is_dir()",
        "archive_first: whether any loose texture folder is left to prefer over the archive",
    ),
    (
        "sf-install/src/lib.rs",
        "openforce-setup.json",
        "whether a folder is a curated game folder",
    ),
    (
        "sf-install/src/lib.rs",
        ".any(|name| dir.join(name).is_dir())",
        "whether a folder is a curated game folder",
    ),
    (
        "sf-render/src/cooked_mesh.rs",
        "with_extension(\"glb\").is_file()",
        "the cooked-twin writer's orphan sweep (a tool over a loose folder)",
    ),
    (
        "sf-render/src/hd_models.rs",
        "models_hd_dir().is_dir()",
        "pack_sources: whether a loose models_hd folder is left",
    ),
    (
        "sf-render/src/hd_models.rs",
        "folder_pack_path(\"models_hd\").is_file()",
        "pack_sources: whether models_hd.ofpak exists",
    ),
    (
        "sf-render/src/hd_models.rs",
        "std::fs::read(path).ok()",
        "the loose file's fallback after the sources (a case-sensitive file system)",
    ),
    (
        "openforce/src/install.rs",
        "SETUP_MANIFEST",
        "the setup's manifest beside the exe",
    ),
    (
        "openforce/src/shell/hdmodels.rs",
        "models_hd\").is_dir()",
        "whether models_hd exists as a folder or as a pack",
    ),
    (
        "sf-mod/src/runtime.rs",
        "if !dir.is_dir()",
        "a mod's own script subfolder (not an install family): a missing one is skipped",
    ),
];

const FS_READ: &[&str] = &[
    "fs::read(",
    "fs::read_to_string(",
    "read_dir(",
    "File::open(",
    ".is_file()",
    ".is_dir()",
    ".exists()",
];

const FOLDER_WORDS: &[&str] = &[
    "textures_hd",
    "models_hd",
    "faces_dir",
    "hd_texture(",
    "converted_texture(",
    "hd_model(",
    "textures_dir(",
    "\"faces\"",
    // `script/` is a pak family too (the retail install keeps `SndEnvSounds.lua`,
    // `SndTracks.lua` and the map scripts inside the paks).
    "\"script\"",
];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            if name != "tests" && name != "examples" && name != "target" {
                rust_files(&path, out);
            }
        } else if name.ends_with(".rs") && !name.contains("test") {
            out.push(path);
        }
    }
}

#[test]
fn install_folders_are_read_through_the_sources() {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let workspace = manifest
        .parent()
        .and_then(Path::parent)
        .expect("the workspace root");
    let mut files = Vec::new();
    let Ok(crates) = std::fs::read_dir(workspace.join("crates")) else {
        return;
    };
    for krate in crates.flatten() {
        rust_files(&krate.path().join("src"), &mut files);
    }
    rust_files(&workspace.join("apps/openforce/src"), &mut files);
    assert!(
        files.len() > 100,
        "the scan found only {} files",
        files.len()
    );

    let mut unknown: Vec<String> = Vec::new();
    for file in &files {
        let rel = file
            .strip_prefix(workspace)
            .unwrap_or(file)
            .to_string_lossy()
            .replace('\\', "/");
        let Ok(text) = std::fs::read_to_string(file) else {
            continue;
        };
        // Test modules are cut off: they build loose folders on purpose.
        let live: Vec<&str> = text
            .lines()
            .take_while(|l| !l.trim_start().starts_with("#[cfg(test)]"))
            .collect();
        for (i, line) in live.iter().enumerate() {
            let t = line.trim();
            if t.starts_with("//") || !FS_READ.iter().any(|p| t.contains(p)) {
                continue;
            }
            let lo = i.saturating_sub(3);
            let hi = (i + 3).min(live.len().saturating_sub(1));
            let near = live[lo..=hi].join("\n");
            if !FOLDER_WORDS.iter().any(|w| near.contains(w)) {
                continue;
            }
            let known = KNOWN
                .iter()
                .any(|(suffix, needle, _)| rel.ends_with(suffix) && t.contains(needle));
            if !known {
                unknown.push(format!("{rel}:{}: {t}", i + 1));
            }
        }
    }
    assert!(
        unknown.is_empty(),
        "direct reads of an install folder (a packed install has no such folder): read through \
         `Sources`, or list the line in KNOWN with its reason:\n{}",
        unknown.join("\n")
    );
}

/// Direct reads the editor's scan accepts: each is a loose file's read or a folder probe that
/// sits **behind** the base mount, never the only path to an install family.
const EDITOR_KNOWN: &[(&str, &str, &str)] = &[
    (
        "editor/src/cinematic/audio.rs",
        ".join(\"sound\").is_dir()",
        "whether a loose converted audio folder is left (else `audio.ofpak` is mounted)",
    ),
    (
        "editor/src/cinematic/audio.rs",
        "read_dir(&dir)",
        "the speech picker's walk of the mod's and the root's loose sound/speech; the pack's \
         names come from the mount",
    ),
    (
        "editor/src/uiskin/inventory.rs",
        "read_dir(root.join(folder))",
        "the UI skins' loose mesh/texture/cursor listing; the base mount's keys are listed too",
    ),
    (
        "editor/src/media/library.rs",
        "base.is_dir()",
        "the Sound and video window's probe of the mod's own loose videos/; the install's \
         `videos.ofpak` is opened in the same function",
    ),
    (
        "editor/src/media/library.rs",
        "dir.is_dir()",
        "the Sound and video window's probe of loose videos/ folders (enabled mods' loose roots, \
         an unpacked install), listed after the archives that hold them",
    ),
    (
        "editor/src/media/library.rs",
        "pack.is_file()",
        "whether the root's `videos.ofpak` exists before the window opens it as an archive",
    ),
    (
        "editor/src/assets/art.rs",
        "_ if file.is_dir() =>",
        "the media library's own origin path: a movie tile is a loose `videos/` folder (the mod's \
         or an unpacked install's) when that path is a folder, else the `videos.ofpak` the library \
         already opened",
    ),
    (
        "editor/src/assets/usages.rs",
        "if root.is_dir() {",
        "the readable Lua text the setup copies loose into the install (`resources/scripts`, else \
         `modding/Original Scripts`, SETUP-01-17 - the owner-approved exception to the \
         archives-only layout), and the unpacked corpus's `script/`/`object/` (a development \
         source, not an install family)",
    ),
    (
        "editor/src/particles/mod_effects.rs",
        "mod_dir.join(\"object\")",
        "the mod's own `object/` scripts, read through the editor's staged view of the project \
         folder (never the install: the mod's files shadow it)",
    ),
    (
        "editor/src/terrain/new_map.rs",
        "if path.is_dir() {",
        "the user-typed output path of the new-map dialog (introduced in 562f2e45c), not an \
         install read: the nearby `map` is the `map` file extension",
    ),
];

/// The install families a packed 0.1.6 install keeps **only** inside an archive: `base.ofpak`
/// (mesh, texture, sound, cursor, object, map, videos, and the original's source families), the
/// folder packs and `map.ofpak`. `data/`, `script/` and `modding/` stay loose, so a direct read
/// of those is not a packed-install failure.
const EDITOR_ARCHIVE_FAMILIES: &[&str] = &[
    "\"pak\"",
    "\"map\"",
    "\"sound\"",
    "\"videos\"",
    "\"texture\"",
    "\"mesh\"",
    "\"object\"",
    "\"cursor\"",
    "\"skinning\"",
    "\"animation\"",
    "\"figure_template\"",
];

/// The editor reads every archive-only family through the install's resolver too: its base mount
/// (`base.ofpak`, a loose `pak/`, `patches/`), the folder packs and `map.ofpak`, or a loose file
/// that wins over them. A direct read in `apps/editor/src` within three lines of one of the
/// family names fails unless it is listed in [`EDITOR_KNOWN`], exactly like the game crates'
/// scan above.
#[test]
fn the_editors_reads_go_through_the_install_resolver() {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let workspace = manifest
        .parent()
        .and_then(Path::parent)
        .expect("the workspace root");
    let mut files = Vec::new();
    rust_files(&workspace.join("apps/editor/src"), &mut files);
    assert!(
        files.len() > 60,
        "the scan found only {} editor files",
        files.len()
    );

    let mut unknown: Vec<String> = Vec::new();
    for file in &files {
        let rel = file
            .strip_prefix(workspace)
            .unwrap_or(file)
            .to_string_lossy()
            .replace('\\', "/");
        let Ok(text) = std::fs::read_to_string(file) else {
            continue;
        };
        // Test modules are cut off: they build loose folders on purpose.
        let live: Vec<&str> = text
            .lines()
            .take_while(|l| !l.trim_start().starts_with("#[cfg(test)]"))
            .collect();
        for (i, line) in live.iter().enumerate() {
            let t = line.trim();
            if t.starts_with("//") || !FS_READ.iter().any(|p| t.contains(p)) {
                continue;
            }
            let lo = i.saturating_sub(3);
            let hi = (i + 3).min(live.len().saturating_sub(1));
            let near = live[lo..=hi].join("\n");
            if !EDITOR_ARCHIVE_FAMILIES.iter().any(|w| near.contains(w)) {
                continue;
            }
            let known = EDITOR_KNOWN
                .iter()
                .any(|(suffix, needle, _)| rel.ends_with(suffix) && t.contains(needle));
            if !known {
                unknown.push(format!("{rel}:{}: {t}", i + 1));
            }
        }
    }
    assert!(
        unknown.is_empty(),
        "the editor reads an install family that a packed install keeps only in an archive: go \
         through `crate::install` (`InstallArt`, `base_mount`, `read_base`) and the game's base \
         mount, or list the line in EDITOR_KNOWN with its reason:\n{}",
        unknown.join("\n")
    );
}

/// The readers whose own constants name textures the curated lookup never sees (each constant is
/// a stem the reader hands to `Art::decoded_texture`): the file and the constants to read there.
const DIRECT_READER_CONSTANTS: &[(&str, &[&str])] = &[
    (
        "crates/sf-render/src/water.rs",
        &[
            "NORMAL_TEXTURES",
            "CLOUD_LAYER_TEXTURES",
            "CLOUD_TEXTURE",
            "SKY_LAYER_TEXTURE",
            "STAR_TEXTURE",
            "CLASSIC_SKY_TEXTURES",
            "LAVA_TEXTURE",
        ],
    ),
    ("crates/sf-render/src/shafts.rs", &["GLARE_TEXTURES"]),
];

fn read_source(workspace: &Path, relative: &str) -> String {
    std::fs::read_to_string(workspace.join(relative)).unwrap_or_else(|e| panic!("{relative}: {e}"))
}

/// Every `"..."` literal on a line that declares (or sits in the value of) one of `constants`.
fn declared_strings(text: &str, constants: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_value = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("pub const") || t.starts_with("const ") {
            in_value = constants
                .iter()
                .any(|name| t.contains(&format!(" {name} ")) || t.contains(&format!(" {name}:")));
        }
        if !in_value {
            continue;
        }
        let mut rest = t;
        while let Some(start) = rest.find('"') {
            let after = &rest[start + 1..];
            let Some(end) = after.find('"') else {
                break;
            };
            out.push(after[..end].to_string());
            rest = &after[end + 1..];
        }
        if t.ends_with(';') {
            in_value = false;
        }
    }
    out
}

#[test]
fn the_prune_keeps_every_name_a_reader_states() {
    use sf_assets::gamedata::prune::{verdict, Converted};

    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let workspace = manifest
        .parent()
        .and_then(Path::parent)
        .expect("the workspace root");

    // The worst case for the prune: every texture and every MP3 is claimed to have a converted
    // twin, so only the readers' own rules can keep an entry. A reader that names a texture
    // outside them fails here instead of losing its file on a packed install.
    let mut converted = Converted::default();
    let mut names: Vec<String> = Vec::new();

    // Full install paths a reader states literally (a format placeholder is a template, not a
    // name: its stem comes from data and is covered by the class rules or the effect meshes).
    let mut files = Vec::new();
    for krate in [
        "crates/sf-render/src",
        "apps/openforce/src",
        "apps/editor/src",
    ] {
        rust_files(&workspace.join(krate), &mut files);
    }
    assert!(
        files.len() > 100,
        "the scan found only {} files",
        files.len()
    );
    for file in &files {
        let Ok(text) = std::fs::read_to_string(file) else {
            continue;
        };
        let live: Vec<&str> = text
            .lines()
            .take_while(|l| !l.trim_start().starts_with("#[cfg(test)]"))
            .collect();
        for line in live {
            let t = line.trim();
            if t.starts_with("//") {
                continue;
            }
            for prefix in ["texture/", "sound/"] {
                let mut rest = t;
                while let Some(at) = rest.find(&format!("\"{prefix}")) {
                    let start = at + 1;
                    let after = &rest[start..];
                    let Some(end) = after.find('"') else {
                        break;
                    };
                    let literal = &after[..end];
                    rest = &after[end + 1..];
                    if literal.contains('{')
                        || literal.contains('<')
                        || literal.contains('%')
                        || literal.ends_with('/')
                    {
                        continue;
                    }
                    names.push(literal.to_string());
                }
            }
        }
    }

    for (relative, constants) in DIRECT_READER_CONSTANTS {
        let text = read_source(workspace, relative);
        let stems = declared_strings(&text, constants);
        assert!(
            !stems.is_empty(),
            "{relative}: none of {constants:?} was found; the reader's names moved"
        );
        for stem in stems {
            if stem.is_empty() || !stem.is_ascii() {
                continue;
            }
            names.push(format!("texture/{stem}.dds"));
            names.push(format!("texture/{stem}.tga"));
        }
    }
    // The minimap's base maps (a prefix, not a full name) and the UI's probes.
    names.push("texture/landscape_island_03_grass.dds".to_string());
    names.push("texture/ui_frame.tga".to_string());
    names.push("texture/font_fonttable_1024_18px.tga".to_string());
    names.push("texture/editor/brush.tga".to_string());
    // A lake bump frame (`water/wm_{i:04}` in water.rs).
    names.push("texture/water/wm_0001.tga".to_string());

    for name in &names {
        // Claim a converted twin for exactly this name's stem.
        let stem = sf_assets::gamedata::prune::texture_stem(name);
        converted.add_texture(&stem);
        if name.starts_with("sound/") {
            converted.add_opus(&name.replace(".mp3", ".opus"));
        }
        let verdict = verdict(name, &converted);
        assert!(
            verdict.keep(),
            "a reader opens {name} and the prune would drop it ({}); add the reader's rule to \
             sf_assets::gamedata::prune or keep the name there",
            verdict.reason()
        );
    }
}

#[test]
fn a_pruned_base_pack_still_serves_what_the_readers_open() {
    use sf_assets::gamedata::prune::{verdict, Converted};

    // The converted twins: one texture and one Opus. Every entry of the base pack that a twin
    // serves goes; the readers' names stay.
    let mut converted = Converted::default();
    converted.add_texture("shadowed");
    converted.add_texture("ui_frame");
    converted.add_opus("sound/music/town.opus");

    let entries = [
        ("texture/shadowed.dds", false),
        ("texture/ui_frame.tga", true),
        ("texture/terrain/grass_l8.tga", true),
        ("texture/only_hd.dds", true),
        ("sound/music/town.mp3", false),
        ("sound/music/stereo.mp3", true),
        ("sound/steps/grass_01.wav", true),
        ("script/sndtracks.lua", true),
        ("mesh/figure_elf_ranger.msb", true),
    ];
    let root = scratch("prune");
    let mut base = PackWriter::new();
    for (name, keep) in entries {
        assert_eq!(verdict(name, &converted).keep(), keep, "{name}");
        if keep {
            base.add(EntryInput::new(
                name,
                format!("{name}|").repeat(40).into_bytes(),
            ));
        }
    }
    std::fs::write(
        sf_assets::gamedata::base_pack_path(&root),
        base.finish().unwrap(),
    )
    .unwrap();

    let mut vfs = sf_io::vfs::Vfs::new();
    sf_assets::gamedata::mount_install_base(&mut vfs, &root, "").unwrap();
    for (name, keep) in entries {
        assert_eq!(
            vfs.read_virtual(name).is_ok(),
            keep,
            "{name}: the pruned base pack does not answer as the prune planned"
        );
    }
    let _ = std::fs::remove_dir_all(&root);
}
