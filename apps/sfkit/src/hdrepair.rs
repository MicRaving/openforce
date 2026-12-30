// SPDX-License-Identifier: GPL-3.0-or-later
//! The HD pack's per-output record and its repair mode (ASSETS-02-CR4, round 23).
//!
//! A ready-made HD pack (the owner's: 4,666 `textures_hd/*.ktx2`, no loose folder, no PNG
//! sources) carries no per-output record, so a converter rule cannot name the outputs it must
//! re-make, and `openforce-setup.json` records the stage with `outputs: 0`. This module gives it
//! one, and repairs a named rule or list of outputs from the **shipped** textures:
//!
//! * [`adopt_placed_hd_pack`] runs when the setup places a downloaded pack. It writes a
//!   `textures_hd/manifest.json` into the pack itself (a loose record would be removed by the
//!   next pack stage, and a placed pack is never repacked for a record): one entry per output
//!   with its shipped source path and hash, the upscaler id it was placed with and the mask-rule
//!   version it was honestly given (`0`, "not recorded", for an unstamped pack - the next
//!   rule-repair examines it rather than trusting it).
//! * [`cmd_assets_repair`] takes a rule (`cut-out-mask`, the first one) or an explicit list,
//!   re-upscales only the flagged sources from the shipped texture (Real-ESRGAN when configured;
//!   the CPU only under the owner's explicit `--allow-cpu-upscale`), re-encodes them, and
//!   rewrites the pack and its record. The PNG cache stays optional: no source is needed.
//!
//! The record is never deleted: a pack that has none gets one; a pack that has one keeps it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_json::{json, Value};

use sf_assets::curated_textures::{mask_rule_of_tool, texture_stem, MASK_RULE};
use sf_core::error::{Error, ErrorKind, R};
use sf_io::vfs::Vfs;

use crate::assets_convert::{
    self, gpu_upscale, install_texture_stems, is_normal_map, mount_install, upscale_settings,
    Entry, Manifest, MANIFEST_VERSION, TOOL, UPSCALE_CPU, UPSCALE_PLACED,
};
use crate::folder_files::FolderFiles;
use crate::packwrite;

fn schema(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Schema).context(message.into())
}

fn io(what: &str, path: &Path, e: impl std::fmt::Display) -> Error {
    Error::new(ErrorKind::Io)
        .context(format!("{what} {}", path.display()))
        .context(e.to_string())
}

fn gamedata_root(params: &Value) -> R<PathBuf> {
    match params.get("gamedata").and_then(Value::as_str) {
        Some(path) => Ok(PathBuf::from(path)),
        None => sf_assets::GamedataDir::resolve()
            .map(|dir| dir.root().to_path_buf())
            .ok_or_else(|| schema("no game folder: set OPENFORCE_GAMEDATA or LOCALAPPDATA")),
    }
}

/// The factor and downscale an `upscale_settings` string names (`x4`, `x4/2`); `None` when the
/// record does not say (a placed pack, an entry written before the recipe was recorded).
fn settings_of(text: &str) -> (Option<u32>, u32) {
    let Some(rest) = text.trim().strip_prefix('x') else {
        return (None, 1);
    };
    let (factor, downscale) = match rest.split_once('/') {
        Some((factor, downscale)) => (factor, downscale.parse::<u32>().ok().unwrap_or(1)),
        None => (rest, 1),
    };
    (factor.parse::<u32>().ok().filter(|f| *f >= 1), downscale)
}

/// What a repair was asked for.
enum Selection {
    /// The cut-out mask rule: outputs recorded below [`MASK_RULE`] whose shipped source is a
    /// cut-out and whose copy draws texels the source leaves empty.
    Rule,
    /// The ground rule (ASSETS-02-7): every ground the install ships a `.dds` for and the HD
    /// folder serves only from a chart level. The copies are made again from the ground's own
    /// `.dds`; the rest of the set is kept.
    Grounds,
    /// Explicit stems (an output name, `textures_hd/<stem>.ktx2`, or `hd:<stem>`).
    List(Vec<String>),
}

/// The mask rule a repair applies: the first one, and the only one today.
const RULE_MASK: &str = "cut-out-mask";
/// The ground rule (ASSETS-02-7): re-make the grounds made from a chart level.
const RULE_GROUNDS: &str = "grounds";

/// Read the selection from the params: `rule` and `list` are mutually exclusive, and one of them
/// is required (a repair that names nothing would either guess or redo everything).
fn selection(params: &Value) -> R<Selection> {
    let rule = params
        .get("rule")
        .and_then(Value::as_str)
        .map(|r| r.trim().to_ascii_lowercase());
    let list: Vec<String> = params
        .get("list")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    match (rule.as_deref(), list.is_empty()) {
        (Some("mask" | "cut-out-mask" | "cutout-mask"), true) => Ok(Selection::Rule),
        (Some("grounds" | "ground" | "ground-plan"), true) => Ok(Selection::Grounds),
        (Some(_), false) => Err(schema(
            "assets.repair: rule and list are alternatives; name one of them",
        )),
        (Some(other), true) => Err(schema(format!(
            "assets.repair: unknown rule '{other}'; the rules are: {RULE_MASK}, {RULE_GROUNDS}"
        ))),
        (None, false) => Ok(Selection::List(list)),
        (None, true) => Err(schema(
            "assets.repair: name what to repair - \"rule\": \"cut-out-mask\", or a \"list\" of \
             outputs",
        )),
    }
}

/// One output the repair re-makes.
struct Target {
    stem: String,
    /// The entry's output name below `textures_hd/` (`<stem>.ktx2`).
    output: String,
    /// The shipped source key (`texture/...`), empty when the install does not serve it.
    source: Option<String>,
    source_bytes: Option<Vec<u8>>,
    factor: u32,
    downscale: u32,
    /// The source holes the copy drew above the renderer's alpha floor: the defect the rule
    /// repairs (0 after it wrote the output).
    holes_before: usize,
    /// The texels the mask rule rewrites in the copy: the owner's "spilled texel" unit
    /// (6,091 on the headband), and what a conversion records in its note.
    mask_texels_before: usize,
}

/// The bookkeeping of one repair run: what was re-made, what remains refused, and the record and
/// pack inputs it fills.
struct RepairLog<'a> {
    manifest: &'a mut Manifest,
    written: &'a mut BTreeMap<String, PathBuf>,
    items: &'a mut Vec<Value>,
    refusals: &'a mut Vec<String>,
    repaired: usize,
    cpu_written: usize,
    spilled_before: usize,
    spilled_after: usize,
    mask_texels: usize,
}

impl RepairLog<'_> {
    /// Fold one target's outcome in: a repaired output takes its record (with the recipe), a
    /// failure is a warning on the list.
    fn commit(
        &mut self,
        target: &Target,
        result: Result<(usize, PathBuf, Entry), String>,
        id: &str,
        cpu: bool,
    ) {
        match result {
            Ok((after, path, mut entry)) => {
                // The repair keeps the entry's origin (own/hrt/set): the new entry comes from the
                // converter with an empty origin, which would drop a combined pack's provenance.
                let key = format!("hd:{}", target.stem);
                if let Some(origin) = self.manifest.entries.get(&key).map(|e| e.origin.clone()) {
                    entry.origin = origin;
                }
                self.manifest.entries.insert(key, entry);
                mark_entry(self.manifest, target, id, after);
                self.repaired += 1;
                if cpu {
                    self.cpu_written += 1;
                }
                self.spilled_before += target.holes_before;
                self.mask_texels += target.mask_texels_before;
                self.spilled_after += after;
                self.written.insert(target.output.clone(), path);
                self.items.push(item_json(target, after, id));
            }
            Err(why) => self.refuse(target, why),
        }
    }

    fn refuse(&mut self, target: &Target, why: impl AsRef<str>) {
        self.refusals
            .push(format!("{}: {}", target.stem, why.as_ref()));
    }
}

/// Decode an output's mip 0 (its BC7 blocks), for the mask check and the after-count.
fn output_pixels(bytes: &[u8]) -> Option<sf_image::DecodedImage> {
    sf_image::ktx2::Ktx2Image::parse(bytes)
        .ok()
        .and_then(|image| image.into_block_image().decode_mip0().ok())
}

/// The spilled texels of an existing output against its shipped source, when both compare: the
/// source's holes the copy draws above the renderer's alpha floor (the rule's staleness test).
fn spilled_of(bytes: &[u8], source: &sf_image::DecodedImage) -> usize {
    let Some(copy) = output_pixels(bytes) else {
        return 0;
    };
    sf_render::texprep::cut_out_mask_spill_count(
        &copy.pixels,
        copy.width as usize,
        copy.height as usize,
        &source.pixels,
        source.width as usize,
        source.height as usize,
    )
}

/// The texels the cut-out mask rule rewrites in an existing output: the owner's unit for a spill
/// ("6,091 spilled texels" on the headband), and the note a conversion records. Zero after the
/// rule wrote the output (its mask is the shipped one exactly).
fn mask_changes_of(bytes: &[u8], source: &sf_image::DecodedImage) -> usize {
    let Some(copy) = output_pixels(bytes) else {
        return 0;
    };
    let (w, h) = (copy.width as usize, copy.height as usize);
    let mut masked = copy.pixels;
    sf_render::texprep::take_cut_out_mask(
        &mut masked,
        w,
        h,
        &source.pixels,
        source.width as usize,
        source.height as usize,
    )
}

/// Whether the output's dimensions are a whole multiple of the source's, and by which factor.
fn derive_factor(copy: (u32, u32), source: (u32, u32)) -> Option<u32> {
    let (cw, ch) = copy;
    let (sw, sh) = source;
    if sw == 0 || sh == 0 || cw % sw != 0 || ch % sh != 0 {
        return None;
    }
    let (kx, ky) = (cw / sw, ch / sh);
    (kx == ky && kx >= 1).then_some(kx)
}

/// One progress line of a repair: `done` of `total` outputs re-made, the pack's rewrite not yet
/// begun (the stage's first half).
fn progress_of(total: usize, done: usize, written: usize) -> crate::jobs::Progress {
    crate::jobs::Progress {
        written,
        work: (total.max(1) * 2) as u64,
        done_work: done as u64,
        ..crate::jobs::Progress::counted(crate::jobs::Stage::TexturesHd, done, total)
    }
}

/// One progress line while the pack is rewritten: the copies are the stage's second half, so the
/// fraction moves from one half to the next (`bytes` of `total` copied, written and checked).
fn progress_of_pack(total: usize, bytes: u64, total_bytes: u64) -> crate::jobs::Progress {
    let work = (total.max(1) * 2) as u64;
    let pack_done = (bytes.min(total_bytes) * (total.max(1) as u64))
        .checked_div(total_bytes)
        .unwrap_or(0);
    let done = (total.max(1) as u64) + pack_done;
    crate::jobs::Progress {
        work,
        done_work: done.min(work),
        ..crate::jobs::Progress::counted(crate::jobs::Stage::TexturesHd, total, total)
    }
}

/// `assets.repair`: re-make the outputs a rule or a list names, from the shipped textures.
pub fn cmd_assets_repair(_ctx: &crate::commands::Context, params: &Value) -> R<Value> {
    cmd_assets_repair_with(_ctx, params, &crate::jobs::Watcher::silent())
}

/// [`cmd_assets_repair`] with a watcher: the setup's bar follows the entries as they are re-made,
/// and a stop is obeyed between batches.
pub fn cmd_assets_repair_with(
    _ctx: &crate::commands::Context,
    params: &Value,
    watcher: &crate::jobs::Watcher,
) -> R<Value> {
    let started = Instant::now();
    let root = gamedata_root(params)?;
    let selection = selection(params)?;
    let dry = params.get("dry").and_then(Value::as_bool).unwrap_or(false);
    let limit = params
        .get("limit")
        .and_then(Value::as_u64)
        .map_or(usize::MAX, |l| l as usize);
    let allow_cpu = params
        .get("allow_cpu_upscale")
        .and_then(Value::as_bool)
        .unwrap_or(false)
        || std::env::var_os("OPENFORCE_UPSCALE_CPU").is_some_and(|v| v != "0");
    let strict = params
        .get("strict_upscale")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let repack = params.get("repack").and_then(Value::as_bool) != Some(false);
    let force_factor = params
        .get("upscale")
        .and_then(Value::as_u64)
        .map(|f| f as u32)
        .filter(|f| matches!(f, 2 | 4 | 8));

    let install = {
        let named = params
            .get("install")
            .and_then(Value::as_str)
            .map(PathBuf::from);
        let root = named
            .or_else(|| std::env::var_os("SPELLFORCE_INSTALL").map(PathBuf::from))
            .ok_or_else(|| {
                schema(
                    "assets.repair needs the game install: set SPELLFORCE_INSTALL (or pass \
                     \"install\") so the shipped textures are there to re-upscale",
                )
            })?;
        mount_install(&root)?
    };
    let install_stems = install_texture_stems(&install);
    let hd_dir = root.join("textures_hd");
    let files = FolderFiles::open(&root, "textures_hd");
    let mut manifest = Manifest::load_in(&files);
    let record_present = Manifest::record_present(&files);
    let pack_path = root.join(format!("textures_hd.{}", sf_pack::PACK_EXTENSION));
    // A pack placed before the record existed carries none: the repair writes one for **every**
    // output before it touches a target, so the record it rewrites names the whole set (and the
    // owner's pack of 2026-11-26 stops being an install a rule cannot reach).
    let mut record_created = false;
    if !record_present {
        if let Ok(archive) = sf_pack::Archive::open(&pack_path) {
            let stamp = pack_stamp(&archive);
            let from = pack_path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let entries = record_outputs(
                &archive,
                &install,
                &install_stems,
                stamp
                    .as_ref()
                    .map(|(tool, settings)| (tool.as_str(), settings.as_str())),
                &from,
            );
            for (key, entry) in entries {
                manifest.entries.entry(key).or_insert(entry);
            }
            record_created = !manifest.entries.is_empty();
        }
    }

    // ---- the candidates -------------------------------------------------------------------
    let mut targets: Vec<Target> = Vec::new();
    let mut missing: Vec<String> = Vec::new();
    let mut checked = 0usize;
    let mut restamped = 0usize;
    match &selection {
        Selection::Rule => {
            let mut stems: Vec<String> = sf_assets::curated_textures::stems_in_sources(
                &sf_assets::GamedataDir::at(root.clone()).sources(),
                "textures_hd",
            )
            .into_iter()
            .collect();
            stems.sort();
            for stem in stems {
                if targets.len() >= limit {
                    break;
                }
                let key = format!("hd:{stem}");
                let entry = manifest.entries.get(&key);
                // A terrain level's alpha is ground data, not coverage: the mask rule leaves it
                // alone (the converter's own guard), so a rule repair does not name it.
                // A UI sheet's alpha is blended, not a cut-out's mask (ASSETS-02-2).
                if sf_render::texprep::is_terrain_level(&stem) || assets_convert::is_ui_sheet(&stem)
                {
                    continue;
                }
                // A record of this rule is trusted: it was checked when it was written.
                if entry.is_some_and(|e| e.mask_rule >= MASK_RULE) {
                    continue;
                }
                let output = entry
                    .map(|e| e.output.clone())
                    .filter(|o| !o.is_empty())
                    .unwrap_or_else(|| format!("{stem}.ktx2"));
                let Some(source_key) = entry
                    .and_then(|e| (!e.source.is_empty()).then(|| e.source.clone()))
                    .or_else(|| install_stems.get(&stem).cloned())
                else {
                    continue;
                };
                let Some(source_bytes) = read_source(&install, &source_key) else {
                    continue;
                };
                let Some(source) = sf_image::decode(&source_bytes).ok() else {
                    continue;
                };
                // The rule only changes a cut-out whose copy spills: an opaque, soft or normal
                // texture is left as it is, and its record is stamped so no later run reads it.
                if source.faces > 1
                    || is_normal_map(&source.pixels)
                    || !sf_render::texprep::is_cut_out_mask(&source.pixels)
                {
                    continue;
                }
                let Some(bytes) = files.read(&output) else {
                    missing.push(output);
                    continue;
                };
                checked += 1;
                let holes = spilled_of(&bytes, &source);
                let spilled = mask_changes_of(&bytes, &source);
                let (factor, downscale) = entry
                    .map(|e| settings_of(&e.upscale_settings))
                    .unwrap_or((None, 1));
                let factor = force_factor.or(factor).or_else(|| {
                    output_pixels(&bytes).and_then(|copy| {
                        derive_factor((copy.width, copy.height), (source.width, source.height))
                    })
                });
                if holes == 0 {
                    // Draws no texel its shipped cut-out leaves empty: current by the rule. Its
                    // record is re-stamped (written into the pack below) and nothing is re-encoded,
                    // so its bytes and every capture stay identical.
                    if !dry {
                        if let Some(e) = manifest.entries.get_mut(&key) {
                            e.mask_rule = MASK_RULE;
                            e.tool = TOOL.to_string();
                            if let Some(source_key) = install_stems.get(&stem) {
                                e.source = source_key.clone();
                                e.shipped_hash = sf_assets::bc_encode::fnv1a64(&source_bytes);
                            }
                        }
                    }
                    restamped += 1;
                    continue;
                }
                let Some(factor) = factor else {
                    missing.push(format!(
                        "{stem}: its output is not a whole multiple of the source"
                    ));
                    continue;
                };
                targets.push(Target {
                    stem,
                    output,
                    source: Some(source_key),
                    source_bytes: Some(source_bytes),
                    factor,
                    downscale,
                    holes_before: holes,
                    mask_texels_before: spilled,
                });
            }
        }
        Selection::Grounds => {
            // The rule (ASSETS-02-7): a ground the install ships a `.dds` for whose HD copy is
            // only a chart level's. The list is the shared detection the game and the setup read
            // (`sf_assets::curated_textures::grounds_from_levels_only`), so all three agree on
            // what is old and never disagree on a filename.
            let sources = sf_assets::GamedataDir::at(root.clone()).sources();
            let hd: std::collections::HashSet<String> =
                sf_assets::curated_textures::stems_in_sources(&sources, "textures_hd");
            let dds: Vec<String> = install
                .keys()
                .iter()
                .filter_map(|key| {
                    let file = key.strip_prefix("texture/")?;
                    if file.contains('/') || !file.ends_with(".dds") {
                        return None;
                    }
                    let stem = texture_stem(file);
                    sf_assets::curated_textures::is_ground_stem(&stem).then_some(stem)
                })
                .collect();
            let grounds = sf_assets::curated_textures::grounds_from_levels_only(
                &hd,
                dds.iter().map(String::as_str),
            );
            for stem in grounds {
                if targets.len() >= limit {
                    break;
                }
                let key = format!("hd:{stem}");
                let entry = manifest.entries.get(&key);
                let output = format!("{stem}.ktx2");
                // The copy is made from the ground's own `.dds` - the picture the near ground
                // draws (MAP-01-22) - whatever its old record named as the source.
                let Some(source_key) = install_stems.get(&stem).cloned() else {
                    missing.push(format!("{stem}: the install serves no .dds of that ground"));
                    continue;
                };
                if !source_key.ends_with(".dds") {
                    missing.push(format!(
                        "{stem}: {source_key} is not the ground's own picture"
                    ));
                    continue;
                }
                let Some(source_bytes) = read_source(&install, &source_key) else {
                    missing.push(format!("{stem}: {source_key} cannot be read"));
                    continue;
                };
                let Some(source) = sf_image::decode(&source_bytes).ok() else {
                    missing.push(format!("{stem}: {source_key} is not a picture"));
                    continue;
                };
                let bytes = files.read(&output);
                let holes = bytes
                    .as_deref()
                    .map(|b| spilled_of(b, &source))
                    .unwrap_or(0);
                let spilled = bytes
                    .as_deref()
                    .map(|b| mask_changes_of(b, &source))
                    .unwrap_or(0);
                // The recipe: the old entry's if it names one, else the pack's usual x4 (a
                // 256 px ground at 1024, the size the owner's pack holds).
                let (factor, downscale) = entry
                    .map(|e| settings_of(&e.upscale_settings))
                    .unwrap_or((None, 1));
                let factor = force_factor.or(factor).unwrap_or(4);
                targets.push(Target {
                    stem,
                    output,
                    source: Some(source_key),
                    source_bytes: Some(source_bytes),
                    factor,
                    downscale,
                    holes_before: holes,
                    mask_texels_before: spilled,
                });
            }
        }
        Selection::List(list) => {
            let mut named: BTreeSet<String> = BTreeSet::new();
            for name in list {
                let clean = name.trim_start_matches("hd:");
                let clean = clean.rsplit(['/', '\\']).next().unwrap_or(clean);
                let stem = texture_stem(clean);
                if stem.is_empty() {
                    continue;
                }
                named.insert(stem);
            }
            for stem in named {
                if targets.len() >= limit {
                    break;
                }
                let key = format!("hd:{stem}");
                let entry = manifest.entries.get(&key);
                let output = entry
                    .map(|e| e.output.clone())
                    .filter(|o| !o.is_empty())
                    .unwrap_or_else(|| format!("{stem}.ktx2"));
                if !files.present(&output) {
                    missing.push(format!("{stem}: no {output} in the folder or its pack"));
                    continue;
                }
                let Some(source_key) = entry
                    .and_then(|e| (!e.source.is_empty()).then(|| e.source.clone()))
                    .or_else(|| install_stems.get(&stem).cloned())
                else {
                    missing.push(format!("{stem}: the install serves no shipped texture"));
                    continue;
                };
                let Some(source_bytes) = read_source(&install, &source_key) else {
                    missing.push(format!("{stem}: {source_key} cannot be read"));
                    continue;
                };
                let Some(source) = sf_image::decode(&source_bytes).ok() else {
                    missing.push(format!("{stem}: {source_key} is not a picture"));
                    continue;
                };
                let bytes = files.read(&output);
                let holes = bytes
                    .as_deref()
                    .map(|b| spilled_of(b, &source))
                    .unwrap_or(0);
                let spilled = bytes
                    .as_deref()
                    .map(|b| mask_changes_of(b, &source))
                    .unwrap_or(0);
                let (factor, downscale) = entry
                    .map(|e| settings_of(&e.upscale_settings))
                    .unwrap_or((None, 1));
                let factor = force_factor
                    .or(factor)
                    .or_else(|| {
                        bytes.as_deref().and_then(|b| {
                            output_pixels(b).and_then(|copy| {
                                derive_factor(
                                    (copy.width, copy.height),
                                    (source.width, source.height),
                                )
                            })
                        })
                    })
                    .or_else(|| bytes.as_deref().and_then(|b| output_pixels(b).map(|_| 4)))
                    .unwrap_or(4);
                targets.push(Target {
                    stem,
                    output,
                    source: Some(source_key),
                    source_bytes: Some(source_bytes),
                    factor,
                    downscale,
                    holes_before: holes,
                    mask_texels_before: spilled,
                });
            }
        }
    }
    let target_count = targets.len();

    // ---- the upscaler, under the owner's policy -------------------------------------------
    let scratch = root.join("tools").join("upscale_scratch");
    let backend = gpu_upscale::choose_backend(gpu_upscale::find_tool(&root), allow_cpu, |tool| {
        gpu_upscale::vulkan_probe(tool, &scratch.join("probe"))
    });
    let warning = if target_count == 0 {
        // Nothing to re-make: no backend is used, so a missing GPU is not a failure (the same
        // rule `assets.convert` follows for a current folder).
        None
    } else {
        assets_convert::cpu_upscale_policy(&backend, allow_cpu).map_err(schema)?
    };
    if let Some(warning) = &warning {
        eprintln!("[assets.repair] WARNING: {warning}");
    }
    let backend_line = backend.describe();
    eprintln!("[assets.repair] backend: {backend_line}; {target_count} output(s) to repair");
    watcher.report(progress_of(target_count, 0, 0));

    // ---- the work ---------------------------------------------------------------------------
    let mut repaired = 0usize;
    let mut spilled_before_total = 0usize;
    let mut spilled_after_total = 0usize;
    let mut mask_texels_before = 0usize;
    let mut refusals: Vec<String> = Vec::new();
    let mut cpu_written = 0usize;
    let mut items: Vec<Value> = Vec::new();
    let mut written: BTreeMap<String, PathBuf> = BTreeMap::new();
    if !dry {
        std::fs::create_dir_all(&hd_dir).map_err(|e| io("create", &hd_dir, e))?;
        let mut log = RepairLog {
            manifest: &mut manifest,
            written: &mut written,
            items: &mut items,
            refusals: &mut refusals,
            repaired: 0,
            cpu_written: 0,
            spilled_before: 0,
            spilled_after: 0,
            mask_texels: 0,
        };
        match &backend {
            gpu_upscale::Backend::Gpu(tool) => {
                let mut gpu_index: Vec<usize> = Vec::new();
                let mut cpu_index: Vec<usize> = Vec::new();
                for (index, target) in targets.iter().enumerate() {
                    let Some(source) = target
                        .source_bytes
                        .as_deref()
                        .and_then(|b| sf_image::decode(b).ok())
                    else {
                        log.refuse(target, "the source does not decode");
                        continue;
                    };
                    match gpu_upscale::skip_reason(
                        target.source.as_deref().unwrap_or_default(),
                        source.width,
                        source.height,
                        target.factor,
                    ) {
                        // The tool's own rules keep this one (a font/UI atlas, a source at the
                        // cap): it keeps the CPU resize, and that is a warning on the list.
                        Some(why) => {
                            log.refuse(target, format!("{why}; kept the CPU resize"));
                            cpu_index.push(index);
                        }
                        None => gpu_index.push(index),
                    }
                }
                let mut items_in: Vec<gpu_upscale::GpuItem> = Vec::new();
                for &index in &gpu_index {
                    let Some(target) = targets.get(index) else {
                        continue;
                    };
                    let Some(source) = target
                        .source_bytes
                        .as_deref()
                        .and_then(|b| sf_image::decode(b).ok())
                    else {
                        continue;
                    };
                    items_in.push(gpu_upscale::GpuItem {
                        key: target.source.clone().unwrap_or_default(),
                        rgba: source.pixels,
                        width: source.width,
                        height: source.height,
                    });
                }
                let results = gpu_upscale::upscale_batch(tool, &items_in, 4, &scratch);
                // The GPU pass does the whole batch in one launch: the bar is moved by the
                // encodes below (one report per output written), not by the launch.
                // The GPU pass runs at the tool's own x4; the target's factor may be 2 or 8, so
                // the native result is resampled to it. A failed texture keeps the CPU resize and
                // is a warning, never a silent hole in the set.
                for ((&index, item), result) in gpu_index.iter().zip(&items_in).zip(results) {
                    if watcher.cancelled() {
                        break;
                    }
                    let Some(target) = targets.get(index) else {
                        continue;
                    };
                    let outcome = match result {
                        Ok((rgba, w, h)) => {
                            let (nw, nh) =
                                (item.width * target.factor, item.height * target.factor);
                            if (w, h) == (nw, nh) {
                                Ok((rgba, w, h))
                            } else {
                                assets_convert::resample_rgba_channel_separated(&rgba, w, h, nw, nh)
                                    .ok_or_else(|| "the resample refused the image".to_string())
                            }
                        }
                        Err(why) => Err(why),
                    };
                    match outcome
                        .and_then(|(rgba, w, h)| finish_target(target, rgba, w, h, &hd_dir))
                    {
                        Ok(done) => {
                            let id = gpu_upscale::upscale_id(&item.key);
                            log.commit(target, Ok(done), id, false)
                        }
                        Err(why) => {
                            log.refuse(target, format!("{why}; kept the CPU resize"));
                            let done = cpu_upscale_target(target, &hd_dir);
                            log.commit(target, done, UPSCALE_CPU, true);
                        }
                    }
                    // The re-made outputs are the first half, the pack's rewrite the second: the
                    // bar follows the grounds as they are written.
                    watcher.report(progress_of(target_count, log.repaired, log.repaired));
                }
                for index in cpu_index {
                    let Some(target) = targets.get(index) else {
                        continue;
                    };
                    let done = cpu_upscale_target(target, &hd_dir);
                    log.commit(target, done, UPSCALE_CPU, true);
                }
            }
            // The whole-run CPU backend, only with the owner's explicit flag.
            gpu_upscale::Backend::Lanczos(_) => {
                for (at, target) in targets.iter().enumerate() {
                    if watcher.cancelled() {
                        break;
                    }
                    let done = cpu_upscale_target(target, &hd_dir);
                    log.commit(target, done, UPSCALE_CPU, true);
                    // A ground is ~1.2 MiB of BC7: the setup's bar moves as they are written.
                    watcher.report(progress_of(target_count, at + 1, log.repaired));
                }
            }
        }
        repaired = log.repaired;
        cpu_written = log.cpu_written;
        spilled_before_total = log.spilled_before;
        spilled_after_total = log.spilled_after;
        mask_texels_before = log.mask_texels;
        let _ = std::fs::remove_dir_all(&scratch);
    } else {
        // A dry run names what a real one would re-make, with the spilled texels before.
        for target in &targets {
            items.push(item_json(target, target.holes_before, "planned"));
        }
    }

    // ---- the record and the pack -----------------------------------------------------------
    // The rewrite copies the pack's other payloads by byte range; it is the long half of the
    // stage, so the bar reports its bytes (a repack of 4.5 GiB reads and writes all of it).
    let mut pack_report = Value::Null;
    if !dry {
        // The ground rule's result is the folder's plan (ASSETS-02-7): every ground it named was
        // made from its own `.dds` (or none did), so the record states the current plan and the
        // next setup run has nothing to do. A ground that failed keeps the old plan, honestly.
        if matches!(selection, Selection::Grounds) {
            manifest.source_plan = if repaired == target_count {
                sf_assets::curated_textures::SOURCE_PLAN
            } else {
                sf_assets::curated_textures::SOURCE_PLAN_CHART_LEVELS
            };
        }
        // The record through the converter's own save (a temporary then a rename): a crash must
        // never leave a half-written record in front of the pack (an unreadable one makes the
        // next run treat the whole folder as unconverted).
        manifest.save(&hd_dir)?;
        let record = hd_dir.join("manifest.json");
        if repack && pack_path.is_file() {
            let mut replaced: BTreeMap<String, PathBuf> = BTreeMap::new();
            for (output, path) in &written {
                replaced.insert(output.clone(), path.clone());
            }
            replaced.insert("manifest.json".to_string(), record);
            let mut bytes = 0u64;
            // The pack's own bytes bound the copy+write+check (three passes over it): the bar's
            // last half follows that work, the first half was the upscales.
            let total_bytes = std::fs::metadata(&pack_path).map_or(0, |m| m.len()) * 3;
            let rewritten = packwrite::rewrite_folder_pack(
                &root,
                "textures_hd",
                &replaced,
                &BTreeSet::new(),
                &mut |n| {
                    bytes += n;
                    watcher.report(progress_of_pack(target_count, bytes, total_bytes));
                    true
                },
            )?;
            pack_report = json!({
                "path": pack_path.display().to_string(),
                "rewritten": true,
                "entries": rewritten.entries,
                "replaced": rewritten.replaced,
                "removed": rewritten.removed,
                "bytes": rewritten.bytes,
                "verified_bytes": bytes,
            });
        }
    }
    let strict_failure = assets_convert::strict_upscale_failure(
        strict,
        backend_line.starts_with("Lanczos"),
        &refusals,
        cpu_written,
    );
    let items: Vec<Value> = items.into_iter().take(limit.min(500)).collect();
    let report = json!({
        "gamedata": root.display().to_string(),
        "seconds": started.elapsed().as_secs_f64(),
        "dry": dry,
        "cancelled": watcher.cancelled(),
        "rule": match selection { Selection::Rule => RULE_MASK, Selection::Grounds => RULE_GROUNDS, Selection::List(_) => "list" },
        "record_present": record_present,
        "record_created": record_created && !dry,
        "record_would_be_written": record_created && dry,
        "targets": target_count,
        "repaired": repaired,
        "restamped": restamped,
        "checked": checked,
        "spilled_before": spilled_before_total,
        "spilled_after": spilled_after_total,
        "mask_texels_before": mask_texels_before,
        "upscale_backend": backend_line,
        "upscale_warning": warning,
        "refused": refusals.len(),
        "refusals": refusals.iter().take(20).cloned().collect::<Vec<_>>(),
        "missing": missing.iter().take(20).cloned().collect::<Vec<_>>(),
        "missing_count": missing.len(),
        "items": items,
        "pack": pack_report,
        "strict_upscale": strict,
        "strict_failed": strict_failure.is_some(),
    });
    if let Some(why) = strict_failure {
        eprintln!("[assets.repair] {why}");
        return Err(Error::new(ErrorKind::Schema).context(why));
    }
    Ok(report)
}

/// Read an install texture by its key.
fn read_source(install: &Vfs, key: &str) -> Option<Vec<u8>> {
    install.read_virtual(key).ok()
}

/// Re-encode one repaired upscale (the same HD alpha/colour rules the converter applies) and
/// write its KTX2. Returns the output's spilled-texel count after the encode, its file and the
/// record entry.
fn finish_target(
    target: &Target,
    rgba: Vec<u8>,
    w: u32,
    h: u32,
    hd_dir: &Path,
) -> Result<(usize, PathBuf, Entry), String> {
    let source_bytes = target
        .source_bytes
        .as_deref()
        .ok_or("the shipped source is absent")?;
    let (rgba, w, h) = if target.downscale == 2 {
        assets_convert::downscale_half_rgba_channel_separated(&rgba, w, h)
            .ok_or("the downscale refused the image")?
    } else {
        (rgba, w, h)
    };
    let source = sf_image::decode(source_bytes).map_err(|e| e.to_string())?;
    let (entry, files) =
        assets_convert::encode_hd_repair(&target.stem, rgba, w, h, source_bytes, source_bytes)
            .map_err(|e| e.to_string())?;
    let Some((name, data)) = files.first() else {
        return Err("the encode wrote no file".to_string());
    };
    let path = hd_dir.join(name);
    std::fs::write(&path, data).map_err(|e| format!("{name}: {e}"))?;
    let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    // The rule's own test after the encode: no source hole the copy draws (BC7 keeps alpha 0 at
    // 0). The mask-texel count of the new copy is not 0 - its band is the shipped alpha, which a
    // BC7 encode rounds by a level - and it is not a defect.
    let after = spilled_of(&bytes, &source);
    Ok((after, path, entry))
}

/// The CPU path of one repair target: the same channel-separated kernel the converter uses, the
/// colour restoration against the shipped source, then the HD rules ([`finish_target`]).
fn cpu_upscale_target(target: &Target, hd_dir: &Path) -> Result<(usize, PathBuf, Entry), String> {
    let source_bytes = target
        .source_bytes
        .as_deref()
        .ok_or("the shipped source is absent")?;
    let source = sf_image::decode(source_bytes).map_err(|e| e.to_string())?;
    let (mut rgba, w, h) = assets_convert::upscale_rgba_channel_separated(
        &source.pixels,
        source.width,
        source.height,
        target.factor,
    )
    .ok_or("the upscale refused the image")?;
    if !is_normal_map(&source.pixels) {
        let tiled = target
            .source
            .as_deref()
            .is_some_and(gpu_upscale::is_tiling_key);
        assets_convert::restore_source_colour(
            &mut rgba,
            w,
            h,
            &source.pixels,
            source.width,
            source.height,
            tiled,
            sf_assets::curated_textures::is_ground_stem(&target.stem),
        );
    }
    finish_target(target, rgba, w, h, hd_dir)
}

/// Update the record of one repaired output with its whole recipe.
fn mark_entry(manifest: &mut Manifest, target: &Target, id: &str, spilled_after: usize) {
    let key = format!("hd:{}", target.stem);
    let shipped_hash = target
        .source_bytes
        .as_deref()
        .map_or(0, sf_assets::bc_encode::fnv1a64);
    let Some(entry) = manifest.entries.get_mut(&key) else {
        return;
    };
    entry.tool = TOOL.to_string();
    entry.upscale = id.to_string();
    entry.upscale_settings = upscale_settings(target.factor, target.downscale);
    entry.source = target.source.clone().unwrap_or_default();
    entry.shipped_hash = shipped_hash;
    entry.mask_rule = MASK_RULE;
    let note = if spilled_after == 0 {
        format!(
            "repaired: {} spilled texels -> 0",
            target.mask_texels_before
        )
    } else {
        format!(
            "repaired: {} spilled texels -> {spilled_after} left",
            target.mask_texels_before
        )
    };
    entry.note = if entry.note.is_empty() {
        note
    } else {
        format!("{}; {note}", entry.note)
    };
}

fn item_json(target: &Target, after: usize, id: &str) -> Value {
    json!({
        "stem": target.stem,
        "source": target.source,
        "factor": target.factor,
        "downscale": target.downscale,
        "upscale": id,
        "holes_before": target.holes_before,
        "mask_texels_before": target.mask_texels_before,
        "spilled_before": target.holes_before,
        "spilled_after": after,
    })
}

/// The stamp a pack carries inside itself (`textures_hd/pack-info.json`, or `pack-info.json` at
/// the root): its converter tool and settings, when it has one.
fn pack_stamp(archive: &sf_pack::Archive) -> Option<(String, String)> {
    for name in ["textures_hd/pack-info.json", "pack-info.json"] {
        let Ok(bytes) = archive.read(name) else {
            continue;
        };
        let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
            continue;
        };
        let text = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string()
        };
        if !text("tool").is_empty() {
            return Some((text("tool"), text("settings")));
        }
    }
    None
}

/// One record entry per `textures_hd/*.ktx2` of `archive`: the shipped source and its hash, the
/// placed upscaler id and the mask-rule version the pack may honestly claim. A pack whose stamp
/// is not this converter's (or has none) is recorded as the previous converter with mask rule 0:
/// a rule-repair then examines its cut-outs rather than trusting a claim nobody made.
fn record_outputs(
    archive: &sf_pack::Archive,
    install: &Vfs,
    install_stems: &BTreeMap<String, String>,
    stamped: Option<(&str, &str)>,
    from: &str,
) -> BTreeMap<String, Entry> {
    // The record states the pack's own converter, not "the nearest one we accept": a texfmt-7
    // pack is recorded as texfmt-7 with mask rule 0, so the next rule pass examines it - treating
    // it as texfmt-8 would claim a mask rule the pack never ran.
    let tool = match stamped.map(|(tool, _)| tool) {
        Some(tool) if tool == TOOL => TOOL.to_string(),
        _ => sf_assets::curated_textures::CONVERTER_TOOL_PREVIOUS.to_string(),
    };
    let mask_rule = mask_rule_of_tool(&tool);
    let settings = stamped.map_or("(no stamp)", |(_, settings)| settings);
    let mut entries = BTreeMap::new();
    for entry in archive.entries() {
        let Some(name) = entry.name.strip_prefix("textures_hd/") else {
            continue;
        };
        if name.contains('/') || !name.ends_with(".ktx2") {
            continue;
        }
        let stem = texture_stem(name);
        let (source, shipped_hash, source_bytes) = match install_stems.get(&stem) {
            Some(key) => match install.read_virtual(key) {
                Ok(bytes) => (
                    key.clone(),
                    sf_assets::bc_encode::fnv1a64(&bytes),
                    bytes.len() as u64,
                ),
                Err(_) => (key.clone(), 0, 0),
            },
            None => (String::new(), 0, 0),
        };
        entries.insert(
            format!("hd:{stem}"),
            Entry {
                source_hash: 0,
                tool: tool.clone(),
                output: name.to_string(),
                sidecar: String::new(),
                class: sf_assets::bc_encode::Class::Colour,
                width: 0,
                height: 0,
                source_bytes,
                output_bytes: entry.original_size,
                gpu_bytes: entry.original_size,
                gpu_bytes_before: entry.original_size,
                psnr: 0.0,
                note: format!("placed as it is from {from}; the upscaler was not recorded"),
                upscale: UPSCALE_PLACED.to_string(),
                upscale_settings: if settings.is_empty() {
                    "(no stamp)".to_string()
                } else {
                    settings.to_string()
                },
                source,
                shipped_hash,
                mask_rule,
                edge_rule: 0,
                origin: String::new(),
            },
        );
    }
    entries
}

/// The record a **placed** ready-made pack gets when the setup puts it into the install: one
/// entry per `textures_hd/*.ktx2`, naming the shipped source and its hash, the placed upscaler id
/// and an honest mask-rule version.
///
/// `stamped` says whether the pack carried a `pack-info.json` of this setup's own converter. An
/// unstamped pack is written with the previous converter's tag and mask rule `0` ("not
/// recorded"): the next rule-repair examines its cut-outs instead of trusting a claim nobody
/// made. A pack that already carries a record is left untouched.
pub fn adopt_placed_hd_pack(
    root: &Path,
    install_root: &Path,
    stamp_tool: &str,
    stamp_settings: &str,
    stamped: bool,
) -> R<Value> {
    let files = FolderFiles::open(root, "textures_hd");
    let pack = root.join(format!("textures_hd.{}", sf_pack::PACK_EXTENSION));
    if !pack.is_file() {
        return Err(io(
            "the placed pack is not there:",
            &pack,
            "nothing to record",
        ));
    }
    if Manifest::record_present(&files) {
        return Ok(json!({
            "status": "kept",
            "reason": "the pack already carries its per-output record",
            "entries": Manifest::load_in(&files).entries.len(),
        }));
    }
    let install = mount_install(install_root)?;
    let install_stems = install_texture_stems(&install);
    let archive = sf_pack::Archive::open(&pack)
        .map_err(|e| Error::new(ErrorKind::Io).context(format!("{}: {e}", pack.display())))?;
    // The setup's own stamp wins when it is this converter's; a pack without one is recorded as
    // the previous converter with mask rule 0 (honest: nobody claimed the rule).
    let inner = pack_stamp(&archive);
    let (stamp_tool, stamp_settings) = match (inner, stamped) {
        (Some((tool, settings)), _) => (tool, settings),
        (None, true) => (stamp_tool.to_string(), stamp_settings.to_string()),
        (None, false) => (String::new(), String::new()),
    };
    let from = pack
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let entries = record_outputs(
        &archive,
        &install,
        &install_stems,
        Some((&stamp_tool, &stamp_settings)),
        &from,
    );
    let with_source = entries.values().filter(|e| !e.source.is_empty()).count();
    if entries.is_empty() {
        return Err(schema(
            "the placed pack holds no textures_hd/*.ktx2 to record",
        ));
    }
    // The plan the pack honestly is (ASSETS-02-7): a ready-made set may hold its grounds only as
    // chart levels, and the record must not claim the current plan for them - the next setup run
    // reads the stamp and converts them again. The ground stems the install ships a `.dds` for
    // decide, the same rule the game and the repair read.
    let grounds_dds: Vec<String> = install
        .keys()
        .iter()
        .filter_map(|key| {
            let file = key.strip_prefix("texture/")?;
            if file.contains('/') || !file.ends_with(".dds") {
                return None;
            }
            let stem = texture_stem(file);
            sf_assets::curated_textures::is_ground_stem(&stem).then_some(stem)
        })
        .collect();
    let served: std::collections::HashSet<String> = entries
        .keys()
        .filter_map(|key| key.strip_prefix("hd:").map(str::to_string))
        .collect();
    let source_plan = sf_assets::curated_textures::record_plan_of(
        &served,
        grounds_dds.iter().map(String::as_str),
    );
    let mask_rule = entries.values().next().map_or(0, |e| e.mask_rule);
    let manifest = Manifest {
        version: MANIFEST_VERSION,
        source_plan,
        entries,
    };
    manifest.save(&root.join("textures_hd"))?;
    let record = root.join("textures_hd/manifest.json");
    let record_bytes = std::fs::metadata(&record).map(|m| m.len()).unwrap_or(0);
    let mut replaced = BTreeMap::new();
    replaced.insert("manifest.json".to_string(), record);
    let mut bytes = 0u64;
    let rewritten = packwrite::rewrite_folder_pack(
        root,
        "textures_hd",
        &replaced,
        &BTreeSet::new(),
        &mut |n| {
            bytes += n;
            true
        },
    )?;
    Ok(json!({
        "status": "recorded",
        "entries": manifest.entries.len(),
        "with_source": with_source,
        "source_plan": manifest.source_plan,
        "grounds_to_convert": sf_assets::curated_textures::grounds_from_levels_only(
            &served,
            grounds_dds.iter().map(String::as_str),
        )
        .len(),
        "tool": manifest.entries.values().next().map(|e| e.tool.clone()).unwrap_or_default(),
        "mask_rule": mask_rule,
        "pack_entries": rewritten.entries,
        "record_bytes": record_bytes,
        "verified_bytes": bytes,
    }))
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::useless_vec
)]
mod tests {
    use super::*;
    use sf_image::ktx2::{AlphaClass, Ktx2Format, Ktx2Image};

    #[test]
    fn the_settings_of_an_entry_are_read_back() {
        assert_eq!(settings_of("x4"), (Some(4), 1));
        assert_eq!(settings_of("x4/2"), (Some(4), 2));
        assert_eq!(settings_of("x8/2"), (Some(8), 2));
        assert_eq!(settings_of("placed as it is"), (None, 1));
        assert_eq!(settings_of(""), (None, 1));
    }

    #[test]
    fn the_selection_names_a_rule_or_a_list() {
        assert!(matches!(
            selection(&json!({"rule": "cut-out-mask"})).unwrap(),
            Selection::Rule
        ));
        assert!(matches!(
            selection(&json!({"rule": "mask"})).unwrap(),
            Selection::Rule
        ));
        assert!(matches!(
            selection(&json!({"rule": "grounds"})).unwrap(),
            Selection::Grounds
        ));
        assert!(matches!(
            selection(&json!({"rule": "ground-plan"})).unwrap(),
            Selection::Grounds
        ));
        assert!(matches!(
            selection(&json!({"list": ["a", "hd:b"]})).unwrap(),
            Selection::List(_)
        ));
        assert!(selection(&json!({})).is_err());
        assert!(selection(&json!({"rule": "nope"})).is_err());
        assert!(selection(&json!({"rule": "mask", "list": ["a"]})).is_err());
    }

    /// ASSETS-02-7 from a **packed** HD folder with no PNGs: a ground the pack holds only as its
    /// chart level is made again from the install's own `.dds`, at the ground's own stem, and the
    /// record states the current plan afterwards. A ground that already has its own copy, and a
    /// ground the install ships as a level only, are left alone.
    #[test]
    fn a_ground_made_from_a_chart_level_is_made_again_from_its_own_dds() {
        let root = std::env::temp_dir().join(format!("of-hd-grounds-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let install = root.join("install");
        let gamedata = root.join("gamedata");
        std::fs::create_dir_all(install.join("texture")).unwrap();
        std::fs::create_dir_all(install.join("pak")).unwrap();
        std::fs::create_dir_all(&gamedata).unwrap();
        // A 32x32 ground `.dds` (the shipped shape, a quarter of the 1024 the pack must hold),
        // a `...D` strip map with no `.dds` in the install, and a plain texture.
        let picture = |seed: u8| -> Vec<u8> {
            let mut px = Vec::with_capacity(32 * 32 * 4);
            for i in 0..32 * 32 {
                px.extend_from_slice(&[seed, (i % 251) as u8, (i % 7) as u8, 255]);
            }
            sf_image::write_dds(
                &px,
                32,
                32,
                sf_image::dds_write::DdsWriteFormat::Bgra8,
                true,
            )
            .unwrap()
        };
        std::fs::create_dir_all(install.join("texture/terrain")).unwrap();
        std::fs::write(
            install.join("texture/landscape_island_005_grass.dds"),
            picture(40),
        )
        .unwrap();
        std::fs::write(
            install.join("texture/landscape_island_008_rock.dds"),
            picture(90),
        )
        .unwrap();
        std::fs::write(
            install.join("texture/terrain/landscape_island_011_moss_l8.tga"),
            b"a chart level of a ground shipped without a .dds",
        )
        .unwrap();
        // The pack: the two grounds as their chart levels (the old plan), one ground already at
        // its own stem, and the level-only ground.
        let mut old = vec![0u8; 64 * 64 * 4];
        for (i, b) in old.iter_mut().enumerate() {
            *b = [7, 30, 200, 255][i % 4];
        }
        let old_image = |w: u32| {
            let mut levels = vec![(w, w, old.clone())];
            levels[0].2.truncate(w as usize * w as usize * 4);
            Ktx2Image {
                format: Ktx2Format::Bc7Srgb,
                width: w,
                height: w,
                levels: vec![sf_assets::bc_encode::encode_bc7(
                    &levels[0].2,
                    w,
                    w,
                    false,
                    |_, _, _| None,
                )],
                alpha: AlphaClass::Opaque,
                verdicts: None,
            }
        };
        let mut writer = sf_pack::PackWriter::new();
        for stem in [
            "landscape_island_005_grass_l8",
            "landscape_island_008_rock",
            "landscape_island_011_moss_l8",
        ] {
            writer.add(sf_pack::EntryInput::new(
                format!("textures_hd/{stem}.ktx2"),
                old_image(64).write(3).unwrap(),
            ));
        }
        writer.add(sf_pack::EntryInput::new(
            "textures_hd/manifest.json",
            br#"{"version":1,"entries":{}}"#.to_vec(),
        ));
        std::fs::write(gamedata.join("textures_hd.ofpak"), writer.finish().unwrap()).unwrap();

        let params = json!({
            "gamedata": gamedata.display().to_string(),
            "install": install.display().to_string(),
            "rule": "grounds",
            "allow_cpu_upscale": true,
        });
        let ctx = crate::commands::Context::new(&gamedata);
        // A dry run names the one ground that needs it and writes nothing.
        let dry = crate::hdrepair::cmd_assets_repair(&ctx, &{
            let mut p = params.clone();
            if let Some(obj) = p.as_object_mut() {
                obj.insert("dry".to_string(), Value::Bool(true));
            }
            p
        })
        .expect("the dry run plans");
        assert_eq!(dry["targets"], 1, "{dry}");
        assert_eq!(
            dry["items"][0]["source"], "texture/landscape_island_005_grass.dds",
            "{dry}"
        );
        // The real run: one ground re-made, from its own `.dds`.
        let report = crate::hdrepair::cmd_assets_repair(&ctx, &params).expect("the repair runs");
        assert_eq!(report["targets"], 1, "{report}");
        assert_eq!(report["repaired"], 1, "{report}");
        assert_eq!(
            report["items"][0]["stem"], "landscape_island_005_grass",
            "{report}"
        );
        assert_eq!(
            report["items"][0]["source"], "texture/landscape_island_005_grass.dds",
            "{report}"
        );
        let files = FolderFiles::open(&gamedata, "textures_hd");
        // The new copy is the ground's own stem, at its own picture's factor.
        let bytes = files
            .read("landscape_island_005_grass.ktx2")
            .expect("the ground's own copy is in the pack");
        let copy = Ktx2Image::parse(&bytes).unwrap();
        assert_eq!((copy.width, copy.height), (128, 128));
        // The other two are untouched: the ground that had its own copy, and the level-only one.
        assert!(files.read("landscape_island_008_rock.ktx2").is_some());
        assert!(files.read("landscape_island_011_moss_l8.ktx2").is_some());
        assert!(files.read("landscape_island_011_moss.ktx2").is_none());
        // The record states the current plan: a second run has nothing to do.
        let manifest = Manifest::load_in(&files);
        assert_eq!(
            manifest.source_plan,
            sf_assets::curated_textures::SOURCE_PLAN
        );
        assert!(manifest
            .entries
            .get("hd:landscape_island_005_grass")
            .is_some_and(|e| e.source.ends_with("landscape_island_005_grass.dds")));
        let again = crate::hdrepair::cmd_assets_repair(&ctx, &params).expect("the second run");
        assert_eq!(again["targets"], 0, "{again}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_factor_is_derived_only_from_a_whole_multiple() {
        assert_eq!(derive_factor((512, 512), (256, 256)), Some(2));
        assert_eq!(derive_factor((2048, 2048), (512, 512)), Some(4));
        assert_eq!(derive_factor((512, 256), (256, 256)), None);
        assert_eq!(derive_factor((511, 511), (256, 256)), None);
        assert_eq!(derive_factor((512, 512), (0, 0)), None);
    }
}
