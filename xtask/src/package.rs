// SPDX-License-Identifier: GPL-3.0-or-later
//! `cargo xtask package <out-dir>`: lays out the Windows release folder exactly as the `windows`
//! job of `.github/workflows/release.yml` does (docs/RELEASE.md), so the lead and the owner can
//! reproduce what a player unzips. No game data goes in (D15).
//!
//! The package carries the programs and the notices only. The mod that ships with OpenForce is
//! inside the setup (`apps/openforce-setup/build.rs` embeds it, `src/included.rs` writes it as one
//! `.ofpak`), and the third-party tools
//! (the Real-ESRGAN upscaler, the ICT-FaceKit face template) are not shipped: the setup downloads
//! each from its own repository when the player starts the conversion that needs it
//! (`apps/openforce-setup/src/tools.rs`, owner 2026-12-02).

use std::path::{Path, PathBuf};
use std::process::Command;

use std::collections::BTreeMap;

/// What the folder holds: (source relative to the release dir or the repo, name in the package).
const PROGRAMS: [(&str, &str); 3] = [
    ("openforce.exe", "openforce.exe"),
    ("openforce-setup.exe", "openforce-setup.exe"),
    ("editor.exe", "openforce-editor.exe"),
];

/// The repository files copied into the package: (repo path, name in the package).
const DOCS: [(&str, &str); 3] = [
    ("NOTICE", "NOTICE.txt"),
    ("LICENSE", "LICENSE.txt"),
    ("packaging/windows/README.txt", "README.txt"),
];

pub struct Options<'a> {
    pub out: &'a Path,
    /// Skip the cargo build (the release binaries are already there).
    pub no_build: bool,
}

fn target_dir(root: &Path) -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"))
}

fn run(cmd: &mut Command, what: &str) -> Result<(), String> {
    match cmd.status() {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(format!("{what} failed: {s}")),
        Err(e) => Err(format!("{what} could not start: {e}")),
    }
}

/// Build (unless told not to), pack the programs and the docs into
/// `options.out`.
pub fn run_package(root: &Path, options: &Options) -> Result<(), String> {
    let target = target_dir(root);
    let release = target.join("release");
    if !options.no_build {
        run(
            Command::new("cargo")
                .args([
                    "build",
                    "--release",
                    "--locked",
                    "-p",
                    "openforce",
                    "-p",
                    "openforce-setup",
                    "-p",
                    "editor",
                ])
                .current_dir(root),
            "cargo build --release",
        )?;
    }
    std::fs::create_dir_all(options.out).map_err(|e| format!("{}: {e}", options.out.display()))?;
    for (from, to) in PROGRAMS {
        let src = release.join(from);
        std::fs::copy(&src, options.out.join(to))
            .map_err(|e| format!("copy {}: {e}", src.display()))?;
    }
    for (from, to) in DOCS {
        let src = root.join(from);
        std::fs::copy(&src, options.out.join(to))
            .map_err(|e| format!("copy {}: {e}", src.display()))?;
    }
    println!("[package] OK {}", options.out.display());
    Ok(())
}

/// Where a package state's file lives: a loose file, or a payload inside one of its `.ofpak`s.
#[derive(Clone)]
enum StateFile {
    Loose(PathBuf),
    Packed {
        archive: PathBuf,
        name: String,
        compression: sf_pack::Compression,
        payload_offset: u64,
        stored_size: u64,
    },
}

/// The bytes' identity for the comparison: length and crc32 (the archive's own record, or the
/// loose file's computed hash).
#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    len: u64,
    crc: u32,
}

fn file_crc32(path: &Path) -> std::io::Result<u32> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = sf_pack::Crc32::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(buf.get(..n).unwrap_or_default());
    }
    Ok(hasher.finish())
}

/// Whether a state entry may go into a patch: game data only. The programs, the settings, the
/// player's saves and mods, logs, the upscaler's working images, temporaries and the packs
/// themselves (their entries are expanded) are not a delivery's files.
fn is_game_data(name: &str) -> bool {
    let top = name.split('/').next().unwrap_or_default();
    if matches!(
        top,
        "save" | "saves" | "mods" | "modpacks" | "logs" | "dumps"
    ) {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    for ext in [
        ".exe", ".dll", ".pdb", ".log", ".cfg", ".json", ".png", ".tmp", ".7z", ".zip",
    ] {
        if lower.ends_with(ext) {
            return false;
        }
    }
    !lower.ends_with(sf_pack::PACK_EXTENSION) && lower != "patch.json"
}

/// One state's files by the name the game serves them under.
fn state(dir: &Path) -> Result<BTreeMap<String, (Stamp, StateFile)>, String> {
    let mut out = BTreeMap::new();
    // The loose files, by their path under `dir`.
    let mut files = Vec::new();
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
    walk(dir, &mut files);
    for path in files {
        let Ok(rel) = path.strip_prefix(dir) else {
            continue;
        };
        let name = rel
            .to_string_lossy()
            .replace('\\', "/")
            .to_ascii_lowercase();
        if !is_game_data(&name) {
            continue;
        }
        let Ok(len) = std::fs::metadata(&path).map(|m| m.len()) else {
            continue;
        };
        let Ok(crc) = file_crc32(&path) else {
            continue;
        };
        out.insert(name, (Stamp { len, crc }, StateFile::Loose(path)));
    }
    // The packs at the top level: their entries are the files the packed layout serves.
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(out);
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case(sf_pack::PACK_EXTENSION))
        {
            continue;
        }
        let Ok(archive) = sf_pack::Archive::open(&path) else {
            return Err(format!("{}: not a readable archive", path.display()));
        };
        for file in archive.entries() {
            if file.name == "patch.json" {
                continue;
            }
            out.insert(
                file.name.clone(),
                (
                    Stamp {
                        len: file.original_size,
                        crc: file.crc32,
                    },
                    StateFile::Packed {
                        archive: path.clone(),
                        name: file.name.clone(),
                        compression: file.compression,
                        payload_offset: file.payload_offset,
                        stored_size: file.stored_size,
                    },
                ),
            );
        }
    }
    Ok(out)
}

/// A delta patch between two package states (`cargo xtask package --patch-from … --patch-to …`).
pub struct PatchOptions<'a> {
    /// The state the patch is against (the install before the fix).
    pub from: &'a Path,
    /// The state the patch brings the install to (the install after the fix).
    pub to: &'a Path,
    /// The fix's name (`[a-z0-9._-]+`); the setup replaces a pack of the same id by version.
    pub id: &'a str,
    /// Ascending within the id.
    pub version: u32,
    /// The `.ofpak` to write (`patches/<id>-v<version>.ofpak` for a release).
    pub out: &'a Path,
}

/// Write the delta between two package states as one patch pack: every file that `to` has and
/// `from` has not, or holds different bytes for (`patch.json` first, see
/// `sf_assets::gamedata::patch`). A state is a game folder - loose files, and every `.ofpak` at
/// its top level, read by entry name - so a release can diff two packed installs.
pub fn run_patch(options: &PatchOptions) -> Result<(), String> {
    let info = sf_assets::gamedata::patch::PatchInfo::new(options.id, options.version).ok_or_else(
        || {
            format!(
                "--patch-id '{id}' takes [a-z0-9._-]{{1,64}}",
                id = options.id
            )
        },
    )?;
    if !options.from.is_dir() || !options.to.is_dir() {
        return Err(format!(
            "--patch-from and --patch-to take two folders ({} and {})",
            options.from.display(),
            options.to.display()
        ));
    }
    let from = state(options.from)?;
    let to = state(options.to)?;
    let mut changed: Vec<(&String, &StateFile)> = Vec::new();
    for (name, (stamp, file)) in &to {
        let same = from.get(name).is_some_and(|(other, _)| other == stamp);
        if !same {
            changed.push((name, file));
        }
    }
    if changed.is_empty() {
        return Err(format!(
            "{} and {} hold the same files: there is no delta to pack",
            options.from.display(),
            options.to.display()
        ));
    }
    if let Some(parent) = options.out.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    // The unpacked entries and the record go in a scratch folder beside the output; the packer
    // streams one file at a time, so a large delta never sits in memory.
    let scratch = options.out.with_extension("patch-stage");
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).map_err(|e| format!("{}: {e}", scratch.display()))?;
    let meta = scratch.join(sf_assets::gamedata::patch::PATCH_INFO);
    std::fs::write(&meta, info.encode()).map_err(|e| format!("{}: {e}", meta.display()))?;
    let mut inputs = vec![sf_pack::StreamInput::new(
        sf_assets::gamedata::patch::PATCH_INFO,
        &meta,
    )];
    let mut written = 0u64;
    for (index, (name, file)) in changed.iter().enumerate() {
        let input = match file {
            StateFile::Loose(path) => sf_pack::StreamInput::new((*name).clone(), path),
            StateFile::Packed {
                archive,
                name: entry,
                compression,
                payload_offset,
                stored_size,
            } => {
                if *compression == sf_pack::Compression::Stored {
                    sf_pack::StreamInput::range(
                        (*name).clone(),
                        archive,
                        *payload_offset,
                        *stored_size,
                    )
                } else {
                    // A framed entry: its stored bytes are not its bytes. Read it through the
                    // archive (which checks its hash) and stage the original bytes.
                    let archive =
                        sf_pack::Archive::open(archive).map_err(|e| format!("{name}: {e}"))?;
                    let bytes = archive.read(entry).map_err(|e| format!("{name}: {e}"))?;
                    let staged = scratch.join(format!("{index:05}.bin"));
                    std::fs::write(&staged, &bytes)
                        .map_err(|e| format!("{}: {e}", staged.display()))?;
                    sf_pack::StreamInput::new((*name).clone(), staged)
                }
            }
        };
        written =
            written.saturating_add(std::fs::metadata(&input.path).map(|m| m.len()).unwrap_or(0));
        inputs.push(input);
    }
    inputs.sort_by(|a, b| a.name.cmp(&b.name));
    let temp = options.out.with_extension("ofpak.tmp");
    let pack = sf_pack::pack_files(&temp, inputs.clone(), &mut |_| true);
    let report = match pack {
        Ok(report) => report,
        Err(e) => {
            let _ = std::fs::remove_file(&temp);
            let _ = std::fs::remove_dir_all(&scratch);
            return Err(format!("{}: {e}", options.out.display()));
        }
    };
    if let Err(e) = sf_pack::verify_files(&temp, &inputs, &mut |_| true) {
        let _ = std::fs::remove_file(&temp);
        let _ = std::fs::remove_dir_all(&scratch);
        return Err(format!("{}: it did not verify: {e}", options.out.display()));
    }
    std::fs::rename(&temp, options.out).map_err(|e| {
        let _ = std::fs::remove_file(&temp);
        format!("{}: {e}", options.out.display())
    })?;
    let _ = std::fs::remove_dir_all(&scratch);
    println!(
        "[package] patch {} v{}: {} file(s) that changed between {} and {} ({} MiB in, {} MiB \
         out) -> {}",
        info.id,
        info.version,
        report.entries.len().saturating_sub(1),
        options.from.display(),
        options.to.display(),
        written as f64 / 1_048_576.0,
        report.file_len as f64 / 1_048_576.0,
        options.out.display()
    );
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_delta_patch_holds_only_the_files_that_changed_between_two_states() {
        let root = std::env::temp_dir().join(format!("of-delta-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let from = root.join("from");
        let to = root.join("to");
        std::fs::create_dir_all(&from).unwrap();
        std::fs::create_dir_all(&to).unwrap();
        // The same file, one changed, one new.
        std::fs::write(from.join("same.txt"), b"same").unwrap();
        std::fs::write(to.join("same.txt"), b"same").unwrap();
        std::fs::write(from.join("changed.txt"), b"old").unwrap();
        std::fs::write(to.join("changed.txt"), b"new").unwrap();
        std::fs::write(to.join("new.txt"), b"new file").unwrap();
        // A pack in each state: one entry equal, one different.
        let pack = |equal: u8| {
            let mut writer = sf_pack::PackWriter::new();
            writer.add(sf_pack::EntryInput::new(
                "textures/equal.ktx2",
                vec![7u8; 200],
            ));
            writer.add(sf_pack::EntryInput::new(
                "textures/changed.ktx2",
                vec![equal; 200],
            ));
            writer.finish().unwrap()
        };
        std::fs::write(from.join("textures.ofpak"), pack(1)).unwrap();
        std::fs::write(to.join("textures.ofpak"), pack(2)).unwrap();

        let out = root.join("patches").join("fix-v2.ofpak");
        let options = PatchOptions {
            from: &from,
            to: &to,
            id: "fix",
            version: 2,
            out: &out,
        };
        run_patch(&options).unwrap();
        let archive = sf_pack::Archive::open(&out).unwrap();
        let names: Vec<&str> = archive.entries().iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "changed.txt",
                "new.txt",
                "patch.json",
                "textures/changed.ktx2"
            ]
        );
        assert_eq!(
            sf_assets::gamedata::patch::read(&archive),
            sf_assets::gamedata::patch::PatchInfo::new("fix", 2)
        );
        assert_eq!(
            archive.read("textures/changed.ktx2").unwrap(),
            vec![2u8; 200],
            "a framed entry is staged as its original bytes"
        );
        // Two identical states are refused: an empty patch is a mistake, not a delivery.
        let err = run_patch(&PatchOptions {
            from: &to,
            to: &to,
            id: "fix",
            version: 3,
            out: &out,
        })
        .unwrap_err();
        assert!(err.contains("no delta"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
