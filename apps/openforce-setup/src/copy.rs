// SPDX-License-Identifier: GPL-3.0-or-later
//! The install stage: a complete, self-contained copy of the game in the install location.
//!
//! # What the copy holds
//!
//! * **the original's game files** - every folder of the original install the game reads
//!   (`pak/`, `data/`, `map/`, `script/`, `texture/`, `videos/`, `mod/`, `modding/`, `save/`,
//!   `figure_template/`, `mesh/`, ... - everything except the original's own programs and
//!   documents, [`SKIPPED_DIRS`]) and the install's identification files
//!   (`<appid>_install.vdf`, `steam_appid.txt`);
//! * **OpenForce's programs** - the game, the setup, `sfkit` and the editor, from the folder the
//!   setup runs in ([`PROGRAMS`]);
//! * the converted folders (`textures/`, `textures_hd/`, `models_hd/`, `audio/`, `videos/` and the
//!   setup manifest) directly in `<location>`, no extra level, and the paths recorded for the
//!   game (`crate::job`).
//!
//! The game started from the copy finds its install **beside its exe** (`sf_install`, the first
//! lookup after the overrides: the folder holds `pak/`) and its converted folders in the exe's own
//! folder (older installs: `<exe dir>/gamedata`), so the original folder, its registry key and
//! Steam are no longer read.
//!
//! The copy is incremental: a file whose size and write time match the original's is current
//! (`std::fs::copy` keeps the write time on Windows), so a second run copies only what changed.
//! A source already sealed byte for byte in `map.ofpak` (or `videos.ofpak`) is current without
//! restoring a loose copy for the pack stage to seal again. The original is only ever read.
//!
//! # `data/` and `script/` are read from the original (`SETUP-01-1`)
//!
//! The two folders the game opens by path - `data/` (`GameData.cff` and the tables) and
//! `script/` - are **not** copied when the game will read them from the original installation the
//! setup records: [`sf_install::shares`], the same rule the game resolves them with
//! ([`sf_install::game_dir`]). The owner counted 10,687 files / 0.18 GB on their installation;
//! every run prints its own measured number. The decision is made per folder: an install that
//! already keeps its own copy (an older install) keeps it and the copy stage refreshes it as
//! before - the copy is the fallback. The plan reports what it left out so every run's line says
//! so.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use sf_core::error::{Error, ErrorKind, R};
use sf_pack::Archive;

/// The original's top-level folders the game never reads: its own editor, manual, mod launcher,
/// and crash-dump/log folders, plus
/// * `miles` - the Miles Sound System's provider plug-ins (`mss*.m3d`, `mssmp3.asi`, ...) that the
///   original engine loaded; OpenForce plays sound through `sf-audio` and never loads them;
/// * `sfsf` - the SpellForce Script Framework's own data (`sfcov.sfm`, API dumps), only present
///   on a machine that ran the original with the framework;
/// * `shard0` - a second copy of the whole tree some dumps carry (the game reads the top-level
///   folders; only the research tools probe `shard0`);
/// * the **source material the base pack covers**: `pak/`, `texture/`, `mesh/`, `skinning/`,
///   `animation/`, `figure_template/`, `cursor/`, `object/`. The setup packs the PAKs' entries into
///   `base.ofpak` (the pack stage's first step), and every reader that mounted the paks - the raw
///   art, the scripts, the sound library, the add-on markers - reads the pack instead; the
///   converters that need the sources read the **original** install, not the copy. Copying this
///   tree would only double it for the first run and then be deleted.
pub const SKIPPED_DIRS: [&str; 16] = [
    "editor",
    "manual",
    "modlauncher",
    "dumps",
    "archive",
    "miles",
    "sfsf",
    "shard0",
    "pak",
    "texture",
    "mesh",
    "skinning",
    "animation",
    "figure_template",
    "cursor",
    "object",
];
/// The top-level files of the original that are copied (the install's identification); the
/// original's programs, libraries, logs and documents are not.
pub const KEPT_FILE_SUFFIXES: [&str; 2] = ["_install.vdf", "steam_appid.txt"];
/// OpenForce's programs, by stem, copied from the setup's own folder when they are there.
///
/// The release ships the editor as `openforce-editor` (`openforce-editor.exe` on Windows); a
/// build tree has `editor`. Either is accepted and lands under `openforce-editor`. The setup
/// itself is copied too: it is the updater of the install.
/// `spellforce` was the game's name before the rename to openforce: a build tree or an
/// install made then still has it, and it is copied under that name (the fallback for old installs).
/// [`sf_install::program_file`] gives the spelling this platform uses (`.exe` on Windows only).
pub const PROGRAM_STEMS: [&str; 7] = [
    "spellforce",
    "openforce",
    "openforce-setup",
    "sfkit",
    "openforce-editor",
    "editor",
    "ffmpeg",
];
/// Program stems that land under another name in the install.
const PROGRAM_RENAMES: [(&str, &str); 1] = [("editor", "openforce-editor")];

/// The programs in this platform's spelling, in copy order (see [`PROGRAM_STEMS`]).
pub fn programs() -> Vec<String> {
    PROGRAM_STEMS
        .iter()
        .map(|stem| sf_install::program_file(stem))
        .collect()
}

/// Whether the file `name` is one of the programs the copy ships.
pub fn is_program(name: &str) -> bool {
    PROGRAM_STEMS
        .iter()
        .any(|stem| sf_install::is_program_file(name, stem))
}

/// One file to copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub from: PathBuf,
    pub to: PathBuf,
    pub size: u64,
}

/// One folder the install reads from the original instead of copying (`SETUP-01-1`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shared {
    /// The top-level folder's name (`data`, `script`).
    pub name: String,
    /// Files the copy leaves out.
    pub files: usize,
    /// Bytes the copy leaves out.
    pub bytes: u64,
}

/// What the install stage would copy, and what it leaves in the original.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InstallPlan {
    /// The files to copy.
    pub items: Vec<Item>,
    /// The folders read from the original (empty when the copy has to carry them).
    pub shared: Vec<Shared>,
}

impl InstallPlan {
    /// The bytes the copy leaves in the original.
    pub fn shared_bytes(&self) -> u64 {
        self.shared.iter().map(|shared| shared.bytes).sum()
    }
}

/// A file the copy could not write: both names (a message that shows only the source cannot say
/// whether the lock was on the source or the target) and the operating system's reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Uncopied {
    pub from: PathBuf,
    pub to: PathBuf,
    pub error: String,
}

impl Uncopied {
    /// One log line.
    pub fn describe(&self) -> String {
        format!(
            "{} -> {}: {}",
            self.from.display(),
            self.to.display(),
            self.error
        )
    }
}

/// Whether a failure concerns the setup programme itself (`openforce-setup`). The setup is
/// the install's updater and may be the programme that is running the copy: a copy of it that
/// fails is a warning, never a stage failure (and never a reason to skip packing every folder).
pub fn is_setup_programme(failed: &Uncopied) -> bool {
    failed
        .to
        .file_name()
        .is_some_and(|n| sf_install::is_program_file(&n.to_string_lossy(), "openforce-setup"))
}

/// What the copy did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Copied {
    pub files: usize,
    pub copied: usize,
    pub current: usize,
    pub bytes: u64,
    pub failed: Vec<Uncopied>,
    pub cancelled: bool,
}

fn same_place(a: &Path, b: &Path) -> bool {
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    canon(a) == canon(b)
}

/// Every file of `dir`, recursively, with its size.
fn walk(dir: &Path, out: &mut Vec<(PathBuf, u64)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            walk(&path, out);
        } else if meta.is_file() {
            out.push((path, meta.len()));
        }
    }
}

/// The files the copy takes from the original install, in a stable order; empty when the
/// original and the location are the same folder. `skip_videos`: the videos stage converts them
/// from the original, so the Bink files are not copied (a packed install keeps no `.bik`).
///
/// `data/` and `script/` are left out when [`sf_install::shares`] says the game reads them from
/// the original (`SETUP-01-1`); the plan's [`InstallPlan::shared`] names what stayed there. A
/// folder the install already carries, or whose source is unreadable, is copied as before - the
/// fallback.
pub fn plan_install(original: &Path, location: &Path, skip_videos: bool) -> InstallPlan {
    let mut plan = InstallPlan::default();
    if same_place(original, location) {
        return plan;
    }
    let mut packs: BTreeMap<String, Option<Archive>> = BTreeMap::new();
    let Ok(entries) = std::fs::read_dir(original) else {
        return plan;
    };
    let mut top: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    top.sort();
    for path in top {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if path.is_dir() {
            if SKIPPED_DIRS.contains(&name.as_str()) || (skip_videos && name == "videos") {
                continue;
            }
            // The location may sit inside the original (a player's `SpellForce\OpenForce`):
            // never copy the copy into itself.
            if location.starts_with(&path) || same_place(&path, location) {
                continue;
            }
            // The shared folders stay in the original when the game will read them there. The
            // count is the walk that would have built their items, so the line can say what the
            // install does not carry.
            if sf_install::SHARED_DIRS.contains(&name.as_str())
                && sf_install::shares(location, original, &name)
            {
                let mut files = Vec::new();
                walk(&path, &mut files);
                plan.shared.push(Shared {
                    name,
                    files: files.len(),
                    bytes: files.iter().map(|(_, size)| *size).sum(),
                });
                continue;
            }
            let mut files = Vec::new();
            walk(&path, &mut files);
            files.sort();
            for (from, size) in files {
                if let Ok(rel) = from.strip_prefix(original) {
                    let to = location.join(rel);
                    // A sealed map (or a copied video) is already in the install. Restoring its
                    // loose source only makes the pack stage seal and remove it again, rewriting
                    // map.ofpak on every run. A changed source fails the byte comparison and is
                    // copied, so the next pack carries the change.
                    if !to.is_file() && sealed_in_pack(location, rel, &from, &mut packs) {
                        continue;
                    }
                    plan.items.push(Item { to, from, size });
                }
            }
        } else if KEPT_FILE_SUFFIXES.iter().any(|s| name.ends_with(s)) {
            let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            plan.items.push(Item {
                to: location.join(path.file_name().unwrap_or_default()),
                from: path,
                size,
            });
        }
    }
    plan
}

/// Whether the install already serves `from` byte for byte from its folder pack. Only folders the
/// pack stage seals are candidates; `data/`, `script/`, `mods/` and the player's files stay loose.
fn sealed_in_pack(
    location: &Path,
    relative: &Path,
    from: &Path,
    packs: &mut BTreeMap<String, Option<Archive>>,
) -> bool {
    let Some(folder) = relative
        .components()
        .next()
        .and_then(|part| part.as_os_str().to_str())
        .map(str::to_ascii_lowercase)
    else {
        return false;
    };
    if !crate::pack::folders().contains(&folder.as_str()) {
        return false;
    }
    let archive = packs.entry(folder.clone()).or_insert_with(|| {
        Archive::open(location.join(format!("{folder}.{}", sf_pack::PACK_EXTENSION))).ok()
    });
    let Some(archive) = archive.as_ref() else {
        return false;
    };
    let name = relative
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    let Some(entry) = archive.entry(&name) else {
        return false;
    };
    if entry.original_size
        != std::fs::metadata(from)
            .map(|meta| meta.len())
            .unwrap_or(u64::MAX)
    {
        return false;
    }
    archive
        .read(&name)
        .ok()
        .and_then(|packed| std::fs::read(from).ok().map(|source| packed == source))
        .unwrap_or(false)
}

/// OpenForce's programs beside `here` (the setup's folder), to copy to where the install in
/// `location` keeps its programs ([`sf_install::programs_dir`]). A package
/// ([`sf_install::is_package_dir`]) carries its programs and updates them itself: none is copied.
pub fn plan_programs(here: &Path, location: &Path) -> Vec<Item> {
    let location = &sf_install::programs_dir(location);
    if sf_install::is_package_dir(here) || same_place(here, location) {
        return Vec::new();
    }
    let mut out: Vec<Item> = Vec::new();
    for stem in PROGRAM_STEMS {
        let name = sf_install::program_file(stem);
        let from = here.join(&name);
        if !from.is_file() {
            continue;
        }
        let target = PROGRAM_RENAMES
            .iter()
            .find(|(from_stem, _)| *from_stem == stem)
            .map_or(stem, |(_, to)| *to);
        let to = location.join(sf_install::program_file(target));
        // Two sources for one target (`openforce-editor` and `editor`): the first wins.
        if out.iter().any(|i| i.to == to) {
            continue;
        }
        out.push(Item {
            size: std::fs::metadata(&from).map(|m| m.len()).unwrap_or(0),
            from,
            to,
        });
    }
    out
}

/// Whether `item` is already in place: the same size and the same write time.
pub(crate) fn current(item: &Item) -> bool {
    let (Ok(src), Ok(dst)) = (std::fs::metadata(&item.from), std::fs::metadata(&item.to)) else {
        return false;
    };
    src.len() == dst.len() && matches!((src.modified(), dst.modified()), (Ok(a), Ok(b)) if a == b)
}

/// Copy `items`, reporting `(bytes done, bytes total)` as it goes.
pub fn run(items: &[Item], cancel: &AtomicBool, progress: &dyn Fn(u64, u64)) -> Copied {
    let total: u64 = items.iter().map(|i| i.size).sum();
    let mut out = Copied {
        files: items.len(),
        ..Copied::default()
    };
    let mut done = 0u64;
    let mut last_report = 0u64;
    for item in items {
        if cancel.load(Ordering::Relaxed) {
            out.cancelled = true;
            break;
        }
        if current(item) {
            out.current += 1;
        } else {
            if let Some(parent) = item.to.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            match copy_file(&item.from, &item.to) {
                Ok(bytes) => {
                    out.copied += 1;
                    out.bytes += bytes;
                    // A program must be runnable: `std::fs::copy` keeps the source's mode, the
                    // sharing fallback below writes a new file (no executable bit on Unix).
                    if item
                        .to
                        .file_name()
                        .is_some_and(|n| is_program(&n.to_string_lossy()))
                    {
                        make_executable(&item.to);
                    }
                    // `CopyFileExW` keeps the write time; elsewhere it is set so the next run
                    // sees the file as current.
                    if let Ok(time) = std::fs::metadata(&item.from).and_then(|m| m.modified()) {
                        if let Ok(file) = std::fs::File::options().write(true).open(&item.to) {
                            let _ = file.set_modified(time);
                        }
                    }
                }
                Err(e) => out.failed.push(Uncopied {
                    from: item.from.clone(),
                    to: item.to.clone(),
                    error: e.to_string(),
                }),
            }
        }
        done += item.size;
        // About every 64 MiB and at the end: a bar that moves without flooding the channel.
        if done - last_report >= 64 << 20 || done == total {
            last_report = done;
            progress(done, total);
        }
    }
    out.failed.truncate(20);
    out
}

/// Copy one file. The first attempt is the platform's own copy (`CopyFileExW`, which keeps the
/// write time); when it fails, the bytes are read with every sharing mode granted and written
/// beside the target first, then renamed over it.
///
/// That fallback is what makes the copy of a **running programme** work: Windows refuses a plain
/// copy of an image the loader holds (the setup's own `openforce-setup.exe` is one: its image
/// section is mapped, and a second data section of the same file is refused with
/// `ERROR_SHARING_VIOLATION`, os error 32 - the owner's run, 2026-11-24). A handle opened with
/// `FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE` can read it, which is how an updater
/// copies itself. The destination is never written in place: a lock there (another setup of the
/// install that is still closing, a scanner) would leave a half-written programme, and the
/// rename either replaces the file whole or leaves the old one.
fn copy_file(from: &Path, to: &Path) -> std::io::Result<u64> {
    match std::fs::copy(from, to) {
        Ok(bytes) => Ok(bytes),
        Err(first) => copy_via_temp(from, to).map_err(|second| {
            // The first error names what the platform's copy refused; the second the fallback's.
            std::io::Error::new(second.kind(), format!("{first}; with sharing, {second}"))
        }),
    }
}

/// The bytes of `from` read with every sharing mode granted, written to a temporary name beside
/// `to` and renamed over it; the temporary file is removed when anything fails.
fn copy_via_temp(from: &Path, to: &Path) -> std::io::Result<u64> {
    use std::io::{Read, Write};
    let mut open = std::fs::OpenOptions::new();
    open.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE.
        open.share_mode(0x1 | 0x2 | 0x4);
    }
    let mut source = open.open(from)?;
    let name = to
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "copy".to_string());
    let tmp = to.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    let written = (|| -> std::io::Result<u64> {
        let mut out = std::fs::File::create(&tmp)?;
        let mut buf = vec![0u8; 1 << 20];
        let mut total = 0u64;
        loop {
            let n = source.read(&mut buf)?;
            if n == 0 {
                break;
            }
            out.write_all(buf.get(..n).unwrap_or_default())?;
            total += n as u64;
        }
        out.sync_all()?;
        drop(out);
        // `MoveFileExW(MOVEFILE_REPLACE_EXISTING)`.
        std::fs::rename(&tmp, to)?;
        Ok(total)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

/// Give a copied program the executable bit. `std::fs::copy` copies the source's mode on Unix,
/// so this matters for [`copy_via_temp`], which creates a plain file.
fn make_executable(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(path) {
            let mut permissions = meta.permissions();
            permissions.set_mode(permissions.mode() | 0o755);
            let _ = std::fs::set_permissions(path, permissions);
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// A refusal when the location would be the original itself (a copy onto the source).
pub fn check_location(original: &Path, location: &Path) -> R<()> {
    let location = &sf_install::programs_dir(location);
    if original.starts_with(location) && !same_place(original, location) {
        return Err(Error::new(ErrorKind::Schema).context(format!(
            "the install location {} contains the original game: choose another folder",
            location.display()
        )));
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("openforce-copy-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// SETUP-01-21: a packaged setup copies no program, misses none, and plays the
    /// location with the game beside itself.
    #[test]
    fn a_packaged_setup_uses_the_packages_programs() {
        let root = scratch("package");
        let here = root.join("OpenForce Setup.app/Contents/MacOS");
        let location = root.join("gamedata");
        std::fs::create_dir_all(&here).unwrap();
        std::fs::write(here.join(sf_install::program_file("openforce")), b"G").unwrap();
        assert!(plan_programs(&here, &location).is_empty());
        assert!(crate::missing::programs_missing(&location, Some(&here)).is_empty());
        assert_eq!(
            crate::launcher::game_path(&location, Some(&here)),
            here.join(crate::launcher::GAME)
        );
        assert_eq!(
            crate::launcher::game_path(&location, Some(&root)),
            location.join(crate::launcher::GAME)
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_copy_takes_the_game_files_and_leaves_the_originals_programs() {
        let root = scratch("plan");
        let original = root.join("SpellForce");
        for dir in [
            "pak",
            "data",
            "map/campaign",
            "videos",
            "texture",
            "mesh",
            "Editor",
            "Manual",
            "miles",
            "sfsf",
            "shard0/data",
        ] {
            std::fs::create_dir_all(original.join(dir)).unwrap();
        }
        std::fs::write(original.join("miles/mssmp3.asi"), b"asi").unwrap();
        std::fs::write(original.join("sfsf/sfcov.sfm"), b"sfm").unwrap();
        std::fs::write(original.join("shard0/data/GameData.cff"), b"cff").unwrap();
        std::fs::write(original.join("pak/sf0.pak"), b"pak").unwrap();
        std::fs::write(original.join("texture/a.dds"), b"dds").unwrap();
        std::fs::write(original.join("mesh/a.msb"), b"msb").unwrap();
        std::fs::write(original.join("videos/intro.bik"), b"bik").unwrap();
        std::fs::write(original.join("data/GameData.cff"), b"cff").unwrap();
        std::fs::write(original.join("map/campaign/a.map"), b"map").unwrap();
        std::fs::write(original.join("Editor/editor.exe"), b"exe").unwrap();
        std::fs::write(original.join("SpellForce.exe"), b"exe").unwrap();
        std::fs::write(original.join("39540_install.vdf"), b"vdf").unwrap();
        let location = root.join("OpenForce");
        let names = |skip_videos: bool| -> Vec<String> {
            plan_install(&original, &location, skip_videos)
                .items
                .iter()
                .map(|i| {
                    i.to.strip_prefix(&location)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/")
                })
                .collect()
        };
        // The PAKs and the source material the base pack covers are not copied; with the videos
        // stage converting them, the Bink files are not either, and `data/` is read from the
        // original the setup records (SETUP-01-1).
        assert_eq!(names(true), vec!["39540_install.vdf", "map/campaign/a.map"]);
        assert_eq!(
            names(false),
            vec![
                "39540_install.vdf",
                "map/campaign/a.map",
                "videos/intro.bik"
            ]
        );
        let plan = plan_install(&original, &location, true);
        assert_eq!(
            plan.shared,
            vec![Shared {
                name: "data".to_string(),
                files: 1,
                bytes: 3
            }]
        );
        assert_eq!(plan.shared_bytes(), 3);
        assert!(
            location.join("data").symlink_metadata().is_err(),
            "data/ is not copied"
        );
        assert!(plan
            .items
            .iter()
            .all(|item| item.from != original.join("data/GameData.cff")));
        let cancel = AtomicBool::new(false);
        let first = run(&plan.items, &cancel, &|_, _| {});
        assert_eq!((first.copied, first.current), (2, 0));
        assert!(plan
            .shared
            .iter()
            .all(|shared| !location.join(&shared.name).exists()));
        assert!(!location.join("pak").exists());
        // A second run copies nothing: every file is current.
        let second = run(&plan.items, &cancel, &|_, _| {});
        assert_eq!((second.copied, second.current), (0, 2));
        // The same folder as source and target plans nothing.
        assert!(plan_install(&original, &original, false).items.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// SETUP-01-1, the fallback: a location that already keeps its own `data/` copy keeps it and
    /// the copy stage refreshes it; a source folder that is gone is not shared (nothing to read),
    /// and the game then answers the install's own copy. The copy stage and the game's resolver
    /// are one rule - `sf_install::shares` is exactly `game_dir` answering the original.
    #[test]
    fn a_local_copy_is_kept_and_copied_and_a_gone_source_is_not_shared() {
        let root = scratch("shared-fallback");
        let original = root.join("SpellForce");
        let location = root.join("OpenForce");
        for dir in ["data", "script/p63", "map"] {
            std::fs::create_dir_all(original.join(dir)).unwrap();
        }
        std::fs::write(original.join("data/GameData.cff"), b"cff").unwrap();
        std::fs::write(original.join("script/p63/n1.lua"), b"x = 1").unwrap();
        std::fs::write(original.join("map/a.map"), b"map").unwrap();

        // A fresh install: `data/` and `script/` are read from the original.
        let fresh = plan_install(&original, &location, true);
        let shared: Vec<&str> = fresh.shared.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(shared, vec!["data", "script"]);
        assert!(fresh
            .items
            .iter()
            .all(|item| !item.to.starts_with(location.join("data"))
                && !item.to.starts_with(location.join("script"))));
        for name in sf_install::SHARED_DIRS {
            assert!(sf_install::shares(&location, &original, name), "{name}");
            assert_eq!(
                sf_install::game_dir(&location, Some(&original), name),
                original.join(name),
                "the game reads {name}/ where the copy stage left it"
            );
        }

        // An older install keeps its own copy: the stage copies (refreshes) it, and the game
        // reads the install's copy.
        std::fs::create_dir_all(location.join("data")).unwrap();
        std::fs::write(location.join("data/GameData.cff"), b"old").unwrap();
        assert!(!sf_install::shares(&location, &original, "data"));
        assert_eq!(
            sf_install::game_dir(&location, Some(&original), "data"),
            location.join("data")
        );
        let fallback = plan_install(&original, &location, true);
        assert_eq!(
            fallback
                .shared
                .iter()
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>(),
            vec!["script"]
        );
        assert!(fallback
            .items
            .iter()
            .any(|item| item.to == location.join("data/GameData.cff")));

        // A source folder that is gone is not shared: the install's own copy (here: none) is the
        // answer, never a path into a folder that does not exist.
        std::fs::remove_dir_all(original.join("script")).unwrap();
        assert!(!sf_install::shares(&location, &original, "script"));
        assert_eq!(
            sf_install::game_dir(&location, Some(&original), "script"),
            location.join("script")
        );
        assert!(plan_install(&original, &location, true)
            .shared
            .iter()
            .all(|s| s.name != "script"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_sealed_map_is_not_restored_and_repacked_on_the_second_run() {
        let root = scratch("sealed-map");
        let original = root.join("SpellForce");
        let location = root.join("OpenForce");
        std::fs::create_dir_all(original.join("map/campaign")).unwrap();
        let source = original.join("map/campaign/a.map");
        std::fs::write(&source, b"map-one").unwrap();
        let cancel = AtomicBool::new(false);

        // Run 1 copies the map, and the pack stage seals and removes it.
        let first = plan_install(&original, &location, true);
        assert_eq!(first.items.len(), 1);
        let copied = run(&first.items, &cancel, &|_, _| {});
        assert_eq!((copied.copied, copied.current), (1, 0));
        let packed = crate::pack::pack_folder(&location, "map", &mut |_| true)
            .unwrap()
            .unwrap();
        assert_eq!((packed.files, packed.removed), (1, 1));
        assert!(!location.join("map/campaign/a.map").exists());
        let pack = location.join("map.ofpak");
        let before = std::fs::metadata(&pack).unwrap();

        // Run 2's dry plan and real copy both see the sealed source as current. The pack stage has
        // nothing loose, so it cannot rewrite map.ofpak.
        let second = plan_install(&original, &location, true);
        assert!(second.items.is_empty(), "the sealed map is not a copy item");
        assert_eq!(second.items.iter().filter(|item| !current(item)).count(), 0);
        let copied = run(&second.items, &cancel, &|_, _| {});
        assert_eq!((copied.copied, copied.current), (0, 0));
        assert!(crate::pack::pack_folder(&location, "map", &mut |_| true)
            .unwrap()
            .is_none());
        let after = std::fs::metadata(&pack).unwrap();
        assert_eq!(
            (before.len(), before.modified().unwrap()),
            (after.len(), after.modified().unwrap())
        );

        // A changed source is copied even when the pack holds the old bytes, then repacked.
        std::fs::write(&source, b"map-two").unwrap();
        let newer = std::time::SystemTime::now() + std::time::Duration::from_secs(2);
        std::fs::File::options()
            .write(true)
            .open(&source)
            .unwrap()
            .set_modified(newer)
            .unwrap();
        let changed = plan_install(&original, &location, true);
        assert_eq!(changed.items.len(), 1);
        let copied = run(&changed.items, &cancel, &|_, _| {});
        assert_eq!(copied.copied, 1);
        let repacked = crate::pack::pack_folder(&location, "map", &mut |_| true)
            .unwrap()
            .unwrap();
        assert!(!repacked.reused);
        assert_eq!(
            sf_pack::Archive::open(&pack)
                .unwrap()
                .read("map/campaign/a.map")
                .unwrap(),
            b"map-two"
        );
        assert!(plan_install(&original, &location, true).items.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn programs_accept_both_editor_names_and_include_the_setup() {
        let root = scratch("programs");
        let here = root.join("zip");
        std::fs::create_dir_all(&here).unwrap();
        let name = |stem: &str| sf_install::program_file(stem);
        for n in [
            name("openforce"),
            name("openforce-setup"),
            name("openforce-editor"),
        ] {
            std::fs::write(here.join(&n), b"x").unwrap();
        }
        let location = root.join("OpenForce");
        let names = |h: &Path| -> Vec<String> {
            plan_programs(h, &location)
                .iter()
                .map(|i| i.to.file_name().unwrap().to_string_lossy().into_owned())
                .collect()
        };
        let shipped = names(&here);
        assert!(shipped.contains(&name("openforce-editor")));
        assert!(shipped.contains(&name("openforce-setup")));
        // A build tree's `editor` lands under the shipped name.
        std::fs::remove_file(here.join(name("openforce-editor"))).unwrap();
        std::fs::write(here.join(name("editor")), b"x").unwrap();
        let built = names(&here);
        assert!(built.contains(&name("openforce-editor")));
        assert!(!built.contains(&name("editor")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_location_that_holds_the_original_is_refused() {
        let root = scratch("refuse");
        let original = root.join("Games").join("SpellForce");
        std::fs::create_dir_all(&original).unwrap();
        assert!(check_location(&original, &root.join("Games")).is_err());
        assert!(check_location(&original, &root.join("OpenForce")).is_ok());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The environment variable that tells a spawned copy of this test binary to wait instead of
    /// spawning another copy.
    const CHILD_ENV: &str = "OPENFORCE_COPY_SELF_CHILD";

    /// The owner's failure (2026-11-24): the install stage copies the package's programmes,
    /// including the setup that is running the copy. A running image can be read (the loader
    /// holds it with delete sharing), so the copy must succeed; the child here is a copy of this
    /// test binary, running this test, held open as an image while the parent copies its file.
    #[test]
    fn a_running_programme_is_copied_while_it_runs() {
        if std::env::var_os(CHILD_ENV).is_some() {
            // The child: stay loaded long enough for the parent's copy.
            std::thread::sleep(std::time::Duration::from_millis(2500));
            return;
        }
        let root = scratch("running");
        let running = root.join("running.exe");
        std::fs::copy(std::env::current_exe().unwrap(), &running).unwrap();
        let mut child = std::process::Command::new(&running)
            .args([
                "--exact",
                "copy::tests::a_running_programme_is_copied_while_it_runs",
                "--test-threads",
                "1",
            ])
            .env(CHILD_ENV, "1")
            .spawn()
            .unwrap();
        // Let it load: the image section is what a plain copy is refused for.
        std::thread::sleep(std::time::Duration::from_millis(700));
        let copy = root.join("copied.exe");
        let bytes = copy_file(&running, &copy).unwrap();
        assert_eq!(bytes, std::fs::metadata(&running).unwrap().len());
        assert_eq!(
            std::fs::read(&copy).unwrap(),
            std::fs::read(&running).unwrap()
        );
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A destination another handle refuses to release fails with both names, and the fallback
    /// leaves no temporary file behind (the old programme stays as it was).
    #[cfg(windows)]
    #[test]
    fn a_locked_destination_is_named_and_leaves_no_temporary() {
        use std::os::windows::fs::OpenOptionsExt;
        let root = scratch("locked");
        let from = root.join("openforce-setup.exe");
        let to = root.join("installed").join("openforce-setup.exe");
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(&from, b"the new programme").unwrap();
        std::fs::write(&to, b"the old programme").unwrap();
        // FILE_SHARE_READ: the handle refuses a writer and refuses to be replaced.
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0x1)
            .open(&to)
            .unwrap();
        let error = copy_file(&from, &to).unwrap_err().to_string();
        let failed = Uncopied {
            from: from.clone(),
            to: to.clone(),
            error,
        };
        assert!(
            failed.describe().contains("openforce-setup.exe"),
            "{}",
            failed.describe()
        );
        assert_eq!(std::fs::read(&to).unwrap(), b"the old programme");
        let leftovers: Vec<String> = std::fs::read_dir(to.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        drop(held);
        // Nothing holds it now: the retry path replaces it whole.
        assert_eq!(copy_file(&from, &to).unwrap(), 17);
        assert_eq!(std::fs::read(&to).unwrap(), b"the new programme");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The setup programme's own copy is a warning; every other missing file is a failure.
    #[test]
    fn only_the_setup_programmes_own_copy_is_a_warning() {
        let failed = |name: &str| Uncopied {
            // Joined, not spelled with `\`: elsewhere that is part of the file name.
            from: Path::new("pkg").join(name),
            to: Path::new("OpenForce").join(name),
            error: "in use".into(),
        };
        assert!(is_setup_programme(&failed("openforce-setup.exe")));
        assert!(is_setup_programme(&failed("OPENFORCE-SETUP.EXE")));
        assert!(!is_setup_programme(&failed("openforce.exe")));
        assert!(!is_setup_programme(&failed("sfkit.exe")));
    }
}
