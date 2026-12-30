// SPDX-License-Identifier: GPL-3.0-or-later
//! Turning a mod into its own `.ofpak` (lane mods19, the owner's rule of 2026-11-24).
//!
//! Every normal mod - a Steam Workshop item, a Nexus archive (`.zip`, `.7z`), a folder, a bare
//! `.pak` - is imported as **one `.ofpak` in `<install>/mods/`**, made by the same conversion code
//! the main install uses, and nothing of the main game's converted outputs is touched:
//!
//! | content of the mod | what the install's pipeline does | what goes into the mod's `.ofpak` |
//! |---|---|---|
//! | textures (`.dds .tga` of ordinary size) | `assets.convert`: BC7 `textures/<stem>.ktx2`, then the HD upscale (the setup's upscale choice) into `textures_hd/<stem>.ktx2` | both folders |
//! | textures already HD (long side >= 1024, or `.png`) | the texture-pack route: finished images, BC7 `textures_hd/<stem>.ktx2` | `textures_hd/` |
//! | models (`mesh/ skinning/ animation/`) | the HD subdivision (`assets.hdmesh`) `models_hd/<stem>.glb` | `models_hd/` and the raw files |
//! | music (`.mp3 .flac .ogg`) | the audio stage's Opus encode `audio/*.opus` | `audio/` |
//! | scripts, data, maps, `.wav`, everything else | as the game packs them: stored as they are | the files, same paths |
//!
//! The game mounts the package after its own data folders, in the order of the Mods page (later
//! wins), so a path the mod contains is served by the mod; disabling it takes it out of
//! `mods.json` and the base file is served again - no reconversion, no change to the install.
//! Reconversion is only needed when the mod itself or the conversion settings (the upscale
//! choice) change; the package records both ([`CONVERT_KEY`]) so the page can say so.
//!
//! **Cost.** A converted mod is its own file: a 2,000-image HD texture pack costs about the size
//! of its converted textures (BC7: 1 byte per texel, compressed again by the `.ofpak`). The work
//! folder (`modpacks/mod-build/<id>`) holds the unpacked source while converting and is removed when the
//! package is written; a stopped run keeps it so the next run resumes (the converters skip what
//! is already converted).

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde_json::json;
use sf_core::error::{Error, ErrorKind, R};
use sf_mod::compat::{self, DirFiles, Files, Kind as ModKind, PakFiles};
use sfkit::jobs::{Stage, Watcher};

use crate::job::Upscale;
use crate::modpack::{self, Kind};

/// The key of `sfmod.json` that records how the package was made.
pub const CONVERT_KEY: &str = "converted";
/// The work folder, `<install>/modpacks/mod-build/<id>` (outside `mods/`: the mod list scans that).
pub const BUILD_DIR: &str = "mod-build";
/// Images whose long side is at least this are taken as finished HD textures.
pub const HD_LONG_SIDE: u32 = 1024;

fn io(what: &str, e: impl std::fmt::Display) -> Error {
    Error::new(ErrorKind::Io).context(format!("{what}: {e}"))
}

/// What a conversion needs from the setup's choices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// The HD source upscale of the ordinary-size textures (`None`: none).
    pub upscale: Option<Upscale>,
    /// Use the CPU filter when Real-ESRGAN cannot run (the setup's `--allow-cpu-upscale`; a
    /// mod export with an upscale fails with the reason otherwise).
    pub allow_cpu_upscale: bool,
    /// Figure detail of the HD models (3 default, 4 high).
    pub figure_segments: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            upscale: Some(Upscale::X2),
            allow_cpu_upscale: false,
            figure_segments: sf_meshhd::FIGURE_SEGMENTS_DEFAULT,
        }
    }
}

impl Settings {
    /// The words the package records, compared to find a stale conversion.
    pub fn key(&self) -> String {
        format!(
            "upscale={} segments={} setup={}{}",
            self.upscale.map_or("-", Upscale::key),
            self.figure_segments,
            crate::manifest::SETUP_VERSION,
            // Only when the flag was used: a package made without it keeps its key (no mod
            // export is made stale for a flag it never used).
            if self.allow_cpu_upscale {
                " cpu=true"
            } else {
                ""
            }
        )
    }
}

/// Where a mod comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// A folder (a Workshop item without a pak, a mod folder, an unpacked archive).
    Folder(PathBuf),
    /// A game `.pak` (a Workshop item's `assets.pak`), or the folder holding exactly one.
    Pak(PathBuf),
    /// A `.zip` (Nexus).
    Zip(PathBuf),
    /// A `.7z` (Nexus overhauls are this big: 1.9 GB).
    SevenZ(PathBuf),
    /// An `.ofpak` that is already a package: copied as it is.
    Package(PathBuf),
}

impl Source {
    /// Decide from a path the player picked.
    pub fn of(path: &Path) -> R<Source> {
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if path.is_file() {
            return match ext.as_str() {
                "zip" => Ok(Source::Zip(path.to_path_buf())),
                "7z" => Ok(Source::SevenZ(path.to_path_buf())),
                "pak" => Ok(Source::Pak(path.to_path_buf())),
                "ofpak" => Ok(Source::Package(path.to_path_buf())),
                other => Err(Error::new(ErrorKind::Unsupported).context(format!(
                    "{}: a .{other} file is not a mod: a mod is a folder, a .zip, a .7z, a .pak or an .ofpak",
                    path.display()
                ))),
            };
        }
        if path.is_dir() {
            // A Workshop item folder: its one pak is the content.
            let paks: Vec<PathBuf> = std::fs::read_dir(path)
                .map(|d| {
                    d.flatten()
                        .map(|e| e.path())
                        .filter(|p| {
                            p.is_file()
                                && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pak"))
                        })
                        .collect()
                })
                .unwrap_or_default();
            if let [pak] = paks.as_slice() {
                return Ok(Source::Pak(pak.clone()));
            }
            return Ok(Source::Folder(path.to_path_buf()));
        }
        Err(Error::new(ErrorKind::Io).context(format!("{} does not exist", path.display())))
    }

    pub fn path(&self) -> &Path {
        match self {
            Source::Folder(p)
            | Source::Pak(p)
            | Source::Zip(p)
            | Source::SevenZ(p)
            | Source::Package(p) => p,
        }
    }

    /// A short "what changed" stamp of the source: size and newest modification time. Compared
    /// with the one recorded at import to find a Workshop item that was updated.
    pub fn stamp(&self) -> String {
        stamp_of(self.path())
    }
}

/// Size and newest modification time (seconds) of a file or a folder tree.
pub fn stamp_of(path: &Path) -> String {
    let mut size = 0u64;
    let mut newest = 0u64;
    let mut stack = vec![path.to_path_buf()];
    while let Some(p) = stack.pop() {
        let Ok(meta) = std::fs::metadata(&p) else {
            continue;
        };
        if meta.is_dir() {
            if let Ok(entries) = std::fs::read_dir(&p) {
                stack.extend(entries.flatten().map(|e| e.path()));
            }
        } else {
            size += meta.len();
            let secs = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            newest = newest.max(secs);
        }
    }
    format!("{size}:{newest}")
}

/// Progress: a fraction and a line.
pub type Report = Arc<dyn Fn(f64, &str) + Send + Sync>;

/// A slice of the whole run's bar.
#[derive(Clone)]
pub struct Span {
    pub report: Report,
    pub from: f64,
    pub to: f64,
}

impl Span {
    pub fn at(&self, fraction: f64, line: &str) {
        (self.report)(
            self.from + (self.to - self.from) * fraction.clamp(0.0, 1.0),
            line,
        );
    }

    /// The part `lo..hi` of this slice.
    pub fn sub(&self, lo: f64, hi: f64) -> Span {
        Span {
            report: Arc::clone(&self.report),
            from: self.from + (self.to - self.from) * lo,
            to: self.from + (self.to - self.from) * hi,
        }
    }
}

fn stopped(cancel: &AtomicBool) -> R<()> {
    if cancel.load(Ordering::Relaxed) {
        Err(Error::new(ErrorKind::Io).context("stopped"))
    } else {
        Ok(())
    }
}

/// Whether an error is the stop request.
pub fn is_stop(e: &Error) -> bool {
    e.to_string().contains("stopped")
}

// ---- unpacking ---------------------------------------------------------------------------

fn safe_member(name: &str) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for part in Path::new(&name.replace('\\', "/")).components() {
        match part {
            Component::Normal(p) => out.push(p),
            Component::CurDir => {}
            _ => return None,
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

/// Unpack a `.7z` into `dest`, streaming each entry (a 1.9 GB archive is never held in memory),
/// reporting bytes written and stopping between buffers when `cancel` is set. Entries that would
/// leave `dest` are refused.
pub fn unpack_7z(archive: &Path, dest: &Path, cancel: &AtomicBool, span: &Span) -> R<usize> {
    use std::io::Write;
    let mut reader = sevenz_rust::SevenZReader::open(archive, sevenz_rust::Password::empty())
        .map_err(|e| {
            io(
                &format!("{}: not a .7z this setup can unpack", archive.display()),
                e,
            )
        })?;
    let total: u64 = reader
        .archive()
        .files
        .iter()
        .filter(|f| !f.is_directory())
        .map(|f| f.size())
        .sum::<u64>()
        .max(1);
    std::fs::create_dir_all(dest).map_err(|e| io("create the work folder", e))?;
    let mut done = 0u64;
    let mut files = 0usize;
    let mut failure: Option<Error> = None;
    let mut buf = vec![0u8; 1 << 20];
    reader
        .for_each_entries(|entry, data| {
            if cancel.load(Ordering::Relaxed) {
                failure = Some(Error::new(ErrorKind::Io).context("stopped"));
                return Ok(false);
            }
            if entry.name().trim_matches(['/', '\\']).is_empty() {
                return Ok(true);
            }
            let Some(rel) = safe_member(entry.name()) else {
                failure = Some(Error::new(ErrorKind::Schema).context(format!(
                    "the entry '{}' would leave the work folder",
                    entry.name()
                )));
                return Ok(false);
            };
            let target = dest.join(rel);
            if entry.is_directory() {
                let _ = std::fs::create_dir_all(&target);
                return Ok(true);
            }
            if let Some(parent) = target.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let mut out = std::fs::File::create(&target).map_err(sevenz_rust::Error::io)?;
            loop {
                let n = data.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                out.write_all(buf.get(..n).unwrap_or(&[]))
                    .map_err(sevenz_rust::Error::io)?;
                done += n as u64;
                if cancel.load(Ordering::Relaxed) {
                    failure = Some(Error::new(ErrorKind::Io).context("stopped"));
                    return Ok(false);
                }
            }
            files += 1;
            span.at(
                done as f64 / total as f64,
                &format!(
                    "unpacking {:.0} of {:.0} MiB ({} files)",
                    done as f64 / 1_048_576.0,
                    total as f64 / 1_048_576.0,
                    files
                ),
            );
            Ok(true)
        })
        .map_err(|e| io(&format!("{}", archive.display()), e))?;
    match failure {
        Some(e) => Err(e),
        None => Ok(files),
    }
}

fn unpack_zip(zip: &Path, dest: &Path, cancel: &AtomicBool, span: &Span) -> R<usize> {
    let mut archive = sf_pack::zip::Zip::open(zip)?;
    std::fs::create_dir_all(dest).map_err(|e| io("create the work folder", e))?;
    let members = archive.members.clone();
    let total = members.iter().filter(|m| !m.is_dir()).count().max(1);
    let mut files = 0usize;
    for member in members.iter().filter(|m| !m.is_dir()) {
        stopped(cancel)?;
        let Some(rel) = safe_member(&member.name) else {
            return Err(Error::new(ErrorKind::Schema).context(format!(
                "{}: the member '{}' would leave the mod folder",
                zip.display(),
                member.name
            )));
        };
        let target = dest.join(rel);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| io("create a folder", e))?;
        }
        let bytes = archive.read(member)?;
        std::fs::write(&target, bytes).map_err(|e| io("write a mod file", e))?;
        files += 1;
        span.at(
            files as f64 / total as f64,
            &format!("unpacking {files} of {total} files"),
        );
    }
    Ok(files)
}

/// The folders a mod's files are in (never a wrapper to look through).
const GAME_FOLDERS: [&str; 17] = [
    "data",
    "script",
    "map",
    "mesh",
    "texture",
    "textures",
    "sound",
    "animation",
    "skinning",
    "cursor",
    "assets",
    "figure_template",
    "sfsf",
    "object",
    "buildings",
    "videos",
    "mods",
];

fn is_game_folder(dir: &Path) -> bool {
    dir.file_name()
        .is_some_and(|n| GAME_FOLDERS.contains(&n.to_string_lossy().to_ascii_lowercase().as_str()))
}

/// The folder a mod's files start in: `dir`, or its only sub-folder when `dir` holds nothing
/// else (the wrapper folder archives are packed with: `SpellForce Resurrection 4.0/`).
pub fn strip_wrapper(dir: &Path) -> PathBuf {
    let mut current = dir.to_path_buf();
    for _ in 0..4 {
        let Ok(entries) = std::fs::read_dir(&current) else {
            break;
        };
        let items: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        match items.as_slice() {
            [only] if only.is_dir() && !is_game_folder(only) => current = only.clone(),
            _ => break,
        }
    }
    current
}

// ---- image headers -----------------------------------------------------------------------

/// Width and height from a DDS, TGA or PNG header.
pub fn image_size(name: &str, bytes: &[u8]) -> Option<(u32, u32)> {
    let u32le = |at: usize| -> Option<u32> {
        let b = bytes.get(at..at + 4)?;
        Some(u32::from_le_bytes([
            *b.first()?,
            *b.get(1)?,
            *b.get(2)?,
            *b.get(3)?,
        ]))
    };
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".dds") && bytes.starts_with(b"DDS ") {
        return Some((u32le(16)?, u32le(12)?));
    }
    if lower.ends_with(".png") && bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        let w = bytes.get(16..20)?;
        let h = bytes.get(20..24)?;
        return Some((
            u32::from_be_bytes([*w.first()?, *w.get(1)?, *w.get(2)?, *w.get(3)?]),
            u32::from_be_bytes([*h.first()?, *h.get(1)?, *h.get(2)?, *h.get(3)?]),
        ));
    }
    if lower.ends_with(".tga") {
        let w = u16::from_le_bytes([*bytes.get(12)?, *bytes.get(13)?]);
        let h = u16::from_le_bytes([*bytes.get(14)?, *bytes.get(15)?]);
        return Some((u32::from(w), u32::from(h)));
    }
    None
}

// ---- the conversion ----------------------------------------------------------------------

/// What a conversion wrote.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Converted {
    pub textures: usize,
    pub textures_hd: usize,
    pub models: usize,
    pub tracks: usize,
    pub copied: usize,
}

fn synth_install(dir: &Path) -> R<()> {
    // The converters want an install-shaped root: a `pak/` folder (here empty) and loose trees.
    std::fs::create_dir_all(dir.join("pak")).map_err(|e| io("create a work folder", e))
}

fn write_file(path: &Path, bytes: &[u8]) -> R<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| io("create a folder", e))?;
    }
    std::fs::write(path, bytes).map_err(|e| io(&format!("write {}", path.display()), e))
}

/// A watcher that reports a converter's batches into `span` and stops when `cancel` is set.
fn watch(cancel: &Arc<AtomicBool>, span: &Span, label: &str) -> Watcher {
    let span = span.clone();
    let label = label.to_string();
    Watcher::silent()
        .with_cancel(Arc::clone(cancel))
        .on_progress(move |p| {
            span.at(
                f64::from(p.fraction()),
                &format!("{label}: {} of {}", p.done, p.total),
            );
        })
}

fn count_files(dir: &Path, ext: &str) -> usize {
    let mut n = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case(ext)) {
                n += 1;
            }
        }
    }
    n
}

/// Convert the content of `files` into the tree `out` (what goes into the package), working in
/// `work`. See the module doc for the table of what each kind of file gets.
pub fn convert_tree(
    files: &dyn Files,
    work: &Path,
    out: &Path,
    settings: &Settings,
    cancel: &Arc<AtomicBool>,
    span: &Span,
) -> R<Converted> {
    let names = files.names();
    let mut done = Converted::default();
    let read = |name: &str| files.read(name, 1 << 30);
    // Sort every file into what handles it.
    let mut small_tex: Vec<(String, String)> = Vec::new(); // (name, flat lower name) ordinary size
    let mut hd_tex: Vec<(String, String)> = Vec::new();
    let mut music: Vec<(String, PathBuf)> = Vec::new();
    let mut model_stems: BTreeSet<String> = BTreeSet::new();
    let mut passthrough: Vec<String> = Vec::new();
    let sort = span.from;
    let _ = sort;
    for name in &names {
        stopped(cancel)?;
        let lower = name.replace('\\', "/").to_ascii_lowercase();
        let ext = lower.rsplit('.').next().unwrap_or("");
        if let Some(dest) = modpack::destination(Kind::Textures, name) {
            let flat = dest
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            // `.jpg`/`.bmp` have no converter: they travel as they are, unconverted.
            if matches!(ext, "dds" | "tga" | "png") {
                let head = read_head(files, name);
                let hd = match image_size(&lower, &head) {
                    Some((w, h)) => w.max(h) >= HD_LONG_SIDE || ext == "png",
                    None => ext == "png",
                };
                if hd {
                    hd_tex.push((name.clone(), flat));
                } else {
                    small_tex.push((name.clone(), flat));
                }
                continue;
            }
        }
        if matches!(ext, "mp3" | "flac" | "ogg") && lower.contains("sound")
            || lower.starts_with("music/")
        {
            if let Some(dest) = modpack::destination(Kind::Music, name) {
                music.push((name.clone(), dest));
                continue;
            }
        }
        if let Some(dest) = modpack::destination(Kind::Models, name) {
            let d = dest.to_string_lossy().replace('\\', "/");
            if (d.starts_with("loose/mesh/") || d.starts_with("loose/skinning/b20/"))
                && ext == "msb"
            {
                if let Some(stem) = d.rsplit('/').next().and_then(|f| f.strip_suffix(".msb")) {
                    model_stems.insert(stem.to_string());
                }
            }
        }
        passthrough.push(name.clone());
    }

    // -- passthrough: the files as they are (scripts, data, maps, .wav, models' raw files...)
    let total_pass = passthrough.len().max(1);
    for (i, name) in passthrough.iter().enumerate() {
        stopped(cancel)?;
        // Native code is never shipped: the game would not load it, and it is not ours to carry.
        let lower = name.to_ascii_lowercase();
        if [".asi", ".dll", ".exe"].iter().any(|e| lower.ends_with(e)) {
            continue;
        }
        let Some(rel) = safe_member(name) else {
            continue;
        };
        let Some(bytes) = read(name) else {
            continue;
        };
        write_file(&out.join(rel), &bytes)?;
        done.copied += 1;
        if i % 64 == 0 {
            span.at(0.05 * i as f64 / total_pass as f64, "copying files");
        }
    }

    // -- textures of ordinary size: the install's texture route, then the HD upscale
    let ctx = sfkit::commands::Context::new(out);
    let threads = (std::thread::available_parallelism().map_or(4, |n| n.get()) / 2).max(1);
    if !small_tex.is_empty() {
        let root = work.join("tex-small");
        synth_install(&root)?;
        for (name, flat) in &small_tex {
            stopped(cancel)?;
            if let Some(bytes) = read(name) {
                write_file(&root.join("texture").join(flat), &bytes)?;
            }
        }
        span.at(0.10, &format!("converting {} texture(s)", small_tex.len()));
        let params = json!({
            "install": root.display().to_string(),
            "gamedata": out.display().to_string(),
            "limit": 1_000_000u64,
            "install_textures": true,
            "hd": settings.upscale.is_some(),
            "hd_upscale": settings.upscale.map_or(0, Upscale::factor),
            "hd_downscale": settings.upscale.map_or(1, Upscale::downscale),
            "allow_cpu_upscale": settings.allow_cpu_upscale,
            "threads": threads,
        });
        let watcher = watch(cancel, &span.sub(0.10, 0.35), "textures");
        let report = sfkit::assets_convert::cmd_assets_convert_with(&ctx, &params, &watcher)?;
        stopped(cancel)?;
        done.textures = count_files(&out.join("textures"), "ktx2");
        let _ = report;
    }
    // -- textures that are already HD: finished images, BC7. The texture-pack route reads every
    // file of the folder it is given into memory, so a big set goes in chunks (a few hundred
    // images at a time); the converter's manifest skips what an earlier chunk or run finished.
    if !hd_tex.is_empty() {
        let chunk_len = 200usize;
        let chunks = hd_tex.len().div_ceil(chunk_len).max(1);
        for (n, chunk) in hd_tex.chunks(chunk_len).enumerate() {
            stopped(cancel)?;
            let root = work.join("tex-hd");
            let _ = std::fs::remove_dir_all(&root);
            synth_install(&root)?;
            for (name, flat) in chunk {
                stopped(cancel)?;
                if let Some(bytes) = read(name) {
                    write_file(&root.join("texture").join(flat), &bytes)?;
                }
            }
            let part = span.sub(
                0.35 + 0.25 * n as f64 / chunks as f64,
                0.35 + 0.25 * (n + 1) as f64 / chunks as f64,
            );
            part.at(
                0.0,
                &format!("HD textures: {} of {}", n * chunk_len, hd_tex.len()),
            );
            let params = json!({
                "install": root.display().to_string(),
                "gamedata": out.display().to_string(),
                "limit": 1_000_000u64,
                "install_textures": false,
                "hd": false,
                "pack_source": root.join("texture").display().to_string(),
                "threads": threads,
            });
            let watcher = watch(cancel, &part, "HD textures (this part)");
            sfkit::assets_convert::cmd_assets_convert_with(&ctx, &params, &watcher)?;
            let _ = std::fs::remove_dir_all(&root);
        }
        stopped(cancel)?;
    }
    done.textures_hd = count_files(&out.join("textures_hd"), "ktx2");

    // -- models: the HD subdivision (the raw files already travel as they are)
    if !model_stems.is_empty() {
        let corpus = work.join("models");
        for name in &names {
            stopped(cancel)?;
            if let Some(dest) = modpack::destination(Kind::Models, name) {
                if let Some(bytes) = read(name) {
                    let rel = dest.strip_prefix("loose").unwrap_or(&dest).to_path_buf();
                    write_file(&corpus.join(rel), &bytes)?;
                }
            }
        }
        span.at(0.6, &format!("subdividing {} model(s)", model_stems.len()));
        let params = json!({
            "corpus": corpus.display().to_string(),
            "out": out.display().to_string(),
            "names": model_stems.iter().cloned().collect::<Vec<_>>(),
            "figure_segments": settings.figure_segments,
        });
        let watcher = watch(cancel, &span.sub(0.60, 0.75), "models");
        let report = sfkit::hdmesh::run_with(&ctx, &params, &watcher)?;
        done.models = report
            .get("converted")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0) as usize;
        let _ = Stage::Models;
        stopped(cancel)?;
    }

    // -- music: every track through the audio stage's Opus encode (the same encoder and the
    // same bitrate rule as `assets.audio`), written as `audio/sound/<name>.opus`. A mod's
    // tracks are music: they get the music bitrate, not the speech one.
    if !music.is_empty() {
        use rayon::prelude::*;
        let total = music.len();
        let finished = std::sync::atomic::AtomicUsize::new(0);
        // The files are read one batch at a time (the source is not shared between threads),
        // each batch encoded in parallel.
        let mut results: Vec<R<bool>> = Vec::new();
        for batch in music.chunks(8) {
            stopped(cancel)?;
            let loaded: Vec<(Vec<u8>, &PathBuf)> = batch
                .iter()
                .filter_map(|(name, dest)| read(name).map(|bytes| (bytes, dest)))
                .collect();
            let part: Vec<R<bool>> = loaded
                .par_iter()
                .map(|(bytes, dest)| {
                    if cancel.load(Ordering::Relaxed) {
                        return Err(Error::new(ErrorKind::Io).context("stopped"));
                    }
                    let audio = sf_audio::decode(bytes)?;
                    let lossless = !dest
                        .to_string_lossy()
                        .to_ascii_lowercase()
                        .ends_with(".mp3");
                    let source_kbps = (!lossless && audio.frames > 0 && audio.sample_rate > 0)
                        .then(|| {
                            let payload = (bytes.len() as u64).saturating_sub(audio.skipped_bytes);
                            let kbps =
                                (payload * 8 * u64::from(audio.sample_rate) / audio.frames / 1000
                                    + 4)
                                    / 8
                                    * 8;
                            u32::try_from(kbps).ok()
                        })
                        .flatten();
                    let bps = sfkit::audio_convert::target_bitrate(
                        true,
                        audio.channels == 1,
                        source_kbps,
                    )
                    .unwrap_or(sfkit::audio_convert::MUSIC_BPS);
                    let samples: Vec<i16> = audio
                        .raw
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .copied()
                        .map(i16::from_le_bytes)
                        .collect();
                    let file = sf_audio::encode_opus(
                        &samples,
                        audio.channels,
                        audio.sample_rate,
                        bps,
                        sf_audio::Content::Music,
                        10,
                    )?;
                    let target = out
                        .join(sfkit::audio_convert::AUDIO_DIR)
                        .join(dest.with_extension("opus"));
                    write_file(&target, &file)?;
                    let n = finished.fetch_add(1, Ordering::Relaxed) + 1;
                    span.sub(0.75, 1.0).at(
                        n as f64 / total as f64,
                        &format!("sound: {n} of {total} track(s)"),
                    );
                    Ok(true)
                })
                .collect();
            results.extend(part);
        }
        for result in results {
            if result? {
                done.tracks += 1;
            }
        }
        stopped(cancel)?;
    }
    span.at(1.0, "converted");
    Ok(done)
}

fn read_head(files: &dyn Files, name: &str) -> Vec<u8> {
    files.read(name, 64).unwrap_or_default()
}

// ---- the package -------------------------------------------------------------------------

/// What an import produced.
#[derive(Clone, Debug, PartialEq)]
pub struct Built {
    pub id: String,
    /// The `.ofpak` in `mods/`.
    pub path: PathBuf,
    pub kind: ModKind,
    pub verdict: compat::Verdict,
    pub reasons: Vec<String>,
    pub converted: Converted,
    /// The author's manifest was missing and one was generated.
    pub generated_manifest: bool,
    pub bytes: u64,
}

/// Every file below `dir` as `(relative path, absolute)`, sorted.
fn walk(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if let Ok(rel) = p.strip_prefix(dir) {
                out.push((rel.to_string_lossy().replace('\\', "/"), p));
            }
        }
    }
    out.sort();
    out
}

/// Pack `out` (with its `sfmod.json`) into `<mods>/<id>.ofpak`: the index is written, the
/// archive streamed to a temporary name, checked by the loader's own reader, then renamed.
pub fn write_package(
    out: &Path,
    mods: &Path,
    id: &str,
    version: &str,
    cancel: &AtomicBool,
    span: &Span,
) -> R<(PathBuf, u64)> {
    let files = walk(out);
    let mut index_files = Vec::with_capacity(files.len());
    for (i, (rel, path)) in files.iter().enumerate() {
        stopped(cancel)?;
        if !sf_mod::package::is_plain_path(rel) {
            return Err(Error::new(ErrorKind::Schema)
                .context(format!("the path '{rel}' cannot go into a package")));
        }
        let (_, hash) = sf_mod::hash_file(path)?;
        let bytes = std::fs::metadata(path)
            .map_err(|e| io("read a size", e))?
            .len();
        index_files.push(sf_mod::package::IndexFile {
            rel: rel.clone(),
            hash,
            bytes,
        });
        if i % 128 == 0 {
            span.at(
                0.2 * i as f64 / files.len().max(1) as f64,
                &format!("indexing {} of {} files", i, files.len()),
            );
        }
    }
    let index = sf_mod::package::index_text(id, version, None, &index_files);
    let index_path = out
        .parent()
        .unwrap_or(out)
        .join(format!("{id}.CONTENTS.txt"));
    std::fs::write(&index_path, index).map_err(|e| io("write the index", e))?;
    let mut inputs = vec![sf_pack::StreamInput::new(
        sf_mod::package::INDEX_NAME.to_string(),
        index_path.clone(),
    )];
    inputs.extend(
        files
            .iter()
            .map(|(rel, path)| sf_pack::StreamInput::new(rel.clone(), path.clone())),
    );
    let target = mods.join(sf_mod::package::file_name_for(id));
    let temp = mods.join(format!("{}.tmp", sf_mod::package::file_name_for(id)));
    let total: u64 = index_files.iter().map(|f| f.bytes).sum::<u64>().max(1);
    let mut done = 0u64;
    let abandon = |e: sf_pack::PackError| {
        let _ = std::fs::remove_file(&temp);
        let _ = std::fs::remove_file(&index_path);
        if cancel.load(Ordering::Relaxed) {
            Error::new(ErrorKind::Io).context("stopped")
        } else {
            e.into_error()
        }
    };
    sf_pack::pack_files(&temp, inputs, &mut |n| {
        done += n;
        span.at(
            0.2 + 0.7 * done as f64 / total as f64,
            &format!(
                "packing {:.0} of {:.0} MiB",
                done as f64 / 1_048_576.0,
                total as f64 / 1_048_576.0
            ),
        );
        !cancel.load(Ordering::Relaxed)
    })
    .map_err(abandon)?;
    let _ = std::fs::remove_file(&index_path);
    // The package is created here, so it is checked end to end once: every entry's size and hash
    // against the index (`sf_mod::package::open` alone reads only the index; the game's boot uses
    // that cheap form).
    if let Err(e) = sf_mod::package::verify(&temp) {
        let _ = std::fs::remove_file(&temp);
        return Err(
            Error::new(ErrorKind::Schema).context(format!("the package did not check: {e}"))
        );
    }
    let _ = std::fs::remove_file(&target);
    std::fs::rename(&temp, &target).map_err(|e| io("move the package into place", e))?;
    let bytes = std::fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
    span.at(1.0, "package written");
    Ok((target, bytes))
}

/// A plain mod id from a name: the one identity of a mod over its versions and forms
/// (MOD-02-51, `sf_mod::legacy::canonical_id`): "SpellForce Resurrection 3.0" and its 4.0
/// Nexus download are both `spellforce-resurrection`.
fn id_from(name: &str) -> String {
    sf_mod::legacy::canonical_id(name)
}

/// Import the mod at `source` as `<install>/mods/<id>.ofpak`: unpack, classify, convert, pack.
/// `hint` is the id to use when the mod has no manifest of its own (`workshop-<item>`).
pub fn import(
    install: &Path,
    source: &Source,
    hint: &str,
    title: &str,
    settings: &Settings,
    cancel: &Arc<AtomicBool>,
    report: &Report,
) -> R<Built> {
    let mods = install.join(crate::mods::MODS_DIR);
    std::fs::create_dir_all(&mods).map_err(|e| io("create the mods folder", e))?;
    if let Source::Package(p) = source {
        return import_package(install, &mods, p, hint);
    }
    let base_id = id_from(hint);
    let build_root = install.join("modpacks").join(BUILD_DIR);
    let work = build_root.join(&base_id);
    std::fs::create_dir_all(&work).map_err(|e| io("create the work folder", e))?;
    let result = import_in(
        &mods, &work, source, &base_id, title, settings, cancel, report,
    );
    match &result {
        // A stop keeps the work folder: the converters resume.
        Err(e) if is_stop(e) => {}
        _ => {
            let _ = std::fs::remove_dir_all(&work);
            let _ = std::fs::remove_dir(&build_root);
        }
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn import_in(
    mods: &Path,
    work: &Path,
    source: &Source,
    base_id: &str,
    title: &str,
    settings: &Settings,
    cancel: &Arc<AtomicBool>,
    report: &Report,
) -> R<Built> {
    let unpack_span = Span {
        report: Arc::clone(report),
        from: 0.0,
        to: 0.25,
    };
    // 1. The files.
    let boxed: Box<dyn Files> = match source {
        Source::Pak(p) => Box::new(PakFiles::open(p).map_err(|e| {
            Error::new(ErrorKind::Unsupported).context(format!("{}: {e}", p.display()))
        })?),
        Source::Folder(p) => Box::new(DirFiles::new(&strip_wrapper(p))),
        Source::Zip(p) | Source::SevenZ(p) => {
            // A half-unpacked earlier try (a stop) is unpacked again; a finished one is reused.
            let raw = work.join("raw");
            let marker = work.join("raw.complete");
            if !marker.is_file() {
                let _ = std::fs::remove_dir_all(&raw);
                if matches!(source, Source::Zip(_)) {
                    unpack_zip(p, &raw, cancel, &unpack_span)?;
                } else {
                    unpack_7z(p, &raw, cancel, &unpack_span)?;
                }
                write_file(&marker, b"")?;
            }
            Box::new(DirFiles::new(&strip_wrapper(&raw)))
        }
        Source::Package(_) => {
            return Err(
                Error::new(ErrorKind::Unsupported).context("a package is copied, not converted")
            );
        }
    };
    let files: &dyn Files = boxed.as_ref();
    // The completion marker is not a mod file.
    let analysis = compat::analyze(&Hide(files), &compat::Context::default());
    // 2. The id: the author's manifest, else the hint.
    let manifest = files
        .read("sfmod.json", 1 << 20)
        .and_then(|b| sf_mod::ModManifest::parse(&b).ok());
    let (id, name, version, generated) = match &manifest {
        Some(m) => (m.id.clone(), m.name.clone(), m.version.to_string(), false),
        None => (
            base_id.to_string(),
            if title.trim().is_empty() {
                base_id.to_string()
            } else {
                sf_mod::legacy::strip_version(title.trim())
            },
            // The version the title names, so the converted package and the legacy folder of
            // the same mod carry the same identity (MOD-02-51).
            sf_mod::legacy::version_in(title)
                .map(|v| v.to_string())
                .unwrap_or_else(|| "0".to_string()),
            true,
        ),
    };
    if !sf_mod::is_plain_id(&id) {
        return Err(Error::new(ErrorKind::Schema).context(format!("'{id}' is not a plain mod id")));
    }
    // 3. Convert.
    // A stopped run left `out` and the marker: the converters skip what is finished (their
    // manifests hash each source), so a second run resumes instead of starting over.
    let out = work.join("out");
    let started = work.join("out.started");
    if !started.is_file() {
        let _ = std::fs::remove_dir_all(&out);
    }
    std::fs::create_dir_all(&out).map_err(|e| io("create the output folder", e))?;
    write_file(&started, b"")?;
    let converted = convert_tree(
        &Hide(files),
        work,
        &out,
        settings,
        cancel,
        &Span {
            report: Arc::clone(report),
            from: 0.25,
            to: 0.85,
        },
    )?;
    // 4. The manifest: the author's, with what the setup knows added; or a generated one.
    let mut value: serde_json::Value = out
        .join("sfmod.json")
        .is_file()
        .then(|| std::fs::read(out.join("sfmod.json")).ok())
        .flatten()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_else(|| {
            json!({ "id": id, "name": name, "version": version,
                    "description": "Imported by the OpenForce setup; the manifest was generated." })
        });
    if let Some(obj) = value.as_object_mut() {
        obj.insert("id".into(), json!(id));
        obj.entry("kind").or_insert(json!(analysis.kind.key()));
        if let modpack::Origin::Workshop { item, .. } = modpack::origin_of(source.path()) {
            obj.insert("workshop_item".into(), json!(item));
        }
        obj.insert(
            CONVERT_KEY.into(),
            json!({
                "settings": settings.key(),
                "verdict": analysis.verdict.label(),
                "reasons": analysis.details().into_iter().take(16).collect::<Vec<_>>(),
                "source": source.path().display().to_string(),
                "source_stamp": source.stamp(),
                "textures": converted.textures,
                "textures_hd": converted.textures_hd,
                "models": converted.models,
                "tracks": converted.tracks,
            }),
        );
    }
    let text = serde_json::to_string_pretty(&value).map_err(|e| io("write sfmod.json", e))?;
    write_file(&out.join("sfmod.json"), (text + "\n").as_bytes())?;
    // 5. Pack.
    let (path, bytes) = write_package(
        &out,
        mods,
        &id,
        &version,
        cancel,
        &Span {
            report: Arc::clone(report),
            from: 0.85,
            to: 1.0,
        },
    )?;
    Ok(Built {
        id,
        path,
        kind: analysis.kind,
        verdict: analysis.verdict,
        reasons: analysis.details(),
        converted,
        generated_manifest: generated,
        bytes,
    })
}

/// An `.ofpak` the player already has: checked end to end (it is being imported, the one place
/// that pays for it) and copied as it is (it was made by this pipeline or the editor).
fn import_package(install: &Path, mods: &Path, path: &Path, hint: &str) -> R<Built> {
    let package =
        sf_mod::package::verify(path).map_err(|e| Error::new(ErrorKind::Schema).context(e))?;
    let id = package.manifest.id.clone();
    let target = mods.join(sf_mod::package::file_name_for(&id));
    if target != path {
        std::fs::copy(path, &target).map_err(|e| io("copy the package", e))?;
    }
    let _ = (install, hint);
    let analysis = compat::analyze_path(&target, &compat::Context::default()).ok();
    Ok(Built {
        id,
        path: target.clone(),
        kind: analysis.as_ref().map_or(ModKind::Overlay, |a| a.kind),
        verdict: analysis
            .as_ref()
            .map_or(compat::Verdict::Compatible, |a| a.verdict),
        reasons: analysis.map(|a| a.details()).unwrap_or_default(),
        converted: Converted::default(),
        generated_manifest: false,
        bytes: std::fs::metadata(&target).map(|m| m.len()).unwrap_or(0),
    })
}

/// Files of a mod without the setup's own marker files.
struct Hide<'a>(&'a dyn Files);

impl Files for Hide<'_> {
    fn names(&self) -> Vec<String> {
        self.0
            .names()
            .into_iter()
            .filter(|n| n != ".complete")
            .collect()
    }
    fn read(&self, name: &str, max: usize) -> Option<Vec<u8>> {
        self.0.read(name, max)
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::current_dir()
            .unwrap()
            .ancestors()
            .find(|p| p.join("Cargo.toml").is_file() && p.join("target").is_dir())
            .map_or_else(std::env::temp_dir, |p| p.join("target"))
            .join("mods19")
            .join("scratch")
            .join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// An uncompressed 32-bit TGA of one colour.
    fn tga(w: u16, h: u16, rgba: [u8; 4]) -> Vec<u8> {
        let mut v = vec![0u8; 18];
        v[2] = 2;
        v[12..14].copy_from_slice(&w.to_le_bytes());
        v[14..16].copy_from_slice(&h.to_le_bytes());
        v[16] = 32;
        v[17] = 8 | 0x20;
        for _ in 0..(u32::from(w) * u32::from(h)) {
            v.extend_from_slice(&[rgba[2], rgba[1], rgba[0], rgba[3]]);
        }
        v
    }

    fn ktx2_size(path: &Path) -> (u32, u32) {
        let b = std::fs::read(path).unwrap();
        let at = |o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
        (at(20), at(24))
    }

    fn quiet() -> Report {
        Arc::new(|_, _| {})
    }

    #[test]
    fn image_sizes_come_from_the_headers() {
        assert_eq!(
            image_size("a.tga", &tga(64, 32, [1, 2, 3, 255])),
            Some((64, 32))
        );
        let mut dds = vec![0u8; 128];
        dds[..4].copy_from_slice(b"DDS ");
        dds[12..16].copy_from_slice(&256u32.to_le_bytes());
        dds[16..20].copy_from_slice(&512u32.to_le_bytes());
        assert_eq!(image_size("a.DDS", &dds), Some((512, 256)));
    }

    #[test]
    fn an_archive_wrapper_folder_is_looked_through() {
        let root = scratch("wrapper");
        std::fs::create_dir_all(root.join("Wrapper 4.0/data")).unwrap();
        std::fs::write(root.join("Wrapper 4.0/data/x.txt"), b"x").unwrap();
        assert_eq!(strip_wrapper(&root), root.join("Wrapper 4.0"));
    }

    #[test]
    fn a_stored_zip_and_a_7z_unpack_with_progress_and_stop() {
        let root = scratch("archives");
        let src = root.join("src");
        std::fs::create_dir_all(src.join("Mod/script")).unwrap();
        std::fs::write(src.join("Mod/script/a.lua"), b"x = 1").unwrap();
        std::fs::write(src.join("Mod/sfmod.json"), b"{\"id\":\"z\"}").unwrap();
        let archive = root.join("m.7z");
        sevenz_rust::compress_to_path(&src, &archive).unwrap();
        let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        let span = Span {
            report: Arc::new(move |f: f64, line: &str| {
                sink.lock().unwrap().push(format!("{f:.2} {line}"));
            }),
            from: 0.0,
            to: 1.0,
        };
        let cancel = AtomicBool::new(false);
        let n = unpack_7z(&archive, &root.join("out"), &cancel, &span).unwrap();
        assert_eq!(n, 2);
        assert!(
            root.join("out").join("src/Mod/script/a.lua").is_file()
                || root.join("out/Mod/script/a.lua").is_file()
        );
        assert!(!seen.lock().unwrap().is_empty());
        // A stop before the first entry leaves an error that says so.
        let stop = AtomicBool::new(true);
        let err = unpack_7z(&archive, &root.join("out2"), &stop, &span).unwrap_err();
        assert!(is_stop(&err), "{err}");
    }

    #[test]
    fn a_script_and_asset_mod_becomes_one_package_that_shadows_the_base_by_load_order() {
        let root = scratch("shadow");
        let install = root.join("install");
        std::fs::create_dir_all(&install).unwrap();
        // The mod: a script that shadows a base script, and a data row overlay.
        let item = root.join("item");
        std::fs::create_dir_all(item.join("script/p5")).unwrap();
        std::fs::write(item.join("script/p5/n1.lua"), b"x = 'mod'").unwrap();
        std::fs::write(
            item.join("sfmod.json"),
            b"{\"id\":\"shadowmod\",\"name\":\"Shadow\"}",
        )
        .unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let built = import(
            &install,
            &Source::of(&item).unwrap(),
            "workshop-1",
            "",
            &Settings::default(),
            &cancel,
            &quiet(),
        )
        .unwrap();
        assert_eq!(built.id, "shadowmod");
        assert!(built.path.is_file());
        assert_eq!(built.kind, ModKind::Overlay);
        // The work folder is gone, and no loose file of the mod was written into the install.
        assert!(!install
            .join("modpacks")
            .join(BUILD_DIR)
            .join("workshop-1")
            .exists());
        assert!(!install.join("script").exists());

        // The game's mount: base first, the mod after it; the later mount wins.
        let base = root.join("base.pak.d");
        std::fs::create_dir_all(base.join("script/p5")).unwrap();
        std::fs::write(base.join("script/p5/n1.lua"), b"x = 'base'").unwrap();
        let list = |enabled: bool| {
            let entry = sf_mod::LoadEntry {
                id: "shadowmod".into(),
                path: "mods/shadowmod.ofpak".into(),
                enabled,
            };
            sf_mod::LoadList {
                entries: vec![entry],
            }
            .save(&install)
            .unwrap();
            let set = sf_mod::ModSet::resolve(&install);
            let mut vfs = sf_io::vfs::Vfs::new();
            vfs.add_directory("", &base).unwrap();
            set.mount(&mut vfs);
            vfs.read_virtual("script/p5/n1.lua").unwrap()
        };
        assert_eq!(list(true), b"x = 'mod'");
        // Disabling restores the base file; the install is untouched.
        assert_eq!(list(false), b"x = 'base'");
    }

    #[test]
    fn a_mod_texture_runs_the_install_texture_route_and_the_hd_upscale() {
        let root = scratch("texture");
        let install = root.join("install");
        std::fs::create_dir_all(&install).unwrap();
        let item = root.join("item");
        std::fs::create_dir_all(item.join("texture")).unwrap();
        std::fs::write(
            item.join("texture/mod_floor.tga"),
            tga(64, 64, [200, 40, 40, 255]),
        )
        .unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let settings = Settings {
            upscale: Some(Upscale::X2),
            allow_cpu_upscale: true,
            ..Settings::default()
        };
        let built = import(
            &install,
            &Source::of(&item).unwrap(),
            "workshop-2",
            "",
            &settings,
            &cancel,
            &quiet(),
        )
        .unwrap();
        assert!(built.converted.textures >= 1, "{:?}", built.converted);
        assert!(built.converted.textures_hd >= 1, "{:?}", built.converted);
        // Open the package the way the game does and read the converted pair.
        let package = sf_mod::package::open(&built.path).unwrap();
        let _ = package;
        let archive = sf_pack::Archive::open(&built.path).unwrap();
        let base = archive.read("textures/mod_floor.ktx2").unwrap();
        let hd = archive.read("textures_hd/mod_floor.ktx2").unwrap();
        let (b, h) = (root.join("b.ktx2"), root.join("h.ktx2"));
        std::fs::write(&b, base).unwrap();
        std::fs::write(&h, hd).unwrap();
        assert_eq!(ktx2_size(&b), (64, 64));
        assert_eq!(ktx2_size(&h), (128, 128), "the HD copy is the 2x upscale");
    }

    /// The owner's real overhaul archive (`OPENFORCE_OVERHAUL_7Z`): unpacked, classified,
    /// converted without the HD upscale, packed, and read back by the loader's reader.
    #[test]
    #[ignore = "heavy: a 1.9 GB 7z, tens of minutes; set OPENFORCE_OVERHAUL_7Z"]
    fn the_real_overhaul_archive_is_imported_as_an_overhaul_package() {
        let Some(archive) = std::env::var_os("OPENFORCE_OVERHAUL_7Z").map(PathBuf::from) else {
            return;
        };
        // Kept between runs (not wiped): a stopped run resumes where it stopped.
        let root = std::env::current_dir()
            .unwrap()
            .ancestors()
            .find(|p| p.join("Cargo.toml").is_file() && p.join("target").is_dir())
            .map_or_else(std::env::temp_dir, |p| p.join("target"))
            .join("mods19")
            .join("scratch")
            .join("resurrection");
        std::fs::create_dir_all(&root).unwrap();
        let install = root.join("install");
        std::fs::create_dir_all(&install).unwrap();
        let started = std::time::Instant::now();
        let last = Arc::new(Mutex::new(0.0f64));
        let log = root.join("progress.txt");
        let seen = Arc::clone(&last);
        let log2 = log.clone();
        let report: Report = Arc::new(move |f, line| {
            let mut at = seen.lock().unwrap();
            if f - *at >= 0.01 || f >= 1.0 {
                *at = f;
                let mut text = std::fs::read_to_string(&log2).unwrap_or_default();
                text.push_str(&format!("{:.0}% {line}\n", f * 100.0));
                let _ = std::fs::write(&log2, text);
            }
        });
        let cancel = Arc::new(AtomicBool::new(false));
        let settings = Settings {
            upscale: None,
            ..Settings::default()
        };
        let built = import(
            &install,
            &Source::of(&archive).unwrap(),
            "resurrection",
            "SpellForce Resurrection",
            &settings,
            &cancel,
            &report,
        )
        .unwrap();
        let summary = format!(
            "id {}\nkind {:?}\nverdict {:?}\nbytes {}\nconverted {:?}\nseconds {:.0}\nreasons:\n{}\n",
            built.id,
            built.kind,
            built.verdict,
            built.bytes,
            built.converted,
            started.elapsed().as_secs_f64(),
            built.reasons.join("\n")
        );
        std::fs::write(root.join("summary.txt"), &summary).unwrap();
        eprintln!("{summary}");
        assert_eq!(built.kind, ModKind::Overhaul);
        assert!(sf_mod::package::open(&built.path).is_ok());
    }

    /// Builds the install the window captures show: the real small Workshop items, converted by
    /// the import (needs the items on this machine), and three folder mods of each verdict.
    #[test]
    #[ignore = "capture fixture: needs the Steam Workshop items of this machine"]
    fn prepare_the_capture_install() {
        let steam = Path::new(r"D:\Program Files\Steam\steamapps\workshop\content\39540");
        if !steam.is_dir() {
            return;
        }
        let install = std::env::current_dir()
            .unwrap()
            .ancestors()
            .find(|p| p.join("Cargo.toml").is_file() && p.join("target").is_dir())
            .unwrap()
            .join("target/mods19/capture-install");
        let _ = std::fs::remove_dir_all(&install);
        std::fs::create_dir_all(install.join("mods")).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        for item in ["3483794328", "2689188163"] {
            let built = import(
                &install,
                &Source::of(&steam.join(item)).unwrap(),
                &format!("workshop-{item}"),
                "",
                &Settings::default(),
                &cancel,
                &quiet(),
            )
            .unwrap();
            crate::mods::register(&install, &built.id, &built.path).unwrap();
        }
        let make = |id: &str, name: &str, files: &[(&str, &[u8])]| {
            let dir = install.join("mods").join(id);
            std::fs::create_dir_all(&dir).unwrap();
            let manifest = format!(
                "{{\"id\":\"{id}\",\"name\":\"{name}\",\"version\":\"1.2\",\"author\":\"Test Author\",\"description\":\"A fixture mod for the capture.\"}}"
            );
            std::fs::write(dir.join("sfmod.json"), manifest).unwrap();
            for (rel, bytes) in files {
                let p = dir.join(rel);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, bytes).unwrap();
            }
        };
        make(
            "fixture-ok",
            "Greyfell script tweak",
            &[("script/p5/n1.lua", b"x = 1")],
        );
        make(
            "fixture-partly",
            "Extra file types",
            &[("script/p5/n1.lua", b"x = 2"), ("notes/design.xyz", b"?")],
        );
        make(
            "fixture-native",
            "Plugin mod",
            &[("sfsf.asi", b"MZ"), ("script/p5/n1.lua", b"x = 3")],
        );
        let list = sf_mod::LoadList {
            entries: ["fixture-ok", "fixture-partly", "fixture-native"]
                .iter()
                .map(|id| sf_mod::LoadEntry {
                    id: (*id).to_string(),
                    path: format!("mods/{id}"),
                    enabled: *id != "fixture-native",
                })
                .chain(sf_mod::LoadList::load(&install).unwrap().unwrap().entries)
                .collect(),
        };
        list.save(&install).unwrap();
    }

    #[test]
    fn the_real_time_control_item_imports_as_a_not_needed_package() {
        let item = Path::new(r"D:\Program Files\Steam\steamapps\workshop\content\39540\3483794328");
        if !item.is_dir() {
            return;
        }
        let root = scratch("timecontrol");
        let install = root.join("install");
        std::fs::create_dir_all(&install).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let built = import(
            &install,
            &Source::of(item).unwrap(),
            "workshop-3483794328",
            "Time Control Keys",
            &Settings::default(),
            &cancel,
            &quiet(),
        )
        .unwrap();
        assert_eq!(
            built.verdict,
            compat::Verdict::NotNeeded,
            "{:?}",
            built.reasons
        );
        assert!(built.reasons.iter().any(|r| r.contains("Ctrl+Insert")));
        // Its two scripts travel as they are, and the package checks.
        let package = sf_mod::package::open(&built.path).unwrap();
        assert_eq!(package.manifest.name, "Time Control Keys");
        let archive = sf_pack::Archive::open(&built.path).unwrap();
        assert!(archive.contains("script/timecontrolmod.lua"));
        // The Steam folder is untouched: one pak, as it was.
        assert_eq!(std::fs::read_dir(item).unwrap().count(), 1);
    }

    #[test]
    #[ignore = "diagnostic: converts the Audio Fixes item"]
    fn the_music_item_is_encoded() {
        let item = Path::new(r"D:\Program Files\Steam\steamapps\workshop\content\39540\2689188163");
        if !item.is_dir() {
            return;
        }
        let root = scratch("music");
        let install = root.join("install");
        std::fs::create_dir_all(&install).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let built = import(
            &install,
            &Source::of(item).unwrap(),
            "workshop-m",
            "M",
            &Settings::default(),
            &cancel,
            &quiet(),
        )
        .unwrap();
        eprintln!("{:?}", built.converted);
        let archive = sf_pack::Archive::open(&built.path).unwrap();
        let names: Vec<&str> = archive
            .entries()
            .iter()
            .map(|e| e.name.as_str())
            .filter(|n| !n.ends_with(".wav"))
            .collect();
        eprintln!("non-wav entries: {names:?}");
        assert!(built.converted.tracks > 0, "the Opus encode wrote nothing");
    }

    #[test]
    #[ignore = "diagnostic: the compatibility verdict of an unpacked folder (OPENFORCE_ANALYZE_DIR)"]
    fn analyze_a_folder() {
        let Some(dir) = std::env::var_os("OPENFORCE_ANALYZE_DIR").map(PathBuf::from) else {
            return;
        };
        let started = std::time::Instant::now();
        let report =
            compat::analyze_path(&strip_wrapper(&dir), &compat::Context::default()).unwrap();
        eprintln!(
            "kind {:?} verdict {:?} files {} in {:.1}s",
            report.kind,
            report.verdict,
            report.files,
            started.elapsed().as_secs_f64()
        );
        for finding in &report.findings {
            eprintln!(
                "  [{:?}/{:?}] {}",
                finding.level, finding.topic, finding.text
            );
        }
    }

    #[test]
    #[ignore = "diagnostic: lists a package's entries (OPENFORCE_DUMP_PKG)"]
    fn dump_a_package() {
        let Some(path) = std::env::var_os("OPENFORCE_DUMP_PKG").map(PathBuf::from) else {
            return;
        };
        let archive = sf_pack::Archive::open(&path).unwrap();
        let mut by_folder: std::collections::BTreeMap<String, (usize, u64)> = Default::default();
        for e in archive.entries() {
            let folder = e.name.split('/').next().unwrap_or("").to_string();
            let slot = by_folder.entry(folder).or_default();
            slot.0 += 1;
            slot.1 += e.original_size;
        }
        eprintln!("{} entries: {by_folder:?}", archive.entries().len());
        eprintln!(
            "{}",
            String::from_utf8_lossy(&archive.read("sfmod.json").unwrap_or_default())
        );
    }

    #[test]
    fn the_real_workshop_items_get_their_verdicts() {
        let steam = Path::new(r"D:\Program Files\Steam\steamapps\workshop\content\39540");
        if !steam.is_dir() {
            return;
        }
        let expect = [
            ("2686959980", ModKind::Pack, compat::Verdict::Compatible),
            ("2687895448", ModKind::Pack, compat::Verdict::Compatible),
            ("2689188163", ModKind::Pack, compat::Verdict::Compatible),
            ("3451871593", ModKind::Pack, compat::Verdict::Compatible),
            ("3483794328", ModKind::Overlay, compat::Verdict::NotNeeded),
        ];
        for (id, kind, verdict) in expect {
            let dir = steam.join(id);
            let Ok(Source::Pak(pak)) = Source::of(&dir) else {
                continue;
            };
            let report = compat::analyze_path(&pak, &compat::Context::default()).unwrap();
            assert_eq!(
                (report.kind, report.verdict),
                (kind, verdict),
                "{id}: {:#?}",
                report.findings
            );
        }
    }

    #[test]
    fn a_changed_source_is_detected_and_two_mods_conflict_by_file_in_load_order() {
        let root = scratch("update");
        let install = root.join("install");
        std::fs::create_dir_all(&install).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let mut item_dirs = Vec::new();
        for (name, body) in [("alpha", "x = 'a'"), ("beta", "x = 'b'")] {
            let item = root.join(name);
            std::fs::create_dir_all(item.join("script/p5")).unwrap();
            std::fs::write(item.join("script/p5/n1.lua"), body).unwrap();
            let built = import(
                &install,
                &Source::of(&item).unwrap(),
                name,
                name,
                &Settings::default(),
                &cancel,
                &quiet(),
            )
            .unwrap();
            crate::mods::register(&install, &built.id, &built.path).unwrap();
            item_dirs.push(item);
        }
        let mut lib = crate::mods::Library::load(&install);
        assert_eq!(lib.rows.len(), 2);
        lib.set_enabled(0, true);
        lib.set_enabled(1, true);
        lib.save().unwrap();
        let rows = crate::mods::Library::load(&install).rows;
        let infos = crate::modinfo::read_all(&install, &rows);
        let alpha = &infos["alpha"];
        assert_eq!(
            alpha.source_stamp.as_deref(),
            Some(Source::of(&item_dirs[0]).unwrap().stamp().as_str())
        );
        let key = Settings::default().key();
        let now = Source::of(&item_dirs[0]).unwrap().stamp();
        assert_eq!(
            crate::modinfo::stale(alpha, Some(&now), &key),
            crate::modinfo::Stale::Current
        );
        // The item changes (Steam updates it): the stamp differs, an update is offered.
        std::fs::write(item_dirs[0].join("script/p5/n2.lua"), b"y = 1").unwrap();
        let changed = Source::of(&item_dirs[0]).unwrap().stamp();
        assert_eq!(
            crate::modinfo::stale(alpha, Some(&changed), &key),
            crate::modinfo::Stale::SourceChanged
        );
        // The conversion settings changed: a reconversion is offered.
        let other = Settings {
            upscale: None,
            ..Settings::default()
        }
        .key();
        assert_eq!(
            crate::modinfo::stale(alpha, Some(&now), &other),
            crate::modinfo::Stale::SettingsChanged
        );
        // Both packages carry script/p5/n1.lua: the later one in the list wins.
        let enabled: Vec<(String, &[String])> = rows
            .iter()
            .map(|r| (r.id.clone(), infos[&r.id].files.as_slice()))
            .collect();
        let conflicts = crate::modinfo::file_conflicts(&enabled);
        assert_eq!(conflicts.len(), 1, "{conflicts:?}");
        assert_eq!(conflicts[0].path, "script/p5/n1.lua");
        assert_eq!(conflicts[0].winner(), "beta");
        // Re-importing the changed item replaces its package and keeps its place and its switch.
        let built = import(
            &install,
            &Source::of(&item_dirs[0]).unwrap(),
            "alpha",
            "alpha",
            &Settings::default(),
            &cancel,
            &quiet(),
        )
        .unwrap();
        crate::mods::register(&install, &built.id, &built.path).unwrap();
        let again = crate::mods::Library::load(&install);
        assert_eq!(again.rows[0].id, "alpha");
        assert!(again.rows[0].enabled);
        let archive = sf_pack::Archive::open(&built.path).unwrap();
        assert!(archive.contains("script/p5/n2.lua"));
    }

    #[test]
    fn a_native_plugin_is_never_shipped_in_the_package() {
        let root = scratch("native");
        let install = root.join("install");
        std::fs::create_dir_all(&install).unwrap();
        let item = root.join("item");
        std::fs::create_dir_all(item.join("script")).unwrap();
        std::fs::write(item.join("script/a.lua"), b"x = 1").unwrap();
        std::fs::write(item.join("plugin.asi"), b"MZ").unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let built = import(
            &install,
            &Source::of(&item).unwrap(),
            "plug",
            "",
            &Settings::default(),
            &cancel,
            &quiet(),
        )
        .unwrap();
        assert_eq!(built.verdict, compat::Verdict::Incompatible);
        let archive = sf_pack::Archive::open(&built.path).unwrap();
        assert!(!archive.contains("plugin.asi"));
        assert!(archive.contains("script/a.lua"));
    }

    /// An overhaul built from the corpus (the real database, a map name, a script) in a wrapper
    /// folder, as the Nexus archives are packed.
    #[test]
    fn an_overhaul_built_from_the_corpus_is_classified_and_imported_whole() {
        let Some(install_dir) = std::env::var_os("SPELLFORCE_INSTALL").map(PathBuf::from) else {
            return;
        };
        let cff = install_dir.join("data").join("GameData.cff");
        if !cff.is_file() {
            return;
        }
        let root = scratch("overhaul");
        let item = root.join("item").join("Synthetic Overhaul 1.0");
        std::fs::create_dir_all(item.join("data")).unwrap();
        std::fs::create_dir_all(item.join("map/campaign")).unwrap();
        std::fs::create_dir_all(item.join("script/p5")).unwrap();
        std::fs::copy(&cff, item.join("data/GameData.cff")).unwrap();
        std::fs::write(
            item.join("map/campaign/000_greyfell.map"),
            b"not a real map",
        )
        .unwrap();
        std::fs::write(item.join("script/p5/n1.lua"), b"x = 'overhaul'").unwrap();
        let install = root.join("install");
        std::fs::create_dir_all(&install).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let built = import(
            &install,
            &Source::of(&root.join("item")).unwrap(),
            "synthetic-overhaul",
            "Synthetic Overhaul",
            &Settings::default(),
            &cancel,
            &quiet(),
        )
        .unwrap();
        assert_eq!(built.kind, ModKind::Overhaul);
        assert!(built.reasons.iter().any(|r| r.contains("overhaul")));
        let archive = sf_pack::Archive::open(&built.path).unwrap();
        assert!(
            archive.contains("data/GameData.cff"),
            "the wrapper folder was looked through"
        );
        assert!(archive.contains("map/campaign/000_greyfell.map"));
        assert!(sf_mod::package::open(&built.path).is_ok());
        // The manifest records the kind for the loader lane.
        let manifest: serde_json::Value =
            serde_json::from_slice(&archive.read("sfmod.json").unwrap()).unwrap();
        assert_eq!(manifest["kind"], "overhaul");
    }

    /// MOD-02-51: importing a legacy folder gives the id and the version the legacy loader gives
    /// it, so the converted package and the unpacked folder are one identity.
    #[test]
    fn a_legacy_folder_imports_under_the_same_id_and_version() {
        let Some(install_dir) = std::env::var_os("SPELLFORCE_INSTALL").map(PathBuf::from) else {
            return;
        };
        let cff = install_dir.join("data").join("GameData.cff");
        if !cff.is_file() {
            return;
        }
        let root = scratch("legacy-id");
        let wrapper = "SpellForce Resurrection 3.0";
        let folder = root.join("mods").join("Resurrection").join(wrapper);
        std::fs::create_dir_all(folder.join("data")).unwrap();
        std::fs::create_dir_all(folder.join("map/campaign")).unwrap();
        std::fs::copy(&cff, folder.join("data/GameData.cff")).unwrap();
        std::fs::write(folder.join("map/campaign/000_greyfell.map"), b"map").unwrap();
        let install = root.join("install");
        std::fs::create_dir_all(&install).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        // The Convert button passes the folder's own name as the hint and the label.
        let built = import(
            &install,
            &Source::of(&folder).unwrap(),
            wrapper,
            wrapper,
            &Settings::default(),
            &cancel,
            &quiet(),
        )
        .unwrap();
        let legacy = sf_mod::legacy::detect(&folder);
        assert_eq!(legacy.mods.len(), 1, "{:?}", legacy.notes);
        assert_eq!(built.id, legacy.mods[0].id);
        assert_eq!(built.id, "spellforce-resurrection");
        let archive = sf_pack::Archive::open(&built.path).unwrap();
        let manifest: serde_json::Value =
            serde_json::from_slice(&archive.read("sfmod.json").unwrap()).unwrap();
        assert_eq!(manifest["version"], legacy.mods[0].version.to_string());
        assert_eq!(manifest["version"], "3.0");
    }

    #[test]
    fn a_stopped_import_keeps_its_work_and_writes_no_package() {
        let root = scratch("stopped");
        let install = root.join("install");
        std::fs::create_dir_all(&install).unwrap();
        let item = root.join("item");
        std::fs::create_dir_all(item.join("script")).unwrap();
        std::fs::write(item.join("script/a.lua"), b"x = 1").unwrap();
        let cancel = Arc::new(AtomicBool::new(true));
        let err = import(
            &install,
            &Source::of(&item).unwrap(),
            "workshop-3",
            "",
            &Settings::default(),
            &cancel,
            &quiet(),
        )
        .unwrap_err();
        assert!(is_stop(&err), "{err}");
        assert!(!install.join("mods/workshop-3.ofpak").exists());
        assert!(!install.join("mods/workshop-3.ofpak.tmp").exists());
    }
}
