// SPDX-License-Identifier: GPL-3.0-or-later
//! Where the game folder's bytes come from (`docs/spec/ASSETS-04-PACK.md`).
//!
//! The curated game folder is read through one trait, [`FileSource`], so the same lookup code
//! serves the loose folder (`<gamedata>/textures_hd/grass.ktx2`) and the archive
//! (`<gamedata>/openforce.ofpak` with the entry `textures_hd/grass.ktx2`). The archive is
//! preferred when it is present and holds the name; the loose file is the fallback, so a
//! half-built archive never hides a file the folder has.
//!
//! # Threads
//!
//! `FileSource` is `Send + Sync`: the renderer builds scene textures from several threads
//! (`crates/sf-render`'s builders), and every read is a positioned read of its own handle.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use sf_pack::Archive;

use crate::gamedata::GamedataDir;

/// The archive's file name inside the game folder.
pub const ARCHIVE_NAME: &str = "openforce.ofpak";

/// The install's **base pack**: every entry of the original's PAK archives, named as the mounted
/// VFS saw them (`script/drwsound.lua`, `sound/battle_fire_arrow_01.wav`, `mesh/...`). The
/// installer writes it so a packed install (no `pak/` folder) reads the same bytes the paks
/// served; [`mount_install_base`] mounts it wherever the paks were mounted.
pub const BASE_PACK: &str = "base.ofpak";

/// The converted cutscenes packed into one archive, entries `videos/<stem>.av1|opus|crop|meta`.
/// Stored (uncompressed) so the player reads a stream straight out of the archive
/// ([`sf_pack::Archive::open_stored`]).
pub const VIDEOS_PACK: &str = "videos.ofpak";

/// The folder a delivery's patch packs are installed into: `<root>/patches/*.ofpak`, mounted
/// after the base packs and below the mod layers, sorted by name (a later name wins). Each holds
/// only the files a converter fix changed, in the same namespace as the folder packs
/// (`textures_hd/<stem>.ktx2`); see [`patch_packs`].
pub const PATCH_DIR: &str = "patches";

/// `<root>/base.ofpak`.
pub fn base_pack_path(root: &Path) -> PathBuf {
    root.join(BASE_PACK)
}

/// `<root>/videos.ofpak`.
pub fn videos_pack_path(root: &Path) -> PathBuf {
    root.join(VIDEOS_PACK)
}

/// The patch packs under `<root>/patches`, sorted by file name (the load order: a later pack
/// wins over an earlier one, and all of them over the folder packs).
pub fn patch_packs(root: &Path) -> Vec<PathBuf> {
    let dir = root.join(PATCH_DIR);
    let Ok(entries) = std::fs::read_dir(&dir) else {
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

/// What [`mount_install_base`] mounted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BaseMount {
    /// `pak/*.pak` archives mounted, in the engine's order.
    pub paks: u32,
    /// Whether `base.ofpak` was mounted.
    pub packed: bool,
    /// Patch packs mounted over it.
    pub patches: u32,
}

/// Mount the install's base data into `vfs` at `prefix`: `base.ofpak` first, then the loose
/// `pak/*.pak` (a kept pak folder wins over the pack, so a modded or re-extracted archive is
/// still the newer copy), then the delivery's patch packs (`<install>/patches`), which win over
/// both. A packed install has no `pak/` folder; the base pack serves the same names, so every
/// reader that mounted the paks reads the same bytes.
///
/// A missing `pak/` folder is not an error (that is the packed layout); a pak or pack that
/// cannot be mounted is, named with its path.
pub fn mount_install_base(
    vfs: &mut sf_io::vfs::Vfs,
    install: &Path,
    prefix: &str,
) -> sf_core::error::R<BaseMount> {
    let mut mounted = mount_install_unpatched(vfs, install, prefix)?;
    for patch in patch_packs(install) {
        if let Some(mount) = mount_root_pack(vfs, &patch, prefix) {
            mount?;
            mounted.patches = mounted.patches.saturating_add(1);
        }
    }
    Ok(mounted)
}

/// [`mount_install_base`] without the patch packs: the shipped layer under them, for a reader
/// that has to know what a patch replaces (the cursors' shipped size).
pub fn mount_install_unpatched(
    vfs: &mut sf_io::vfs::Vfs,
    install: &Path,
    prefix: &str,
) -> sf_core::error::R<BaseMount> {
    let mut mounted = BaseMount::default();
    let base = base_pack_path(install);
    if base.is_file() {
        let archive = Archive::open(&base).map_err(sf_pack::PackError::into_error)?;
        let source = FolderPackSource {
            archive,
            strip: String::new(),
        };
        vfs.add_package(prefix, &base, Arc::new(source))?;
        mounted.packed = true;
    }
    let dir = install.join("pak");
    let mut paks: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pak")))
                .collect()
        })
        .unwrap_or_default();
    sf_io::pak::sort_mount_order(&mut paks);
    for pak in paks {
        vfs.add_pak(prefix, &pak)?;
        mounted.paks = mounted.paks.saturating_add(1);
    }
    Ok(mounted)
}

/// Mount the archive at `path` at the VFS root (`prefix`): each entry keeps its own name, so a
/// pack holding `sound/x.wav` and `script/y.lua` serves exactly what the mounted PAK archives
/// served. `None` when the file is not there.
pub fn mount_root_pack(
    vfs: &mut sf_io::vfs::Vfs,
    path: &Path,
    prefix: &str,
) -> Option<sf_core::error::R<u32>> {
    if !path.is_file() {
        return None;
    }
    let archive = match Archive::open(path) {
        Ok(archive) => archive,
        Err(e) => return Some(Err(e.into_error())),
    };
    let source = FolderPackSource {
        archive,
        strip: String::new(),
    };
    Some(vfs.add_package(prefix, path, Arc::new(source)))
}

/// The entry names of the install's base pack (`base.ofpak`), sorted; empty without one. The
/// main menu's add-on markers are looked up here when a packed install has no `pak/` folder.
pub fn base_pack_names(install: &Path) -> Vec<String> {
    match Archive::open(base_pack_path(install)) {
        Ok(archive) => archive.entries().iter().map(|e| e.name.clone()).collect(),
        Err(_) => Vec::new(),
    }
}

/// The folders the installer packs one by one (`<root>/<folder>.ofpak`, entries named
/// `<folder>/...`). A pack is read in front of its loose folder when the loose folder is gone (the
/// installer removes it once the pack verifies) or OPENFORCE_GAMEDATA_ARCHIVE=1 asks for it.
pub const FOLDER_PACKS: [&str; 6] = [
    "textures",
    "textures_hd",
    "models_hd",
    // The optional 4-segment figure set Model quality Extreme reads (ASSETS-03-18).
    "models_hd_extreme",
    "faces",
    "audio",
];

/// Set to `1` to read the game folder from its archive first (ASSETS-04-PACK-2: the archive is
/// not the faster path for the curated folder's already-compressed KTX2, so it is opt-in).
pub const ARCHIVE_ENV: &str = "OPENFORCE_GAMEDATA_ARCHIVE";

/// Whether the game folder is read from its archive first: `OPENFORCE_GAMEDATA_ARCHIVE=1`, or a
/// folder that holds an archive and no loose texture file (there is nothing to prefer over it).
pub fn archive_first(dir: &GamedataDir) -> bool {
    if !dir.archive_path().is_file() {
        return false;
    }
    if std::env::var_os(ARCHIVE_ENV).is_some_and(|v| v == "1") {
        return true;
    }
    !dir.textures_dir().is_dir() && !dir.textures_hd_dir().is_dir()
}

/// The session's asset layers: the enabled mods' packages and folders, and a variant's or a
/// campaign's own, **highest priority first** (MOD-02-40, `docs/MODS.md` 9). Their names are the
/// curated folder's own (`textures/<stem>.ktx2`, `textures_hd/<stem>.ktx2`,
/// `models_hd/<stem>.glb`, `audio/sound/<name>.opus`), so every lookup of the folder
/// ([`Sources::for_dir`], [`Sources::archive_then_folder`], [`Sources::layers_only`]) tries them
/// before the folder's own files: one resolver for the textures, the HD models and the audio.
/// Empty (the default) is the plain game. The app sets it when the session's layers change
/// ([`set_layers`]); nothing else writes it.
fn layer_slot() -> &'static std::sync::RwLock<LayerSlot> {
    static SLOT: std::sync::OnceLock<std::sync::RwLock<LayerSlot>> = std::sync::OnceLock::new();
    SLOT.get_or_init(|| std::sync::RwLock::new((0, Vec::new())))
}

/// The generation and the layers it holds.
type LayerSlot = (u64, Vec<Arc<dyn FileSource>>);

/// Replace the session's asset layers (highest priority first). Bumps [`layers_generation`], so a
/// cache that holds a parsed file knows to drop it.
pub fn set_layers(layers: Vec<Arc<dyn FileSource>>) {
    if let Ok(mut slot) = layer_slot().write() {
        slot.0 = slot.0.wrapping_add(1);
        slot.1 = layers;
    }
}

/// The current asset layers, highest priority first.
pub fn layers() -> Vec<Arc<dyn FileSource>> {
    layer_slot()
        .read()
        .map(|slot| slot.1.clone())
        .unwrap_or_default()
}

/// How many times the layers were replaced: a cache keyed by a file's name compares it.
pub fn layers_generation() -> u64 {
    layer_slot().read().map(|slot| slot.0).unwrap_or(0)
}

/// A set of named files the game folder can be read from.
pub trait FileSource: Send + Sync + std::fmt::Debug {
    /// The bytes of `name` (forward slashes, relative to the folder's root), or `None` when
    /// this source does not hold it.
    fn read(&self, name: &str) -> Option<Vec<u8>>;

    /// Whether `name` is present, without reading it.
    fn contains(&self, name: &str) -> bool;

    /// The first `len` bytes of `name` (all of a shorter file), unverified, where the source can
    /// give them without reading the whole of it; `None` otherwise ([`FileSource::read`] then).
    fn read_prefix(&self, _name: &str, _len: usize) -> Option<Vec<u8>> {
        None
    }

    /// The names under `prefix` (a folder name with its trailing slash, or `""` for every
    /// name), in ascending order.
    fn names_under(&self, prefix: &str) -> Vec<String>;

    /// A short name for the report ("folder", "archive").
    fn describe(&self) -> String;
}

/// The loose folder: one file per name.
#[derive(Clone, Debug)]
pub struct LooseFolder {
    root: PathBuf,
}

impl LooseFolder {
    /// The folder at `root`.
    pub fn new(root: impl Into<PathBuf>) -> LooseFolder {
        LooseFolder { root: root.into() }
    }

    /// The folder's root.
    pub fn root(&self) -> &Path {
        &self.root
    }
}

impl FileSource for LooseFolder {
    fn read(&self, name: &str) -> Option<Vec<u8>> {
        let path = self.root.join(name);
        std::fs::read(path).ok()
    }

    fn contains(&self, name: &str) -> bool {
        self.root.join(name).is_file()
    }

    fn read_prefix(&self, name: &str, len: usize) -> Option<Vec<u8>> {
        use std::io::Read;
        let file = std::fs::File::open(self.root.join(name)).ok()?;
        let mut out = Vec::new();
        file.take(len as u64).read_to_end(&mut out).ok()?;
        Some(out)
    }

    fn names_under(&self, prefix: &str) -> Vec<String> {
        // The folder is one level deep for every family the game folder holds; a nested name
        // is walked so a future family does not need a new reader.
        let base = self.root.join(prefix.trim_end_matches('/'));
        let mut out = Vec::new();
        collect_names(&base, prefix.trim_end_matches('/'), &mut out, 0);
        out.sort_unstable();
        out.dedup();
        out
    }

    fn describe(&self) -> String {
        format!("folder {}", self.root.display())
    }
}

/// How deep [`LooseFolder::names_under`] walks.
const MAX_NAME_DEPTH: usize = 4;

fn collect_names(dir: &Path, prefix: &str, out: &mut Vec<String>, depth: usize) {
    if depth > MAX_NAME_DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        let full = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        match entry.file_type() {
            Ok(ft) if ft.is_dir() => collect_names(&entry.path(), &full, out, depth + 1),
            Ok(ft) if ft.is_file() => out.push(full),
            _ => {}
        }
    }
}

/// An opened archive.
#[derive(Debug)]
pub struct ArchiveSource {
    archive: Archive,
}

impl ArchiveSource {
    /// Wrap an opened archive.
    pub fn new(archive: Archive) -> ArchiveSource {
        ArchiveSource { archive }
    }

    /// Open the archive at `path`.
    pub fn open(path: impl AsRef<Path>) -> Option<ArchiveSource> {
        let path = path.as_ref();
        match Archive::open(path) {
            Ok(archive) => Some(ArchiveSource::new(archive)),
            Err(e) => {
                eprintln!("gamedata: archive unusable ({e}); reading the loose folder");
                None
            }
        }
    }

    /// The archive behind the source.
    pub fn archive(&self) -> &Archive {
        &self.archive
    }
}

impl FileSource for ArchiveSource {
    fn read(&self, name: &str) -> Option<Vec<u8>> {
        // The archive's keys are normalised (forward slashes, lower case) by the reader.
        match self.archive.read(name) {
            Ok(bytes) => Some(bytes),
            Err(sf_pack::PackError::Missing(_)) => None,
            Err(e) => {
                eprintln!(
                    "gamedata: archive entry '{name}' unusable ({e}); reading the loose file"
                );
                None
            }
        }
    }

    fn contains(&self, name: &str) -> bool {
        self.archive.contains(name)
    }

    fn read_prefix(&self, name: &str, len: usize) -> Option<Vec<u8>> {
        self.archive.read_prefix(name, len)
    }

    fn names_under(&self, prefix: &str) -> Vec<String> {
        self.archive
            .entries()
            .iter()
            .map(|e| e.name.as_str())
            .filter(|n| n.starts_with(prefix))
            .map(str::to_string)
            .collect()
    }

    fn describe(&self) -> String {
        match self.archive.path() {
            Some(p) => format!("archive {}", p.display()),
            None => "archive (memory)".to_string(),
        }
    }
}

/// Every source a folder is read from, in the order a lookup tries them.
#[derive(Clone, Debug, Default)]
pub struct Sources {
    all: Vec<Arc<dyn FileSource>>,
}

impl Sources {
    /// Sources that hold nothing (the folder is off).
    pub fn empty() -> Sources {
        Sources::default()
    }

    /// The sources of `dir`, in lookup order: the loose folder, and its archive when
    /// [`archive_first`] says the archive is the one to read (then the archive is tried first and
    /// the loose folder is the fallback). A folder with an archive the game does not read keeps
    /// the loose folder alone, so the default load path is exactly the measured one.
    pub fn for_dir(dir: &GamedataDir) -> Sources {
        let mut all: Vec<Arc<dyn FileSource>> = layers();
        // A delivery's patch packs are the newest shipped copy of the files they hold: they win
        // over the folder packs and the loose files, and the mod layers still win over them.
        Sources::push_patch_packs(dir, &mut all);
        let archive = archive_first(dir)
            .then(|| ArchiveSource::open(dir.archive_path()))
            .flatten();
        if let Some(archive) = archive {
            all.push(Arc::new(archive));
        }
        let forced = std::env::var_os(ARCHIVE_ENV).is_some_and(|v| v == "1");
        if forced {
            Sources::push_folder_packs(dir, &mut all);
        }
        all.push(Arc::new(LooseFolder::new(dir.root())));
        // A folder pack is read behind the loose folder: a loose file is the fresher copy, and
        // a name the folder lacks (the installer removed it once the pack verified) is the
        // pack's. A miss costs one failed open.
        if !forced {
            Sources::push_folder_packs(dir, &mut all);
        }
        Sources { all }
    }

    /// The sources of `dir` with its archive first, whether or not the switch would read it: the
    /// tools (`pack.build`, a verification run) and the tests ask for the archive explicitly.
    pub fn archive_then_folder(dir: &GamedataDir) -> Sources {
        let mut all: Vec<Arc<dyn FileSource>> = layers();
        Sources::push_patch_packs(dir, &mut all);
        if dir.archive_path().is_file() {
            if let Some(archive) = ArchiveSource::open(dir.archive_path()) {
                all.push(Arc::new(archive));
            }
        }
        Sources::push_folder_packs(dir, &mut all);
        all.push(Arc::new(LooseFolder::new(dir.root())));
        Sources { all }
    }

    /// A lookup takes the first source that holds the name, so the packs are added newest
    /// first: a later file name wins, as in the VFS mount ([`mount_install_base`]).
    fn push_patch_packs(dir: &GamedataDir, all: &mut Vec<Arc<dyn FileSource>>) {
        for path in patch_packs(dir.root()).into_iter().rev() {
            if let Some(pack) = ArchiveSource::open(path) {
                all.push(Arc::new(pack));
            }
        }
    }

    fn push_folder_packs(dir: &GamedataDir, all: &mut Vec<Arc<dyn FileSource>>) {
        for (_, path) in dir.folder_packs() {
            if let Some(pack) = ArchiveSource::open(path) {
                all.push(Arc::new(pack));
            }
        }
    }

    /// The session's asset layers alone (see [`set_layers`]): the start of a lookup that adds the
    /// folder's own files behind them.
    pub fn layers_only() -> Sources {
        Sources { all: layers() }
    }

    /// The sources in lookup order.
    pub fn all(&self) -> &[Arc<dyn FileSource>] {
        &self.all
    }

    /// Add a source at the end (the last one wins nothing: the first hit is taken).
    pub fn push(&mut self, source: Arc<dyn FileSource>) {
        self.all.push(source);
    }

    /// The bytes of `name` from the first source that holds it.
    pub fn read(&self, name: &str) -> Option<Vec<u8>> {
        if sf_core::audit::enabled() {
            // The layer that answers is the first source that holds the name.
            let layer = self.all.iter().find(|s| s.contains(name));
            sf_core::audit::record("sources", name, layer.map(|s| s.describe()).as_deref());
        }
        self.all.iter().find_map(|s| s.read(name))
    }

    /// [`FileSource::read_prefix`] of the first source that holds `name`; `None` when that
    /// source gives none (the caller reads the whole file, from whichever source can).
    pub fn read_prefix(&self, name: &str, len: usize) -> Option<Vec<u8>> {
        let holder = self.all.iter().find(|s| s.contains(name))?;
        if sf_core::audit::enabled() {
            sf_core::audit::record("sources", name, Some(&holder.describe()));
        }
        holder.read_prefix(name, len)
    }

    /// Whether any source holds `name`.
    pub fn contains(&self, name: &str) -> bool {
        if sf_core::audit::enabled() {
            let layer = self.all.iter().find(|s| s.contains(name));
            sf_core::audit::record("sources", name, layer.map(|s| s.describe()).as_deref());
            return layer.is_some();
        }
        self.all.iter().any(|s| s.contains(name))
    }

    /// The union of the sources' names under `prefix`, sorted and deduplicated.
    pub fn names_under(&self, prefix: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for source in &self.all {
            out.extend(source.names_under(prefix));
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Whether there is anything to read.
    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }
}

/// A folder pack mounted into a [`sf_io::vfs::Vfs`]: the entries under `<strip>/` become keys with
/// the folder cut off (`audio/sound/x.opus` serves `sound/x.opus`), so a pack mounts exactly
/// where the loose folder did. Reads go through the archive, which checks each entry's hash.
#[derive(Debug)]
struct FolderPackSource {
    archive: Archive,
    strip: String,
}

impl sf_io::vfs::PackageSource for FolderPackSource {
    fn entries(&self) -> Vec<(String, u64)> {
        self.archive
            .entries()
            .iter()
            .filter_map(|e| {
                let rest = e.name.strip_prefix(&self.strip)?;
                Some((rest.to_string(), e.original_size))
            })
            .collect()
    }

    fn read(&self, name: &str) -> sf_core::error::R<Vec<u8>> {
        self.archive
            .read(&format!("{}{name}", self.strip))
            .map_err(sf_core::error::Error::from)
    }
}

/// Mount `<root>/<folder>.ofpak` into `vfs` under `prefix`, with the folder's name cut off the
/// entry names (the pack of `audio/` mounted at `""` serves what `vfs.add_directory("", audio)`
/// served). Returns the mount id, or `None` when the folder has no pack.
pub fn mount_folder_pack(
    vfs: &mut sf_io::vfs::Vfs,
    dir: &GamedataDir,
    folder: &str,
    prefix: &str,
) -> Option<sf_core::error::R<u32>> {
    mount_archive_folder(vfs, &dir.folder_pack_path(folder), folder, prefix)
}

/// Mount the entries under `<folder>/` of the archive at `path` into `vfs` under `prefix`, the
/// folder's name cut off (a mod package's `audio/sound/x.opus` serves `sound/x.opus`, over the
/// base audio the same way). `None` when the file is not there or holds nothing under `folder`.
pub fn mount_archive_folder(
    vfs: &mut sf_io::vfs::Vfs,
    path: &Path,
    folder: &str,
    prefix: &str,
) -> Option<sf_core::error::R<u32>> {
    if !path.is_file() {
        return None;
    }
    let strip = format!("{folder}/");
    let archive = match Archive::open(path) {
        Ok(archive) => archive,
        Err(e) => return Some(Err(e.into_error())),
    };
    if !archive.entries().iter().any(|e| e.name.starts_with(&strip)) {
        return None;
    }
    let source = FolderPackSource { archive, strip };
    Some(vfs.add_package(prefix, path, Arc::new(source)))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use sf_pack::{EntryInput, PackWriter};

    #[test]
    fn an_archive_is_read_before_the_loose_folder_and_the_folder_is_the_fallback() {
        let root = std::env::temp_dir().join(format!("of-sources-{}-a", std::process::id()));
        let dir = GamedataDir::at(&root);
        std::fs::create_dir_all(dir.textures_hd_dir()).unwrap();
        std::fs::write(dir.hd_texture("packed"), b"loose").unwrap();
        std::fs::write(dir.hd_texture("only_loose"), b"loose only").unwrap();
        let mut writer = PackWriter::new();
        // Long enough that the packer compresses it (a short payload is stored, by design).
        let packed = b"packed".repeat(64);
        writer.add(EntryInput::new("textures_hd/packed.ktx2", packed.clone()));
        let archive = writer.finish().unwrap();
        std::fs::write(dir.archive_path(), &archive).unwrap();

        // The folder has loose textures, so the archive is not read unless the switch says so.
        assert_eq!(Sources::for_dir(&dir).all().len(), 1);
        let sources = Sources::archive_then_folder(&dir);
        assert_eq!(
            sources.all().len(),
            2,
            "the archive did not open: {:?}",
            sources
                .all()
                .iter()
                .map(|s| s.describe())
                .collect::<Vec<_>>()
        );
        assert_eq!(
            sources.read("textures_hd/packed.ktx2").as_deref(),
            Some(packed.as_slice())
        );
        assert_eq!(
            sources.read("textures_hd/only_loose.ktx2").as_deref(),
            Some(&b"loose only"[..])
        );
        assert!(sources.read("textures_hd/absent.ktx2").is_none());
        assert_eq!(
            sources.names_under("textures_hd/"),
            vec![
                "textures_hd/only_loose.ktx2".to_string(),
                "textures_hd/packed.ktx2".to_string()
            ]
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A later patch pack's file name wins ([`PATCH_DIR`]): an overlay installed beside a set
    /// (`x_edges.ofpak` after `x.ofpak`) replaces the textures it holds, and over the folder.
    #[test]
    fn the_later_patch_pack_wins_a_name_two_packs_hold() {
        let root = std::env::temp_dir().join(format!("of-sources-{}-p", std::process::id()));
        let dir = GamedataDir::at(&root);
        std::fs::create_dir_all(dir.textures_hd_dir()).unwrap();
        std::fs::create_dir_all(root.join(PATCH_DIR)).unwrap();
        std::fs::write(dir.hd_texture("leaf"), b"folder").unwrap();
        for (name, entries) in [
            (
                "set.ofpak",
                &[("leaf", &b"set"[..]), ("rock", b"set rock")][..],
            ),
            ("set_edges.ofpak", &[("leaf", b"overlay")]),
        ] {
            let mut writer = PackWriter::new();
            for (stem, bytes) in entries {
                writer.add(EntryInput::new(
                    format!("textures_hd/{stem}.ktx2"),
                    bytes.to_vec(),
                ));
            }
            std::fs::write(root.join(PATCH_DIR).join(name), writer.finish().unwrap()).unwrap();
        }
        let sources = Sources::for_dir(&dir);
        let read = |stem: &str| sources.read(&format!("textures_hd/{stem}.ktx2"));
        assert_eq!(read("leaf").as_deref(), Some(&b"overlay"[..]));
        assert_eq!(read("rock").as_deref(), Some(&b"set rock"[..]));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_folder_with_only_an_archive_reads_it() {
        let root = std::env::temp_dir().join(format!("of-sources-{}-c", std::process::id()));
        let dir = GamedataDir::at(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mut writer = PackWriter::new();
        writer.add(EntryInput::new("textures_hd/only.ktx2", b"packed".to_vec()));
        std::fs::write(dir.archive_path(), writer.finish().unwrap()).unwrap();
        // No loose texture folder at all: nothing to prefer over the archive.
        assert!(archive_first(&dir));
        let sources = Sources::for_dir(&dir);
        assert_eq!(sources.all().len(), 2);
        assert_eq!(
            sources.read("textures_hd/only.ktx2").as_deref(),
            Some(&b"packed"[..])
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_damaged_archive_falls_back_to_the_loose_folder() {
        let root = std::env::temp_dir().join(format!("of-sources-{}-b", std::process::id()));
        let dir = GamedataDir::at(&root);
        std::fs::create_dir_all(dir.textures_hd_dir()).unwrap();
        std::fs::write(dir.hd_texture("grass"), b"loose").unwrap();
        std::fs::write(dir.archive_path(), b"not an archive").unwrap();
        let sources = Sources::archive_then_folder(&dir);
        assert_eq!(
            sources.read("textures_hd/grass.ktx2").as_deref(),
            Some(&b"loose"[..])
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_folder_pack_replaces_its_removed_loose_folder_and_mounts_where_the_folder_did() {
        let root = std::env::temp_dir().join(format!("of-sources-{}-d", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = GamedataDir::at(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mut writer = PackWriter::new();
        writer.add(EntryInput::new("textures_hd/grass.ktx2", b"hd".repeat(64)));
        std::fs::write(
            dir.folder_pack_path("textures_hd"),
            writer.finish().unwrap(),
        )
        .unwrap();
        let mut writer = PackWriter::new();
        writer.add(EntryInput::new("audio/sound/boom.opus", b"opus".repeat(64)));
        std::fs::write(dir.folder_pack_path("audio"), writer.finish().unwrap()).unwrap();

        assert_eq!(dir.folder_packs().len(), 2);
        // The loose folders are gone, so the packs answer.
        let sources = Sources::for_dir(&dir);
        assert_eq!(
            sources.read("textures_hd/grass.ktx2").as_deref(),
            Some(b"hd".repeat(64).as_slice())
        );
        assert!(sources.read("textures_hd/absent.ktx2").is_none());
        // A loose file that is still there is read before the pack.
        std::fs::create_dir_all(dir.textures_hd_dir()).unwrap();
        std::fs::write(dir.hd_texture("grass"), b"loose").unwrap();
        let both = Sources::for_dir(&dir);
        assert_eq!(both.all().len(), 3);
        assert_eq!(
            both.read("textures_hd/grass.ktx2").as_deref(),
            Some(&b"loose"[..])
        );
        assert_eq!(Sources::archive_then_folder(&dir).all().len(), 3);

        let mut vfs = sf_io::vfs::Vfs::new();
        assert!(mount_folder_pack(&mut vfs, &dir, "audio", "")
            .unwrap()
            .is_ok());
        assert_eq!(
            vfs.read_virtual("sound/boom.opus").unwrap(),
            b"opus".repeat(64)
        );
        assert!(mount_folder_pack(&mut vfs, &dir, "faces", "").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }
}
