// SPDX-License-Identifier: GPL-3.0-or-later
//! `pack.hrt`: one `textures_hd.ofpak` from a ready-made texture set (HRT) and, where the set has
//! no picture, an existing HD pack (`docs/spec/ASSETS-02-CURATED.md`, `docs/HRT.md`).
//!
//! The order per stem is: the set's picture (copied from a pack that already holds it, or
//! converted from the set's own file), else the HD pack's own picture unless a rule of
//! [`LEFT_OUT`] names it, else nothing - the game then draws the shipped texture. A UI sheet the
//! HUD's alpha check refuses is left out whatever it came from.
//!
//! Entries are copied as they are stored (no re-encode). The conversion of the set's files is the
//! `assets.convert` texture-pack route in a work folder, which resumes. The pack is written beside
//! its target, every entry verified, and only then renamed over it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_json::{json, Value};
use sf_assets::curated_textures::{is_terrain_level_stem, texture_stem, MASK_RULE};
use sf_core::error::{Error, ErrorKind, R};
use sf_image::ktx2::Ktx2Image;
use sf_io::vfs::Vfs;
use sf_pack::{Archive, ComposeEntry, PatchFile};

use crate::assets_convert::{Entry, Manifest, EDGE_RULE, MANIFEST_VERSION, SOURCE_PLAN};
use crate::commands::Context;
use crate::jobs::Watcher;

/// The record's `origin` of an entry made from a ready-made set (this command).
pub const ORIGIN_SET_HRT: &str = "hrt";
/// The record's `origin` of an entry the setup's texture-pack route made from a ready-made set.
pub const ORIGIN_SET: &str = "set";
/// The record's `origin` of an entry carried over from the HD pack.
pub const ORIGIN_OWN: &str = "own";

/// Whether a record's `origin` names a ready-made set.
fn from_a_set(origin: &str) -> bool {
    origin == ORIGIN_SET || origin == ORIGIN_SET_HRT
}

/// Which of the HD pack's own stems a rule names.
#[derive(Clone, Copy, Debug)]
pub enum Matcher {
    /// A terrain level `<ground>_l<N>` while the combined pack holds `<ground>` itself, the file
    /// the near ground is drawn from.
    LevelOfAHeldGround,
    /// A name prefix.
    Prefix(&'static str),
    /// Whole stems.
    Stems(&'static [&'static str]),
}

impl Matcher {
    fn matches(self, stem: &str, held: &BTreeSet<String>) -> bool {
        match self {
            Matcher::LevelOfAHeldGround => {
                is_terrain_level_stem(stem)
                    && stem
                        .rsplit_once("_l")
                        .is_some_and(|(ground, _)| held.contains(ground))
            }
            Matcher::Prefix(prefix) => stem.starts_with(prefix),
            Matcher::Stems(stems) => stems.contains(&stem),
        }
    }
}

/// An own picture closer than this to a plain magnification of the shipped one ([`gain`]) adds
/// nothing: the shipped picture, magnified when it is drawn, is the same picture.
pub const ADDS_NOTHING: f64 = 0.5;

/// One rule that leaves an own picture out of the combined pack.
#[derive(Clone, Copy, Debug)]
pub struct LeaveOut {
    pub class: &'static str,
    pub matcher: Matcher,
    pub why: &'static str,
}

/// The own pictures a combined pack does not carry: no reader of the game asks the HD tier for
/// them, so the shipped picture is what is drawn with or without them. A set's picture is never
/// left out by this table.
pub const LEFT_OUT: &[LeaveOut] = &[
    LeaveOut {
        class: "terrain level of a ground the pack holds",
        matcher: Matcher::LevelOfAHeldGround,
        why: "the near ground is drawn from the ground's own file; its levels are only the \
              stand-in for a ground without one",
    },
    LeaveOut {
        class: "font sheet",
        matcher: Matcher::Prefix("font_"),
        why: "the UI reads the font sheets from the install's files, never from the HD tier",
    },
    LeaveOut {
        class: "water frame",
        matcher: Matcher::Prefix("wm_"),
        why: "the water decodes the install's frames",
    },
    LeaveOut {
        class: "sky layer",
        matcher: Matcher::Prefix("sky_"),
        why: "the sky decodes the install's layers",
    },
    LeaveOut {
        class: "cube map",
        matcher: Matcher::Stems(&["cube", "landscape_lake_cube"]),
        why: "the lake and the sky decode the install's files",
    },
    LeaveOut {
        class: "effect picture",
        matcher: Matcher::Prefix("effect_"),
        why: "the effect atlas decodes the install's files",
    },
    LeaveOut {
        class: "editor art",
        matcher: Matcher::Prefix("editor_"),
        why: "placeholder art of the editor's dummies",
    },
];

/// The class a stem is counted under.
fn class_of(stem: &str) -> &'static str {
    if is_terrain_level_stem(stem) {
        return "terrain level";
    }
    for (prefix, class) in [
        ("landscape_island_", "ground"),
        ("landscape_", "landscape"),
        ("ui_", "ui sheet"),
        ("font_", "font sheet"),
        ("wm_", "water frame"),
        ("sky_", "sky layer"),
        ("effect_", "effect picture"),
        ("editor_", "editor art"),
        ("figure_", "figure"),
        ("building_", "building"),
        ("nature_", "nature"),
        ("equipment_", "equipment"),
        ("worlditem_", "world item"),
        ("checkmark", "checkmark"),
    ] {
        if stem.starts_with(prefix) {
            return class;
        }
    }
    "other"
}

/// What to combine.
#[derive(Clone, Debug, Default)]
pub struct Spec {
    /// The set's own files: a folder, a `.zip`, a `.7z` or a Workshop `.pak`.
    pub set: Option<PathBuf>,
    /// Packs made from the set already (`hrt-x2.ofpak` and its UI and ground packs).
    pub overlays: Vec<PathBuf>,
    /// An HD pack that fills the gaps (it may be `out` itself).
    pub base: Option<PathBuf>,
    pub out: PathBuf,
    /// The work folder: the set's extracted files and the converter's resumable outputs.
    pub work: PathBuf,
    pub install: PathBuf,
    pub threads: Option<u64>,
    /// Decide and measure; convert and write nothing.
    pub plan_only: bool,
}

/// Where a chosen picture comes from.
#[derive(Clone, Debug)]
enum From {
    /// Copied from a pack.
    Pack(PathBuf),
    /// Converted from the set's own file.
    Convert,
}

#[derive(Clone, Debug)]
struct Candidate {
    from: From,
    /// `None`: the pack's record has no entry for it (or it is still to be converted).
    entry: Option<Entry>,
    stored: u64,
    set: bool,
}

/// The entries and the record of one source pack.
struct Source {
    path: PathBuf,
    /// stem -> stored bytes
    stems: BTreeMap<String, u64>,
    record: BTreeMap<String, Entry>,
}

fn context(what: impl std::fmt::Display) -> impl Fn(std::io::Error) -> Error {
    move |e| Error::new(ErrorKind::Io).context(format!("{what}: {e}"))
}

fn schema(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Schema).context(message.into())
}

fn open_source(path: &Path) -> R<Source> {
    let archive = Archive::open(path)
        .map_err(Error::from)
        .map_err(|e| e.context(format!("{}", path.display())))?;
    let mut stems = BTreeMap::new();
    for entry in archive.entries() {
        if let Some(stem) = entry
            .name
            .strip_prefix("textures_hd/")
            .and_then(|n| n.strip_suffix(".ktx2"))
            .filter(|s| !s.contains('/'))
        {
            stems.insert(stem.to_string(), entry.stored_size);
        }
    }
    let mut record = BTreeMap::new();
    // The ground pack keeps its record under its own name, so that it does not hide the base's.
    for name in [
        "textures_hd/hrt-ground-manifest.json",
        "textures_hd/manifest.json",
    ] {
        if !archive.contains(name) {
            continue;
        }
        let bytes = archive.read(name).map_err(Error::from)?;
        let manifest: Manifest = serde_json::from_slice(&bytes)
            .map_err(|e| schema(format!("{}: {name}: {e}", path.display())))?;
        record.extend(manifest.entries);
    }
    Ok(Source {
        path: path.to_path_buf(),
        stems,
        record,
    })
}

fn image_extension(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    [".dds", ".png", ".tga"].iter().any(|e| lower.ends_with(e))
}

/// Whether a member of a set is one of its textures: an image that is not in the alternative-art
/// folder (`Optional/`) and not a cursor.
pub fn is_set_texture(path: &str) -> bool {
    let lower = path.replace('\\', "/").to_ascii_lowercase();
    image_extension(&lower)
        && !lower
            .split('/')
            .any(|part| part == "optional" || part == "cursor")
}

fn file_name(member: &str) -> String {
    member
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(member)
        .to_ascii_lowercase()
}

fn walk(dir: &Path, root: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk(&path, root, out);
        } else if let Ok(relative) = path.strip_prefix(root) {
            out.push((relative.to_string_lossy().replace('\\', "/"), path));
        }
    }
}

/// The set's textures by stem, and how to get one's bytes into the stage folder.
enum SetFiles {
    /// stem -> (file name, path on disk)
    Folder(BTreeMap<String, (String, PathBuf)>),
    /// stem -> (file name, zip member)
    Zip(PathBuf, BTreeMap<String, (String, sf_pack::zip::Member)>),
    /// stem -> (file name, pak key)
    Pak(PathBuf, BTreeMap<String, (String, String)>),
}

/// Unpack the textures of a `.7z` into `dest` (a solid archive is read through once). A marker
/// naming the archive's size makes a second run skip it.
fn extract_7z_textures(archive: &Path, dest: &Path) -> R<()> {
    let size = std::fs::metadata(archive)
        .map_err(context(archive.display()))?
        .len();
    let marker = dest.join("extracted.txt");
    let stamp = format!("{}\n{size}\n", archive.display());
    if std::fs::read_to_string(&marker).is_ok_and(|have| have == stamp) {
        return Ok(());
    }
    let _ = std::fs::remove_dir_all(dest);
    std::fs::create_dir_all(dest).map_err(context(dest.display()))?;
    sevenz_rust::decompress_file_with_extract_fn(archive, dest, |entry, reader, _| {
        let name = entry.name().replace('\\', "/");
        let flat = file_name(&name);
        if entry.is_directory() || !is_set_texture(&name) || flat.contains("..") {
            std::io::copy(reader, &mut std::io::sink()).map_err(sevenz_rust::Error::io)?;
            return Ok(true);
        }
        let mut file = std::fs::File::create(dest.join(flat)).map_err(sevenz_rust::Error::io)?;
        std::io::copy(reader, &mut file).map_err(sevenz_rust::Error::io)?;
        Ok(true)
    })
    .map_err(|e| {
        schema(format!(
            "{}: not a .7z this can unpack: {e}",
            archive.display()
        ))
    })?;
    std::fs::write(&marker, stamp).map_err(context(marker.display()))
}

impl SetFiles {
    fn open(set: &Path, work: &Path) -> R<SetFiles> {
        let extension = set
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if set.is_dir() {
            // A Workshop item is a folder holding its .pak.
            let mut files = Vec::new();
            walk(set, set, &mut files);
            let loose = files.iter().any(|(r, _)| is_set_texture(r));
            if !loose {
                if let Some((_, inner)) = files.iter().find(|(r, _)| {
                    let lower = r.to_ascii_lowercase();
                    lower.ends_with(".pak") || lower.ends_with(".zip") || lower.ends_with(".7z")
                }) {
                    return SetFiles::open(inner, work);
                }
            }
            let mut out = BTreeMap::new();
            files.sort();
            for (relative, path) in files {
                if is_set_texture(&relative) {
                    let name = file_name(&relative);
                    out.entry(texture_stem(&name)).or_insert((name, path));
                }
            }
            return Ok(SetFiles::Folder(out));
        }
        match extension.as_str() {
            "7z" => {
                let dest = work.join("set-7z");
                extract_7z_textures(set, &dest)?;
                SetFiles::open(&dest, work)
            }
            "zip" => {
                let zip = sf_pack::zip::Zip::open(set)?;
                let mut out = BTreeMap::new();
                for member in zip.members {
                    if !member.is_dir() && is_set_texture(&member.name) {
                        let name = file_name(&member.name);
                        out.entry(texture_stem(&name)).or_insert((name, member));
                    }
                }
                Ok(SetFiles::Zip(set.to_path_buf(), out))
            }
            "pak" => {
                let mut vfs = Vfs::new();
                vfs.add_pak("", set)?;
                let mut keys: Vec<String> = vfs.keys().into_iter().map(str::to_string).collect();
                keys.sort();
                let mut out = BTreeMap::new();
                for key in keys {
                    if is_set_texture(&key) {
                        let name = file_name(&key);
                        out.entry(texture_stem(&name)).or_insert((name, key));
                    }
                }
                Ok(SetFiles::Pak(set.to_path_buf(), out))
            }
            _ => Err(schema(format!(
                "{}: a set is a folder, a .zip, a .7z or a .pak",
                set.display()
            ))),
        }
    }

    fn stems(&self) -> Vec<String> {
        match self {
            SetFiles::Folder(m) => m.keys().cloned().collect(),
            SetFiles::Zip(_, m) => m.keys().cloned().collect(),
            SetFiles::Pak(_, m) => m.keys().cloned().collect(),
        }
    }

    /// Put the files of `wanted` into `stage` as one flat folder (a hard link where it can be).
    fn stage(&self, wanted: &BTreeSet<String>, stage: &Path) -> R<()> {
        let _ = std::fs::remove_dir_all(stage);
        std::fs::create_dir_all(stage).map_err(context(stage.display()))?;
        match self {
            SetFiles::Folder(m) => {
                for (name, path) in wanted.iter().filter_map(|s| m.get(s)) {
                    let target = stage.join(name);
                    if std::fs::hard_link(path, &target).is_err() {
                        std::fs::copy(path, &target).map_err(context(path.display()))?;
                    }
                }
            }
            SetFiles::Zip(path, m) => {
                let mut zip = sf_pack::zip::Zip::open(path)?;
                for (name, member) in wanted.iter().filter_map(|s| m.get(s)) {
                    let bytes = zip.read(member)?;
                    std::fs::write(stage.join(name), bytes).map_err(context(name))?;
                }
            }
            SetFiles::Pak(path, m) => {
                let mut vfs = Vfs::new();
                vfs.add_pak("", path)?;
                for (name, key) in wanted.iter().filter_map(|s| m.get(s)) {
                    let bytes = vfs.read_virtual(key)?;
                    std::fs::write(stage.join(name), bytes).map_err(context(name))?;
                }
            }
        }
        Ok(())
    }
}

/// Whether a pack's output has to be made again from the set's own file: it predates the cut-out
/// mask rule, or it is a cut-out that took the shipped mask while the edge clean-up still painted
/// dark gaps with flat leaf colour (ASSETS-02-3).
fn is_outdated(entry: Option<&Entry>) -> bool {
    match entry {
        None => true,
        Some(e) => {
            e.mask_rule < MASK_RULE
                || (e.edge_rule < EDGE_RULE && e.note.contains("cut-out mask texels"))
        }
    }
}

/// The pictures of a pack's entry, decoded.
fn decoded(archive: &Archive, stem: &str) -> Option<sf_image::DecodedImage> {
    let bytes = archive.read(&format!("textures_hd/{stem}.ktx2")).ok()?;
    Ktx2Image::parse_mip0(&bytes)
        .ok()?
        .into_block_image()
        .decode_mip0()
        .ok()
}

/// The shipped file of a UI sheet as the UI's loader probes it.
fn shipped_sheet(vfs: &Vfs, stem: &str) -> Option<sf_image::DecodedImage> {
    sf_ui::texture_candidates(stem)
        .iter()
        .find_map(|path| vfs.read_virtual(path).ok())
        .and_then(|bytes| sf_image::decode(&bytes).ok())
}

/// Whether the HUD would refuse the UI sheet `hd` and draw the shipped one (its alpha differs).
/// `None`: there is nothing to compare with. Both are in their source file's row order.
fn hud_refuses(vfs: &Vfs, archive: &Archive, stem: &str) -> Option<bool> {
    let shipped = shipped_sheet(vfs, stem)?;
    let hd = decoded(archive, stem)?;
    let original = sf_ui::Texture::from_rgba(shipped.width, shipped.height, shipped.pixels)?;
    let hd = sf_ui::Texture::from_rgba(hd.width, hd.height, hd.pixels)?;
    Some(!sf_ui::hd_sheet_matches(&original, &hd))
}

/// The shipped picture of a stem, by the renderer's probe order.
fn shipped_picture(vfs: &Vfs, stem: &str) -> Option<sf_image::DecodedImage> {
    let flat = [format!("texture/{stem}.dds"), format!("texture/{stem}.tga")];
    flat.into_iter()
        .chain([format!("texture/terrain/{stem}.tga")])
        .find_map(|path| vfs.read_virtual(&path).ok())
        .and_then(|bytes| sf_image::decode(&bytes).ok())
}

/// What an HD picture adds over a plain (bilinear) magnification of the shipped one: the larger
/// of two mean absolute differences, 0..255 - the colour channels weighted by the picture's own
/// alpha, and the alpha channel itself (a mask sheet's shape is all in it); and the shipped
/// picture's own spread (standard deviation of its brightness).
fn gain(shipped: &sf_image::DecodedImage, hd: &sf_image::DecodedImage) -> (f64, f64) {
    let (sw, sh) = (shipped.width as usize, shipped.height as usize);
    let (w, h) = (hd.width as usize, hd.height as usize);
    if sw == 0 || sh == 0 || w == 0 || h == 0 {
        return (0.0, 0.0);
    }
    let at = |x: usize, y: usize, c: usize| {
        f64::from(
            shipped
                .pixels
                .get((y.min(sh - 1) * sw + x.min(sw - 1)) * 4 + c)
                .copied()
                .unwrap_or(0),
        )
    };
    let (mut sum, mut weight, mut coverage) = (0.0, 0.0, 0.0);
    for (i, px) in hd.pixels.as_chunks::<4>().0.iter().enumerate() {
        let u = (((i % w) as f64 + 0.5) * sw as f64 / w as f64 - 0.5).max(0.0);
        let v = (((i / w) as f64 + 0.5) * sh as f64 / h as f64 - 0.5).max(0.0);
        let (x, y) = (u as usize, v as usize);
        let (tx, ty) = (u - x as f64, v - y as f64);
        let alpha = f64::from(px.get(3).copied().unwrap_or(0)) / 255.0;
        for c in 0..4 {
            let top = at(x, y, c) * (1.0 - tx) + at(x + 1, y, c) * tx;
            let bottom = at(x, y + 1, c) * (1.0 - tx) + at(x + 1, y + 1, c) * tx;
            let plain = top * (1.0 - ty) + bottom * ty;
            let off = (f64::from(px.get(c).copied().unwrap_or(0)) - plain).abs();
            if c == 3 {
                coverage += off;
            } else {
                sum += alpha * off;
            }
        }
        weight += 3.0 * alpha;
    }
    let lumas: Vec<f64> = shipped
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[3] > 0)
        .map(|p| p.iter().take(3).map(|v| f64::from(*v)).sum::<f64>() / 3.0)
        .collect();
    let n = lumas.len().max(1) as f64;
    let mean = lumas.iter().sum::<f64>() / n;
    let spread = (lumas.iter().map(|l| (l - mean).powi(2)).sum::<f64>() / n).sqrt();
    let colour = sum / f64::max(weight, 1.0);
    (colour.max(coverage / (w * h) as f64), spread)
}

#[derive(Default)]
struct Tally(BTreeMap<(String, &'static str), (u64, u64)>);

impl Tally {
    fn add(&mut self, how: impl Into<String>, class: &'static str, bytes: u64) {
        let slot = self.0.entry((how.into(), class)).or_insert((0, 0));
        slot.0 += 1;
        slot.1 += bytes;
    }

    fn rows(&self) -> Vec<Value> {
        self.0
            .iter()
            .map(|((how, class), (count, bytes))| {
                json!({"what": how, "class": class, "count": count,
                       "mb": (*bytes as f64 / 1.0e5).round() / 10.0})
            })
            .collect()
    }
}

/// Build the combined pack of `spec`.
pub fn combine(ctx: &Context, spec: &Spec, watcher: &Watcher) -> R<Value> {
    let started = Instant::now();
    if spec.set.is_none() && spec.overlays.is_empty() && spec.base.is_none() {
        return Err(schema(
            "pack.hrt: name a set (\"set\"), packs made from it (\"overlays\") or an HD pack (\"base\")",
        ));
    }
    let vfs = crate::assets_convert::mount_install(&spec.install)?;
    let installed = crate::assets_convert::install_texture_stems(&vfs);
    std::fs::create_dir_all(&spec.work).map_err(context(spec.work.display()))?;
    let overlays: Vec<Source> = spec
        .overlays
        .iter()
        .map(|p| open_source(p))
        .collect::<R<_>>()?;
    let base = spec.base.as_deref().map(open_source).transpose()?;
    let set = spec
        .set
        .as_deref()
        .map(|s| SetFiles::open(s, &spec.work))
        .transpose()?;
    let set_stems: BTreeSet<String> = set
        .as_ref()
        .map_or_else(BTreeSet::new, |s| s.stems().into_iter().collect());
    let unmatched: Vec<&String> = set_stems
        .iter()
        .filter(|s| !installed.contains_key(*s))
        .collect();

    // The set's pictures: a later overlay wins, as a later patch pack does.
    let mut ready: BTreeMap<String, Candidate> = BTreeMap::new();
    for source in &overlays {
        for (stem, stored) in &source.stems {
            ready.insert(
                stem.clone(),
                Candidate {
                    from: From::Pack(source.path.clone()),
                    entry: source.record.get(&format!("hd:{stem}")).cloned(),
                    stored: *stored,
                    set: true,
                },
            );
        }
    }
    let mut outdated_without_source = 0u64;
    for (stem, candidate) in &mut ready {
        if is_outdated(candidate.entry.as_ref()) {
            if set_stems.contains(stem) && installed.contains_key(stem) {
                candidate.from = From::Convert;
            } else {
                outdated_without_source += 1;
            }
        }
    }
    for stem in &set_stems {
        if installed.contains_key(stem) && !ready.contains_key(stem) {
            ready.insert(
                stem.clone(),
                Candidate {
                    from: From::Convert,
                    entry: None,
                    stored: 0,
                    set: true,
                },
            );
        }
    }
    // The HD pack: what it holds from a set counts as the set's, the rest fills the gaps.
    let mut own: BTreeMap<String, Candidate> = BTreeMap::new();
    if let Some(source) = &base {
        for (stem, stored) in &source.stems {
            let entry = source.record.get(&format!("hd:{stem}")).cloned();
            let is_set = entry.as_ref().is_some_and(|e| from_a_set(&e.origin));
            let candidate = Candidate {
                from: From::Pack(source.path.clone()),
                entry,
                stored: *stored,
                set: is_set,
            };
            if is_set {
                ready.entry(stem.clone()).or_insert(candidate);
            } else {
                own.insert(stem.clone(), candidate);
            }
        }
    }

    let convert: BTreeSet<String> = ready
        .iter()
        .filter(|(_, c)| matches!(c.from, From::Convert))
        .map(|(s, _)| s.clone())
        .collect();
    let converted_dir = spec.work.join("gd").join("textures_hd");
    let mut conversion = Value::Null;
    if let Some(set) = set
        .as_ref()
        .filter(|_| !convert.is_empty() && !spec.plan_only)
    {
        let stage = spec.work.join("stage");
        set.stage(&convert, &stage)?;
        let mut params = json!({
            "install": spec.install.display().to_string(),
            "gamedata": spec.work.join("gd").display().to_string(),
            "limit": 1_000_000u64,
            "install_textures": false,
            "hd": false,
            "pack_source": stage.display().to_string(),
            "pack_origin": ORIGIN_SET_HRT,
        });
        if let (Some(threads), Some(map)) = (spec.threads, params.as_object_mut()) {
            map.insert("threads".to_string(), json!(threads));
        }
        let report = crate::assets_convert::cmd_assets_convert_with(ctx, &params, watcher)?;
        conversion = report.get("texture_pack").cloned().unwrap_or(Value::Null);
        let _ = std::fs::remove_dir_all(&stage);
        if report.get("cancelled").and_then(Value::as_bool) == Some(true) {
            return Ok(json!({"cancelled": true, "conversion": conversion}));
        }
        let made = Manifest::load(&converted_dir);
        let mut missing = Vec::new();
        for stem in &convert {
            let entry = made.entries.get(&format!("hd:{stem}"));
            let file = converted_dir.join(format!("{stem}.ktx2"));
            match (entry, std::fs::metadata(&file)) {
                (Some(entry), Ok(meta)) if !entry.output.is_empty() => {
                    if let Some(c) = ready.get_mut(stem) {
                        c.entry = Some(entry.clone());
                        c.stored = meta.len();
                    }
                }
                // Not whole 4x4 blocks: the shipped picture stays.
                (Some(_), _) => {
                    ready.remove(stem);
                }
                _ => missing.push(stem.clone()),
            }
        }
        if !missing.is_empty() {
            return Err(schema(format!(
                "pack.hrt: {} picture(s) of the set did not convert, no pack was written: {}",
                missing.len(),
                missing
                    .iter()
                    .take(10)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
    }

    // The HUD's refusal, for every UI sheet whatever it comes from: the set's first, then the
    // HD pack's, else the shipped one.
    let mut open: BTreeMap<PathBuf, Archive> = BTreeMap::new();
    for source in overlays.iter().chain(base.iter()) {
        open.insert(
            source.path.clone(),
            Archive::open(&source.path).map_err(Error::from)?,
        );
    }
    let refused = |c: &Candidate, stem: &str| -> bool {
        if !stem.starts_with("ui_") {
            return false;
        }
        match &c.from {
            From::Pack(path) => open
                .get(path)
                .and_then(|a| hud_refuses(&vfs, a, stem))
                .unwrap_or(false),
            From::Convert => {
                let file = converted_dir.join(format!("{stem}.ktx2"));
                let Some((shipped, bytes)) =
                    shipped_sheet(&vfs, stem).zip(std::fs::read(file).ok())
                else {
                    return false;
                };
                let hd = Ktx2Image::parse_mip0(&bytes)
                    .ok()
                    .and_then(|k| k.into_block_image().decode_mip0().ok());
                let original =
                    sf_ui::Texture::from_rgba(shipped.width, shipped.height, shipped.pixels);
                let hd = hd.and_then(|h| sf_ui::Texture::from_rgba(h.width, h.height, h.pixels));
                original
                    .zip(hd)
                    .is_some_and(|(o, h)| !sf_ui::hd_sheet_matches(&o, &h))
            }
        }
    };

    let mut tally = Tally::default();
    let mut chosen: BTreeMap<String, Candidate> = BTreeMap::new();
    let mut left_out: BTreeMap<String, &'static str> = BTreeMap::new();
    for (stem, candidate) in ready {
        if refused(&candidate, &stem) {
            left_out.insert(stem.clone(), "UI sheet the HUD's alpha check refuses");
            tally.add(
                "left out: set sheet the HUD refuses",
                class_of(&stem),
                candidate.stored,
            );
        } else {
            chosen.insert(stem, candidate);
        }
    }
    let mut held: BTreeSet<String> = chosen.keys().cloned().collect();
    held.extend(own.keys().cloned());
    // A set whose files are planned but not converted yet still names its grounds.
    let mut measured: Vec<Value> = Vec::new();
    for (stem, candidate) in own {
        if chosen.contains_key(&stem) {
            tally.add(
                "own picture replaced by the set's",
                class_of(&stem),
                candidate.stored,
            );
            continue;
        }
        if let Some(rule) = LEFT_OUT.iter().find(|r| r.matcher.matches(&stem, &held)) {
            left_out.insert(stem.clone(), rule.class);
            tally.add(
                format!("left out: {}", rule.class),
                class_of(&stem),
                candidate.stored,
            );
            continue;
        }
        if refused(&candidate, &stem) {
            left_out.insert(stem.clone(), "UI sheet the HUD's alpha check refuses");
            tally.add(
                "left out: own sheet the HUD refuses",
                class_of(&stem),
                candidate.stored,
            );
            continue;
        }
        let archive = match &candidate.from {
            From::Pack(path) => open.get(path),
            From::Convert => None,
        };
        if let Some((shipped, hd)) =
            shipped_picture(&vfs, &stem).zip(archive.and_then(|a| decoded(a, &stem)))
        {
            let (adds, spread) = gain(&shipped, &hd);
            measured.push(json!({"stem": stem, "adds": (adds * 100.0).round() / 100.0,
                "shipped_spread": (spread * 10.0).round() / 10.0,
                "shipped": [shipped.width, shipped.height], "hd": [hd.width, hd.height]}));
            // A ground's level stays however flat: the terrain counts the grounds the HD tier
            // holds, and in builds that do not tell a blank ground apart one gap draws them all
            // from the shipped files (RENDER-01-45).
            if adds < ADDS_NOTHING && !is_terrain_level_stem(&stem) {
                let class = "adds nothing to the shipped picture";
                left_out.insert(stem.clone(), class);
                tally.add(
                    format!("left out: {class}"),
                    class_of(&stem),
                    candidate.stored,
                );
                continue;
            }
        }
        chosen.insert(stem, candidate);
    }
    for (stem, c) in &chosen {
        let how = match (&c.from, c.set) {
            (From::Convert, _) => "set: converted from its own file",
            (From::Pack(_), true) => "set: copied from a pack",
            (From::Pack(_), false) => "own: copied from the HD pack",
        };
        tally.add(how, class_of(stem), c.stored);
    }

    let mut report = json!({
        "entries": chosen.len(),
        "set_pictures": chosen.values().filter(|c| c.set).count(),
        "own_pictures": chosen.values().filter(|c| !c.set).count(),
        "to_convert": convert.len(),
        "left_out": left_out.len(),
        "left_out_stems": left_out.keys().collect::<Vec<_>>(),
        "outdated_without_the_sets_file": outdated_without_source,
        "set_files_without_a_game_texture": unmatched,
        "conversion": conversion,
        "table": tally.rows(),
    });
    if spec.plan_only {
        let plan = spec.work.join("plan.json");
        let detail = json!({"report": report, "left_out": left_out, "own_measured": measured});
        std::fs::write(
            &plan,
            serde_json::to_vec_pretty(&detail).unwrap_or_default(),
        )
        .map_err(context(plan.display()))?;
        if let Some(map) = report.as_object_mut() {
            map.insert("plan".to_string(), json!(plan.display().to_string()));
        }
        return Ok(report);
    }

    // The pack is trimmed in place and there is nothing to trim: it stays as it is.
    if overlays.is_empty()
        && spec.set.is_none()
        && spec.base.as_deref() == Some(spec.out.as_path())
        && left_out.is_empty()
    {
        if let Some(map) = report.as_object_mut() {
            map.insert("unchanged".to_string(), json!(true));
        }
        return Ok(report);
    }

    let mut record = Manifest {
        version: MANIFEST_VERSION,
        source_plan: SOURCE_PLAN,
        entries: BTreeMap::new(),
    };
    let mut unrecorded = 0u64;
    let mut items: Vec<ComposeEntry> = Vec::with_capacity(chosen.len() + 1);
    for (stem, c) in &chosen {
        let name = format!("textures_hd/{stem}.ktx2");
        match c.entry.clone() {
            Some(mut entry) => {
                entry.origin = match (c.set, entry.origin.as_str()) {
                    (false, _) => ORIGIN_OWN.to_string(),
                    (true, ORIGIN_SET) => ORIGIN_SET.to_string(),
                    (true, _) => ORIGIN_SET_HRT.to_string(),
                };
                record.entries.insert(format!("hd:{stem}"), entry);
            }
            None => unrecorded += 1,
        }
        items.push(match &c.from {
            From::Pack(pack) => ComposeEntry::Copy {
                name,
                pack: pack.clone(),
            },
            From::Convert => ComposeEntry::File(PatchFile::new(
                name,
                converted_dir.join(format!("{stem}.ktx2")),
            )),
        });
    }
    drop(open);
    let record_path = spec.work.join("manifest.json");
    std::fs::write(
        &record_path,
        serde_json::to_vec_pretty(&record).map_err(|e| schema(e.to_string()))?,
    )
    .map_err(context(record_path.display()))?;
    items.push(ComposeEntry::File(PatchFile::new(
        "textures_hd/manifest.json",
        &record_path,
    )));
    if let Some(parent) = spec.out.parent() {
        std::fs::create_dir_all(parent).map_err(context(parent.display()))?;
    }
    let (mut moved, mut said) = (0u64, 0u64);
    let written = sf_pack::compose_archive(&items, &spec.out, &mut |n| {
        moved = moved.saturating_add(n);
        if moved - said >= 512 << 20 {
            said = moved;
            eprintln!("[pack.hrt] {:.1} GiB", moved as f64 / 1_073_741_824.0);
        }
        !watcher.cancelled()
    })
    .map_err(Error::from)?;
    if let Some(map) = report.as_object_mut() {
        map.insert("pack".to_string(), json!(spec.out.display().to_string()));
        map.insert("pack_bytes".to_string(), json!(written.archive_bytes));
        map.insert(
            "verified_entries".to_string(),
            json!(written.verified_entries),
        );
        map.insert("without_a_record".to_string(), json!(unrecorded));
        map.insert(
            "seconds".to_string(),
            json!((started.elapsed().as_secs_f64() * 10.0).round() / 10.0),
        );
    }
    Ok(report)
}

/// The `hrt-x2*.ofpak` / `hrt-x4*.ofpak` overlays of an install's `patches/` folder: they win
/// over `textures_hd.ofpak`, so a combined pack replaces them.
pub fn leftover_overlays(gamedata: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(gamedata.join("patches"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            (name.starts_with("hrt-x2") || name.starts_with("hrt-x4")) && name.ends_with(".ofpak")
        })
        .collect();
    out.sort();
    out
}

/// The pictures of the patch pack `patch` that `pack` lacks and did not leave out on purpose
/// (`left_out`): only a patch pack with none may go.
pub fn uncovered(patch: &Path, pack: &Path, left_out: &BTreeSet<String>) -> R<usize> {
    let patch = open_source(patch)?;
    let pack = open_source(pack)?;
    Ok(patch
        .stems
        .keys()
        .filter(|stem| !pack.stems.contains_key(*stem) && !left_out.contains(*stem))
        .count())
}

/// `pack.hrt` as a command.
pub fn cmd_pack_hrt(ctx: &Context, params: &Value) -> R<Value> {
    let path = |key: &str| params.get(key).and_then(Value::as_str).map(PathBuf::from);
    let out = path("out").ok_or_else(|| schema("pack.hrt: name the pack to write with \"out\""))?;
    let work = path("work").unwrap_or_else(|| out.with_extension("work"));
    let install = path("install")
        .or_else(|| std::env::var_os("SPELLFORCE_INSTALL").map(PathBuf::from))
        .ok_or_else(|| schema("pack.hrt needs the game: set SPELLFORCE_INSTALL or \"install\""))?;
    let overlays = match params.get("overlays") {
        None => Vec::new(),
        Some(value) => value
            .as_array()
            .ok_or_else(|| schema("pack.hrt: \"overlays\" is a list of packs"))?
            .iter()
            .map(|v| {
                v.as_str()
                    .map(PathBuf::from)
                    .ok_or_else(|| schema("pack.hrt: every overlay is a path"))
            })
            .collect::<R<_>>()?,
    };
    let spec = Spec {
        set: path("set"),
        overlays,
        base: path("base"),
        out,
        work,
        install,
        threads: params.get("threads").and_then(Value::as_u64),
        plan_only: params.get("plan").and_then(Value::as_bool) == Some(true),
    };
    combine(ctx, &spec, &Watcher::default())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn a_ground_level_goes_only_while_the_pack_holds_its_ground() {
        let held: BTreeSet<String> = ["landscape_island_002_grass".to_string()].into();
        let rule = Matcher::LevelOfAHeldGround;
        assert!(rule.matches("landscape_island_002_grass_l8", &held));
        assert!(!rule.matches("landscape_island_003_grass_l8", &held));
        assert!(!rule.matches("landscape_island_002_grass", &held));
        assert!(!rule.matches("figure_x_l8", &held));
    }

    /// A decoded 1x1 Targa: the fields a test picture does not set.
    fn blank() -> sf_image::DecodedImage {
        let mut tga = vec![0u8; 18];
        tga[2] = 2;
        tga[12] = 1;
        tga[14] = 1;
        tga[16] = 32;
        tga[17] = 8;
        tga.extend_from_slice(&[0, 0, 0, 255]);
        sf_image::decode(&tga).unwrap()
    }

    #[test]
    fn a_plain_magnification_adds_nothing_and_a_new_edge_in_the_alpha_does() {
        let image = |w: u32, pixels: Vec<u8>| sf_image::DecodedImage {
            width: w,
            height: w,
            pixels,
            ..blank()
        };
        let flat = image(2, [90u8, 90, 90, 255].repeat(4));
        let bigger = image(4, [90u8, 90, 90, 255].repeat(16));
        assert!(gain(&flat, &bigger).0 < ADDS_NOTHING);
        let mut masked = bigger.clone();
        for texel in masked.pixels.as_chunks_mut::<4>().0.iter_mut().take(8) {
            texel[3] = 0;
        }
        assert!(gain(&flat, &masked).0 > ADDS_NOTHING);
    }

    /// What the setup runs after installing a set: the install's own HD pack trimmed in place.
    #[test]
    fn a_pack_is_trimmed_in_place_once_and_a_set_picture_is_never_left_out() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").map(PathBuf::from) else {
            eprintln!("skipped: SPELLFORCE_INSTALL absent");
            return;
        };
        let root = std::env::temp_dir().join(format!("of-hrt-trim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let entry = |origin: &str| {
            json!({"source_hash": 0, "tool": "t", "output": "a.ktx2", "class": "colour",
                "width": 4, "height": 4, "source_bytes": 0, "output_bytes": 0, "gpu_bytes": 0,
                "gpu_bytes_before": 0, "psnr": 0.0, "origin": origin})
        };
        let record = json!({"version": MANIFEST_VERSION, "entries": {
            "hd:wm_0000": entry(""), "hd:effect_from_set": entry(ORIGIN_SET),
            "hd:trim_other": entry("")}});
        let mut writer = sf_pack::PackWriter::new();
        for stem in ["wm_0000", "effect_from_set", "trim_other"] {
            writer.add(sf_pack::EntryInput::new(
                format!("textures_hd/{stem}.ktx2"),
                stem.as_bytes().to_vec(),
            ));
        }
        writer.add(sf_pack::EntryInput::new(
            "textures_hd/manifest.json",
            record.to_string().into_bytes(),
        ));
        let pack = root.join("textures_hd.ofpak");
        std::fs::write(&pack, writer.finish().unwrap()).unwrap();
        let spec = Spec {
            base: Some(pack.clone()),
            out: pack.clone(),
            work: root.join("work"),
            install,
            ..Spec::default()
        };
        let ctx = Context::new(&root);
        let first = combine(&ctx, &spec, &Watcher::default()).unwrap();
        assert_eq!(first["left_out_stems"], json!(["wm_0000"]));
        assert_eq!(first["set_pictures"], json!(1));
        let source = open_source(&pack).unwrap();
        let stems: Vec<&str> = source.stems.keys().map(String::as_str).collect();
        assert_eq!(stems, ["effect_from_set", "trim_other"]);
        assert_eq!(source.record["hd:trim_other"].origin, ORIGIN_OWN);
        assert_eq!(source.record["hd:effect_from_set"].origin, ORIGIN_SET);
        let bytes = std::fs::read(&pack).unwrap();
        let second = combine(&ctx, &spec, &Watcher::default()).unwrap();
        assert_eq!(second["unchanged"], json!(true));
        assert_eq!(std::fs::read(&pack).unwrap(), bytes);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn alternative_art_and_cursors_are_not_the_sets_textures() {
        assert!(is_set_texture("texture/figure_x.dds"));
        assert!(is_set_texture("figure_x.DDS"));
        assert!(!is_set_texture("Optional/terrain/texture/x.dds"));
        assert!(!is_set_texture("cursor/arrow.TGA"));
        assert!(!is_set_texture("readme.txt"));
    }

    /// Every stem of the old combination (the HD pack with the set's overlays in `patches/`)
    /// against the combined pack, both read through the game's own mount order from scratch game
    /// folders of hard links. `OPENFORCE_HRT_OLD`: the HD pack then the overlays, `;`-separated;
    /// `OPENFORCE_HRT_NEW`: the combined pack; `OPENFORCE_HRT_REPORT`: the build's report;
    /// `OPENFORCE_HRT_WORK`: its work folder; `OPENFORCE_HRT_SCRATCH`: a folder on the same
    /// volume.
    #[test]
    #[ignore = "heavy: reads two 4.5 GB packs, about 2 min; needs the built packs"]
    fn every_stem_of_the_old_packs_resolves_to_the_chosen_source() {
        let var = |name: &str| std::env::var(name).ok();
        let (Some(old), Some(new), Some(report), Some(work), Some(scratch)) = (
            var("OPENFORCE_HRT_OLD"),
            var("OPENFORCE_HRT_NEW"),
            var("OPENFORCE_HRT_REPORT"),
            var("OPENFORCE_HRT_WORK"),
            var("OPENFORCE_HRT_SCRATCH"),
        ) else {
            eprintln!("skipped: OPENFORCE_HRT_OLD/NEW/REPORT/WORK/SCRATCH");
            return;
        };
        let old: Vec<PathBuf> = old.split(';').map(PathBuf::from).collect();
        let scratch = PathBuf::from(scratch);
        let _ = std::fs::remove_dir_all(&scratch);
        let (before, after) = (scratch.join("before"), scratch.join("after"));
        std::fs::create_dir_all(before.join("patches")).unwrap();
        std::fs::create_dir_all(&after).unwrap();
        std::fs::hard_link(&old[0], before.join("textures_hd.ofpak")).unwrap();
        for overlay in &old[1..] {
            let name = overlay.file_name().unwrap();
            std::fs::hard_link(overlay, before.join("patches").join(name)).unwrap();
        }
        std::fs::hard_link(&new, after.join("textures_hd.ofpak")).unwrap();
        let mount = |dir: &Path| sf_assets::GamedataDir::at(dir).sources();
        let (a, b) = (mount(&before), mount(&after));
        let stems = |s: &sf_assets::Sources| {
            sf_assets::curated_textures::stems_in_sources(s, "textures_hd")
        };
        let base = Archive::open(&old[0]).unwrap();
        let report: Value = serde_json::from_slice(&std::fs::read(report).unwrap()).unwrap();
        let left_out: BTreeSet<&str> = report["left_out_stems"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        let record: Manifest =
            serde_json::from_slice(&b.read("textures_hd/manifest.json").unwrap()).unwrap();
        let converted = PathBuf::from(work).join("gd").join("textures_hd");
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        let mut wrong = Vec::new();
        let (old_stems, new_stems) = (stems(&a), stems(&b));
        for stem in &old_stems {
            let name = format!("textures_hd/{stem}.ktx2");
            let kind = match b.read(&name) {
                None if left_out.contains(stem.as_str()) => "left to the shipped picture",
                None => {
                    wrong.push(format!("{stem}: gone without a rule"));
                    continue;
                }
                Some(bytes) => {
                    let origin = record
                        .entries
                        .get(&format!("hd:{stem}"))
                        .map_or("", |e| e.origin.as_str());
                    let made = std::fs::read(converted.join(format!("{stem}.ktx2"))).ok();
                    if origin == ORIGIN_OWN && base.read(&name).ok().as_ref() == Some(&bytes) {
                        "the HD pack's own"
                    } else if origin == ORIGIN_SET_HRT && made.as_ref() == Some(&bytes) {
                        "the set's, converted again"
                    } else if origin == ORIGIN_SET_HRT && a.read(&name).as_ref() == Some(&bytes) {
                        "the set's, as the overlay held it"
                    } else {
                        wrong.push(format!("{stem}: origin '{origin}' matches no source"));
                        continue;
                    }
                }
            };
            *counts.entry(kind).or_insert(0) += 1;
        }
        let added: Vec<&String> = new_stems.difference(&old_stems).collect();
        eprintln!(
            "old {} stems, new {}, new only {}: {counts:?}",
            old_stems.len(),
            new_stems.len(),
            added.len()
        );
        assert!(added.is_empty(), "{added:?}");
        assert!(
            wrong.is_empty(),
            "{} wrong: {:?}",
            wrong.len(),
            &wrong[..wrong.len().min(20)]
        );
        let _ = std::fs::remove_dir_all(&scratch);
    }

    #[test]
    fn a_masked_output_of_the_old_edge_clean_up_is_made_again() {
        let entry = |mask_rule: u32, edge_rule: u32, note: &str| -> Entry {
            serde_json::from_value(json!({"source_hash": 0, "tool": "t", "output": "a.ktx2",
                "class": "colour", "width": 4, "height": 4, "source_bytes": 0,
                "output_bytes": 0, "gpu_bytes": 0, "gpu_bytes_before": 0, "psnr": 0.0,
                "note": note, "mask_rule": mask_rule, "edge_rule": edge_rule}))
            .unwrap()
        };
        let masked = "5 cut-out mask texels from the shipped texture";
        assert!(is_outdated(None));
        assert!(is_outdated(Some(&entry(0, 0, ""))));
        assert!(is_outdated(Some(&entry(MASK_RULE, 0, masked))));
        assert!(!is_outdated(Some(&entry(MASK_RULE, EDGE_RULE, masked))));
        assert!(!is_outdated(Some(&entry(MASK_RULE, 0, ""))));
    }
}
