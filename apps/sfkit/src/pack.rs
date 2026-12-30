// SPDX-License-Identifier: GPL-3.0-or-later
//! `pack.build` and `pack.measure` (`docs/spec/ASSETS-04-PACK.md`).
//!
//! `pack.build` writes `<gamedata>/openforce.ofpak` from the curated game folder — its
//! `textures/`, `textures_hd/` (`.ktx2` only by default; the upscaler's `.png` working files are
//! 15 GB the game never reads), `models_hd/` and `faces/` — and, when asked, from the install's
//! loose files. The install is only read: its paks and files are never written.
//!
//! `pack.measure` answers the question the archive exists to answer, on this machine and this
//! folder: how many files, how many bytes, and what a read of them costs split into open, read
//! and decode. It is the measurement `docs/spec/ASSETS-04-PACK.md` records.

use crate::commands::{default_path, env_path, Context};
use serde_json::{json, Value};
use sf_assets::curated_textures::{stems_in_sources, TEXTURES_DIR, TEXTURES_HD_DIR};
use sf_assets::GamedataDir;
use sf_core::error::{Error, ErrorKind, R};
use sf_image::ktx2::Ktx2Image;
use sf_pack::{EntryInput, PackWriter, StreamInput};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// The families the packer reads from the game folder, in the order they are added.
pub const FAMILIES: [&str; 4] = [TEXTURES_DIR, TEXTURES_HD_DIR, "models_hd", "faces"];

/// Ceiling on the entries one build packs (a bounded allocation).
pub const MAX_PACK_ENTRIES: usize = 200_000;

/// The game folder a command works on. A caller that names none gets the environment's folder
/// only when it holds something to pack or measure: a machine with no curated data (the front
/// tests' scratch directory) is answered at once instead of reading a multi-gigabyte folder it
/// was never pointed at.
fn gamedata_root(params: &Value) -> R<GamedataDir> {
    let dir = match params.get("gamedata").and_then(Value::as_str) {
        Some(p) => GamedataDir::at(PathBuf::from(p)),
        None => GamedataDir::resolve()
            .ok_or_else(|| schema("no game folder: set OPENFORCE_GAMEDATA or LOCALAPPDATA"))?,
    };
    let holds_data = FAMILIES
        .iter()
        .any(|folder| dir.root().join(folder).is_dir());
    if !holds_data && !dir.has_archive() {
        return Err(schema(format!(
            "the game folder {} holds no textures, models or faces to pack; name one with \
             \"gamedata\"",
            dir.root().display()
        )));
    }
    Ok(dir)
}

fn schema(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Schema).context(message.into())
}

fn io(context: &str) -> impl Fn(std::io::Error) -> Error + '_ {
    move |e| {
        Error::new(ErrorKind::Io)
            .context(context.to_string())
            .context(e.to_string())
    }
}

/// Whether `name` is one the packer takes: no `.png` unless asked, no manifest and no log.
fn wanted(name: &str, include_png: bool) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".ktx2") {
        return true;
    }
    if lower.ends_with(".png") {
        return include_png;
    }
    // The models and faces families hold their own formats; everything but a manifest or a
    // log is content.
    !(lower.ends_with(".json") || lower.ends_with(".log") || lower.ends_with(".tmp"))
}

/// The files of `folder` under `root`, as `(entry name, path)`, sorted by name.
fn family_files(root: &Path, folder: &str, include_png: bool) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    let dir = root.join(folder);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase())
        else {
            continue;
        };
        if !wanted(&name, include_png) {
            continue;
        }
        out.push((format!("{folder}/{name}"), path));
    }
    out.sort();
    out
}

/// Whether a payload is already compressed by its own format: it is stored, not framed again.
fn already_compressed(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [
        ".ktx2", ".bik", ".mp3", ".ogg", ".png", ".jpg", ".zip", ".gz", ".zst",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
}

/// `pack.build`.
pub fn cmd_pack_build(_ctx: &Context, params: &Value) -> R<Value> {
    let gd = gamedata_root(params)?;
    let include_png = params.get("include_png").and_then(Value::as_bool) == Some(true);
    let out = match params.get("out").and_then(Value::as_str) {
        Some(p) => PathBuf::from(p),
        None => gd.archive_path(),
    };
    let started = Instant::now();
    // The cooked twins (`.ofm`, ASSETS-03-17) first: the loader takes a twin before its `.glb`, so
    // a pack must never carry a twin older than the model beside it.
    let models_hd = gd.root().join("models_hd");
    let cook = if models_hd.is_dir() {
        sf_render::cooked_mesh::cook_stale(&models_hd)?
    } else {
        sf_render::cooked_mesh::CookReport::default()
    };
    let mut writer = PackWriter::new();
    let mut per_family: Vec<(String, usize, u64)> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    for folder in FAMILIES {
        let files = family_files(gd.root(), folder, include_png);
        let mut bytes = 0u64;
        for (name, path) in &files {
            if writer.len() >= MAX_PACK_ENTRIES {
                return Err(Error::new(ErrorKind::Limit)
                    .context(format!("pack.build: more than {MAX_PACK_ENTRIES} entries")));
            }
            match std::fs::read(path) {
                Ok(data) => {
                    bytes = bytes.saturating_add(data.len() as u64);
                    writer.add(if already_compressed(name) {
                        EntryInput::stored(name.clone(), data)
                    } else {
                        EntryInput::new(name.clone(), data)
                    });
                }
                Err(e) => skipped.push(format!("{}: {e}", path.display())),
            }
        }
        per_family.push((folder.to_string(), files.len(), bytes));
    }
    let install_files = params.get("install").and_then(Value::as_bool) == Some(true);
    let mut install_packed = 0usize;
    if install_files {
        let root = default_path(
            params.get("install_root"),
            env_path("SPELLFORCE_INSTALL"),
            |r| r.join("game_data").join("gamefiles_shard"),
        );
        for (name, path) in install_loose_files(&root, params)? {
            if writer.len() >= MAX_PACK_ENTRIES {
                break;
            }
            match std::fs::read(&path) {
                Ok(data) => {
                    writer.add(EntryInput::new(format!("install/{name}"), data));
                    install_packed += 1;
                }
                Err(e) => skipped.push(format!("{}: {e}", path.display())),
            }
        }
    }
    let entries = writer.len();
    if entries == 0 {
        return Err(schema(
            "pack.build: nothing to pack (the game folder holds no textures, models or faces)",
        ));
    }
    let archive = writer.finish().map_err(|e| {
        Error::new(ErrorKind::Io)
            .context("pack.build: the archive could not be built")
            .context(e.to_string())
    })?;
    // A temporary name then a rename: a half-written archive never replaces a good one.
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent).map_err(io("pack.build: create the folder"))?;
    }
    let temp = out.with_extension("ofpak.tmp");
    std::fs::write(&temp, &archive).map_err(io("pack.build: write the archive"))?;
    std::fs::rename(&temp, &out).map_err(io("pack.build: replace the archive"))?;
    let archive_bytes = archive.len() as u64;
    let opened = sf_pack::Archive::open(&out).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("pack.build: {}", out.display()))
            .context(e.to_string())
    })?;
    let original = opened.original_bytes();
    let stored = opened.stored_bytes();
    let compressed = opened
        .entries()
        .iter()
        .filter(|e| e.compression == sf_pack::Compression::Zstd)
        .count();
    let mib = |b: u64| (b as f64 / 1_048_576.0 * 10.0).round() / 10.0;
    Ok(json!({
        "archive": out.display().to_string(),
        "entries": entries,
        "original_mib": mib(original),
        "stored_mib": mib(stored),
        "archive_mib": mib(archive_bytes),
        "ratio": if original > 0 { (stored as f64 / original as f64 * 1000.0).round() / 1000.0 } else { 1.0 },
        "zstd_entries": compressed,
        "stored_entries": entries - compressed,
        "families": per_family.iter().map(|(f, n, b)| json!({"folder": f, "files": n, "mib": mib(*b)})).collect::<Vec<_>>(),
        "install_entries": install_packed,
        "cooked": { "fresh": cook.fresh, "cooked": cook.cooked, "unreadable": cook.skipped, "removed": cook.removed },
        "skipped": skipped.iter().take(20).cloned().collect::<Vec<_>>(),
        "seconds": (started.elapsed().as_secs_f64() * 10.0).round() / 10.0,
    }))
}

/// The install's loose files (not its paks, which are already one file each): the trees the
/// game reads as many small files.
fn install_loose_files(root: &Path, params: &Value) -> R<Vec<(String, PathBuf)>> {
    let mut trees: Vec<String> = match params.get("install_trees").and_then(Value::as_array) {
        Some(list) => list
            .iter()
            .filter_map(Value::as_str)
            .map(|s| s.to_ascii_lowercase())
            .collect(),
        None => [
            "mesh",
            "script",
            "object",
            "skinning",
            "animation",
            "figure_template",
            "data",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect(),
    };
    trees.sort();
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    for tree in trees {
        let dir = root.join(&tree);
        if !dir.is_dir() {
            continue;
        }
        let mut files: Vec<PathBuf> = Vec::new();
        collect(&dir, &mut files, 0);
        files.sort();
        for path in files {
            let Ok(rel) = path.strip_prefix(root) else {
                continue;
            };
            out.push((
                rel.to_string_lossy()
                    .replace('\\', "/")
                    .to_ascii_lowercase(),
                path,
            ));
        }
    }
    Ok(out)
}

/// Every file below `dir`, bounded in depth so a junction loop cannot run away.
fn collect(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 8 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() {
            collect(&entry.path(), out, depth + 1);
        } else if ft.is_file() {
            out.push(entry.path());
        }
    }
}

/// One texture read: what it cost, split the way the archive's decision needs it.
#[derive(Default, Clone, Copy)]
struct ReadCost {
    files: u64,
    bytes: u64,
    open_nanos: u64,
    read_nanos: u64,
    decode_nanos: u64,
}

impl ReadCost {
    fn add(&mut self, other: ReadCost) {
        self.files = self.files.saturating_add(other.files);
        self.bytes = self.bytes.saturating_add(other.bytes);
        self.open_nanos = self.open_nanos.saturating_add(other.open_nanos);
        self.read_nanos = self.read_nanos.saturating_add(other.read_nanos);
        self.decode_nanos = self.decode_nanos.saturating_add(other.decode_nanos);
    }

    fn json(&self) -> Value {
        let ms = |n: u64| (n as f64 / 1e6 * 10.0).round() / 10.0;
        json!({
            "files": self.files,
            "mib": (self.bytes as f64 / 1_048_576.0 * 10.0).round() / 10.0,
            "open_ms": ms(self.open_nanos),
            "read_ms": ms(self.read_nanos),
            "decode_ms": ms(self.decode_nanos),
            "total_ms": ms(self.open_nanos.saturating_add(self.read_nanos).saturating_add(self.decode_nanos)),
        })
    }
}

/// Read every `.ktx2` of `folder` once, timing open, read and decode separately.
fn read_folder(root: &Path, folder: &str, decode: bool) -> ReadCost {
    let mut cost = ReadCost::default();
    let files = family_files(root, folder, false);
    for (_, path) in files {
        let opened = Instant::now();
        let Ok(mut file) = std::fs::File::open(&path) else {
            continue;
        };
        let open_nanos = opened.elapsed().as_nanos() as u64;
        let started = Instant::now();
        let mut bytes = Vec::new();
        use std::io::Read;
        if file.read_to_end(&mut bytes).is_err() {
            continue;
        }
        let read_nanos = started.elapsed().as_nanos() as u64;
        let started = Instant::now();
        if decode {
            let _ = Ktx2Image::parse(&bytes).map(|i| i.into_block_image());
        }
        let decode_nanos = started.elapsed().as_nanos() as u64;
        cost.add(ReadCost {
            files: 1,
            bytes: bytes.len() as u64,
            open_nanos,
            read_nanos,
            decode_nanos,
        });
    }
    cost
}

/// The archive's side: open once, then every entry read and decoded.
fn read_archive(path: &Path, decode: bool) -> R<ReadCost> {
    let opened = Instant::now();
    let archive = sf_pack::Archive::open(path).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("pack.measure: {}", path.display()))
            .context(e.to_string())
    })?;
    let open_nanos = opened.elapsed().as_nanos() as u64;
    let mut cost = ReadCost {
        open_nanos,
        ..Default::default()
    };
    // The way the game reads a folder: one batch, one handle, entries in index order (the
    // archive is written in that order, so the read runs front to back). Decode is timed per
    // entry, right after its read, as a loader that decodes what it just read does.
    let names: Vec<&str> = archive.entries().iter().map(|e| e.name.as_str()).collect();
    let mut reader = archive.open_reader().map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("pack.measure: {}", path.display()))
            .context(e.to_string())
    })?;
    for name in names {
        let started = Instant::now();
        let Ok(bytes) = reader.read(name) else {
            continue;
        };
        let read_nanos = started.elapsed().as_nanos() as u64;
        let started = Instant::now();
        if decode {
            let _ = Ktx2Image::parse(&bytes).map(|i| i.into_block_image());
        }
        let decode_nanos = started.elapsed().as_nanos() as u64;
        cost.add(ReadCost {
            files: 1,
            bytes: bytes.len() as u64,
            open_nanos: 0,
            read_nanos,
            decode_nanos,
        });
    }
    Ok(cost)
}

/// `pack.measure`: the folder and its archive, read twice each (the second pass is the warm
/// one), split into open, read and decode.
pub fn cmd_pack_measure(_ctx: &Context, params: &Value) -> R<Value> {
    let gd = gamedata_root(params)?;
    let root = gd.root().to_path_buf();
    let decode = params.get("decode").and_then(Value::as_bool) != Some(false);
    let archive_path = match params.get("archive").and_then(Value::as_str) {
        Some(p) => PathBuf::from(p),
        None => gd.archive_path(),
    };
    let sources = gd.sources();
    let mut families = Vec::new();
    for folder in FAMILIES {
        let files = family_files(&root, folder, true);
        let bytes: u64 = files
            .iter()
            .filter_map(|(_, p)| std::fs::metadata(p).ok().map(|m| m.len()))
            .sum();
        let stems = stems_in_sources(&sources, folder).len();
        families.push(json!({
            "folder": folder,
            "files": files.len(),
            "mib": (bytes as f64 / 1_048_576.0 * 10.0).round() / 10.0,
            "ktx2_stems": stems,
        }));
    }
    let cold_folder = read_folder(&root, TEXTURES_HD_DIR, decode);
    let warm_folder = read_folder(&root, TEXTURES_HD_DIR, decode);
    let mut out = json!({
        "gamedata": root.display().to_string(),
        "families": families,
        "archive": archive_path.display().to_string(),
        "archive_present": archive_path.is_file(),
        "folder_cold": cold_folder.json(),
        "folder_warm": warm_folder.json(),
    });
    if archive_path.is_file() {
        let cold = read_archive(&archive_path, decode)?;
        let warm = read_archive(&archive_path, decode)?;
        let size = std::fs::metadata(&archive_path)
            .map(|m| m.len())
            .unwrap_or(0);
        if let Some(obj) = out.as_object_mut() {
            obj.insert(
                "archive_mib".to_string(),
                json!((size as f64 / 1_048_576.0 * 10.0).round() / 10.0),
            );
            obj.insert("archive_cold".to_string(), cold.json());
            obj.insert("archive_warm".to_string(), warm.json());
        }
    }
    Ok(out)
}

/// The files below `dir` that a folder pack takes, as `(relative name, path)`, sorted by name.
/// `*.tmp`, `*.log` and (unless `include_png`) the upscaler's `*.png` working files stay out;
/// the folder's record (`manifest.json`) and every other file go in.
fn folder_files(dir: &Path, include_png: bool) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    collect_folder(dir, dir, &mut out, 0, include_png);
    out.sort();
    out
}

fn collect_folder(
    root: &Path,
    dir: &Path,
    out: &mut Vec<(String, PathBuf)>,
    depth: usize,
    include_png: bool,
) {
    if depth > 8 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() {
            collect_folder(root, &path, out, depth + 1, include_png);
            continue;
        }
        if !ft.is_file() {
            continue;
        }
        let lower = path
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if lower.ends_with(".tmp") || lower.ends_with(".log") {
            continue;
        }
        if lower.ends_with(".png") && !include_png {
            continue;
        }
        let Ok(relative) = path.strip_prefix(root) else {
            continue;
        };
        out.push((
            relative
                .to_string_lossy()
                .replace('\\', "/")
                .to_ascii_lowercase(),
            path,
        ));
    }
}

/// `pack.folder`: pack one game folder into a single `.ofpak` (`<as>/<file>` names), with the
/// folder's own record inside - the form a ready-made or lane-built pack has (`docs/HRT.md`).
///
/// `pack.build` writes the folder's whole archive (`openforce.ofpak`) from the four curated
/// families and deliberately leaves the manifests out; a *folder pack* is the one the setup
/// seals (`<folder>.ofpak`, record travelling inside, ASSETS-04-PACK-8), and this is its
/// command-line form. Every payload is streamed from disk (stored when its format is already
/// compressed, zstd otherwise), the result is verified entry by entry, and only then renamed
/// over `out`: a failure leaves an existing pack untouched.
pub fn cmd_pack_folder(_ctx: &Context, params: &Value) -> R<Value> {
    let folder = params
        .get("folder")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .ok_or_else(|| schema("pack.folder: name the folder to pack with \"folder\""))?;
    if !folder.is_dir() {
        return Err(schema(format!(
            "pack.folder: {} is not a folder",
            folder.display()
        )));
    }
    let as_name = match params.get("as").and_then(Value::as_str) {
        Some(name) => name.trim_matches(['/', '\\']).to_ascii_lowercase(),
        None => folder
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default(),
    };
    if as_name.is_empty() || as_name.contains(['/', '\\']) {
        return Err(schema(
            "pack.folder: \"as\" must be one entry prefix (the folder's name, not a path)",
        ));
    }
    let include_png = params.get("include_png").and_then(Value::as_bool) == Some(true);
    let out = match params.get("out").and_then(Value::as_str) {
        Some(path) => PathBuf::from(path),
        None => folder.with_extension(sf_pack::PACK_EXTENSION),
    };
    let started = Instant::now();
    let files = folder_files(&folder, include_png);
    if files.is_empty() {
        return Err(schema(format!(
            "pack.folder: {} holds nothing to pack",
            folder.display()
        )));
    }
    let mut inputs: Vec<StreamInput> = Vec::with_capacity(files.len());
    let mut by_extension: std::collections::BTreeMap<String, (usize, u64)> = Default::default();
    for (relative, path) in &files {
        let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        let extension = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_else(|| "(none)".to_string());
        let slot = by_extension.entry(extension).or_insert((0, 0));
        slot.0 += 1;
        slot.1 = slot.1.saturating_add(size);
        inputs.push(StreamInput::new(format!("{as_name}/{relative}"), path));
    }
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent).map_err(io("pack.folder: create the folder"))?;
    }
    let temp = out.with_extension("ofpak.tmp");
    let _ = std::fs::remove_file(&temp);
    let mut packed_bytes = 0u64;
    let mut last_report = 0u64;
    let packed = sf_pack::pack_files(&temp, inputs.clone(), &mut |n| {
        packed_bytes = packed_bytes.saturating_add(n);
        if packed_bytes.saturating_sub(last_report) >= 512 * 1024 * 1024 {
            last_report = packed_bytes;
            eprintln!(
                "[pack.folder] packed {:.1} GiB",
                packed_bytes as f64 / 1_073_741_824.0
            );
        }
        true
    })
    .map_err(|e| {
        let _ = std::fs::remove_file(&temp);
        Error::new(ErrorKind::Io)
            .context("pack.folder: the archive could not be built")
            .context(e.to_string())
    })?;
    let mut verified_bytes = 0u64;
    sf_pack::verify_files(&temp, &inputs, &mut |n| {
        verified_bytes = verified_bytes.saturating_add(n);
        true
    })
    .map_err(|e| {
        let _ = std::fs::remove_file(&temp);
        Error::new(ErrorKind::Io)
            .context("pack.folder: an entry did not verify; the pack was not installed")
            .context(e.to_string())
    })?;
    std::fs::rename(&temp, &out).map_err(|e| {
        let _ = std::fs::remove_file(&temp);
        Error::new(ErrorKind::Io)
            .context(format!("pack.folder: replace {}", out.display()))
            .context(e.to_string())
    })?;
    let archive_bytes = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
    let original: u64 = packed.entries.iter().map(|e| e.original_size).sum();
    let stored: u64 = packed.entries.iter().map(|e| e.stored_size).sum();
    let zstd_entries = packed
        .entries
        .iter()
        .filter(|e| e.compression == sf_pack::Compression::Zstd)
        .count();
    let mib = |b: u64| (b as f64 / 1_048_576.0 * 10.0).round() / 10.0;
    Ok(json!({
        "pack": out.display().to_string(),
        "folder": folder.display().to_string(),
        "prefix": as_name,
        "entries": packed.entries.len(),
        "original_mib": mib(original),
        "stored_mib": mib(stored),
        "archive_mib": mib(archive_bytes),
        "zstd_entries": zstd_entries,
        "stored_entries": packed.entries.len() - zstd_entries,
        "verified_bytes": verified_bytes,
        "by_extension": by_extension
            .iter()
            .map(|(ext, (files, bytes))| json!({"extension": ext, "files": files, "mib": mib(*bytes)}))
            .collect::<Vec<_>>(),
        "seconds": (started.elapsed().as_secs_f64() * 10.0).round() / 10.0,
    }))
}

/// `pack.patch`: change one `.ofpak` without unpacking it (`ASSETS-04-PACK-12`).
///
/// The archive has no in-place append, so a change is a rewrite: every kept entry's payload is
/// copied as a byte range (a stored texture is never inflated or recompressed), the entries in
/// `remove` are left out, the files in `replace` are framed as the packer frames them, and the
/// new index is written after them. The result is verified entry by entry (size and crc32) and a
/// temporary beside the target is renamed over it only then, so a stop or a failure leaves the
/// pack exactly as it was. `out` writes a patched copy instead of changing the pack.
pub fn cmd_pack_patch(_ctx: &Context, params: &Value) -> R<Value> {
    let pack = params
        .get("pack")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .ok_or_else(|| schema("pack.patch: name the archive to patch with \"pack\""))?;
    if !pack.is_file() {
        return Err(schema(format!(
            "pack.patch: {} is not a file",
            pack.display()
        )));
    }
    let out = params.get("out").and_then(Value::as_str).map(PathBuf::from);
    let mut plan = sf_pack::PatchPlan::new();
    if let Some(list) = params.get("remove") {
        let list = list
            .as_array()
            .ok_or_else(|| schema("pack.patch: \"remove\" is a list of archive entry names"))?;
        for item in list {
            let name = item.as_str().ok_or_else(|| {
                schema("pack.patch: every \"remove\" entry is an archive entry name")
            })?;
            plan.remove(name);
        }
    }
    if let Some(list) = params.get("replace") {
        let list = list.as_array().ok_or_else(|| {
            schema("pack.patch: \"replace\" is a list of {\"name\": ..., \"file\": ...} objects")
        })?;
        for item in list {
            let name = item.get("name").and_then(Value::as_str).ok_or_else(|| {
                schema("pack.patch: every replacement needs \"name\", the entry it writes")
            })?;
            let file = item.get("file").and_then(Value::as_str).ok_or_else(|| {
                schema("pack.patch: every replacement needs \"file\", the bytes it writes")
            })?;
            plan.replace(name, file);
        }
    }
    // `replace_dir`: every file of a folder written as `<prefix><file name>`, so a whole family of
    // entries (a tier's `_n` maps, say) is replaced without listing each on the command line.
    // `prune` removes the archive's entries under the prefix that the folder no longer holds.
    if let Some(spec) = params.get("replace_dir") {
        let prefix = spec
            .get("prefix")
            .and_then(Value::as_str)
            .ok_or_else(|| schema("pack.patch: \"replace_dir\" needs \"prefix\""))?;
        let folder = spec
            .get("folder")
            .and_then(Value::as_str)
            .map(PathBuf::from)
            .ok_or_else(|| schema("pack.patch: \"replace_dir\" needs \"folder\""))?;
        let mut files: Vec<PathBuf> = std::fs::read_dir(&folder)
            .map_err(|e| {
                Error::new(ErrorKind::Io)
                    .context(format!("pack.patch: read {}: {e}", folder.display()))
            })?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file())
            .collect();
        files.sort();
        let mut held: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        for path in &files {
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            held.insert(format!("{prefix}{name}"));
            plan.replace(format!("{prefix}{name}"), path);
        }
        if spec.get("prune").and_then(Value::as_bool) == Some(true) {
            // `prune_suffix` narrows the sweep to one family (a tier's `_n.ktx2` maps): an entry
            // under the prefix with that suffix that the folder does not hold is removed.
            let suffix = spec
                .get("prune_suffix")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let archive = sf_pack::Archive::open(&pack).map_err(|e| {
                Error::new(ErrorKind::Io)
                    .context(format!("pack.patch: {}", pack.display()))
                    .context(e.to_string())
            })?;
            for entry in archive.entries() {
                if entry.name.starts_with(prefix)
                    && entry.name.ends_with(suffix)
                    && !held.contains(&entry.name)
                {
                    plan.remove(entry.name.clone());
                }
            }
        }
    }
    if plan.is_empty() {
        return Err(schema(
            "pack.patch: name at least one entry to remove or one file to replace",
        ));
    }
    plan.allow_missing = params.get("allow_missing").and_then(Value::as_bool) == Some(true);
    let started = Instant::now();
    let mut bytes = 0u64;
    let mut last_report = 0u64;
    let report = sf_pack::patch_archive(&pack, &plan, out.as_deref(), &mut |n| {
        bytes = bytes.saturating_add(n);
        if bytes.saturating_sub(last_report) >= 512 * 1024 * 1024 {
            last_report = bytes;
            eprintln!(
                "[pack.patch] {:.1} GiB copied, written and checked",
                bytes as f64 / 1_073_741_824.0
            );
        }
        true
    })
    .map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("pack.patch: {}", pack.display()))
            .context(e.to_string())
    })?;
    let target = out.as_ref().unwrap_or(&pack);
    let mib = |b: u64| (b as f64 / 1_048_576.0 * 10.0).round() / 10.0;
    Ok(json!({
        "pack": pack.display().to_string(),
        "out": target.display().to_string(),
        "entries": report.entries,
        "removed": report.removed,
        "replaced": report.replaced,
        "added": report.added,
        "missing": report.missing,
        "archive_mib": mib(report.archive_bytes),
        "copied_mib": mib(report.copied_bytes),
        "written_mib": mib(report.written_bytes),
        "verified_entries": report.verified_entries,
        "verified_mib": mib(report.verified_bytes),
        "seconds": (started.elapsed().as_secs_f64() * 10.0).round() / 10.0,
    }))
}

/// The archive a pack command works on, or why the call named none.
fn pack_file(params: &Value, cmd: &str) -> R<PathBuf> {
    let pack = params
        .get("pack")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .ok_or_else(|| schema(format!("{cmd}: name the archive with \"pack\"")))?;
    if !pack.is_file() {
        return Err(schema(format!("{cmd}: {} is not a file", pack.display())));
    }
    Ok(pack)
}

fn open_pack(pack: &Path, cmd: &str) -> R<sf_pack::Archive> {
    sf_pack::Archive::open(pack).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("{cmd}: {}", pack.display()))
            .context(e.to_string())
    })
}

fn compression_word(compression: sf_pack::Compression) -> &'static str {
    match compression {
        sf_pack::Compression::Stored => "stored",
        sf_pack::Compression::Zstd => "zstd",
    }
}

fn patch_outcome(
    pack: &Path,
    target: &Path,
    report: &sf_pack::PatchReport,
    started: Instant,
) -> Value {
    let mib = |b: u64| (b as f64 / 1_048_576.0 * 10.0).round() / 10.0;
    json!({
        "pack": pack.display().to_string(),
        "out": target.display().to_string(),
        "entries": report.entries,
        "removed": report.removed,
        "replaced": report.replaced,
        "added": report.added,
        "missing": report.missing,
        "archive_mib": mib(report.archive_bytes),
        "copied_mib": mib(report.copied_bytes),
        "written_mib": mib(report.written_bytes),
        "verified_entries": report.verified_entries,
        "verified_mib": mib(report.verified_bytes),
        "seconds": (started.elapsed().as_secs_f64() * 10.0).round() / 10.0,
    })
}

/// `pack.list`: every entry of an archive — name, compression, sizes and the crc32 a read is
/// checked against — newest layout first in the report, `zip_readable` saying whether a ZIP
/// reader finds a central directory at the file's end (`docs/FORMATS.md` §7A). `prefix` keeps
/// only the entries under it.
pub fn cmd_pack_list(_ctx: &Context, params: &Value) -> R<Value> {
    let pack = pack_file(params, "pack.list")?;
    let prefix = params
        .get("prefix")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    let archive = open_pack(&pack, "pack.list")?;
    let mut rows: Vec<Value> = Vec::new();
    let mut original = 0u64;
    let mut stored = 0u64;
    for entry in archive.entries() {
        if !prefix.is_empty() && !entry.name.starts_with(&prefix) {
            continue;
        }
        original = original.saturating_add(entry.original_size);
        stored = stored.saturating_add(entry.stored_size);
        rows.push(json!({
            "name": entry.name,
            "compression": compression_word(entry.compression),
            "original_bytes": entry.original_size,
            "stored_bytes": entry.stored_size,
            "crc32": format!("{:08x}", entry.crc32),
        }));
    }
    Ok(json!({
        "pack": pack.display().to_string(),
        "entries": rows,
        "count": rows.len(),
        "archive_entries": archive.entries().len(),
        "original_bytes": original,
        "stored_bytes": stored,
        "file_bytes": archive.file_len(),
        "zip_readable": sf_pack::file_has_zip_directory(&pack),
    }))
}

/// `pack.verify`: open the pack and read every entry back through its crc32 (the check the
/// game itself makes per read), then — with `require_zip` — require the ZIP side a ZIP reader
/// finds to list the same entries at the same sizes. A legacy pack with no ZIP directory
/// verifies as an OFPACK and reports `zip_readable: false`.
pub fn cmd_pack_verify(_ctx: &Context, params: &Value) -> R<Value> {
    let pack = pack_file(params, "pack.verify")?;
    let archive = open_pack(&pack, "pack.verify")?;
    let require_zip = params.get("require_zip").and_then(Value::as_bool) == Some(true);
    let mut verified: u64 = 0;
    {
        let mut reader = archive.open_reader().map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("pack.verify: {}", pack.display()))
                .context(e.to_string())
        })?;
        for entry in archive.entries() {
            let bytes = reader.read(&entry.name).map_err(|e| {
                Error::new(ErrorKind::Io)
                    .context(format!("pack.verify: {}: {}", pack.display(), entry.name))
                    .context(e.to_string())
            })?;
            verified = verified.saturating_add(bytes.len() as u64);
        }
    }
    let zip_readable = sf_pack::file_has_zip_directory(&pack);
    let mut zip_entries = 0usize;
    if zip_readable {
        let mut zip = sf_pack::zip::Zip::open(&pack).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("pack.verify: ZIP directory of {}", pack.display()))
                .context(e.to_string())
        })?;
        zip_entries = zip.members.len();
        let agree = zip.members.len() == archive.entries().len()
            && zip
                .members
                .iter()
                .zip(archive.entries())
                .all(|(member, entry)| {
                    member.name == entry.name && member.size == entry.original_size
                });
        if !agree {
            return Err(Error::new(ErrorKind::Parse).context(format!(
                "pack.verify: {}: the ZIP directory does not list the entries the OFPACK index does",
                pack.display()
            )));
        }
        // One zstd member through the ZIP reader, as a ZIP reader would read it.
        if let Some(member) = zip.members.iter().find(|m| m.method == 93).cloned() {
            let bytes = zip.read(&member).map_err(|e| {
                Error::new(ErrorKind::Io)
                    .context(format!("pack.verify: ZIP read of {}", member.name))
                    .context(e.to_string())
            })?;
            if bytes.len() as u64 != member.size {
                return Err(Error::new(ErrorKind::Parse).context(format!(
                    "pack.verify: ZIP read of {} disagrees with its recorded size",
                    member.name
                )));
            }
        }
    } else if require_zip {
        return Err(schema(format!(
            "pack.verify: {} has no ZIP directory (a pack written before the ZIP side, or a truncated trailer); repack or patch it to gain one",
            pack.display()
        )));
    }
    Ok(json!({
        "pack": pack.display().to_string(),
        "entries": archive.entries().len(),
        "original_bytes": archive.original_bytes(),
        "stored_bytes": archive.stored_bytes(),
        "file_bytes": archive.file_len(),
        "verified_bytes": verified,
        "zip_readable": zip_readable,
        "zip_entries": zip_entries,
    }))
}

/// `pack.extract`: write entries of a pack (all of them, or the `entries` named) under `out`,
/// keeping their archive names as paths. Every destination is checked before the first file is
/// written, and an existing file is refused unless `overwrite` is true.
pub fn cmd_pack_extract(_ctx: &Context, params: &Value) -> R<Value> {
    let pack = pack_file(params, "pack.extract")?;
    let out = params
        .get("out")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .ok_or_else(|| schema("pack.extract: name the folder to extract into with \"out\""))?;
    let overwrite = params.get("overwrite").and_then(Value::as_bool) == Some(true);
    let archive = open_pack(&pack, "pack.extract")?;
    let wanted: Option<Vec<String>> = match params.get("entries") {
        Some(list) => {
            let list = list
                .as_array()
                .ok_or_else(|| schema("pack.extract: \"entries\" is a list of entry names"))?;
            let mut names: Vec<String> = Vec::with_capacity(list.len());
            for item in list {
                names.push(
                    item.as_str()
                        .ok_or_else(|| schema("pack.extract: every entry is a name"))?
                        .to_string(),
                );
            }
            Some(names)
        }
        None => None,
    };
    let chosen: Vec<sf_pack::ArchiveEntry> = match &wanted {
        Some(names) => {
            let mut picked = Vec::with_capacity(names.len());
            for name in names {
                match archive.entry(name) {
                    Some(entry) => picked.push(entry.clone()),
                    None => {
                        return Err(Error::new(ErrorKind::Io).context(format!(
                            "pack.extract: {} holds no entry '{name}'",
                            pack.display()
                        )));
                    }
                }
            }
            picked
        }
        None => archive.entries().to_vec(),
    };
    // Every destination first: inside `out`, and not already there (unless overwrite).
    let mut jobs: Vec<(sf_pack::ArchiveEntry, PathBuf)> = Vec::with_capacity(chosen.len());
    for entry in &chosen {
        let mut dest = out.clone();
        for part in entry.name.split('/') {
            if part.is_empty() || part == "." || part == ".." {
                return Err(schema(format!(
                    "pack.extract: entry '{}' is not a safe path",
                    entry.name
                )));
            }
            dest.push(part);
        }
        if dest.exists() && !overwrite {
            return Err(schema(format!(
                "pack.extract: {} already exists (set \"overwrite\": true to replace it)",
                dest.display()
            )));
        }
        jobs.push((entry.clone(), dest));
    }
    let mut extracted: Vec<String> = Vec::with_capacity(jobs.len());
    let mut bytes = 0u64;
    let mut reader = archive.open_reader().map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("pack.extract: {}", pack.display()))
            .context(e.to_string())
    })?;
    for (entry, dest) in &jobs {
        let data = reader.read(&entry.name).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("pack.extract: {}: {}", pack.display(), entry.name))
                .context(e.to_string())
        })?;
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(io("pack.extract: create the folder"))?;
        }
        std::fs::write(dest, &data).map_err(io("pack.extract: write the entry"))?;
        bytes = bytes.saturating_add(data.len() as u64);
        extracted.push(entry.name.clone());
    }
    Ok(json!({
        "pack": pack.display().to_string(),
        "out": out.display().to_string(),
        "extracted": extracted,
        "count": jobs.len(),
        "bytes": bytes,
    }))
}

/// `pack.add`: write entries into a pack from files (`files`: {\"name\",\"file\"} objects), the
/// add-or-replace half of `pack.patch` on its own. The result is verified entry by entry and a
/// temporary beside the target is renamed over it only then; `out` writes a patched copy.
pub fn cmd_pack_add(_ctx: &Context, params: &Value) -> R<Value> {
    let pack = pack_file(params, "pack.add")?;
    let files = params
        .get("files")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            schema("pack.add: \"files\" is a list of {\"name\": ..., \"file\": ...} objects")
        })?;
    if files.is_empty() {
        return Err(schema(
            "pack.add: name at least one file to add with \"files\"",
        ));
    }
    let mut plan = sf_pack::PatchPlan::new();
    for item in files {
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| schema("pack.add: every file needs \"name\", the entry it writes"))?;
        let file = item
            .get("file")
            .and_then(Value::as_str)
            .ok_or_else(|| schema("pack.add: every file needs \"file\", the bytes it writes"))?;
        plan.replace(name, file);
    }
    let out = params.get("out").and_then(Value::as_str).map(PathBuf::from);
    let started = Instant::now();
    let report =
        sf_pack::patch_archive(&pack, &plan, out.as_deref(), &mut |_| true).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("pack.add: {}", pack.display()))
                .context(e.to_string())
        })?;
    Ok(patch_outcome(
        &pack,
        out.as_ref().unwrap_or(&pack),
        &report,
        started,
    ))
}

/// `pack.remove`: drop entries from a pack (the remove half of `pack.patch` on its own). The
/// result is verified entry by entry and a temporary beside the target is renamed over it only
/// then; `out` writes a patched copy, `allow_missing` reports an absent name instead of
/// refusing it.
pub fn cmd_pack_remove(_ctx: &Context, params: &Value) -> R<Value> {
    let pack = pack_file(params, "pack.remove")?;
    let remove = params
        .get("remove")
        .and_then(Value::as_array)
        .ok_or_else(|| schema("pack.remove: \"remove\" is a list of archive entry names"))?;
    if remove.is_empty() {
        return Err(schema("pack.remove: name at least one entry to remove"));
    }
    let mut plan = sf_pack::PatchPlan::new();
    for item in remove {
        let name = item.as_str().ok_or_else(|| {
            schema("pack.remove: every \"remove\" entry is an archive entry name")
        })?;
        plan.remove(name);
    }
    plan.allow_missing = params.get("allow_missing").and_then(Value::as_bool) == Some(true);
    let out = params.get("out").and_then(Value::as_str).map(PathBuf::from);
    let started = Instant::now();
    let report =
        sf_pack::patch_archive(&pack, &plan, out.as_deref(), &mut |_| true).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("pack.remove: {}", pack.display()))
                .context(e.to_string())
        })?;
    Ok(patch_outcome(
        &pack,
        out.as_ref().unwrap_or(&pack),
        &report,
        started,
    ))
}

/// `pack.export-zip`: a plain ZIP of a pack's entries for readers that know neither OFPACK nor
/// zstd-in-ZIP — stored entries as stored, zstd entries inflated and deflated. Written to a
/// temporary beside `out` and renamed over it. For a pack the current writers wrote this is a
/// conversion of convenience (the pack itself already opens in 7-Zip); for a legacy pack it is
/// the way in.
pub fn cmd_pack_export_zip(_ctx: &Context, params: &Value) -> R<Value> {
    use std::io::Write as _;
    let pack = pack_file(params, "pack.export-zip")?;
    let out = params
        .get("out")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .ok_or_else(|| schema("pack.export-zip: name the ZIP to write with \"out\""))?;
    let archive = open_pack(&pack, "pack.export-zip")?;
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent).map_err(io("pack.export-zip: create the folder"))?;
    }
    let temp = out.with_extension("zip.tmp");
    let _ = std::fs::remove_file(&temp);
    let result = (|| -> R<u64> {
        let file = std::fs::File::create(&temp).map_err(io("pack.export-zip: create the ZIP"))?;
        let mut writer = sf_pack::ZipWriter::new(std::io::BufWriter::new(file));
        let mut reader = archive.open_reader().map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("pack.export-zip: {}", pack.display()))
                .context(e.to_string())
        })?;
        for entry in archive.entries() {
            let original = reader.read(&entry.name).map_err(|e| {
                Error::new(ErrorKind::Io)
                    .context(format!(
                        "pack.export-zip: {}: {}",
                        pack.display(),
                        entry.name
                    ))
                    .context(e.to_string())
            })?;
            let (method, payload): (u16, Vec<u8>) = match entry.compression {
                sf_pack::Compression::Stored => (sf_pack::polyglot::METHOD_STORED, original),
                sf_pack::Compression::Zstd => {
                    let mut enc = flate2::write::DeflateEncoder::new(
                        Vec::new(),
                        flate2::Compression::default(),
                    );
                    enc.write_all(&original)
                        .map_err(io("pack.export-zip: deflate"))?;
                    let deflated = enc.finish().map_err(io("pack.export-zip: deflate"))?;
                    (sf_pack::polyglot::METHOD_DEFLATE, deflated)
                }
            };
            writer
                .entry(
                    &entry.name,
                    method,
                    entry.crc32,
                    entry.original_size,
                    &payload,
                )
                .map_err(|e| {
                    Error::new(ErrorKind::Io)
                        .context(format!("pack.export-zip: {}", out.display()))
                        .context(e.to_string())
                })?;
        }
        writer.finish().map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("pack.export-zip: {}", out.display()))
                .context(e.to_string())
        })?;
        std::fs::metadata(&temp)
            .map(|m| m.len())
            .map_err(io("pack.export-zip: stat the ZIP"))
    })();
    let zip_bytes = match result {
        Ok(bytes) => bytes,
        Err(e) => {
            let _ = std::fs::remove_file(&temp);
            return Err(e);
        }
    };
    std::fs::rename(&temp, &out).map_err(io("pack.export-zip: replace the ZIP"))?;
    Ok(json!({
        "pack": pack.display().to_string(),
        "out": out.display().to_string(),
        "entries": archive.entries().len(),
        "original_bytes": archive.original_bytes(),
        "zip_bytes": zip_bytes,
    }))
}

/// `pack.from-zip`: an ordinary ZIP (stored, deflate or zstd members) packed as an `.ofpak`,
/// optionally under a `prefix` (`textures_hd/`). The in-memory packer's form: a mod-sized
/// archive, written to a temporary beside `out` and renamed over it.
pub fn cmd_pack_from_zip(_ctx: &Context, params: &Value) -> R<Value> {
    let zip_path = params
        .get("zip")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .ok_or_else(|| schema("pack.from-zip: name the ZIP to pack with \"zip\""))?;
    if !zip_path.is_file() {
        return Err(schema(format!(
            "pack.from-zip: {} is not a file",
            zip_path.display()
        )));
    }
    let out = params
        .get("out")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .ok_or_else(|| schema("pack.from-zip: name the .ofpak to write with \"out\""))?;
    let prefix = params
        .get("prefix")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim_end_matches(['/', '\\'])
        .to_ascii_lowercase();
    let mut zip = sf_pack::zip::Zip::open(&zip_path).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("pack.from-zip: {}", zip_path.display()))
            .context(e.to_string())
    })?;
    let members = zip.members.clone();
    let mut writer = PackWriter::new();
    let mut original: u64 = 0;
    for member in &members {
        if member.is_dir() {
            continue;
        }
        let Some(name) = sf_pack::format::normalise_name(&member.name) else {
            return Err(schema(format!(
                "pack.from-zip: '{}' names no entry",
                member.name
            )));
        };
        let full = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let bytes = zip.read(member).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!(
                    "pack.from-zip: {}: {}",
                    zip_path.display(),
                    member.name
                ))
                .context(e.to_string())
        })?;
        original = original.saturating_add(bytes.len() as u64);
        writer.add(EntryInput::new(full, bytes));
    }
    let entries = writer.len();
    let archive = writer.finish().map_err(|e| {
        Error::new(ErrorKind::Io)
            .context("pack.from-zip: the archive could not be built")
            .context(e.to_string())
    })?;
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent).map_err(io("pack.from-zip: create the folder"))?;
    }
    let temp = out.with_extension("ofpak.tmp");
    std::fs::write(&temp, &archive).map_err(io("pack.from-zip: write the archive"))?;
    std::fs::rename(&temp, &out).map_err(io("pack.from-zip: replace the archive"))?;
    Ok(json!({
        "zip": zip_path.display().to_string(),
        "out": out.display().to_string(),
        "prefix": prefix,
        "entries": entries,
        "original_bytes": original,
        "archive_bytes": archive.len(),
        "zip_readable": true,
    }))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn the_packer_takes_ktx2_and_refuses_the_upscaler_working_files() {
        assert!(wanted("grass.ktx2", false));
        assert!(!wanted("grass.png", false));
        assert!(wanted("grass.png", true));
        assert!(!wanted("manifest.json", true));
        assert!(!wanted("upscale.log", true));
        assert!(wanted("house.glb", false));
        assert!(wanted("head.facerig", false));
    }

    #[test]
    fn already_compressed_formats_are_stored() {
        assert!(already_compressed("textures_hd/grass.ktx2"));
        assert!(already_compressed("videos/intro.bik"));
        assert!(!already_compressed("mesh/house.msb"));
        assert!(!already_compressed("script/sql_item.lua"));
    }

    #[test]
    fn a_folder_packs_and_measures() {
        let root = std::env::temp_dir().join(format!("of-pack-cmd-{}", std::process::id()));
        let gd = GamedataDir::at(&root);
        std::fs::create_dir_all(gd.textures_hd_dir()).unwrap();
        std::fs::write(gd.hd_texture("grass"), vec![3u8; 2048]).unwrap();
        std::fs::write(gd.textures_hd_dir().join("grass.png"), b"png").unwrap();
        std::fs::write(gd.textures_hd_dir().join("manifest.json"), b"{}").unwrap();
        let ctx = Context::new_cli(&root);
        // The folder is named explicitly: `GamedataDir::resolve` reads the environment, which a
        // test must not depend on.
        let folder = json!({ "gamedata": root.to_string_lossy() });
        let report = cmd_pack_build(&ctx, &folder).unwrap();
        assert_eq!(report["entries"], 1);
        assert!(gd.archive_path().is_file());
        let measured = cmd_pack_measure(&ctx, &folder).unwrap();
        assert_eq!(measured["archive_present"], true);
        assert_eq!(measured["archive_warm"]["files"], 1);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A one-submesh model of `n` vertices in a fan.
    fn model(n: u32) -> sf_assets::gltf::HdMesh {
        use sf_assets::gltf::{HdMesh, HdSubMesh, HdVertex};
        let vertices = (0..n)
            .map(|i| HdVertex {
                position: [i as f32, (i % 2) as f32, 0.0],
                normal: [0.0, 0.0, 1.0],
                uv: [0.0, 0.0],
            })
            .collect();
        HdMesh {
            submeshes: vec![HdSubMesh {
                vertices,
                indices: (1..n - 1).flat_map(|i| [0, i, i + 1]).collect(),
                texture: None,
                skin: None,
                file: None,
            }],
            bones: Vec::new(),
            bounds: ([0.0; 3], [n as f32 - 1.0, 1.0, 0.0]),
        }
    }

    #[test]
    fn a_folder_pack_carries_its_record_and_verifies() {
        let root = std::env::temp_dir().join(format!("of-pack-folder-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let folder = root.join("textures_hd");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("grass.ktx2"), vec![7u8; 2048]).unwrap();
        std::fs::write(
            folder.join("manifest.json"),
            b"{\"version\":1,\"entries\":{}}",
        )
        .unwrap();
        std::fs::write(folder.join("grass.png"), b"png").unwrap();
        std::fs::write(folder.join("half.tmp"), b"tmp").unwrap();
        let out = root.join("hrt-test.ofpak");
        let ctx = Context::new_cli(&root);
        let report = cmd_pack_folder(
            &ctx,
            &json!({
                "folder": folder.to_string_lossy(),
                "as": "textures_hd",
                "out": out.to_string_lossy(),
            }),
        )
        .unwrap();
        assert_eq!(report["entries"], 2, "the texture and the record");
        let record = b"{\"version\":1,\"entries\":{}}";
        assert_eq!(report["verified_bytes"], 2048 + record.len());
        let archive = sf_pack::Archive::open(&out).unwrap();
        assert_eq!(
            archive.read("textures_hd/grass.ktx2").unwrap(),
            vec![7u8; 2048]
        );
        assert_eq!(archive.read("textures_hd/manifest.json").unwrap(), record);
        assert!(!archive.contains("textures_hd/grass.png"));
        assert!(!archive.contains("textures_hd/half.tmp"));
        assert!(!out.with_extension("ofpak.tmp").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_folder_pack_refuses_an_empty_folder_and_a_path_prefix() {
        let root = std::env::temp_dir().join(format!("of-pack-empty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let folder = root.join("textures_hd");
        std::fs::create_dir_all(&folder).unwrap();
        let ctx = Context::new_cli(&root);
        assert!(cmd_pack_folder(
            &ctx,
            &json!({ "folder": folder.to_string_lossy(), "out": root.join("x.ofpak").to_string_lossy() })
        )
        .is_err());
        std::fs::write(folder.join("a.ktx2"), vec![1u8; 64]).unwrap();
        assert!(cmd_pack_folder(
            &ctx,
            &json!({
                "folder": folder.to_string_lossy(),
                "as": "a/b",
                "out": root.join("x.ofpak").to_string_lossy(),
            })
        )
        .is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_pack_patch_drops_and_replaces_and_reads_back() {
        let root = std::env::temp_dir().join(format!("of-pack-patch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mut writer = sf_pack::PackWriter::new();
        writer.add(sf_pack::EntryInput::stored(
            "textures_hd/a.ktx2",
            vec![1u8; 2048],
        ));
        writer.add(sf_pack::EntryInput::new(
            "textures_hd/notes.txt",
            b"a note ".repeat(64),
        ));
        writer.add(sf_pack::EntryInput::stored(
            "textures_hd/b.ktx2",
            vec![2u8; 2048],
        ));
        let pack = root.join("textures_hd.ofpak");
        std::fs::write(&pack, writer.finish().unwrap()).unwrap();
        std::fs::write(root.join("b.ktx2"), vec![3u8; 1024]).unwrap();
        let replacement = root.join("b.ktx2");
        let ctx = Context::new_cli(&root);
        let report = cmd_pack_patch(
            &ctx,
            &json!({
                "pack": pack.to_string_lossy(),
                "remove": ["textures_hd/a.ktx2"],
                "replace": [{"name": "textures_hd/b.ktx2", "file": replacement.to_string_lossy()}],
            }),
        )
        .unwrap();
        assert_eq!(report["entries"], 2);
        assert_eq!(report["removed"], 1);
        assert_eq!(report["replaced"], 1);
        assert_eq!(report["added"], 0);
        assert_eq!(report["verified_entries"], 2);
        let archive = sf_pack::Archive::open(&pack).unwrap();
        assert!(!archive.contains("textures_hd/a.ktx2"));
        assert_eq!(archive.read("textures_hd/b.ktx2").unwrap(), vec![3u8; 1024]);
        assert_eq!(
            archive.read("textures_hd/notes.txt").unwrap(),
            b"a note ".repeat(64)
        );
        assert!(!root.join("textures_hd.ofpak.tmp").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_pack_patch_refuses_a_missing_name_and_a_plan_without_work() {
        let root = std::env::temp_dir().join(format!("of-pack-patch2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mut writer = sf_pack::PackWriter::new();
        writer.add(sf_pack::EntryInput::stored(
            "textures_hd/a.ktx2",
            vec![1u8; 256],
        ));
        let pack = root.join("textures_hd.ofpak");
        std::fs::write(&pack, writer.finish().unwrap()).unwrap();
        let before = std::fs::read(&pack).unwrap();
        let ctx = Context::new_cli(&root);
        // A name the pack does not hold is refused by default; allow_missing reports it instead.
        assert!(cmd_pack_patch(
            &ctx,
            &json!({"pack": pack.to_string_lossy(), "remove": ["textures_hd/absent.ktx2"]})
        )
        .is_err());
        assert_eq!(std::fs::read(&pack).unwrap(), before);
        let allowed = cmd_pack_patch(
            &ctx,
            &json!({
                "pack": pack.to_string_lossy(),
                "remove": ["textures_hd/absent.ktx2"],
                "allow_missing": true,
            }),
        )
        .unwrap();
        assert_eq!(allowed["missing"], json!(["textures_hd/absent.ktx2"]));
        assert_eq!(allowed["entries"], 1);
        // A plan with no work is a mistake, not a rewrite.
        assert!(cmd_pack_patch(&ctx, &json!({"pack": pack.to_string_lossy()})).is_err());
        assert!(cmd_pack_patch(&ctx, &json!({"remove": ["a"]})).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_pack_patch_replaces_a_folder_and_prunes_what_it_lost() {
        let root = std::env::temp_dir().join(format!("of-pack-patch-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("maps")).unwrap();
        let mut writer = sf_pack::PackWriter::new();
        writer.add(sf_pack::EntryInput::stored(
            "textures_hd/a.ktx2",
            vec![1u8; 256],
        ));
        writer.add(sf_pack::EntryInput::stored(
            "textures_hd/b.ktx2",
            vec![2u8; 256],
        ));
        writer.add(sf_pack::EntryInput::stored(
            "textures_hd/notes.txt",
            b"a note".to_vec(),
        ));
        writer.add(sf_pack::EntryInput::stored("other/keep.bin", vec![9u8; 16]));
        let pack = root.join("textures_hd.ofpak");
        std::fs::write(&pack, writer.finish().unwrap()).unwrap();
        std::fs::write(root.join("maps/b.ktx2"), vec![3u8; 128]).unwrap();
        std::fs::write(root.join("maps/c.ktx2"), vec![4u8; 128]).unwrap();
        let ctx = Context::new_cli(&root);
        let report = cmd_pack_patch(
            &ctx,
            &json!({
                "pack": pack.to_string_lossy(),
                "replace_dir": {
                    "prefix": "textures_hd/",
                    "folder": root.join("maps").to_string_lossy(),
                    "prune": true,
                    "prune_suffix": ".ktx2",
                },
            }),
        )
        .unwrap();
        assert_eq!(report["removed"], 1);
        assert_eq!(report["replaced"], 1);
        assert_eq!(report["added"], 1);
        let archive = sf_pack::Archive::open(&pack).unwrap();
        assert!(!archive.contains("textures_hd/a.ktx2"), "pruned");
        assert!(
            archive.contains("textures_hd/notes.txt"),
            "not the pruned suffix"
        );
        assert_eq!(archive.read("textures_hd/b.ktx2").unwrap(), vec![3u8; 128]);
        assert_eq!(archive.read("textures_hd/c.ktx2").unwrap(), vec![4u8; 128]);
        assert!(archive.contains("other/keep.bin"), "outside the prefix");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_pack_patch_writes_a_copy_when_out_is_named() {
        let root = std::env::temp_dir().join(format!("of-pack-patch3-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mut writer = sf_pack::PackWriter::new();
        writer.add(sf_pack::EntryInput::stored(
            "textures_hd/a.ktx2",
            vec![1u8; 256],
        ));
        writer.add(sf_pack::EntryInput::stored(
            "textures_hd/b.ktx2",
            vec![2u8; 256],
        ));
        let pack = root.join("textures_hd.ofpak");
        std::fs::write(&pack, writer.finish().unwrap()).unwrap();
        let before = std::fs::read(&pack).unwrap();
        let out = root.join("patched.ofpak");
        let ctx = Context::new_cli(&root);
        let report = cmd_pack_patch(
            &ctx,
            &json!({
                "pack": pack.to_string_lossy(),
                "remove": ["textures_hd/a.ktx2"],
                "out": out.to_string_lossy(),
            }),
        )
        .unwrap();
        assert_eq!(report["out"], out.to_string_lossy().as_ref());
        assert_eq!(report["entries"], 1);
        assert_eq!(
            std::fs::read(&pack).unwrap(),
            before,
            "the source is untouched"
        );
        let patched = sf_pack::Archive::open(&out).unwrap();
        assert!(!patched.contains("textures_hd/a.ktx2"));
        assert!(patched.contains("textures_hd/b.ktx2"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_pack_never_carries_a_twin_older_than_its_model() {
        use sf_render::cooked_mesh::{read_ofm, write_ofm};
        let root = std::env::temp_dir().join(format!("of-pack-ofm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let models = root.join("models_hd");
        std::fs::create_dir_all(&models).unwrap();
        // A twin cooked from an older model, then the model rewritten (a converter or a hand).
        std::fs::write(models.join("house.ofm"), write_ofm(&model(4))).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(
            models.join("house.glb"),
            sf_assets::gltf::write_glb(&model(9)),
        )
        .unwrap();
        // An orphan twin whose model is gone.
        std::fs::write(models.join("barn.ofm"), write_ofm(&model(5))).unwrap();
        let ctx = Context::new_cli(&root);
        let report = cmd_pack_build(&ctx, &json!({ "gamedata": root.to_string_lossy() })).unwrap();
        assert_eq!(report["cooked"]["cooked"], 1);
        assert_eq!(report["cooked"]["removed"], 1);
        let pack = sf_pack::Archive::open(GamedataDir::at(&root).archive_path()).unwrap();
        let twin = read_ofm(&pack.read("models_hd/house.ofm").unwrap()).unwrap();
        assert_eq!(twin.submeshes[0].vertices.len(), 9);
        assert!(pack.entry("models_hd/barn.ofm").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    fn sample_pack(root: &Path, name: &str) -> PathBuf {
        let mut writer = sf_pack::PackWriter::new();
        writer.add(sf_pack::EntryInput::new(
            "textures_hd/a.ktx2",
            vec![1u8; 2048],
        ));
        writer.add(sf_pack::EntryInput::new(
            "script/notes.lua",
            b"local answer = 42\n".repeat(64),
        ));
        let pack = root.join(name);
        std::fs::write(&pack, writer.finish().unwrap()).unwrap();
        pack
    }

    #[test]
    fn pack_list_verify_extract_add_remove_and_zip_conversion() {
        let root = std::env::temp_dir().join(format!("of-pack-tools-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let pack = sample_pack(&root, "tools.ofpak");
        let ctx = Context::new_cli(&root);

        let listed = cmd_pack_list(
            &ctx,
            &json!({"pack": pack.to_string_lossy(), "prefix": "script/"}),
        )
        .unwrap();
        assert_eq!(listed["count"], 1);
        assert_eq!(listed["entries"][0]["name"], "script/notes.lua");
        assert_eq!(listed["entries"][0]["compression"], "zstd");
        assert_eq!(listed["zip_readable"], true);

        let verified = cmd_pack_verify(
            &ctx,
            &json!({"pack": pack.to_string_lossy(), "require_zip": true}),
        )
        .unwrap();
        assert_eq!(verified["entries"], 2);
        assert_eq!(verified["zip_entries"], 2);

        let out = root.join("extracted");
        let extracted = cmd_pack_extract(
            &ctx,
            &json!({
                "pack": pack.to_string_lossy(),
                "out": out.to_string_lossy(),
                "entries": ["script/notes.lua"],
            }),
        )
        .unwrap();
        assert_eq!(extracted["count"], 1);
        assert_eq!(
            std::fs::read(out.join("script/notes.lua")).unwrap(),
            b"local answer = 42\n".repeat(64)
        );
        // A second extract over the same file refuses; with overwrite it writes.
        assert!(cmd_pack_extract(
            &ctx,
            &json!({
                "pack": pack.to_string_lossy(),
                "out": out.to_string_lossy(),
                "entries": ["script/notes.lua"],
            })
        )
        .is_err());
        assert!(cmd_pack_extract(
            &ctx,
            &json!({
                "pack": pack.to_string_lossy(),
                "out": out.to_string_lossy(),
                "entries": ["script/notes.lua"],
                "overwrite": true,
            })
        )
        .is_ok());

        // Add a new entry and remove the texture: two commands, one verified pack each time.
        std::fs::write(root.join("extra.txt"), b"an added entry ".repeat(10)).unwrap();
        let added = cmd_pack_add(
            &ctx,
            &json!({
                "pack": pack.to_string_lossy(),
                "files": [{"name": "data/extra.txt", "file": root.join("extra.txt").to_string_lossy()}],
            }),
        )
        .unwrap();
        assert_eq!(added["added"], 1);
        let removed = cmd_pack_remove(
            &ctx,
            &json!({"pack": pack.to_string_lossy(), "remove": ["textures_hd/a.ktx2"]}),
        )
        .unwrap();
        assert_eq!(removed["removed"], 1);
        assert_eq!(removed["entries"], 2);

        // Export to a plain ZIP: the deflated Lua reads back, and packing that ZIP again
        // gives the same entries in an OFPACK.
        let zip_out = root.join("tools.zip");
        let exported = cmd_pack_export_zip(
            &ctx,
            &json!({"pack": pack.to_string_lossy(), "out": zip_out.to_string_lossy()}),
        )
        .unwrap();
        assert_eq!(exported["entries"], 2);
        let mut plain = sf_pack::zip::Zip::open(&zip_out).unwrap();
        let members = plain.members.clone();
        assert_eq!(members.len(), 2);
        assert!(
            members.iter().all(|m| m.method == 8),
            "exported entries are deflated"
        );
        let notes = members
            .iter()
            .find(|m| m.name == "script/notes.lua")
            .unwrap()
            .clone();
        assert_eq!(
            plain.read(&notes).unwrap(),
            b"local answer = 42\n".repeat(64)
        );

        let repacked = root.join("repacked.ofpak");
        let imported = cmd_pack_from_zip(
            &ctx,
            &json!({"zip": zip_out.to_string_lossy(), "out": repacked.to_string_lossy()}),
        )
        .unwrap();
        assert_eq!(imported["entries"], 2);
        let archive = sf_pack::Archive::open(&repacked).unwrap();
        assert_eq!(
            archive.read("script/notes.lua").unwrap(),
            b"local answer = 42\n".repeat(64)
        );
        assert_eq!(
            archive.read("data/extra.txt").unwrap(),
            b"an added entry ".repeat(10)
        );
        assert!(sf_pack::file_has_zip_directory(&repacked));

        // A damaged payload fails the verify, naming the entry.
        let damaged = root.join("damaged.ofpak");
        let mut bytes = std::fs::read(&pack).unwrap();
        let entry = sf_pack::Archive::open(&pack)
            .unwrap()
            .entry("script/notes.lua")
            .unwrap()
            .clone();
        let at = entry.payload_offset as usize;
        bytes[at] ^= 0xFF;
        std::fs::write(&damaged, &bytes).unwrap();
        assert!(cmd_pack_verify(&ctx, &json!({"pack": damaged.to_string_lossy()})).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_legacy_pack_without_a_zip_side_verifies_and_exports() {
        let root = std::env::temp_dir().join(format!("of-pack-legacy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let pack = sample_pack(&root, "legacy.ofpak");
        // Cut the ZIP trailer: the pack a writer from before the ZIP side produced.
        let archive = sf_pack::Archive::open(&pack).unwrap();
        let last = archive.entries().last().unwrap();
        let payload_end = (last.payload_offset + last.stored_size) as usize;
        drop(archive);
        let bytes = std::fs::read(&pack).unwrap();
        std::fs::write(&pack, &bytes[..payload_end]).unwrap();
        assert!(!sf_pack::file_has_zip_directory(&pack));
        let ctx = Context::new_cli(&root);
        let verified = cmd_pack_verify(&ctx, &json!({"pack": pack.to_string_lossy()})).unwrap();
        assert_eq!(verified["zip_readable"], false);
        assert_eq!(verified["entries"], 2);
        assert!(cmd_pack_verify(
            &ctx,
            &json!({"pack": pack.to_string_lossy(), "require_zip": true})
        )
        .is_err());
        let zip_out = root.join("legacy.zip");
        cmd_pack_export_zip(
            &ctx,
            &json!({"pack": pack.to_string_lossy(), "out": zip_out.to_string_lossy()}),
        )
        .unwrap();
        let mut plain = sf_pack::zip::Zip::open(&zip_out).unwrap();
        assert_eq!(plain.members.len(), 2);
        let members = plain.members.clone();
        assert_eq!(plain.read(&members[0]).unwrap().len(), 1152);
        let _ = std::fs::remove_dir_all(&root);
    }
}
