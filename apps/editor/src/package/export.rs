// SPDX-License-Identifier: GPL-3.0-or-later
//! Export a mod as `<id>-<version>.ofpak` (M-E9): the mod folder packed into one archive that the
//! game reads in place (`docs/MODS.md` 8).
//!
//! # The archive
//!
//! The format is `sf_mod::package`'s: one entry per file of the mod folder at its relative path
//! (`sfmod.json`, `data/12.json`, …) and a `CONTENTS.txt` index at the root with each file's
//! hash and size and the mod-set hash. Entries are compressed one by one where that pays, and
//! the archive is written by `sf_pack` (`docs/spec/ASSETS-04-PACK.md`).
//!
//! # What is left out
//!
//! The project file (`*.sfedit`), older packages (`*.zip`, `*.ofpak`), temporary files (`*.tmp`),
//! anything whose name starts with `.` (a `.git` folder, a hidden editor file), and the `dist` and
//! `target` folders at the top of the mod folder. A symbolic link is skipped, not packed (a link
//! can name a file outside the mod): the check reports each one as a warning, and the export lists
//! the skipped links in [`Exported::skipped_links`].

use std::path::{Path, PathBuf};

use super::validate::{project_dir, read_bounded, validate, Severity};
use crate::project::Project;

/// The index's file name at the archive root (the same name `sf_mod` writes).
pub const CONTENTS_NAME: &str = sf_mod::package::INDEX_NAME;
/// The deepest folder the walk descends into.
const MAX_DEPTH: usize = 8;
/// The most files one mod folder may hold.
const MAX_FILES: usize = 50_000;

/// One file of the mod folder: its path relative to the folder (`/`-separated) and where it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub rel: String,
    pub path: PathBuf,
}

/// What an export wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exported {
    /// The package written.
    pub path: PathBuf,
    /// How many mod files it carries (the index is not counted).
    pub files: usize,
    /// The sum of the mod files' sizes, in bytes (the sizes before compression).
    pub bytes: u64,
    /// The size of the package file on disk, in bytes.
    pub package_bytes: u64,
    /// The mod-set hash, when a mods folder was given.
    pub mod_set: Option<String>,
    /// How many warnings the check raised (they do not block).
    pub warnings: usize,
    /// The symbolic links in the mod folder that were skipped (not packed), sorted.
    pub skipped_links: Vec<String>,
}

/// The default output folder: `target\editor-out` when the project is inside this repository (a
/// folder with `Cargo.toml` and `crates`, found by walking up), else `dist` under the project.
pub fn default_out_dir(project_file: &Path) -> PathBuf {
    let dir = project_dir(project_file);
    let absolute = std::path::absolute(&dir).unwrap_or_else(|_| dir.clone());
    for ancestor in absolute.ancestors() {
        if ancestor.join("Cargo.toml").is_file() && ancestor.join("crates").is_dir() {
            return ancestor.join("target").join("editor-out");
        }
    }
    dir.join("dist")
}

/// What a walk of a mod folder found: the files it lists, sorted by relative path, and the
/// symbolic links it skipped (a link is never packed; the check says so as a warning).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Walked {
    pub files: Vec<Listed>,
    /// The relative paths of the links that were skipped, sorted.
    pub links: Vec<String>,
}

/// Whether a directory entry is a junction (or another directory reparse point that is not a
/// symbolic link): Rust reports those as plain folders, so the walk would descend into the target
/// and could leave the mod folder. Off Windows there are no junctions, so this is `false`.
fn is_junction(entry: &std::fs::DirEntry) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        entry
            .metadata()
            .map(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
            .unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        let _ = entry;
        false
    }
}

/// List a mod folder's files, sorted by relative path, with the exclusions the module doc names.
pub fn walk(dir: &Path) -> Result<Vec<Listed>, String> {
    walk_all(dir).map(|w| w.files)
}

/// [`walk`], and the symbolic links it skipped.
pub fn walk_all(dir: &Path) -> Result<Walked, String> {
    let mut out = Walked::default();
    walk_into(dir, "", 0, &mut out)?;
    out.files.sort_by(|a, b| a.rel.cmp(&b.rel));
    out.links.sort();
    Ok(out)
}

fn walk_into(dir: &Path, prefix: &str, depth: usize, out: &mut Walked) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err(format!(
            "the folder nests deeper than {MAX_DEPTH} levels at {}",
            dir.display()
        ));
    }
    let entries =
        std::fs::read_dir(dir).map_err(|e| format!("cannot list {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("cannot list {}: {e}", dir.display()))?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| format!("a name in {} is not UTF-8", dir.display()))?;
        if name.starts_with('.') || name.chars().any(|c| c.is_control()) {
            continue;
        }
        let file_type = entry
            .file_type()
            .map_err(|e| format!("cannot stat {name}: {e}"))?;
        let rel = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        if file_type.is_symlink() || (file_type.is_dir() && is_junction(&entry)) {
            out.links.push(rel);
            continue;
        }
        let at_root = depth == 0;
        if file_type.is_dir() {
            if at_root && (name == "dist" || name == "target") {
                continue;
            }
            walk_into(&entry.path(), &rel, depth + 1, out)?;
        } else if file_type.is_file() {
            if at_root && name == CONTENTS_NAME {
                continue;
            }
            let excluded = [".sfedit", ".zip", ".ofpak", ".tmp"]
                .iter()
                .any(|ext| name.ends_with(ext));
            if excluded {
                continue;
            }
            out.files.push(Listed {
                rel,
                path: entry.path(),
            });
            if out.files.len() > MAX_FILES {
                return Err(format!("the mod folder holds more than {MAX_FILES} files"));
            }
        }
    }
    Ok(())
}

/// Export the mod a project file describes into `out_dir` as `<id>-<version>.ofpak`. The check
/// runs first; an error in it stops the export and the message lists the errors.
pub fn export(
    project_file: &Path,
    out_dir: &Path,
    mods_root: Option<&Path>,
) -> Result<Exported, String> {
    export_as(project_file, out_dir, None, mods_root)
}

/// The package a publish writes: `<mods_dir>\<the manifest's id>.ofpak`. It is the id the game
/// knows the mod by (`sfmod.json`), never one derived from the folder the mod sits in, so an
/// editable folder `mods\<name>\` and its published package are one mod.
pub fn publish_target(project_file: &Path, mods_dir: &Path) -> Result<PathBuf, String> {
    let dir = project_dir(project_file);
    let manifest = sf_mod::ModManifest::load(&dir)?
        .ok_or_else(|| format!("{} has no {}", dir.display(), sf_mod::MANIFEST_NAME))?;
    let file_name = sf_mod::package::file_name_for(&manifest.id);
    if !sf_mod::package::is_plain_path(&file_name) {
        return Err(format!(
            "the manifest's id \"{}\" is not a plain mod id: it cannot name a package",
            manifest.id
        ));
    }
    Ok(mods_dir.join(file_name))
}

/// Publish the project's package into the game's mods folder as `<manifest id>.ofpak`, replacing
/// the mod's own previous package. Other files in the folder are never touched. The cancel flag
/// the writer checks before it replaces the target (EDAUD-46 review): the packed bytes land in
/// a temporary file, and a cancelled publish removes it and replaces nothing — the game's own
/// package survives.
pub fn publish_cancelled(
    project_file: &Path,
    mods_dir: &Path,
    mods_root: Option<&Path>,
    cancelled: &std::sync::atomic::AtomicBool,
) -> Result<Exported, String> {
    let target = publish_target(project_file, mods_dir)?;
    let name = target
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or_else(|| format!("{} is not a file name", target.display()))?;
    export_as_flagged(
        project_file,
        mods_dir,
        Some(name),
        mods_root,
        Some(cancelled),
    )
}

/// [`export`], with the package's name given (`name` is the file stem; `None` is
/// `<id>-<version>`).
pub fn export_as(
    project_file: &Path,
    out_dir: &Path,
    name: Option<&str>,
    mods_root: Option<&Path>,
) -> Result<Exported, String> {
    export_as_flagged(project_file, out_dir, name, mods_root, None)
}

/// [`export_as`], with the cancel flag the writer checks before it replaces the target
/// (EDAUD-46 review): the check sits between the staged write and the rename, so a cancelled
/// export leaves the target exactly as it was.
fn export_as_flagged(
    project_file: &Path,
    out_dir: &Path,
    name: Option<&str>,
    mods_root: Option<&Path>,
    cancelled: Option<&std::sync::atomic::AtomicBool>,
) -> Result<Exported, String> {
    let report = validate(project_file, mods_root);
    if report.blocks_export() {
        let errors: Vec<String> = report
            .findings
            .iter()
            .filter(|f| f.severity == Severity::Error)
            .map(|f| format!("{}: {}", f.subject, f.message))
            .collect();
        return Err(format!(
            "export refused, {} error{}: {}",
            errors.len(),
            crate::ui::widgets::plural_suffix(errors.len()),
            errors.join("; ")
        ));
    }
    let project = Project::load(project_file).map_err(|e| e.to_string())?;
    let dir = project_dir(project_file);
    let walked = walk_all(&dir)?;
    // A symbolic link is skipped, not packed: the check reports it as a warning.
    let skipped_links = walked.links.clone();
    let listed = walked.files;
    if !listed.iter().any(|f| f.rel == sf_mod::MANIFEST_NAME) {
        return Err(format!(
            "{} is missing from the mod folder",
            sf_mod::MANIFEST_NAME
        ));
    }

    let mut files: Vec<(String, Vec<u8>)> = Vec::with_capacity(listed.len());
    let mut bytes_total: u64 = 0;
    for item in &listed {
        if item.rel.contains('\n') || item.rel.contains('\r') {
            return Err(format!("{} has a line break in its name", item.rel));
        }
        let data = read_bounded(&item.path, sf_pack::MAX_ENTRY_BYTES)?;
        bytes_total = bytes_total.saturating_add(data.len() as u64);
        files.push((item.rel.clone(), data));
    }
    let count = files.len();

    let mod_set = match mods_root {
        Some(root) => {
            let set = sf_mod::ModSet::resolve(root);
            Some((set.hash(), set.ids()))
        }
        None => None,
    };
    let bytes = sf_mod::package::build(
        &project.mod_id,
        &project.version,
        mod_set
            .as_ref()
            .map(|(h, ids)| (h.as_str(), ids.as_slice())),
        files,
    )?;

    std::fs::create_dir_all(out_dir)
        .map_err(|e| format!("cannot create {}: {e}", out_dir.display()))?;
    let name = match name {
        Some(name) => name.to_string(),
        None => format!("{}-{}", project.mod_id, project.version),
    };
    let name = format!("{name}.{}", sf_mod::package::PACKAGE_EXTENSION);
    let path = out_dir.join(&name);
    // Each export stages under its own name: a cancelled publish still packs to its end and then
    // removes its file, which must not be the one a publish started since is writing.
    static STAGED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let staging = out_dir.join(format!(
        "{name}.{}-{}.tmp",
        std::process::id(),
        STAGED.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::write(&staging, &bytes)
        .map_err(|e| format!("cannot write {}: {e}", staging.display()))?;
    // What this export wrote is checked end to end before it is handed out — the check an import
    // and an install pay for (`sf_mod::package::open` alone reads only the index, lane modboot19).
    if let Err(e) = sf_mod::package::verify(&staging) {
        let _ = std::fs::remove_file(&staging);
        return Err(format!("the exported package does not check: {e}"));
    }
    // The cancel check sits here, between the staged write and the rename (EDAUD-46 review):
    // a cancelled publish has replaced nothing, the target keeps its old bytes.
    if cancelled.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::SeqCst)) {
        let _ = std::fs::remove_file(&staging);
        return Err("the publish was cancelled before it wrote".to_string());
    }
    std::fs::rename(&staging, &path).map_err(|e| {
        let _ = std::fs::remove_file(&staging);
        format!("cannot move the package to {}: {e}", path.display())
    })?;

    Ok(Exported {
        path,
        files: count,
        bytes: bytes_total,
        package_bytes: bytes.len() as u64,
        mod_set: mod_set.map(|(h, _)| h),
        warnings: report.count(Severity::Warning),
        skipped_links,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::package::install::install;

    /// The publish with no cancel asked: what the panel's job runs when nobody cancels.
    fn publish(
        project_file: &Path,
        mods_dir: &Path,
        mods_root: Option<&Path>,
    ) -> Result<Exported, String> {
        super::publish_cancelled(
            project_file,
            mods_dir,
            mods_root,
            &std::sync::atomic::AtomicBool::new(false),
        )
    }

    /// A synthetic mod folder with a project file, a manifest, a texture and a script.
    fn sample_mod(root: &Path) -> PathBuf {
        let src = root.join("src");
        std::fs::create_dir_all(src.join("texture")).expect("dir");
        std::fs::create_dir_all(src.join("script")).expect("dir");
        let project = Project {
            mod_id: "demo".to_string(),
            display_name: "Demo".to_string(),
            version: "1.0.0".to_string(),
            ..Project::new()
        };
        let project_file = src.join("demo.sfedit");
        std::fs::write(&project_file, project.to_json().expect("json")).expect("write");
        std::fs::write(
            src.join("sfmod.json"),
            br#"{"id":"demo","name":"Demo","version":"1.0.0"}"#,
        )
        .expect("write");
        std::fs::write(src.join("texture").join("a.dds"), [0u8, 1, 2, 3, 255]).expect("write");
        std::fs::write(src.join("script").join("a.lua"), b"local a = 1\n").expect("write");
        project_file
    }

    fn fresh(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("dir");
        root
    }

    /// Every file under `dir` the export would carry, as `(relative path, bytes)`.
    fn tree_of(dir: &Path) -> Vec<(String, Vec<u8>)> {
        walk(dir)
            .expect("walk")
            .into_iter()
            .filter(|l| !l.rel.ends_with(".sfedit"))
            .map(|l| (l.rel.clone(), std::fs::read(&l.path).expect("read")))
            .collect()
    }

    #[test]
    fn export_writes_an_ofpak_that_opens_and_holds_every_file_identical() {
        let root = fresh("ofpak-export");
        let project_file = sample_mod(&root);
        let done = export(&project_file, &root.join("out"), None).expect("export");
        assert_eq!(
            done.files, 3,
            "sfmod.json, the texture and the script; the project file is left out"
        );
        assert_eq!(
            done.path.file_name().and_then(|n| n.to_str()),
            Some("demo-1.0.0.ofpak")
        );

        let package = sf_mod::package::open(&done.path).expect("open");
        assert_eq!(package.index.files.len(), 3);
        let src_dir = project_file.parent().expect("parent").to_path_buf();
        for (rel, bytes) in tree_of(&src_dir) {
            let read = package.archive.read(&rel).expect("entry");
            assert_eq!(read, bytes, "{rel}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn export_then_install_copies_the_package_as_it_is() {
        let root = fresh("ofpak-roundtrip");
        let project_file = sample_mod(&root);
        let done = export(&project_file, &root.join("out"), None).expect("export");
        let installed = install(&done.path, &root.join("mods")).expect("install");
        assert_eq!(
            std::fs::read(&installed.path).expect("read"),
            std::fs::read(&done.path).expect("read"),
            "the installed package is the exported one, byte for byte"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The package is named by the manifest's id, never by the folder the mod sits in, and a
    /// publish leaves nothing but that one package in the mods folder.
    #[test]
    fn publish_writes_the_manifest_id_and_nothing_else() {
        let root = fresh("ofpak-publish");
        let project_file = sample_mod(&root);
        // Move the mod out of "src": the folder is now named like another mod entirely.
        let src = project_file.parent().expect("parent");
        let moved = root.join("a-folder-name");
        std::fs::rename(src, &moved).expect("move");
        let project_file = moved.join("demo.sfedit");
        assert_eq!(
            publish_target(&project_file, &root).expect("target"),
            root.join("demo.ofpak")
        );

        let mods = root.join("install").join("mods");
        let done = publish(&project_file, &mods, None).expect("publish");
        assert_eq!(done.path, mods.join("demo.ofpak"));
        let mut names: Vec<String> = std::fs::read_dir(&mods)
            .expect("mods")
            .flatten()
            .map(|e| e.file_name().into_string().expect("a name"))
            .collect();
        names.sort();
        assert_eq!(names, ["demo.ofpak"], "nothing else is written");
        assert_eq!(
            sf_mod::package::open(&done.path)
                .expect("open")
                .index
                .mod_id,
            "demo"
        );

        // A second publish replaces the mod's own package in place.
        let again = publish(&project_file, &mods, None).expect("replace");
        assert_eq!(again.path, done.path);
        assert_eq!(std::fs::read_dir(&mods).expect("mods").count(), 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// EDAUD-46 review: a cancelled publish stops before the final rename — the game's own
    /// package keeps its bytes, and the temporary file the thread wrote is removed.
    #[test]
    fn a_cancelled_publish_replaces_nothing() {
        use std::sync::atomic::AtomicBool;
        let root = fresh("ofpak-publish-cancel");
        let project_file = sample_mod(&root);
        let mods = root.join("install").join("mods");
        let done = publish(&project_file, &mods, None).expect("publish");
        let before = std::fs::read(&done.path).expect("the published bytes");

        let cancelled = AtomicBool::new(true);
        let result = publish_cancelled(&project_file, &mods, None, &cancelled);
        assert_eq!(
            result.expect_err("a cancelled publish writes nothing"),
            "the publish was cancelled before it wrote"
        );
        assert_eq!(
            std::fs::read(&done.path).expect("the target survives"),
            before,
            "the target keeps its old bytes"
        );
        assert_eq!(
            std::fs::read_dir(&mods).expect("mods").count(),
            1,
            "the temporary file is removed, nothing else is written"
        );

        // An unset flag publishes exactly as the plain publish does.
        let cancelled = AtomicBool::new(false);
        let again = publish_cancelled(&project_file, &mods, None, &cancelled).expect("publish");
        assert_eq!(again.path, done.path);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_missing_content_file_blocks_the_export() {
        let root = fresh("ofpak-blocked");
        let project_file = sample_mod(&root);
        let mut project = Project::load(&project_file).expect("load");
        project.content.push(crate::project::ContentFile {
            path: "maps/none.map".to_string(),
            kind: "map".to_string(),
        });
        std::fs::write(&project_file, project.to_json().expect("json")).expect("write");
        let out = root.join("out");
        let err = export(&project_file, &out, None).expect_err("must refuse");
        assert!(err.contains("maps/none.map"), "{err}");
        assert!(!out.exists(), "a refused export writes nothing");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Prints the stored size of a mod folder and its packed size. Reads `OPENFORCE_PACK_SAMPLE`
    /// (a folder); skipped when it is not set, so no game data is needed to run the suite.
    #[test]
    fn packed_size_of_a_sample_folder_is_reported() {
        let Some(dir) = std::env::var_os("OPENFORCE_PACK_SAMPLE") else {
            return;
        };
        let dir = PathBuf::from(dir);
        let listed = walk(&dir).expect("walk");
        let files: Vec<(String, Vec<u8>)> = listed
            .iter()
            .map(|l| (l.rel.clone(), std::fs::read(&l.path).expect("read")))
            .collect();
        let stored: u64 = files.iter().map(|(_, b)| b.len() as u64).sum();
        let packed = sf_mod::package::build("sample", "0.0.0", None, files)
            .expect("build")
            .len() as u64;
        println!(
            "pack sample: {} files, stored {stored} bytes, packed {packed} bytes ({:.1} %)",
            listed.len(),
            100.0 * packed as f64 / stored.max(1) as f64
        );
    }

    #[test]
    fn the_autosave_folder_is_never_packed() {
        // UX-03 keeps snapshots in `<mod>/.autosave/`; the walk skips every hidden name, so a
        // snapshot can never reach a package.
        let root = fresh("ofpak-autosave");
        let project_file = sample_mod(&root);
        let src = project_file.parent().expect("parent").to_path_buf();
        let snapshot = src.join(".autosave").join("20231114-221320");
        std::fs::create_dir_all(snapshot.join("data")).expect("snapshot data");
        std::fs::write(snapshot.join("data").join("2024.json"), b"[]").expect("snapshot file");
        std::fs::write(snapshot.join("snapshot.json"), b"{}").expect("meta");
        let rels: Vec<String> = walk(&src)
            .expect("walk")
            .into_iter()
            .map(|listed| listed.rel)
            .collect();
        assert!(
            !rels.iter().any(|rel| rel.starts_with(".autosave")),
            "the snapshots are hidden from the walk: {rels:?}"
        );
        let done = export(&project_file, &root.join("out"), None).expect("export");
        assert_eq!(done.files, 3);
        let package = sf_mod::package::open(&done.path).expect("open");
        assert!(
            !package
                .index
                .files
                .iter()
                .any(|file| file.rel.contains(".autosave")),
            "no snapshot entry in the package"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_mod_folder_with_older_packages_in_it_leaves_them_out() {
        let root = fresh("ofpak-walk");
        let project_file = sample_mod(&root);
        let src = project_file.parent().expect("parent");
        std::fs::write(src.join("old.zip"), b"x").expect("write");
        std::fs::write(src.join("older.ofpak"), b"x").expect("write");
        std::fs::write(src.join("x.tmp"), b"x").expect("write");
        let rels: Vec<String> = walk(src)
            .expect("walk")
            .into_iter()
            .map(|l| l.rel)
            .collect();
        assert!(!rels
            .iter()
            .any(|r| r.ends_with(".zip") || r.ends_with(".ofpak") || r.ends_with(".tmp")));
        let _ = std::fs::remove_dir_all(&root);
    }
}
