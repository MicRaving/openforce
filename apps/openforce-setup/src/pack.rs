// SPDX-License-Identifier: GPL-3.0-or-later
//! "Pack data folders": each converted data folder of the install becomes one `.ofpak`.
//!
//! The install root holds `textures/`, `textures_hd/`, `models_hd/`, `faces/` and `audio/`
//! ([`sf_assets::gamedata::FOLDER_PACKS`]); after the conversions each becomes
//! `<root>/<folder>.ofpak` with entries named `<folder>/<path>` (`docs/spec/ASSETS-04-PACK.md`,
//! `docs/spec/SETUP-01-INSTALL.md`). The game reads the same names from the pack that it read from
//! the folder, behind any loose file and below every mod (`sf_assets::gamedata::Sources`).
//!
//! # The safe order
//!
//! 1. the pack is written next to its final name (`<folder>.ofpak.tmp`), one file in memory at a
//!    time ([`sf_pack::pack_files`]);
//! 2. it is **verified**: the entry count, and for every file its size and crc32 against the entry,
//!    and every entry's payload through the reader ([`sf_pack::verify_files`]);
//! 3. only then it replaces `<folder>.ofpak`, and the loose files that went in are removed.
//!
//! A failure at any step leaves the loose folder exactly as it was.
//!
//! # What stays loose
//!
//! * `.png` files (the upscaler's working images: the next run re-derives from them, the game
//!   never reads them) and `*.tmp`;
//! * the converters' own `manifest.json` files, which they read by path.
//!
//! # A second run
//!
//! The converters find their outputs on disk. [`restore`] puts back, from a pack, the files of a
//! folder that a stage is about to look for and that are not on disk, so a re-run is incremental
//! and the stage that follows packs again.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sf_core::error::{Error, ErrorKind, R};
use sf_pack::{Archive, StreamInput};

/// The folders that are packed, in the order they are written: the converted folders OpenForce
/// writes, then the install's `map/` (`map.ofpak`, read by name through `MapSources` in the game),
/// then `videos/` (the converted cutscene streams, `videos.ofpak`, read through the archive).
pub fn folders() -> &'static [&'static str] {
    const ALL: [&str; 7] = [
        "textures",
        "textures_hd",
        "models_hd",
        "faces",
        "audio",
        "map",
        "videos",
    ];
    &ALL
}

/// Whether the loose files of `folder` stay after its pack is written. None do: every folder is
/// replaced by its pack once the pack verified. `map/` was the one exception until the game, the
/// editor and the headless tools all read a map by name through `sf_mod::MapSources`
/// (CAMPAIGN-PACK lane C): a map is found in the loose folder first and in `map.ofpak` when the
/// folder has not got it. This works on OpenForce's own game folder; the player's install is never
/// touched.
pub fn keeps_loose(_folder: &str) -> bool {
    false
}

/// What one folder's pack did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Packed {
    pub folder: String,
    pub files: usize,
    pub original_bytes: u64,
    pub pack_bytes: u64,
    /// Loose files removed after the pack verified.
    pub removed: usize,
    /// The existing pack already held exactly these files (same names, same sizes, none newer
    /// than the pack): it was kept as it is and not written again.
    pub reused: bool,
    /// Entries the pack does not store because a converted twin serves them (the base pack's
    /// prune, ASSETS-04-PACK-9; 0 for a folder pack).
    pub pruned: usize,
}

fn err(what: &str, e: impl std::fmt::Display) -> Error {
    Error::new(ErrorKind::Io).context(format!("{what}: {e}"))
}

/// Whether a file of a data folder goes into its pack.
///
/// The converters' `manifest.json` **does**: it is the record that tells a re-run what is current,
/// and a packed install has no loose folder to keep it in (`docs/spec/ASSETS-04-PACK.md`). The
/// upscaler's working images (`.png`) and half-written temporaries never go in.
fn goes_in(relative: &str) -> bool {
    let lower = relative.to_ascii_lowercase();
    !(lower.ends_with(".png") || lower.ends_with(".tmp"))
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        match entry.file_type() {
            Ok(t) if t.is_dir() => walk(&path, out),
            Ok(t) if t.is_file() => out.push(path),
            _ => {}
        }
    }
}

/// The files of `<root>/<folder>` that go into its pack, as pack inputs (`<folder>/<relative>`).
pub fn plan_folder(root: &Path, folder: &str) -> Vec<StreamInput> {
    let base = root.join(folder);
    let mut files = Vec::new();
    walk(&base, &mut files);
    files.sort();
    files
        .into_iter()
        .filter_map(|path| {
            let relative = path.strip_prefix(root).ok()?;
            let name = relative.to_string_lossy().replace('\\', "/");
            goes_in(&name).then(|| StreamInput::new(name, path))
        })
        .collect()
}

/// Pack `<root>/<folder>` into `<root>/<folder>.ofpak`, verify it, and remove the loose files.
/// `progress` gets the bytes of each file written and then verified, and returns `false` to
/// stop (the folder is untouched then). `Ok(None)`: the folder has nothing to pack.
#[allow(dead_code)] // the plain form: the tests and a caller with no stamp
pub fn pack_folder(
    root: &Path,
    folder: &str,
    progress: &mut dyn FnMut(u64) -> bool,
) -> R<Option<Packed>> {
    pack_folder_with_stamp(root, folder, None, progress)
}

/// [`pack_folder`] with the pack's own **stamp** (`pack-info.json`, from `packs::stamp_json`)
/// written as the entry `<folder>/pack-info.json` before the pack is made: a pack this setup
/// writes says whose converter made it, so a downloaded pack and a local one can be told apart
/// without the file beside it (`packs::stamp_in` reads it first). The file is left in the folder
/// only for the duration of the pack, and only rewritten when its text changed, so a re-run's
/// up-to-date check still holds.
pub fn pack_folder_with_stamp(
    root: &Path,
    folder: &str,
    stamp: Option<&str>,
    progress: &mut dyn FnMut(u64) -> bool,
) -> R<Option<Packed>> {
    if let Some(stamp) = stamp {
        // Nothing to pack (a folder left with only its manifest or its working images): do not
        // write a stamp for a pack that will not be made.
        if plan_folder(root, folder).is_empty() {
            return Ok(None);
        }
        let dir = root.join(folder);
        if dir.is_dir() {
            let path = dir.join(crate::packs::STAMP_NAME);
            let current = std::fs::read(&path).is_ok_and(|have| have == stamp.as_bytes());
            if !current {
                std::fs::write(&path, stamp.as_bytes())
                    .map_err(|e| err(&format!("write {}", path.display()), e))?;
            }
        }
    }
    pack_folder_files(root, folder, progress)
}

/// The pack itself, once its stamp file is in place.
fn pack_folder_files(
    root: &Path,
    folder: &str,
    progress: &mut dyn FnMut(u64) -> bool,
) -> R<Option<Packed>> {
    // A pack that holds any entry the loose folder has not is the folder's whole content, and the
    // loose files are the part a stage restored or wrote (a stage reads some of it, leaving the
    // rest packed): put the rest back before packing, so a repack never shrinks the pack to the
    // subset - not even when the loose subset is exactly as large as the pack (the owner's
    // interrupted state: one restored output beside a one-entry pack).
    let pack = root.join(format!("{folder}.{}", sf_pack::PACK_EXTENSION));
    let loose = plan_folder(root, folder);
    if !loose.is_empty() {
        if let Ok(archive) = Archive::open(&pack) {
            let loose_names: std::collections::BTreeSet<&str> =
                loose.iter().map(|input| input.name.as_str()).collect();
            let missing_loose = archive
                .entries()
                .iter()
                .any(|entry| !loose_names.contains(entry.name.as_str()));
            if missing_loose {
                // A failed restore aborts the repack with the old pack untouched: sealing the
                // loose subset over it would delete every entry that lives only in the pack
                // (audit 2026-12-12, "A failed restore during repacking silently shrinks the
                // pack").
                restore(root, folder, &mut |_| true).map_err(|e| {
                    e.context(format!(
                        "put back the packed files of {folder} before repacking it"
                    ))
                })?;
                // Defence in depth: if the pack still holds a file the loose folder has not
                // got (an entry the restore could not make loose), refuse to pack rather than
                // shrink the pack to the subset.
                let restored: std::collections::BTreeSet<String> = plan_folder(root, folder)
                    .iter()
                    .map(|input| input.name.clone())
                    .collect();
                if archive
                    .entries()
                    .iter()
                    .any(|entry| goes_in(&entry.name) && !restored.contains(&entry.name))
                {
                    return Err(Error::new(ErrorKind::Io).context(format!(
                        "{folder}: the pack holds entries the loose folder does not, and they \
                         could not be put back; the pack is left untouched"
                    )));
                }
            }
        }
    }
    let inputs = plan_folder(root, folder);
    if inputs.is_empty() {
        return Ok(None);
    }
    let final_path = root.join(format!("{folder}.{}", sf_pack::PACK_EXTENSION));
    if unchanged(&final_path, &inputs) {
        // A re-run whose stages brought nothing new: the pack stands, only the restored loose
        // copies are dropped again.
        let mut removed = 0;
        if !keeps_loose(folder) {
            removed = remove_loose(&inputs).0;
            prune_empty(&root.join(folder));
        }
        let archive = Archive::open(&final_path).map_err(Error::from)?;
        return Ok(Some(Packed {
            folder: folder.to_string(),
            files: inputs.len(),
            original_bytes: archive.original_bytes(),
            pack_bytes: archive.file_len(),
            removed,
            reused: true,
            pruned: 0,
        }));
    }
    let temp = root.join(format!("{folder}.{}.tmp", sf_pack::PACK_EXTENSION));
    let abandon = |e: sf_pack::PackError| {
        let _ = std::fs::remove_file(&temp);
        Error::from(e)
    };
    let report = sf_pack::pack_files(&temp, inputs.clone(), &mut *progress).map_err(abandon)?;
    sf_pack::verify_files(&temp, &inputs, &mut *progress).map_err(abandon)?;
    std::fs::rename(&temp, &final_path).map_err(|e| {
        let _ = std::fs::remove_file(&temp);
        err(&format!("replace {}", final_path.display()), e)
    })?;
    let mut removed = 0;
    if !keeps_loose(folder) {
        removed = remove_loose(&inputs).0;
        prune_empty(&root.join(folder));
    }
    Ok(Some(Packed {
        folder: folder.to_string(),
        files: inputs.len(),
        original_bytes: report.entries.iter().map(|e| e.original_size).sum(),
        pack_bytes: report.file_len,
        removed,
        reused: false,
        pruned: 0,
    }))
}

/// Whether the pack at `pack` already holds exactly `inputs` plus `extra` entries of its own (the
/// base pack's stamp): the same entry count, every input present with the same size, and no input
/// file modified after the pack was written.
fn pack_holds(pack: &Path, inputs: &[StreamInput], extra: usize) -> bool {
    let Ok(archive) = Archive::open(pack) else {
        return false;
    };
    let Ok(pack_time) = std::fs::metadata(pack).and_then(|m| m.modified()) else {
        return false;
    };
    if archive.entries().len() != inputs.len() + extra {
        return false;
    }
    inputs.iter().all(|input| {
        let size = match (input.size, std::fs::metadata(&input.path).map(|m| m.len())) {
            (Some(size), _) => size,
            (None, Ok(len)) => len,
            (None, Err(_)) => return false,
        };
        archive
            .entry(&input.name)
            .is_some_and(|e| e.original_size == size)
            && std::fs::metadata(&input.path)
                .is_ok_and(|m| m.modified().is_ok_and(|t| t <= pack_time))
    })
}

/// Whether the pack at `pack` already holds exactly `inputs`: the same number of entries, every
/// input present with the same size, and no input file modified after the pack was written
/// (a restored file carries the pack's own time, see [`restore`]).
fn unchanged(pack: &Path, inputs: &[StreamInput]) -> bool {
    pack_holds(pack, inputs, 0)
}

/// Remove the empty folders under (and including) `dir`; a folder that still holds a file stays.
fn prune_empty(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            prune_empty(&entry.path());
        }
    }
    let _ = std::fs::remove_dir(dir);
}

/// One PAK archive's entries, from its **name table only** (the header, the entry table and the
/// packed names; the payloads are not read): `(mounted path, payload offset, size)`.
fn pak_entries(pak: &Path) -> R<Vec<(String, u64, u64)>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file =
        std::fs::File::open(pak).map_err(|e| err(&format!("open {}", pak.display()), e))?;
    let file_len = file
        .metadata()
        .map_err(|e| err(&format!("stat {}", pak.display()), e))?
        .len();
    let mut header = [0u8; 0x5C];
    file.read_exact(&mut header)
        .map_err(|e| err(&format!("read {}", pak.display()), e))?;
    let le = |at: usize| -> u64 {
        header.get(at..at + 4).map_or(0, |b| {
            u64::from(u32::from_le_bytes([
                b.first().copied().unwrap_or(0),
                b.get(1).copied().unwrap_or(0),
                b.get(2).copied().unwrap_or(0),
                b.get(3).copied().unwrap_or(0),
            ]))
        })
    };
    let count = le(0x4C);
    let table_end = 0x5C + count * 16;
    let declared = le(0x54);
    let need = table_end.max(declared).min(file_len);
    // The same bound `sf_audio`'s index read uses: a damaged name-table field must not drive an
    // allocation.
    if need > 64 * 1024 * 1024 {
        return Err(Error::new(ErrorKind::Limit).context(format!(
            "{}: the name table wants {need} bytes",
            pak.display()
        )));
    }
    let need = usize::try_from(need).unwrap_or(0);
    let mut prefix = vec![0u8; need];
    file.seek(SeekFrom::Start(0))
        .map_err(|e| err(&format!("seek {}", pak.display()), e))?;
    file.read_exact(&mut prefix)
        .map_err(|e| err(&format!("read {}", pak.display()), e))?;
    let archive = sf_io::pak::PakArchive::parse(&prefix)
        .map_err(|e| Error::new(ErrorKind::Parse).context(format!("{}: {e}", pak.display())))?;
    let base = u64::try_from(archive.data_base()).unwrap_or(u64::MAX);
    Ok(archive
        .entries()
        .into_iter()
        .map(|e| {
            (
                e.full_path(),
                base.saturating_add(u64::from(e.data_offset)),
                u64::from(e.file_size),
            )
        })
        .collect())
}

/// The original's PAK entries in one list, in the engine's mount order with a later archive
/// winning: each is a **range** of its archive file (a PAK's payloads are stored raw, so the
/// packer copies the bytes without unpacking the archives to disk first).
///
/// The **full** tree. [`base_wanted`] is what the pack holds; this is what the install's tree
/// would have served, kept for the tools and the tests that ask.
pub fn base_inputs(original: &Path) -> R<Vec<StreamInput>> {
    let dir = original.join(sf_install::PAK_DIR);
    let mut paks: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pak")))
                .collect()
        })
        .unwrap_or_default();
    sf_io::pak::sort_mount_order(&mut paks);
    let mut winning: std::collections::BTreeMap<String, StreamInput> =
        std::collections::BTreeMap::new();
    for pak in &paks {
        for (name, offset, size) in pak_entries(pak)? {
            let key = name.to_ascii_lowercase().replace('\\', "/");
            winning.insert(
                key.clone(),
                StreamInput::range(key, pak.clone(), offset, size),
            );
        }
    }
    // The original's **loose** copies of those families sit over the paks in the mounted tree
    // (and hold files the archives do not: the language font sheets, `texture/font_fonttable_*`,
    // are only ever loose). They go into the pack as whole files, winning over the pak entry of
    // the same name - exactly the order the instal's own tree serves.
    for folder in BASE_FOLDERS {
        let dir = original.join(folder);
        let mut files = Vec::new();
        walk(&dir, &mut files);
        for path in files {
            let Ok(rel) = path.strip_prefix(original) else {
                continue;
            };
            let key = rel
                .to_string_lossy()
                .replace('\\', "/")
                .to_ascii_lowercase();
            winning.insert(key.clone(), StreamInput::new(key, path));
        }
    }
    Ok(winning.into_values().collect())
}

/// What the base pack holds: [`base_inputs`] minus every entry a converted twin serves
/// (`sf_assets::gamedata::prune::verdict`, ASSETS-04-PACK-9). The reader's exceptions - the UI's
/// own art, the effect atlas, the sky/water/lake art, the terrain levels, the WAVs and twinless
/// MP3s, and every mesh, script, cursor and data file - are decided there, from the readers.
///
/// `root` is the install the converted packs are read from: `textures.ofpak`, `audio.ofpak` and
/// `base.ofpak` (the material bitmaps of the meshes the effect atlas loads). A row the run chose
/// not to convert leaves its pack absent, so nothing it serves is dropped and a re-run restores
/// those entries from the original install. Returns the wanted inputs and how many entries went.
pub fn base_wanted(original: &Path, root: &Path) -> R<(Vec<StreamInput>, usize)> {
    let converted = sf_assets::gamedata::prune::converted(root, atlas_meshes(root).as_ref());
    let inputs = base_inputs(original)?;
    let total = inputs.len();
    let kept: Vec<StreamInput> = inputs
        .into_iter()
        .filter(|input| sf_assets::gamedata::prune::verdict(&input.name, &converted).keep())
        .collect();
    let dropped = total.saturating_sub(kept.len());
    Ok((kept, dropped))
}

/// The meshes the effect atlas loads: every object's `meshes_of` in the effect library the
/// install's own scripts build (`sf-render/src/effects/draw.rs`, `EffectArt::load`, over
/// `EffectLibrary::load`). Their material bitmaps are read from the install file directly, so the
/// base pack keeps them.
///
/// `None` when the library cannot be built (a damaged or foreign install): the prune then keeps the
/// bitmaps of every mesh, the safe superset (ASSETS-04-PACK-9).
fn atlas_meshes(root: &Path) -> Option<std::collections::BTreeSet<String>> {
    let archive = Archive::open(sf_assets::gamedata::base_pack_path(root)).ok()?;
    let read = |path: &str| archive.read(path).ok();
    let library = sf_render::effects::EffectLibrary::load(&read).ok()?;
    let mut out = std::collections::BTreeSet::new();
    for object in 0..library.objects.len() {
        out.extend(library.meshes_of(object));
    }
    Some(out)
}

/// Pack the original PAKs' entries into `<root>/base.ofpak` (entries named as the mounted VFS saw
/// them: `sound/...`, `script/...`, `texture/...`), verify it, and remove the install's redundant
/// copy of the archives and of the folders the pack now serves.
///
/// Only the entries [`base_wanted`] keeps go in, so the pack is written **pruned** whenever the
/// converted packs already exist (a re-run, or the pack stage's pass after the first run's
/// conversions). The pack is written to `base.ofpak.tmp`, verified (every entry's size, crc32 and
/// payload), then renamed; only then is anything removed. A re-run whose original archives and
/// converted packs are unchanged keeps the pack (`pack_holds`). `Ok(None)`: the original has no
/// paks.
pub fn pack_base(
    original: &Path,
    root: &Path,
    stamp: Option<&str>,
    progress: &mut dyn FnMut(u64) -> bool,
) -> R<Option<Packed>> {
    let (mut inputs, dropped) = base_wanted(original, root)?;
    if inputs.is_empty() {
        return Ok(None);
    }
    let final_path = sf_assets::gamedata::base_pack_path(root);
    // The pack is current when its entries are and its embedded stamp is the wanted one; the
    // stamp is written to a scratch file inside the install only while a repack is needed (its
    // mtime must not make every run look stale).
    let stamp_current = match stamp {
        None => true,
        Some(wanted) => Archive::open(&final_path)
            .ok()
            .and_then(|archive| archive.read(crate::packs::STAMP_NAME).ok())
            .is_some_and(|have| have == wanted.as_bytes()),
    };
    if !pack_holds(&final_path, &inputs, usize::from(stamp.is_some())) || !stamp_current {
        let stamp_file = root.join(".base-pack-info.json");
        if let Some(stamp) = stamp {
            std::fs::write(&stamp_file, stamp.as_bytes())
                .map_err(|e| err(&format!("write {}", stamp_file.display()), e))?;
            let len = stamp.len() as u64;
            inputs.push(StreamInput::range(
                crate::packs::STAMP_NAME,
                stamp_file.clone(),
                0,
                len,
            ));
        }
        let temp = root.join(format!(
            "{}.{}.tmp",
            sf_assets::gamedata::BASE_PACK,
            sf_pack::PACK_EXTENSION
        ));
        let abandon = |e: sf_pack::PackError| {
            let _ = std::fs::remove_file(&temp);
            Error::from(e)
        };
        let report = sf_pack::pack_files(&temp, inputs.clone(), &mut *progress).map_err(abandon)?;
        sf_pack::verify_files(&temp, &inputs, &mut *progress).map_err(abandon)?;
        std::fs::rename(&temp, &final_path).map_err(|e| {
            let _ = std::fs::remove_file(&temp);
            err(&format!("replace {}", final_path.display()), e)
        })?;
        let _ = std::fs::remove_file(&stamp_file);
        let _ = report;
    }
    let archive = Archive::open(&final_path).map_err(Error::from)?;
    let packed = Packed {
        folder: "base".to_string(),
        files: archive.entries().len(),
        original_bytes: archive.original_bytes(),
        pack_bytes: archive.file_len(),
        removed: 0,
        reused: false,
        pruned: dropped,
    };
    Ok(Some(packed))
}

/// Remove the loose files of `folder` without writing a pack (a pack placed as it is already
/// holds them). Returns how many files went.
pub fn discard_loose(root: &Path, folder: &str) -> usize {
    let inputs = plan_folder(root, folder);
    let removed = remove_loose(&inputs).0;
    prune_empty(&root.join(folder));
    removed
}

/// What the pack stage would do with one folder, without writing anything: the dry run's answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Would {
    /// The folder holds no packable file and no pack: nothing to do.
    Nothing,
    /// The pack already holds exactly the loose files (and carries the wanted stamp).
    Current { files: usize },
    /// A pack would be written from `files` loose files.
    Repack { files: usize },
}

/// [`Would`] for `folder` (`stamp`: the pack-info.json the pack stage would embed).
pub fn would(root: &Path, folder: &str, stamp: Option<&str>) -> Would {
    let inputs = plan_folder(root, folder);
    let pack = root.join(format!("{folder}.{}", sf_pack::PACK_EXTENSION));
    if inputs.is_empty() {
        return if pack.is_file() {
            Would::Current { files: 0 }
        } else {
            Would::Nothing
        };
    }
    let stamp_current = match stamp {
        None => true,
        Some(wanted) => Archive::open(&pack)
            .ok()
            .and_then(|archive| archive.read(crate::packs::STAMP_NAME).ok())
            .is_some_and(|have| have == wanted.as_bytes()),
    };
    if stamp_current && unchanged(&pack, &inputs) {
        Would::Current {
            files: inputs.len(),
        }
    } else {
        Would::Repack {
            files: inputs.len(),
        }
    }
}

/// [`Would`] for the base pack (`base.ofpak` holds the entries [`base_wanted`] keeps and the
/// wanted stamp).
pub fn base_would(original: &Path, root: &Path, stamp: Option<&str>) -> Would {
    let Ok((inputs, _)) = base_wanted(original, root) else {
        return Would::Nothing;
    };
    if inputs.is_empty() {
        return Would::Nothing;
    }
    let final_path = sf_assets::gamedata::base_pack_path(root);
    let Ok(archive) = Archive::open(&final_path) else {
        return Would::Repack {
            files: inputs.len(),
        };
    };
    let stamp_current = match stamp {
        None => true,
        Some(wanted) => archive
            .read(crate::packs::STAMP_NAME)
            .is_ok_and(|have| have == wanted.as_bytes()),
    };
    let all_there = inputs.iter().all(|input| {
        let size = input
            .size
            .or_else(|| std::fs::metadata(&input.path).ok().map(|m| m.len()));
        archive
            .entry(&input.name)
            .zip(size)
            .is_some_and(|(entry, size)| entry.original_size == size)
    });
    if stamp_current
        && all_there
        && archive.entries().len() == inputs.len() + usize::from(stamp.is_some())
    {
        Would::Current {
            files: inputs.len(),
        }
    } else {
        Would::Repack {
            files: inputs.len(),
        }
    }
}

/// Whether every one of `outputs` (paths under `root`, `/`-separated) is there: the loose file,
/// or its folder pack's entry. The setup record's answer to "is a whole stage current?", without
/// opening a converter or unpacking a pack.
pub fn outputs_present(root: &Path, outputs: &[String]) -> bool {
    let mut packs: BTreeMap<String, Option<Archive>> = BTreeMap::new();
    outputs.iter().all(|relative| {
        if root.join(relative).is_file() {
            return true;
        }
        let folder = relative.split('/').next().unwrap_or_default().to_string();
        let pack = packs.entry(folder.clone()).or_insert_with(|| {
            Archive::open(root.join(format!("{folder}.{}", sf_pack::PACK_EXTENSION))).ok()
        });
        pack.as_ref()
            .is_some_and(|archive| archive.contains(relative))
    })
}

/// The files a converted folder serves, relative to `root` and `/`-separated: the loose folder's
/// and the folder pack's, with one of `extensions` (every file when the list is empty). The setup's
/// stage record lists these, so a record written on a packed install names the whole folder and
/// stands in for the next run - a record built from the loose folder alone is empty exactly when
/// the folder is packed, which is how a current install came to look unconverted
/// (`docs/spec/ASSETS-04-PACK.md`, `ASSETS-04-PACK-8`).
pub fn outputs_served(root: &Path, folder: &str, extensions: &[&str]) -> Vec<String> {
    sfkit::folder_files::FolderFiles::open(root, folder)
        .names()
        .into_iter()
        .filter(|name| {
            extensions.is_empty()
                || Path::new(name)
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| {
                        let extension = extension.to_ascii_lowercase();
                        extensions.iter().any(|want| *want == extension)
                    })
        })
        .map(|name| format!("{folder}/{name}"))
        .collect()
}

/// Remove the half-written temporaries a stopped or killed run left in `<root>/<folder>`
/// (`*.tmp`: a restore's, an encode's, a pack's scratch). They are never packed and never read,
/// and a folder that keeps only them must not look like a folder a stage still has to fill.
/// Returns how many files went.
pub fn tidy_loose(root: &Path, folder: &str) -> usize {
    let base = root.join(folder);
    let mut files = Vec::new();
    walk(&base, &mut files);
    let mut removed = 0;
    for path in files {
        if path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("tmp"))
            && std::fs::remove_file(&path).is_ok()
        {
            removed += 1;
        }
    }
    // A folder a no-op run created empty (the converters make their output folder before they
    // find nothing to do) is not part of the packed layout either.
    prune_empty(&base);
    removed
}

/// Remove the packed loose files. A file another handle holds for a moment (a scanner, a player
/// that just read it) is tried again once; one that still stays is returned, so a stage can say
/// so instead of leaving a silent duplicate. Returns `(removed, staying)`.
fn remove_loose(inputs: &[StreamInput]) -> (usize, Vec<String>) {
    let mut removed = 0;
    let mut staying = Vec::new();
    for input in inputs {
        if std::fs::remove_file(&input.path).is_ok() {
            removed += 1;
            continue;
        }
        if !input.path.exists() {
            removed += 1;
            continue;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
        if std::fs::remove_file(&input.path).is_ok() || !input.path.exists() {
            removed += 1;
        } else {
            staying.push(input.name.clone());
        }
    }
    (removed, staying)
}

/// The top-level folders the base pack replaces: the original's source families. Only these are
/// removed once the pack serves them (the converted folders have their own packs, `map/` its own,
/// and `data/`, `script/`, `mod/` are read by path).
pub const BASE_FOLDERS: [&str; 7] = [
    "texture",
    "mesh",
    "skinning",
    "animation",
    "figure_template",
    "cursor",
    "object",
];

/// Remove the install's copy of the original's source material once `base.ofpak` serves it: the
/// `pak/` archives themselves, and each of [`BASE_FOLDERS`] whose every file has an entry in the
/// pack. A folder with even one file the pack does not hold (a loose override someone put in the
/// copy) stays whole, and the count of files it keeps is reported.
pub fn remove_covered(root: &Path, pack: &Archive) -> (Vec<String>, Vec<String>) {
    let mut removed = Vec::new();
    let mut kept = Vec::new();
    let pak_dir = root.join(sf_install::PAK_DIR);
    if pak_dir.is_dir() {
        let bytes = dir_bytes(&pak_dir);
        match std::fs::remove_dir_all(&pak_dir) {
            Ok(()) => removed.push(format!("pak ({:.2} GiB)", bytes as f64 / 1_073_741_824.0)),
            Err(e) => kept.push(format!("pak: {e}")),
        }
    }
    for name in BASE_FOLDERS {
        let dir = root.join(name);
        if !dir.is_dir() {
            continue;
        }
        let mut files = Vec::new();
        walk(&dir, &mut files);
        if files.is_empty() {
            continue;
        }
        let all_covered = files.iter().all(|path| {
            path.strip_prefix(root)
                .ok()
                .map(|rel| rel.to_string_lossy().replace('\\', "/"))
                .is_some_and(|name| pack.contains(&name))
        });
        if !all_covered {
            kept.push(format!(
                "{name} ({} file(s) not in base.ofpak)",
                files.len()
            ));
            continue;
        }
        let bytes = dir_bytes(&dir);
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => removed.push(format!("{name} ({:.1} MiB)", bytes as f64 / 1_048_576.0)),
            Err(e) => kept.push(format!("{name}: {e}")),
        }
    }
    (removed, kept)
}

/// The bytes under `dir`, recursively.
fn dir_bytes(dir: &Path) -> u64 {
    let mut files = Vec::new();
    walk(dir, &mut files);
    files
        .iter()
        .filter_map(|p| std::fs::metadata(p).ok().map(|m| m.len()))
        .sum()
}

/// Where a release's patch packs are read from: a `patches/` folder beside the setup programme
/// (the zip ships it), and `OPENFORCE_PATCHES` when it names another folder. Only `*.ofpak`.
pub fn patch_sources() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(here) = sf_install::exe_dir() {
        let beside = here.join(sf_assets::gamedata::PATCH_DIR);
        if beside.is_dir() {
            dirs.push(beside);
        }
    }
    if let Some(env) = std::env::var_os("OPENFORCE_PATCHES").filter(|v| !v.is_empty()) {
        let dir = PathBuf::from(env);
        if dir.is_dir() && !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    dirs
}

/// Install the patch packs: every verified `*.ofpak` of [`patch_sources`] into
/// `<root>/patches/` (sorted by file name, which is the load order: a later pack wins over an
/// earlier one, and all of them over the folder packs and the base pack - `Sources::for_dir`
/// and `mount_install_base`). A pack is verified by reading **every entry** through the reader
/// (each payload's crc32) before it is copied; a corrupt one is refused by name and not
/// installed. A pack that is already installed with the same bytes is left alone. Returns one
/// line per patch for the log.
pub fn install_patches(root: &Path) -> Vec<String> {
    install_patches_from(&patch_sources(), root)
}

/// [`install_patches`] over the given source folders, in order.
pub fn install_patches_from(dirs: &[PathBuf], root: &Path) -> Vec<String> {
    let mut lines = Vec::new();
    let target = root.join(sf_assets::gamedata::PATCH_DIR);
    let mut packs: Vec<PathBuf> = Vec::new();
    for dir in dirs {
        match std::fs::read_dir(dir) {
            Ok(entries) => {
                let mut found: Vec<PathBuf> = entries
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| {
                        p.is_file()
                            && p.extension()
                                .is_some_and(|x| x.eq_ignore_ascii_case(sf_pack::PACK_EXTENSION))
                    })
                    .collect();
                found.sort();
                packs.extend(found);
            }
            Err(e) => lines.push(format!("patches: cannot list {}: {e}", dir.display())),
        }
    }
    if packs.is_empty() {
        return lines;
    }
    if let Err(e) = std::fs::create_dir_all(&target) {
        lines.push(format!("patches: cannot create {}: {e}", target.display()));
        return lines;
    }
    for pack in packs {
        let name = pack
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        match verify_patch(&pack) {
            Ok(entries) => {
                let wanted = patch_identity(&pack, &name);
                let to = target.join(&name);
                // The installed packs of this id: a stack holds one version of a fix, so an
                // older file is removed when the newer is installed (ASSETS-04-PACK-10).
                let mut older: Vec<PathBuf> = Vec::new();
                let mut newer: Option<(String, u32)> = None;
                for installed in installed_patches(&target) {
                    let installed_name = installed
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    let other = patch_identity(&installed, &installed_name);
                    if other.id != wanted.id {
                        continue;
                    }
                    if other.version > wanted.version {
                        newer = Some((installed_name, other.version));
                    } else if installed != to {
                        older.push(installed);
                    }
                }
                if let Some((newer_name, newer_version)) = newer {
                    lines.push(format!(
                        "patches: {name} ({} v{}) not installed: {newer_name} (v{newer_version}) \
                         is newer",
                        wanted.id, wanted.version
                    ));
                    continue;
                }
                let same = std::fs::read(&to)
                    .ok()
                    .zip(std::fs::read(&pack).ok())
                    .is_some_and(|(a, b)| a == b);
                if same {
                    lines.push(format!(
                        "patches: {name} is installed ({} v{}, {entries} entries)",
                        wanted.id, wanted.version
                    ));
                    continue;
                }
                let temp = to.with_extension("installing.tmp");
                match std::fs::copy(&pack, &temp).and_then(|_| std::fs::rename(&temp, &to)) {
                    Ok(()) => {
                        // The version this replaces leaves the stack: a later name would win
                        // over the new one, and the fix is one pack.
                        let mut replaced = Vec::new();
                        for old in older {
                            let old_name = old
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            if std::fs::remove_file(&old).is_ok() {
                                replaced.push(old_name);
                            }
                        }
                        let mut say = format!(
                            "patches: {name} installed ({} v{}, {entries} entries; it wins over \
                             the shipped files by load order)",
                            wanted.id, wanted.version
                        );
                        if !replaced.is_empty() {
                            say.push_str(&format!("; replaced {}", replaced.join(", ")));
                        }
                        lines.push(say);
                    }
                    Err(e) => {
                        let _ = std::fs::remove_file(&temp);
                        lines.push(format!("patches: {name} not installed: {e}"));
                    }
                }
            }
            Err(e) => lines.push(format!("patches: {name} refused: {e}")),
        }
    }
    lines
}

/// A patch's identity: its `patch.json`, else its file stem at version 0 (a hand-made or a
/// first-step patch has no record).
fn patch_identity(pack: &Path, file_name: &str) -> sf_assets::gamedata::patch::PatchInfo {
    let read = Archive::open(pack)
        .ok()
        .and_then(|archive| sf_assets::gamedata::patch::read(&archive));
    read.unwrap_or_else(|| sf_assets::gamedata::patch::PatchInfo {
        id: file_name
            .trim_end_matches(sf_pack::PACK_EXTENSION)
            .trim_end_matches('.')
            .to_ascii_lowercase(),
        version: 0,
    })
}

/// The installed patch packs under `<root>/patches`, sorted by name (the mount order).
fn installed_patches(target: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(target) else {
        return Vec::new();
    };
    let mut packs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case(sf_pack::PACK_EXTENSION))
        })
        .collect();
    packs.sort();
    packs
}

/// Remove every installed patch of `id` (`--remove-patch`): the pack's `patch.json`, else its
/// file stem. Returns one line per pack for the log.
pub fn remove_patch(root: &Path, id: &str) -> Vec<String> {
    let target = root.join(sf_assets::gamedata::PATCH_DIR);
    let wanted = id.to_ascii_lowercase();
    let mut lines = Vec::new();
    for pack in installed_patches(&target) {
        let name = pack
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if patch_identity(&pack, &name).id != wanted {
            continue;
        }
        match std::fs::remove_file(&pack) {
            Ok(()) => lines.push(format!("patches: {name} removed")),
            Err(e) => lines.push(format!("patches: {name} not removed: {e}")),
        }
    }
    if lines.is_empty() {
        lines.push(format!("patches: no installed patch has the id '{id}'"));
    }
    lines
}

/// Read every entry of the pack (each payload's crc32 is checked); `Err` names the first bad
/// entry. Returns the entry count.
fn verify_patch(pack: &Path) -> R<usize> {
    let archive = Archive::open(pack).map_err(Error::from)?;
    if archive.entries().is_empty() {
        return Err(
            Error::new(ErrorKind::Schema).context(format!("{} holds no entries", pack.display()))
        );
    }
    for entry in archive.entries() {
        archive.read_entry(entry).map_err(|e| {
            Error::new(ErrorKind::Parse).context(format!(
                "{}: entry '{}': {e}",
                pack.display(),
                entry.name
            ))
        })?;
    }
    Ok(archive.entries().len())
}

/// Whether `videos.ofpak` already holds `stem`'s complete pair (the video stream, its audio when
/// the cutscene has one, the crop marker and the meta sidecar the player paces from). The videos
/// stage counts such a cutscene as current: a packed install has no loose `videos/` folder.
pub fn pair_packed(root: &Path, stem: &str, audio: bool) -> bool {
    let Ok(archive) = Archive::open(sf_assets::gamedata::videos_pack_path(root)) else {
        return false;
    };
    let has = |name: String| archive.contains(&name);
    // The pair's form: this round's H.264 + Opus (or AV1 + Opus from round 50), an older
    // H.264 + AAC, whichever the install has (vid19: the stage counts either source form as
    // current; the player reads both).
    let new = has(format!(
        "videos/{stem}.{}",
        sf_io::bik_transcode::STREAM_VIDEO_EXTENSION
    )) || has(format!("videos/{stem}.av1"));
    let old = has(format!("videos/{stem}.h264"));
    let audio_ok = !audio
        || has(format!(
            "videos/{stem}.{}",
            sf_io::bik_transcode::STREAM_AUDIO_EXTENSION
        ))
        || has(format!("videos/{stem}.opus"))
        || has(format!("videos/{stem}.aac"));
    (new || old)
        && audio_ok
        && has(format!(
            "videos/{stem}.{}",
            sf_io::bik_transcode::CROP_EXTENSION
        ))
        && has(format!(
            "videos/{stem}.{}",
            sf_io::bik_transcode::META_EXTENSION
        ))
}

/// The `.meta` sidecar's bytes for a container's summary (the frame rate and length the player
/// needs once the `.bik` is gone). `None` when the container states no usable rate.
pub fn video_meta(summary: &sf_io::bik::Summary) -> Option<Vec<u8>> {
    if summary.fps_numerator == 0 {
        return None;
    }
    Some(
        sf_io::bik_transcode::VideoMeta {
            fps_numerator: summary.fps_numerator,
            fps_denominator: summary.fps_denominator.max(1),
            duration_seconds: summary.duration_seconds,
            audio: summary.audio,
        }
        .to_text()
        .into_bytes(),
    )
}

/// Put back the files of `<root>/<folder>.ofpak` that are not on disk (a stage is about to look for
/// them). Returns how many were written. A damaged entry stops it with an error and the pack stays.
pub fn restore(root: &Path, folder: &str, progress: &mut dyn FnMut(u64) -> bool) -> R<usize> {
    let pack = root.join(format!("{folder}.{}", sf_pack::PACK_EXTENSION));
    if !pack.is_file() {
        return Ok(0);
    }
    let archive = Archive::open(&pack).map_err(Error::from)?;
    // A restored file gets the pack's own time, so a later run can tell it from a file a stage
    // wrote after the pack (`unchanged`).
    let pack_time = std::fs::metadata(&pack).and_then(|m| m.modified()).ok();
    let mut written = 0;
    for entry in archive.entries() {
        let target = root.join(&entry.name);
        if target.is_file() {
            continue;
        }
        let bytes = archive.read_entry(entry).map_err(Error::from)?;
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| err("create", e))?;
        }
        let temp = target.with_extension("restoring.tmp");
        std::fs::write(&temp, &bytes).map_err(|e| err(&format!("write {}", temp.display()), e))?;
        if let (Some(time), Ok(file)) = (
            pack_time,
            std::fs::OpenOptions::new().write(true).open(&temp),
        ) {
            let _ = file.set_modified(time);
        }
        std::fs::rename(&temp, &target)
            .map_err(|e| err(&format!("rename {}", target.display()), e))?;
        written += 1;
        if !progress(bytes.len() as u64) {
            break;
        }
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("of-setup-pack-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn fill(root: &Path) {
        let textures = root.join("textures_hd");
        std::fs::create_dir_all(textures.join("sub")).unwrap();
        std::fs::write(textures.join("a.ktx2"), b"ktx2".repeat(100)).unwrap();
        std::fs::write(textures.join("sub").join("b.ktx2"), b"more".repeat(100)).unwrap();
        std::fs::write(textures.join("a.png"), b"working image").unwrap();
        std::fs::write(textures.join("manifest.json"), b"{}").unwrap();
        std::fs::write(textures.join("x.tmp"), b"half").unwrap();
    }

    #[test]
    fn a_folder_is_packed_verified_and_its_files_removed() {
        let root = scratch("pack");
        fill(&root);
        let mut seen = 0u64;
        let packed = pack_folder(&root, "textures_hd", &mut |n| {
            seen += n;
            true
        })
        .unwrap()
        .unwrap();
        assert_eq!(packed.files, 3);
        assert_eq!(packed.removed, 3);
        assert_eq!(packed.original_bytes, 802);
        assert_eq!(seen, 1604, "written once and verified once");
        assert!(root.join("textures_hd.ofpak").is_file());
        assert!(!root.join("textures_hd.ofpak.tmp").exists());
        // The working image and the stray temp file stay; the record goes into the pack.
        assert!(root.join("textures_hd").join("a.png").is_file());
        assert!(!root.join("textures_hd").join("manifest.json").exists());
        assert!(!root.join("textures_hd").join("a.ktx2").exists());
        assert!(!root.join("textures_hd").join("sub").exists());

        let archive = Archive::open(root.join("textures_hd.ofpak")).unwrap();
        assert_eq!(
            archive.read("textures_hd/sub/b.ktx2").unwrap(),
            b"more".repeat(100)
        );
        // The record travels with the outputs: a re-run reads it through the folder's sources.
        assert_eq!(archive.read("textures_hd/manifest.json").unwrap(), b"{}");
        let sources = sf_assets::GamedataDir::at(&root).sources();
        assert_eq!(
            sources.read("textures_hd/manifest.json").as_deref(),
            Some(b"{}".as_slice())
        );

        // The game's reader finds the packed name through the install root.
        let sources = sf_assets::GamedataDir::at(&root).sources();
        assert_eq!(
            sources.read("textures_hd/a.ktx2").as_deref(),
            Some(b"ktx2".repeat(100).as_slice())
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn restore_puts_back_what_is_missing_and_a_repack_matches() {
        let root = scratch("restore");
        fill(&root);
        pack_folder(&root, "textures_hd", &mut |_| true).unwrap();
        let first = std::fs::read(root.join("textures_hd.ofpak")).unwrap();
        assert_eq!(restore(&root, "textures_hd", &mut |_| true).unwrap(), 3);
        assert_eq!(
            std::fs::read(root.join("textures_hd").join("a.ktx2")).unwrap(),
            b"ktx2".repeat(100)
        );
        assert!(root.join("textures_hd/manifest.json").is_file());
        // Nothing is rewritten the second time.
        assert_eq!(restore(&root, "textures_hd", &mut |_| true).unwrap(), 0);
        let again = pack_folder(&root, "textures_hd", &mut |_| true)
            .unwrap()
            .unwrap();
        assert!(
            again.reused,
            "nothing changed: the pack is not written again"
        );
        assert_eq!(again.removed, 3, "the restored copies go again");
        assert_eq!(
            std::fs::read(root.join("textures_hd.ofpak")).unwrap(),
            first
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_failed_restore_leaves_the_pack_untouched_and_errors() {
        let root = scratch("restore-fails");
        fill(&root);
        pack_folder(&root, "textures_hd", &mut |_| true).unwrap();
        let before = std::fs::read(root.join("textures_hd.ofpak")).unwrap();
        // The interrupted state the repack guards against: one loose file beside the pack, and
        // the place of a packed file (`sub/b.ktx2`) taken by a folder, so putting it back
        // fails when the rename onto it is refused.
        std::fs::write(root.join("textures_hd").join("a.ktx2"), b"ktx2".repeat(100)).unwrap();
        std::fs::create_dir_all(root.join("textures_hd").join("sub").join("b.ktx2")).unwrap();
        let outcome = pack_folder(&root, "textures_hd", &mut |_| true);
        assert!(
            outcome.is_err(),
            "the repack must refuse when a packed file cannot be put back: {outcome:?}"
        );
        assert_eq!(
            std::fs::read(root.join("textures_hd.ofpak")).unwrap(),
            before,
            "the old pack is byte-identical"
        );
        let archive = Archive::open(root.join("textures_hd.ofpak")).unwrap();
        assert!(
            archive.contains("textures_hd/sub/b.ktx2"),
            "the entry that lives only in the pack survives"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_file_a_stage_rewrote_makes_the_pack_new() {
        let root = scratch("changed");
        fill(&root);
        pack_folder(&root, "textures_hd", &mut |_| true).unwrap();
        restore(&root, "textures_hd", &mut |_| true).unwrap();
        // A stage rewrote one file (a different size) and added another.
        std::fs::write(
            root.join("textures_hd").join("a.ktx2"),
            b"new content!".repeat(50),
        )
        .unwrap();
        std::fs::write(root.join("textures_hd").join("c.ktx2"), b"c".repeat(100)).unwrap();
        let again = pack_folder(&root, "textures_hd", &mut |_| true)
            .unwrap()
            .unwrap();
        assert!(!again.reused);
        assert_eq!(again.files, 4);
        let archive = Archive::open(root.join("textures_hd.ofpak")).unwrap();
        assert_eq!(
            archive.read("textures_hd/c.ktx2").unwrap(),
            b"c".repeat(100)
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_maps_are_packed_and_the_loose_files_go_after_the_pack_verified() {
        let root = scratch("map");
        let maps = root.join("map").join("campaign");
        std::fs::create_dir_all(&maps).unwrap();
        std::fs::write(maps.join("000_Greyfell.map"), b"map".repeat(100)).unwrap();
        let packed = pack_folder(&root, "map", &mut |_| true).unwrap().unwrap();
        assert_eq!(packed.removed, 1);
        assert!(!maps.join("000_Greyfell.map").exists());
        let archive = Archive::open(root.join("map.ofpak")).unwrap();
        assert_eq!(
            archive.read("map/Campaign/000_Greyfell.map").unwrap(),
            b"map".repeat(100)
        );
        // The map is still found by name, through the pack.
        let sources =
            sf_mod::MapSources::with_cache(std::slice::from_ref(&root), root.join("cache"));
        assert_eq!(
            sources.read("map/campaign/000_Greyfell.map").unwrap(),
            b"map".repeat(100)
        );
        // A second run finds nothing loose to pack and leaves the pack as it is.
        assert!(pack_folder(&root, "map", &mut |_| true).unwrap().is_none());
        assert!(root.join("map.ofpak").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_base_pack_keeps_only_what_no_converted_twin_serves() {
        // The wiring the pack stage uses: `base_inputs` over an original (here its loose source
        // folders, which the same walk covers) filtered by the readers' rule.
        let root = scratch("base-wanted");
        let original = root.join("original");
        std::fs::create_dir_all(original.join("texture")).unwrap();
        std::fs::create_dir_all(original.join("texture").join("terrain")).unwrap();
        std::fs::create_dir_all(original.join("mesh")).unwrap();
        std::fs::write(
            original.join("texture").join("grass.dds"),
            b"dds".repeat(40),
        )
        .unwrap();
        std::fs::write(
            original.join("texture").join("ui_frame.tga"),
            b"tga".repeat(40),
        )
        .unwrap();
        std::fs::write(
            original
                .join("texture")
                .join("terrain")
                .join("grass_l8.tga"),
            b"terrain".repeat(40),
        )
        .unwrap();
        std::fs::write(original.join("mesh").join("figure.msb"), b"msb".repeat(40)).unwrap();
        let install = root.join("install");
        std::fs::create_dir_all(&install).unwrap();
        let mut writer = sf_pack::PackWriter::new();
        writer.add(sf_pack::EntryInput::new(
            "textures/grass.ktx2",
            b"ktx2".repeat(40),
        ));
        std::fs::write(install.join("textures.ofpak"), writer.finish().unwrap()).unwrap();
        let mut writer = sf_pack::PackWriter::new();
        writer.add(sf_pack::EntryInput::new(
            "audio/sound/music/town.opus",
            b"opus".repeat(40),
        ));
        std::fs::write(install.join("audio.ofpak"), writer.finish().unwrap()).unwrap();

        let (wanted, dropped) = base_wanted(&original, &install).unwrap();
        let names: Vec<&str> = wanted.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(dropped, 1, "{names:?}");
        assert!(names.contains(&"texture/ui_frame.tga"), "{names:?}");
        assert!(names.contains(&"texture/terrain/grass_l8.tga"), "{names:?}");
        assert!(names.contains(&"mesh/figure.msb"), "{names:?}");
        assert!(!names.contains(&"texture/grass.dds"), "{names:?}");

        // The row changed (Textures = Copy): no converted pack, so the original file is needed
        // and the plan restores it from the original install.
        std::fs::remove_file(install.join("textures.ofpak")).unwrap();
        let (wanted, dropped) = base_wanted(&original, &install).unwrap();
        assert_eq!(dropped, 0);
        assert!(wanted.iter().any(|i| i.name == "texture/grass.dds"));
    }

    #[test]
    fn a_patch_stack_keeps_one_version_of_a_fix_and_removes_it_on_request() {
        use sf_assets::gamedata::patch::PatchInfo;
        let root = scratch("patch-stack");
        let source = root.join("release").join("patches");
        std::fs::create_dir_all(&source).unwrap();
        let install = root.join("install");
        std::fs::create_dir_all(&install).unwrap();
        // One fix at two versions, and a second fix.
        let write_pack = |name: &str, id: &str, version: u32, payload: u8| {
            let mut writer = sf_pack::PackWriter::new();
            writer.add(sf_pack::EntryInput::new(
                "patch.json",
                PatchInfo::new(id, version).unwrap().encode().into_bytes(),
            ));
            writer.add(sf_pack::EntryInput::new(
                "textures_hd/x.ktx2",
                vec![payload; 200],
            ));
            std::fs::write(source.join(name), writer.finish().unwrap()).unwrap();
        };
        write_pack("matfix-v2.ofpak", "matfix", 2, 2);
        write_pack("other-v1.ofpak", "other", 1, 9);
        let lines = install_patches_from(std::slice::from_ref(&source), &install);
        assert!(
            lines
                .iter()
                .any(|l| l.contains("matfix-v2.ofpak") && l.contains("installed")),
            "{lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|l| l.contains("other-v1.ofpak") && l.contains("installed")),
            "{lines:?}"
        );
        // A newer pack of the same fix replaces the file and removes the old one.
        std::fs::remove_file(source.join("matfix-v2.ofpak")).unwrap();
        write_pack("matfix-v3.ofpak", "matfix", 3, 3);
        let lines = install_patches_from(std::slice::from_ref(&source), &install);
        assert!(
            lines
                .iter()
                .any(|l| l.contains("matfix-v3.ofpak") && l.contains("replaced matfix-v2.ofpak")),
            "{lines:?}"
        );
        assert!(!install.join("patches").join("matfix-v2.ofpak").exists());
        // The older version delivered again does not downgrade.
        write_pack("matfix-v2b.ofpak", "matfix", 2, 2);
        let lines = install_patches_from(std::slice::from_ref(&source), &install);
        assert!(
            lines.iter().any(|l| l.contains("matfix-v2b.ofpak")
                && l.contains("not installed")
                && l.contains("newer")),
            "{lines:?}"
        );
        assert!(install.join("patches").join("matfix-v3.ofpak").is_file());
        assert!(!install.join("patches").join("matfix-v2b.ofpak").exists());
        // Removal is by the patch's own id, and leaves the other fix alone.
        let lines = remove_patch(&install, "matfix");
        assert_eq!(lines, vec!["patches: matfix-v3.ofpak removed"]);
        assert!(!install.join("patches").join("matfix-v3.ofpak").exists());
        assert!(install.join("patches").join("other-v1.ofpak").is_file());
        let lines = remove_patch(&install, "matfix");
        assert!(lines[0].contains("no installed patch"), "{lines:?}");
    }

    #[test]
    fn a_patch_pack_is_verified_and_installed_and_a_corrupt_one_is_refused() {
        let root = scratch("patches");
        let source = root.join("release").join("patches");
        std::fs::create_dir_all(&source).unwrap();
        let mut writer = sf_pack::PackWriter::new();
        writer.add(sf_pack::EntryInput::new(
            "textures_hd/landscape_island_001_based_l8.ktx2",
            vec![9u8; 512],
        ));
        std::fs::write(source.join("fix1.ofpak"), writer.finish().unwrap()).unwrap();
        // A corrupt copy: flip a payload byte (the entry's data, past its ZIP local header;
        // the file's last bytes are its ZIP directory, whose damage no entry read notices).
        let mut corrupt = std::fs::read(source.join("fix1.ofpak")).unwrap();
        let entry = sf_pack::Archive::open_bytes(corrupt.clone())
            .unwrap()
            .entry("textures_hd/landscape_island_001_based_l8.ktx2")
            .unwrap()
            .clone();
        corrupt[entry.payload_offset as usize] ^= 0xFF;
        std::fs::write(source.join("fix0.ofpak"), corrupt).unwrap();
        let install = root.join("install");
        std::fs::create_dir_all(&install).unwrap();
        let lines = install_patches_from(std::slice::from_ref(&source), &install);
        assert!(
            lines
                .iter()
                .any(|l| l.contains("fix1.ofpak") && l.contains("installed")),
            "{lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|l| l.contains("fix0.ofpak") && l.contains("refused")),
            "{lines:?}"
        );
        assert!(install.join("patches").join("fix1.ofpak").is_file());
        assert!(!install.join("patches").join("fix0.ofpak").exists());
        // The installed patch is a source of the folder's files, before the folder packs.
        let sources = sf_assets::GamedataDir::at(&install).sources();
        assert_eq!(
            sources
                .read("textures_hd/landscape_island_001_based_l8.ktx2")
                .as_deref(),
            Some(vec![9u8; 512].as_slice())
        );
    }

    #[test]
    fn a_covered_folder_is_removed_and_one_with_an_unpacked_file_stays() {
        let root = scratch("covered");
        let mut writer = sf_pack::PackWriter::new();
        writer.add(sf_pack::EntryInput::new("mesh/a.msb", b"a".repeat(200)));
        let pack_bytes = writer.finish().unwrap();
        std::fs::write(root.join("base.ofpak"), &pack_bytes).unwrap();
        std::fs::create_dir_all(root.join("mesh")).unwrap();
        std::fs::write(root.join("mesh").join("a.msb"), b"a".repeat(200)).unwrap();
        // A folder the pack serves completely, and one with a file it does not hold.
        std::fs::create_dir_all(root.join("cursor")).unwrap();
        std::fs::write(root.join("cursor").join("c.tga"), b"c".repeat(200)).unwrap();
        std::fs::create_dir_all(root.join("texture")).unwrap();
        std::fs::write(root.join("texture").join("kept.dds"), b"k").unwrap();
        std::fs::create_dir_all(root.join("data")).unwrap();
        std::fs::write(root.join("data").join("GameData.cff"), b"cff").unwrap();
        // Everything else the final layout keeps: never a candidate, whatever the pack holds.
        for name in [
            "script/sndtracks.lua",
            "save/slot1.sav",
            "mods/mod.json",
            "videos.ofpak",
            "openforce.cfg",
            "openforce-setup.json",
            "my-backup.7z",
            "39540_install.vdf",
        ] {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, b"keep").unwrap();
        }
        let archive = Archive::open(root.join("base.ofpak")).unwrap();
        let (removed, kept) = remove_covered(&root, &archive);
        assert!(removed.iter().any(|r| r.starts_with("mesh")), "{removed:?}");
        assert!(!root.join("mesh").exists());
        // `cursor/` holds a file the pack does not serve: it stays whole.
        assert!(kept.iter().any(|k| k.starts_with("cursor")), "{kept:?}");
        assert!(root.join("cursor/c.tga").is_file());
        assert!(kept.iter().any(|k| k.starts_with("texture")), "{kept:?}");
        assert!(root.join("texture/kept.dds").is_file());
        // `data/`, `script/`, `save/`, `mods/`, the packs, the settings and the owner's files are
        // opened by path and are never a candidate.
        for name in [
            "data/GameData.cff",
            "script/sndtracks.lua",
            "save/slot1.sav",
            "mods/mod.json",
            "videos.ofpak",
            "openforce.cfg",
            "openforce-setup.json",
            "my-backup.7z",
            "39540_install.vdf",
        ] {
            assert!(root.join(name).is_file(), "{name} was removed");
            assert!(
                !kept.iter().any(|k| k.starts_with(name)),
                "{name}: {kept:?}"
            );
        }
    }

    #[test]
    fn the_video_meta_round_trips_and_marks_a_packed_pair_current() {
        let summary = sf_io::bik::Summary {
            frames: 100,
            width: 720,
            height: 576,
            fps_numerator: 25,
            fps_denominator: 1,
            audio: true,
            audio_sample_rate_hz: Some(44_100),
            duration_seconds: 4.0,
        };
        let bytes = video_meta(&summary).unwrap();
        let meta = sf_io::bik_transcode::VideoMeta::parse(&bytes).unwrap();
        assert_eq!(meta.fps_numerator, 25);
        assert_eq!(meta.fps_denominator, 1);
        assert!((meta.duration_seconds - 4.0).abs() < 1e-6);
        assert!(meta.audio);
        assert!(
            sf_io::bik_transcode::VideoMeta::parse(b"openforce.video.meta.v1\n").is_none(),
            "a meta without its fields is refused"
        );
        // A pair in videos.ofpak: current only when every piece is there.
        let root = scratch("video-pair");
        let mut writer = sf_pack::PackWriter::new();
        for (name, bytes) in [
            ("videos/intro.av1", vec![1u8; 100]),
            ("videos/intro.opus", vec![2u8; 100]),
            ("videos/intro.crop", vec![3u8; 8]),
        ] {
            writer.add(sf_pack::EntryInput::stored(name, bytes));
        }
        std::fs::write(root.join("videos.ofpak"), writer.finish().unwrap()).unwrap();
        assert!(!pair_packed(&root, "intro", true), "no meta yet");
        let mut writer_meta = sf_pack::PackWriter::new();
        for (name, bytes) in [
            ("videos/intro.av1", vec![1u8; 100]),
            ("videos/intro.opus", vec![2u8; 100]),
            ("videos/intro.crop", vec![3u8; 8]),
            ("videos/intro.meta", bytes.clone()),
        ] {
            writer_meta.add(sf_pack::EntryInput::stored(name, bytes));
        }
        std::fs::write(root.join("videos.ofpak"), writer_meta.finish().unwrap()).unwrap();
        assert!(pair_packed(&root, "intro", true));
        assert!(!pair_packed(&root, "credits", true));
    }

    #[test]
    fn the_originals_paks_index_and_pack_by_range() {
        // The corpus install (skipped without it): the name tables give the entries the base pack
        // writes, and their bytes come out of the PAK files as ranges.
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").map(PathBuf::from) else {
            eprintln!("SKIP: no SPELLFORCE_INSTALL");
            return;
        };
        if !install.join("pak").is_dir() {
            eprintln!("SKIP: the install has no pak/");
            return;
        }
        let inputs = base_inputs(&install).unwrap();
        assert!(
            inputs.len() > 10_000,
            "the corpus has {} entries",
            inputs.len()
        );
        for wanted in [
            "script/sndtracks.lua",
            "script/sndtracktransitions.lua",
            "sound/battle_fire_arrow_01.wav",
        ] {
            assert!(
                inputs.iter().any(|i| i.name.eq_ignore_ascii_case(wanted)),
                "{wanted} is not in the base inputs"
            );
        }
        // A few entries through the range path: bytes read from inside a PAK, packed and verified.
        let subset: Vec<StreamInput> = inputs
            .iter()
            .filter(|i| i.name.starts_with("script/sndtracks"))
            .cloned()
            .collect();
        let root = scratch("base-ranges");
        let out = root.join("subset.ofpak");
        let report = sf_pack::pack_files(&out, subset.clone(), &mut |_| true).unwrap();
        assert_eq!(report.entries.len(), subset.len());
        assert_eq!(
            sf_pack::verify_files(&out, &subset, &mut |_| true).unwrap(),
            subset.len()
        );
        let archive = Archive::open(&out).unwrap();
        let bytes = archive.read("script/sndtracks.lua").unwrap();
        assert!(bytes.len() > 1000, "{} bytes", bytes.len());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_folder_pack_carries_the_stamp_the_packs_reader_prefers() {
        let root = scratch("stamp");
        fill(&root);
        let stamp = crate::packs::stamp_json(
            "textures_hd",
            &crate::packs::Stamp {
                tool: "texfmt-7 test".to_string(),
                settings: "x2".to_string(),
                setup_version: "0.1.5".to_string(),
            },
        );
        let packed = pack_folder_with_stamp(&root, "textures_hd", Some(&stamp), &mut |_| true)
            .unwrap()
            .unwrap();
        assert!(packed.files >= 1);
        let archive = Archive::open(root.join("textures_hd.ofpak")).unwrap();
        let inside = archive
            .read(&format!("textures_hd/{}", crate::packs::STAMP_NAME))
            .unwrap();
        assert_eq!(inside, stamp.as_bytes());
        // The reader the download check uses reads the embedded stamp, not a file beside it.
        let parsed = crate::packs::Stamp::parse(&inside).unwrap();
        assert_eq!(parsed.tool, "texfmt-7 test");
        assert_eq!(parsed.settings, "x2");
        // A re-run with the same stamp does not rewrite the pack.
        let again =
            pack_folder_with_stamp(&root, "textures_hd", Some(&stamp), &mut |_| true).unwrap();
        assert!(again.is_none(), "nothing loose is left to pack");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_stopped_pack_leaves_the_folder_alone() {
        let root = scratch("stop");
        fill(&root);
        let result = pack_folder(&root, "textures_hd", &mut |_| false);
        assert!(result.is_err());
        assert!(!root.join("textures_hd.ofpak").exists());
        assert!(!root.join("textures_hd.ofpak.tmp").exists());
        assert!(root.join("textures_hd").join("a.ktx2").is_file());
        assert!(root
            .join("textures_hd")
            .join("sub")
            .join("b.ktx2")
            .is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_folder_with_no_output_and_no_record_has_nothing_to_pack() {
        let root = scratch("empty");
        assert!(pack_folder(&root, "audio", &mut |_| true)
            .unwrap()
            .is_none());
        // A record alone does go in: it is what a re-run reads.
        std::fs::create_dir_all(root.join("audio")).unwrap();
        std::fs::write(root.join("audio").join("manifest.json"), b"{}").unwrap();
        let packed = pack_folder(&root, "audio", &mut |_| true).unwrap().unwrap();
        assert_eq!(packed.files, 1);
        let archive = Archive::open(root.join("audio.ofpak")).unwrap();
        assert_eq!(archive.read("audio/manifest.json").unwrap(), b"{}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_pack_stage_states_what_it_would_do_without_writing() {
        let root = scratch("would");
        fill(&root);
        assert_eq!(
            would(&root, "textures_hd", None),
            Would::Repack { files: 3 },
            "a folder with no pack yet"
        );
        pack_folder(&root, "textures_hd", &mut |_| true).unwrap();
        assert_eq!(
            would(&root, "textures_hd", None),
            Would::Current { files: 0 },
            "nothing loose and the pack stands"
        );
        // One new loose output: the pack stage would repack the union.
        std::fs::create_dir_all(root.join("textures_hd")).unwrap();
        std::fs::write(root.join("textures_hd/new.ktx2"), b"new").unwrap();
        assert_eq!(
            would(&root, "textures_hd", None),
            Would::Repack { files: 1 }
        );
        assert_eq!(would(&root, "audio", None), Would::Nothing);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_stage_record_can_attest_a_whole_packed_folder() {
        let root = scratch("present");
        fill(&root);
        pack_folder(&root, "textures_hd", &mut |_| true).unwrap();
        let present = vec![
            "textures_hd/a.ktx2".to_string(),
            "textures_hd/sub/b.ktx2".to_string(),
            "textures_hd/manifest.json".to_string(),
        ];
        assert!(outputs_present(&root, &present));
        assert!(!outputs_present(
            &root,
            &[present[0].clone(), "textures_hd/missing.ktx2".to_string()]
        ));
        // A loose output is present too (a stage that has just written one).
        std::fs::create_dir_all(root.join("textures_hd")).unwrap();
        std::fs::write(root.join("textures_hd/loose.ktx2"), b"x").unwrap();
        assert!(outputs_present(
            &root,
            &["textures_hd/loose.ktx2".to_string()]
        ));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_half_written_temporaries_of_a_stopped_run_are_removed() {
        let root = scratch("tidy");
        std::fs::create_dir_all(root.join("textures_hd/heads")).unwrap();
        std::fs::write(root.join("textures_hd/a.ktx2.restoring.tmp"), b"half").unwrap();
        std::fs::write(root.join("textures_hd/heads/b.glb.tmp"), b"half").unwrap();
        std::fs::write(root.join("textures_hd/a.ktx2"), b"good").unwrap();
        assert_eq!(tidy_loose(&root, "textures_hd"), 2);
        assert!(!root.join("textures_hd/a.ktx2.restoring.tmp").exists());
        assert!(!root.join("textures_hd/heads/b.glb.tmp").exists());
        assert!(root.join("textures_hd/a.ktx2").is_file());
        assert_eq!(tidy_loose(&root, "textures_hd"), 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The release rule (lead review, 2026-11-25): on the final layout - the packs beside `data/`,
    /// `script/`, `save/`, `mods/`, the settings, the patches and whatever the owner keeps in the
    /// folder (a `*.7z` backup, the VDF) - a re-run removes none of it. The pack stage runs over
    /// its seven folders only and finds nothing to pack.
    #[test]
    fn a_re_run_on_the_final_layout_deletes_nothing_of_it() {
        let root = scratch("final-layout");
        for folder in ["data", "script", "save", "mods", "patches"] {
            assert!(
                !folders().contains(&folder),
                "the pack stage must never walk {folder}/"
            );
        }
        let keep = [
            "data/GameData.cff",
            "script/sndtracks.lua",
            "script/sndtracktransitions.lua",
            "save/slot1.sav",
            "mods/mod.json",
            "patches/fix1.ofpak",
            "openforce.cfg",
            "openforce-setup.json",
            "my-backup.7z",
            "39540_install.vdf",
            "base.ofpak",
        ];
        for name in keep {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, b"keep me").unwrap();
        }
        // The seven folder packs, each with its sealed output and its stamp.
        let stamp = crate::packs::stamp_json(
            "textures",
            &crate::packs::Stamp {
                tool: "openforce-setup test".to_string(),
                settings: String::new(),
                setup_version: "0.1.5".to_string(),
            },
        );
        for folder in folders() {
            let dir = root.join(folder);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("sealed.out"), b"sealed").unwrap();
            pack_folder_with_stamp(&root, folder, Some(&stamp), &mut |_| true)
                .unwrap()
                .unwrap();
        }
        // Everything as the pack stage would find it: no loose converted folder, every pack there.
        let snapshot: Vec<(String, u64, Option<std::time::SystemTime>)> = keep
            .iter()
            .map(|name| {
                let meta = std::fs::metadata(root.join(name)).unwrap();
                ((*name).to_string(), meta.len(), meta.modified().ok())
            })
            .chain(folders().iter().map(|folder| {
                let path = root.join(format!("{folder}.{}", sf_pack::PACK_EXTENSION));
                let meta = std::fs::metadata(&path).unwrap();
                (
                    format!("{folder}.{}", sf_pack::PACK_EXTENSION),
                    meta.len(),
                    meta.modified().ok(),
                )
            }))
            .collect();

        // The pack stage: tidy, then pack every folder it owns.
        for folder in folders() {
            tidy_loose(&root, folder);
            assert!(
                pack_folder_with_stamp(&root, folder, Some(&stamp), &mut |_| true)
                    .unwrap()
                    .is_none(),
                "{folder} has nothing loose: its pack stands"
            );
        }
        for (name, len, time) in snapshot {
            let path = root.join(&name);
            assert!(
                path.is_file(),
                "{name} was removed by a re-run on the final layout"
            );
            let meta = std::fs::metadata(&path).unwrap();
            assert_eq!(meta.len(), len, "{name} changed size");
            assert_eq!(meta.modified().ok(), time, "{name} was rewritten");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The owner's interrupted state (lead review, 2026-11-25): a stage wrote some loose outputs
    /// beside the packs the previous run sealed. Nothing is removed before its pack holds it: the
    /// tidy pass takes only temporaries, a stopped pack leaves everything as it was, and the
    /// repack carries the pack's entries *and* the loose ones before the loose files go.
    #[test]
    fn the_leftovers_of_an_interrupted_run_are_sealed_before_anything_is_removed() {
        let root = scratch("interrupted");
        for folder in folders() {
            let dir = root.join(folder);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("sealed.out"), b"sealed").unwrap();
            pack_folder(&root, folder, &mut |_| true).unwrap();
        }
        let loose = [
            "textures/a.ktx2",
            "textures/manifest.json",
            "textures_hd/b.ktx2",
            "textures_hd/b.png",
            "textures_hd/manifest.json",
            "models_hd/c.glb",
            "faces/heads/d.glb",
            "faces/manifest.json",
            "audio/sound/e.opus",
            "map/campaign/f.map",
            "videos/g.av1",
            "videos/g.opus",
            "videos/g.crop",
            "videos/g.meta",
        ];
        for name in loose {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, b"left over").unwrap();
        }
        std::fs::write(root.join("textures_hd/zz.restoring.tmp"), b"half").unwrap();

        // 1) The tidy pass removes the temporary and nothing else.
        for folder in folders() {
            tidy_loose(&root, folder);
        }
        assert!(!root.join("textures_hd/zz.restoring.tmp").exists());
        for name in loose {
            assert!(
                root.join(name).is_file(),
                "{name} was removed before its pack held it"
            );
        }

        // 2) A pack stopped mid-write leaves the folder and its pack exactly as they were.
        let before = std::fs::read(root.join("textures.ofpak")).unwrap();
        assert!(pack_folder(&root, "textures", &mut |_| false).is_err());
        assert!(root.join("textures/a.ktx2").is_file());
        assert!(root.join("textures/manifest.json").is_file());
        assert_eq!(std::fs::read(root.join("textures.ofpak")).unwrap(), before);

        // 3) The pack stage seals the union (the pack's sealed entry and the loose ones), then
        //    removes the loose packable files.
        for folder in folders() {
            pack_folder(&root, folder, &mut |_| true).unwrap();
        }
        for folder in folders() {
            let archive =
                Archive::open(root.join(format!("{folder}.{}", sf_pack::PACK_EXTENSION))).unwrap();
            assert!(
                archive.contains(&format!("{folder}/sealed.out")),
                "{folder}.ofpak lost its sealed entry when it was repacked"
            );
        }
        assert!(!root.join("textures/a.ktx2").exists());
        assert!(!root.join("textures_hd/b.ktx2").exists());
        assert!(!root.join("videos/g.av1").exists());
        let textures_hd = Archive::open(root.join("textures_hd.ofpak")).unwrap();
        assert!(textures_hd.contains("textures_hd/b.ktx2"));
        assert!(textures_hd.contains("textures_hd/sealed.out"));
        // The upscaler's working image is never packed: it stays until the textures stage's own
        // stash removes it, and the pack serves the ktx2 either way.
        assert!(root.join("textures_hd/b.png").is_file());
        crate::job::stash_hd_sources(&root, false, &|_| {});
        assert!(!root.join("textures_hd/b.png").exists());
        assert!(Archive::open(root.join("textures_hd.ofpak"))
            .unwrap()
            .contains("textures_hd/b.ktx2"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
