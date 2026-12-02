// SPDX-License-Identifier: GPL-3.0-or-later
//! `cargo xtask package <out-dir>`: lays out the Windows release folder exactly as the `windows`
//! job of `.github/workflows/release.yml` does (docs/RELEASE.md), so the lead and the owner can
//! reproduce what a player unzips. No game data goes in (D15).
//!
//! It also fetches the pinned Real-ESRGAN archive (the texture upscaler the setup runs) and lays
//! it out under `tools/realesrgan`: the download is checked against a SHA-256 recorded here and
//! cached under `target/`, and the binary is never committed (the assets gate forbids it).

use std::path::{Path, PathBuf};
use std::process::Command;

use std::collections::BTreeMap;

/// The ICT-FaceKit commit the release pins (`release.yml`).
const ICT_COMMIT: &str = "da5f95a607f5e6b37755b38d3385d7f2853732e5";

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

/// The mod the release carries (owner 2026-12-01): the repository's own `assets/mods/<id>/`
/// folders, laid out as `mods-included/<id>/` beside the programs (Windows), in
/// `share/openforce/mods-included` (Flatpak) and `Contents/Resources/mods-included` (macOS).
/// Never into `<location>/mods` itself: the updater and the setup must not overwrite a player's
/// own folder there; the setup's Mods page copies one over when the player presses Add. The sample
/// mod is not on the list.
pub const INCLUDED_MODS: [&str; 1] = ["restored-content"];

/// The folder name the included mods travel under (`apps/openforce-setup/src/included.rs`).
pub const INCLUDED_DIR: &str = "mods-included";

fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    for entry in std::fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))? {
        let entry = entry.map_err(|e| format!("{}: {e}", from.display()))?;
        let dest = to.join(entry.file_name());
        let kind = entry
            .file_type()
            .map_err(|e| format!("{}: {e}", entry.path().display()))?;
        if kind.is_dir() {
            copy_tree(&entry.path(), &dest)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &dest)
                .map_err(|e| format!("copy {}: {e}", entry.path().display()))?;
        }
    }
    Ok(())
}

/// Lay [`INCLUDED_MODS`] out under `<out>/mods-included/<id>/` (a clean copy: an older folder of
/// the same name is replaced).
fn pack_mods(root: &Path, out: &Path) -> Result<(), String> {
    for id in INCLUDED_MODS {
        let from = root.join("assets").join("mods").join(id);
        if !from.join("sfmod.json").is_file() {
            return Err(format!("{}: no sfmod.json", from.display()));
        }
        let to = out.join(INCLUDED_DIR).join(id);
        let _ = std::fs::remove_dir_all(&to);
        copy_tree(&from, &to)?;
    }
    println!(
        "[package] included mods {} -> {}",
        INCLUDED_MODS.join(", "),
        out.join(INCLUDED_DIR).display()
    );
    Ok(())
}

/// The Real-ESRGAN release the texture upscale runs: the standalone `realesrgan-ncnn-vulkan`
/// archive of release v0.2.5.0, pinned by its exact length and SHA-256. The setup copies the
/// unpacked folder into `<gamedata>/tools/realesrgan`, where `assets.convert` finds it; without it
/// the upscale falls back to the CPU Lanczos filter.
struct Esrgan<'a> {
    /// The release asset's file name.
    asset: &'a str,
    /// The asset's exact byte length.
    bytes: u64,
    /// Its SHA-256, checked before anything is unpacked.
    sha256: &'a str,
    /// The executable inside the archive and its name in the package.
    exe: (&'a str, &'a str),
    /// Further files kept beside the executable (same name in and out): the Windows build links
    /// Microsoft's Visual C++ OpenMP runtime.
    siblings: &'a [&'a str],
    /// The models kept under `models/`, as `<name>.param` + `<name>.bin`.
    models: &'a [&'a str],
}

/// The two models the converter asks for by name (`gpu_upscale::model_of`).
const ESRGAN_MODELS: [&str; 2] = ["realesrgan-x4plus", "realesrgan-x4plus-anime"];

const ESRGAN_WINDOWS: Esrgan<'static> = Esrgan {
    asset: "realesrgan-ncnn-vulkan-20220424-windows.zip",
    bytes: 45_474_481,
    sha256: "abc02804e17982a3be33675e4d471e91ea374e65b70167abc09e31acb412802d",
    exe: ("realesrgan-ncnn-vulkan.exe", "realesrgan-ncnn-vulkan.exe"),
    siblings: &["vcomp140.dll"],
    models: &ESRGAN_MODELS,
};

const ESRGAN_LINUX: Esrgan<'static> = Esrgan {
    asset: "realesrgan-ncnn-vulkan-20220424-ubuntu.zip",
    bytes: 46_931_474,
    sha256: "e5aa6eb131234b87c0c51f82b89390f5e3e642b7b70f2b9bbe95b6a285a40c96",
    exe: ("realesrgan-ncnn-vulkan", "realesrgan-ncnn-vulkan"),
    siblings: &[],
    models: &ESRGAN_MODELS,
};

const ESRGAN_MACOS: Esrgan<'static> = Esrgan {
    asset: "realesrgan-ncnn-vulkan-20220424-macos.zip",
    bytes: 51_817_124,
    sha256: "e0ad05580abfeb25f8d8fb55aaf7bedf552c375b5b4d9bd3c8d59764d2cc333a",
    exe: ("realesrgan-ncnn-vulkan", "realesrgan-ncnn-vulkan"),
    siblings: &[],
    models: &ESRGAN_MODELS,
};

/// The asset of the platform the package is laid out for; none on a platform the release has no
/// archive for (the setup then upscales with Lanczos).
fn esrgan_for_platform() -> Option<&'static Esrgan<'static>> {
    match std::env::consts::OS {
        "windows" => Some(&ESRGAN_WINDOWS),
        "linux" => Some(&ESRGAN_LINUX),
        "macos" => Some(&ESRGAN_MACOS),
        _ => None,
    }
}

/// The pinned release's download URL.
fn esrgan_url(asset: &str) -> String {
    format!("https://github.com/xinntao/Real-ESRGAN/releases/download/v0.2.5.0/{asset}")
}

/// The SHA-256 of a file, lower-case hex.
fn sha256_file(path: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(buf.get(..n).unwrap_or_default());
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// The pinned archive on disk: the given file or folder, the `REALESRGAN_ASSET` override, or the
/// cached download under `<target>/realesrgan/<asset>` (fetched with curl on the first call).
/// Every archive is checked against the pinned length and SHA-256 before it is used.
fn esrgan_archive(
    target: &Path,
    esrgan: &Esrgan<'_>,
    given: Option<&Path>,
) -> Result<PathBuf, String> {
    let from_env = std::env::var_os("REALESRGAN_ASSET")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let path = match given.map(Path::to_path_buf).or(from_env) {
        Some(found) if found.is_file() || found.is_dir() => found,
        Some(found) => return Err(format!("{}: not a file or folder", found.display())),
        None => {
            let cache = target.join("realesrgan");
            std::fs::create_dir_all(&cache).map_err(|e| format!("{}: {e}", cache.display()))?;
            let zip = cache.join(esrgan.asset);
            if zip.is_file() && sha256_file(&zip).is_ok_and(|h| h == esrgan.sha256) {
                return Ok(zip);
            }
            let url = esrgan_url(esrgan.asset);
            run(
                Command::new("curl")
                    .args(["-fsSL", "--retry", "3", "-o"])
                    .arg(&zip)
                    .arg(&url),
                "download Real-ESRGAN (curl)",
            )?;
            zip
        }
    };
    if path.is_dir() {
        return Ok(path);
    }
    let bytes = std::fs::metadata(&path)
        .map_err(|e| format!("{}: {e}", path.display()))?
        .len();
    if bytes != esrgan.bytes {
        return Err(format!(
            "{}: {bytes} bytes, the pinned archive is {}",
            path.display(),
            esrgan.bytes
        ));
    }
    let got = sha256_file(&path)?;
    if got != esrgan.sha256 {
        return Err(format!(
            "{}: SHA-256 {got}, the pinned archive is {}",
            path.display(),
            esrgan.sha256
        ));
    }
    Ok(path)
}

/// Lay the tool out under `<out>/tools/realesrgan`: the executable, its sibling runtimes, the two
/// models, the BSD-3-Clause licence and the provenance note. `given` may be the pinned archive or
/// a folder holding the same layout (a maintainer's copy).
fn pack_esrgan(root: &Path, target: &Path, out: &Path, given: Option<&Path>) -> Result<(), String> {
    let Some(esrgan) = esrgan_for_platform() else {
        println!(
            "[package] no Real-ESRGAN build is released for {}; the setup falls back to Lanczos",
            std::env::consts::OS
        );
        return Ok(());
    };
    let source = esrgan_archive(target, esrgan, given)?;
    let tool = out.join("tools").join("realesrgan");
    let models = tool.join("models");
    std::fs::create_dir_all(&models).map_err(|e| format!("{}: {e}", models.display()))?;
    let mut wanted: Vec<(String, PathBuf)> =
        vec![(esrgan.exe.0.to_string(), tool.join(esrgan.exe.1))];
    for name in esrgan.siblings {
        wanted.push((name.to_string(), tool.join(name)));
    }
    for model in esrgan.models {
        for ext in ["param", "bin"] {
            wanted.push((
                format!("models/{model}.{ext}"),
                models.join(format!("{model}.{ext}")),
            ));
        }
    }
    if source.is_dir() {
        for (member, dest) in &wanted {
            let src = source.join(member);
            std::fs::copy(&src, dest).map_err(|e| format!("copy {}: {e}", src.display()))?;
        }
    } else {
        let mut zip =
            sf_pack::zip::Zip::open(&source).map_err(|e| format!("{}: {e}", source.display()))?;
        for (member, dest) in &wanted {
            let entry = zip
                .members
                .iter()
                .find(|m| m.name == *member)
                .cloned()
                .ok_or_else(|| format!("{}: no {member}", source.display()))?;
            let bytes = zip
                .read(&entry)
                .map_err(|e| format!("{}: {e}", source.display()))?;
            std::fs::write(dest, bytes).map_err(|e| format!("write {}: {e}", dest.display()))?;
        }
    }
    // An archive does not carry the executable bit: a Unix build must be runnable.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let exe = tool.join(esrgan.exe.1);
        let mut perm = std::fs::metadata(&exe)
            .map_err(|e| format!("{}: {e}", exe.display()))?
            .permissions();
        perm.set_mode(0o755);
        std::fs::set_permissions(&exe, perm).map_err(|e| format!("{}: {e}", exe.display()))?;
    }
    for (from, to) in [
        ("packaging/realesrgan/LICENSE.txt", "LICENSE.txt"),
        ("packaging/realesrgan/README.txt", "README.txt"),
    ] {
        let src = root.join(from);
        std::fs::copy(&src, tool.join(to)).map_err(|e| format!("copy {}: {e}", src.display()))?;
    }
    println!(
        "[package] Real-ESRGAN {} ({}) -> {}",
        esrgan.asset,
        esrgan.sha256,
        tool.display()
    );
    Ok(())
}

pub struct Options<'a> {
    pub out: &'a Path,
    /// Skip the cargo build (the release binaries are already there).
    pub no_build: bool,
    /// An ICT-FaceKit checkout's `FaceXModel` folder (default: `ICT_FACEKIT`, the development
    /// folder beside the repository, else a clone of the pinned commit under `target/`).
    pub ict: Option<PathBuf>,
    /// The pinned Real-ESRGAN archive (or its unpacked folder) to use instead of the download
    /// (default: `REALESRGAN_ASSET`, else the pinned release, cached under `target/`).
    pub esrgan: Option<PathBuf>,
    /// Only lay the texture upscaler out (the release workflow's step: no build, no programs).
    pub esrgan_only: bool,
    /// Only lay the included mods out (the release workflow's step: no build, no programs).
    pub mods_only: bool,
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

/// The `FaceXModel` folder to pack: the option, `ICT_FACEKIT`, `../external/ICT-FaceKit`, else a
/// clone at the pinned commit.
fn ict_dir(root: &Path, target: &Path, given: Option<&Path>) -> Result<PathBuf, String> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    candidates.extend(given.map(Path::to_path_buf));
    candidates.extend(
        std::env::var_os("ICT_FACEKIT")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from),
    );
    if let Some(parent) = root.parent() {
        candidates.push(parent.join("external/ICT-FaceKit/FaceXModel"));
        // A worktree lives at <repo>/.claude/worktrees/<lane>.
        if let Some(repo) = root.ancestors().nth(3) {
            if let Some(p) = repo.parent() {
                candidates.push(p.join("external/ICT-FaceKit/FaceXModel"));
            }
        }
    }
    if let Some(found) = candidates
        .into_iter()
        .find(|p| p.join("generic_neutral_mesh.obj").is_file())
    {
        return Ok(found);
    }
    let clone = target.join("package-ict-facekit");
    if !clone.join("FaceXModel").is_dir() {
        run(
            Command::new("git").args([
                "clone",
                "https://github.com/ICT-VGL/ICT-FaceKit.git",
                &clone.to_string_lossy(),
            ]),
            "git clone ICT-FaceKit",
        )?;
        run(
            Command::new("git").args(["-C", &clone.to_string_lossy(), "checkout", ICT_COMMIT]),
            "git checkout the pinned ICT-FaceKit commit",
        )?;
    }
    Ok(clone.join("FaceXModel"))
}

/// Build (unless told not to), pack the face template, the texture upscaler and the docs into
/// `options.out`.
pub fn run_package(root: &Path, options: &Options) -> Result<(), String> {
    let target = target_dir(root);
    let release = target.join("release");
    if options.esrgan_only {
        std::fs::create_dir_all(options.out)
            .map_err(|e| format!("{}: {e}", options.out.display()))?;
        pack_esrgan(root, &target, options.out, options.esrgan.as_deref())?;
        println!(
            "[package] OK (the texture upscaler only) {}",
            options.out.display()
        );
        return Ok(());
    }
    if options.mods_only {
        std::fs::create_dir_all(options.out)
            .map_err(|e| format!("{}: {e}", options.out.display()))?;
        pack_mods(root, options.out)?;
        println!(
            "[package] OK (the included mods only) {}",
            options.out.display()
        );
        return Ok(());
    }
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
                    "-p",
                    "sfkit",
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
    let ict = ict_dir(root, &target, options.ict.as_deref())?;
    let sfkit = release.join("sfkit.exe");
    let pack = options.out.join("ict-facekit.ofpak");
    let params = serde_json::json!({
        "ict": ict.to_string_lossy(),
        "out": pack.to_string_lossy(),
    });
    run(
        Command::new(&sfkit).args([
            "command",
            "call",
            "face.template_pack",
            "--params",
            &params.to_string(),
        ]),
        "sfkit face.template_pack",
    )?;
    for (from, to) in DOCS {
        let src = root.join(from);
        std::fs::copy(&src, options.out.join(to))
            .map_err(|e| format!("copy {}: {e}", src.display()))?;
    }
    pack_mods(root, options.out)?;
    pack_esrgan(root, &target, options.out, options.esrgan.as_deref())?;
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

    fn repo() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
    }

    /// The Windows layout carries both mods as `mods-included/<id>/` with every file of the
    /// source folder, and nothing else (the sample mod stays out).
    #[test]
    fn the_package_lays_the_included_mods_out_beside_the_programs() {
        let out = std::env::temp_dir().join(format!("of-incl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&out);
        pack_mods(&repo(), &out).unwrap();
        let mut names: Vec<String> = std::fs::read_dir(out.join(INCLUDED_DIR))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            ["restored-content"],
            "one mod, by name; no sample mod"
        );
        assert!(
            out.join(INCLUDED_DIR)
                .join("restored-content/data/wares/2003.json")
                .is_file(),
            "the scrolls option's overlay folder travels with the mod"
        );
        for id in INCLUDED_MODS {
            let source = repo().join("assets/mods").join(id);
            let count = |dir: &Path| {
                fn walk(dir: &Path) -> usize {
                    std::fs::read_dir(dir)
                        .unwrap()
                        .map(|e| {
                            let e = e.unwrap();
                            if e.file_type().unwrap().is_dir() {
                                walk(&e.path())
                            } else {
                                1
                            }
                        })
                        .sum()
                }
                walk(dir)
            };
            let copied = out.join(INCLUDED_DIR).join(id);
            assert!(copied.join("sfmod.json").is_file(), "{id}");
            assert_eq!(
                count(&copied),
                count(&source),
                "{id}: every file comes along"
            );
        }
        let _ = std::fs::remove_dir_all(&out);
    }

    /// The three packages name the same two mods and never the sample, and the Windows job lays
    /// them out through this command: a package that forgets them is a test failure, not a
    /// release surprise.
    #[test]
    fn every_package_shape_carries_the_included_mods() {
        let read = |p: &str| std::fs::read_to_string(repo().join(p)).unwrap();
        for (file, needs) in [
            (
                "packaging/flatpak/com.openforce.OpenForce.yaml",
                "/app/share/openforce/mods-included",
            ),
            (
                "packaging/macos/make-app.sh",
                "Contents/Resources/mods-included",
            ),
            (".github/workflows/release.yml", "--mods-only"),
        ] {
            let text = read(file);
            assert!(text.contains(needs), "{file} has no {needs}");
            if !file.ends_with("release.yml") {
                for id in INCLUDED_MODS {
                    assert!(
                        text.contains(&format!("assets/mods/{id}")),
                        "{file} does not carry {id}"
                    );
                }
            }
            assert!(
                !text.contains("sample-nightfall"),
                "{file} ships the sample"
            );
            // By name, never a wildcard over the mods folder; and wares is an option of the one
            // mod, not a second folder.
            assert!(
                !text.contains("assets/mods/*") && !text.contains("assets/mods/."),
                "{file} copies a wildcard"
            );
            assert!(
                !text.contains("restored-wares"),
                "{file} names a second mod"
            );
        }
        // The release's asset list stays the five files (SHA256SUMS included).
        assert!(!read(".github/workflows/release.yml").contains("mods-included.zip"));
    }

    /// A byte that is not the pinned archive is refused before anything is unpacked: its length
    /// first, then its SHA-256.
    #[test]
    fn a_changed_archive_is_refused_by_its_length_and_its_hash() {
        let dir = std::env::temp_dir().join(format!("openforce-esrgan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let short = dir.join("short.zip");
        std::fs::write(&short, b"not the pinned bytes").unwrap();
        let err = esrgan_archive(&dir, &ESRGAN_WINDOWS, Some(&short)).unwrap_err();
        assert!(err.contains("bytes, the pinned archive is"), "{err}");
        // The pinned length, other bytes: the hash refuses it.
        let forged = dir.join("forged.zip");
        std::fs::write(&forged, vec![0u8; ESRGAN_WINDOWS.bytes as usize]).unwrap();
        let err = esrgan_archive(&dir, &ESRGAN_WINDOWS, Some(&forged)).unwrap_err();
        assert!(err.contains("SHA-256"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The cached pinned download is verified and laid out under `tools/realesrgan` with the two
    /// models and the licence. Skips when the download is not in the cache (this test does not
    /// fetch it: a package run and the release do).
    #[test]
    fn the_cached_pinned_release_lays_the_tool_out() {
        let target = std::env::var_os("CARGO_TARGET_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../target"));
        let Some(esrgan) = esrgan_for_platform() else {
            return;
        };
        let cached = target.join("realesrgan").join(esrgan.asset);
        if !cached.is_file() {
            eprintln!("skipped: {} is not cached", cached.display());
            return;
        }
        let out = target.join("package-esrgan-test");
        let _ = std::fs::remove_dir_all(&out);
        std::fs::create_dir_all(&out).unwrap();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        pack_esrgan(&root, &target, &out, None).unwrap();
        let tool = out.join("tools/realesrgan");
        let exe = tool.join(esrgan.exe.1);
        assert!(
            std::fs::metadata(&exe).unwrap().len() > 1_000_000,
            "the executable is there"
        );
        for model in esrgan.models {
            for ext in ["param", "bin"] {
                let file = tool.join(format!("models/{model}.{ext}"));
                assert!(file.is_file(), "{} is missing", file.display());
            }
        }
        assert!(tool.join("LICENSE.txt").is_file());
        assert!(tool.join("README.txt").is_file());
        let _ = std::fs::remove_dir_all(&out);
    }
}
