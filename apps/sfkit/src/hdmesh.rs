// SPDX-License-Identifier: GPL-3.0-or-later
//! `assets.hdmesh`: the one-time HD-model conversion (`docs/spec/ASSETS-03-HDMESH.md`).
//!
//! Walks the unpacked install's `mesh/*.msb`, subdivides each one through `sf-meshhd` (reading
//! the paired `animation/*.bor` and `skinning/b20/*.bsi` when they exist), and writes
//! `<gamedata>/models_hd/<stem>.glb` plus a resumable `manifest.json`. The install is never
//! written to: only the curated folder is.
//!
//! Resumable and incremental (`ASSETS-r41.md`): an entry whose source hash and tool version match
//! the manifest is skipped, so a rerun only converts what changed.
//!
//! `extreme` makes the second figure set of ASSETS-03-18 instead: every figure at 4 segments into
//! `models_hd_extreme/`, sealed as `models_hd_extreme.ofpak` beside it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use sf_core::error::{Error, ErrorKind, R};
use sf_meshhd::{
    build, Category, HdOptions, FIGURE_SEGMENTS_DEFAULT, FIGURE_SEGMENTS_HIGH, TOOL_VERSION,
};

use crate::commands::Context;

/// The manifest format version.
const MANIFEST_FORMAT: u32 = 1;
/// How many converted models between manifest checkpoints.
const CHECKPOINT_EVERY: usize = 50;

fn write_manifest(
    path: &Path,
    corpus: &Path,
    out_root: &Path,
    entries: &BTreeMap<String, Value>,
) -> R<()> {
    let manifest = json!({
        "format": MANIFEST_FORMAT,
        "tool": "sf-meshhd",
        "tool_version": TOOL_VERSION,
        "generator": sf_assets::gltf::HD_GENERATOR,
        "source_root": corpus.display().to_string(),
        "out_root": out_root.display().to_string(),
        "entries": entries,
    });
    write_json(path, &manifest)
}

/// Run the conversion. See the module docs; `params` are the registry schema's fields.
pub fn run(ctx: &Context, params: &Value) -> R<Value> {
    run_with(ctx, params, &crate::jobs::Watcher::silent())
}

/// [`run`], reporting progress to `watcher` and stopping between models when it asks to (the
/// setup programme's bars and Stop button; a CLI call uses the silent watcher).
///
/// A stopped run writes its manifest first, so the next run continues from what is on disk.
pub fn run_with(ctx: &Context, params: &Value, watcher: &crate::jobs::Watcher) -> R<Value> {
    let corpus = resolve_corpus(params);
    let mesh_dir = corpus.join("mesh");
    if !mesh_dir.is_dir() {
        return Err(Error::new(ErrorKind::Io).context(format!(
            "the corpus has no mesh directory: {}",
            mesh_dir.display()
        )));
    }
    // A parameterless probe is a reach, not a job (`crate::probe`): with neither a category nor a
    // name, the call would subdivide the whole corpus - the work itself (5080 models, minutes).
    // The answer is a refusal that names what a conversion run says, before the corpus is walked.
    // An empty `names` list, or a category that names nothing, selects no model and answers dry.
    let selects_nothing = params
        .get("category")
        .and_then(Value::as_str)
        .is_some_and(|c| category_of(c).is_none())
        || params
            .get("names")
            .and_then(Value::as_array)
            .is_some_and(|a| a.is_empty());
    if selects_nothing {
        return Ok(json!({
            "status": "dry",
            "read_semantics": "no category or name selects any model; nothing was converted",
            "corpus": corpus.display().to_string(),
            "candidates": 0,
            "converted": 0,
            "skipped": 0,
            "failed": 0,
            "failures": [],
        }));
    }
    let extreme = params
        .get("extreme")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if params.get("category").is_none() && params.get("names").is_none() && !extreme {
        return Err(Error::new(ErrorKind::Schema)
            .context(
                "assets.hdmesh: name what to convert (category, names); a parameterless call \
                 would subdivide the whole corpus",
            )
            .context("see: sfkit command schema assets.hdmesh"));
    }

    let out_root = resolve_out(params);
    let set = if extreme {
        sf_meshhd::EXTREME_SET
    } else {
        sf_meshhd::BASE_SET
    };
    let models_dir = out_root.join(set);
    // `dry`: report what a run would do and write nothing (the setup's `--dry-run`).
    let dry = params.get("dry").and_then(Value::as_bool).unwrap_or(false);
    // The setup's own stage record's outputs (`openforce-setup.json`): consulted only when the
    // folder has no converter record (a pack built before the record was embedded). Names are
    // `models_hd/<stem>.glb`.
    let trusted: std::collections::BTreeSet<String> = params
        .get("trusted")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    // The folder as a re-run sees it: the loose files, with `models_hd.ofpak` behind them.
    let files = crate::folder_files::FolderFiles::open(&out_root, set);
    if !dry {
        std::fs::create_dir_all(&models_dir).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("create {}", models_dir.display()))
                .context(e.to_string())
        })?;
    }

    let only: Option<Category> = if extreme {
        Some(Category::Figure)
    } else {
        params
            .get("category")
            .and_then(Value::as_str)
            .and_then(category_of)
    };
    let names: Vec<String> = params
        .get("names")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let limit = params
        .get("limit")
        .and_then(Value::as_u64)
        .map(|n| n as usize)
        .unwrap_or(0);
    let force = params
        .get("force")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    // The figure quality (O5-42): 3 segments per source edge, 4 on "High". It changes only the
    // figures' output, so only a figure entry carries it (and an entry without it is the
    // 4-segment figure of the sf-meshhd 10 rule).
    let figure_segments = params
        .get("figure_segments")
        .and_then(Value::as_u64)
        .map_or(FIGURE_SEGMENTS_DEFAULT, |v| {
            (v as u32).clamp(FIGURE_SEGMENTS_DEFAULT, FIGURE_SEGMENTS_HIGH)
        });
    let figure_segments = if extreme {
        FIGURE_SEGMENTS_HIGH
    } else {
        figure_segments
    };
    // `max_levels` (1 or 2) caps the Loop levels; a different cap needs its own `out` folder
    // (or `force`), because the manifest keys entries by source and tool version only.
    let opts = HdOptions {
        max_levels: params
            .get("max_levels")
            .and_then(Value::as_u64)
            .map_or(HdOptions::default().max_levels, |v| v.clamp(0, 4) as u32),
        figure_segments: Some(figure_segments),
        ..HdOptions::default()
    };

    // The previous manifest, for the incremental skip.
    // The manifest lives in the converter's own folder (one writer per manifest: faces/, textures/
    // and models_hd/ each keep theirs), so two converters never rewrite the same file. It is read
    // through the pack when the installer sealed the folder (`models_hd.ofpak`).
    let manifest_path = models_dir.join("manifest.json");
    let previous = read_manifest_bytes(files.read("manifest.json").as_deref());

    let mut stems: Vec<String> = Vec::new();
    let entries = std::fs::read_dir(&mesh_dir).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("read {}", mesh_dir.display()))
            .context(e.to_string())
    })?;
    // Skinned parts that ship only under `skinning/b20` are candidates too.
    let skinned = std::fs::read_dir(corpus.join("skinning").join("b20"))
        .into_iter()
        .flatten();
    for entry in entries.flatten().chain(skinned.flatten()) {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("msb") {
            continue;
        }
        if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
            if !names.is_empty() && !names.iter().any(|n| stem.eq_ignore_ascii_case(n)) {
                continue;
            }
            if let Some(cat) = only {
                if Category::of_name(stem).family() != cat {
                    continue;
                }
            }
            stems.push(stem.to_string());
        }
    }
    stems.sort_by_key(|s| s.to_ascii_lowercase());
    stems.dedup_by(|a, b| a.eq_ignore_ascii_case(b));

    let mut manifest_entries: BTreeMap<String, Value> = previous;
    let mut converted = 0usize;
    // A dry run: the models a real run would convert (nothing was written).
    let mut would_convert = 0usize;
    // Whether this run added or replaced an entry: an unchanged record is not rewritten (a loose
    // manifest would make the folder pack new for nothing).
    let mut changed = false;
    let mut skipped = 0usize;
    let mut failed: Vec<Value> = Vec::new();
    let mut checked = 0usize;
    let mut cancelled = false;

    for stem in &stems {
        if limit > 0 && converted >= limit {
            break;
        }
        checked += 1;
        if checked.is_multiple_of(16) || checked == stems.len() {
            watcher.report(crate::jobs::Progress {
                written: converted,
                skipped,
                failed: failed.len(),
                ..crate::jobs::Progress::counted(crate::jobs::Stage::Models, checked, stems.len())
            });
        }
        if watcher.cancelled() {
            cancelled = true;
            break;
        }
        // No per-file record and the setup's stage record names this model: current without
        // reading its sources (a packed install's record was never embedded).
        if !force
            && !manifest_entries.contains_key(stem)
            && !trusted.is_empty()
            && trusted.contains(&format!("models_hd/{stem}.glb"))
            && files.present(&format!("{stem}.glb"))
        {
            skipped += 1;
            continue;
        }
        // A skinned figure part is drawn from `skinning/b20/<stem>.msb`, the mesh its `.bsi`
        // palettes describe (`sf_render::figure_model`); `mesh/<stem>.msb` is a different
        // submesh split whose bone bytes the `.bsi` does not index. Convert what is drawn.
        let skinned_msb = corpus
            .join("skinning")
            .join("b20")
            .join(format!("{stem}.msb"));
        let msb_path = if skinned_msb.is_file() {
            skinned_msb
        } else {
            mesh_dir.join(format!("{stem}.msb"))
        };
        let bor_path = corpus.join("animation").join(format!("{stem}.bor"));
        let bsi_path = corpus
            .join("skinning")
            .join("b20")
            .join(format!("{stem}.bsi"));
        let source_hash = source_hash(&[&msb_path, &bor_path, &bsi_path]);

        let recorded_current = manifest_entries.get(stem).is_some_and(|entry| {
            entry.get("source_hash").and_then(Value::as_str) == Some(source_hash.as_str())
                && entry.get("tool").and_then(Value::as_str) == Some(TOOL_VERSION)
                && (Category::of_name(stem) != Category::Figure
                    || entry_figure_segments(Some(entry)) == figure_segments)
        });
        // No record at all (a pack built before the record was embedded): the setup's stage
        // record names the output, and the folder serves it loose or from the pack.
        let trusted_current = !manifest_entries.contains_key(stem)
            && !trusted.is_empty()
            && trusted.contains(&format!("models_hd/{stem}.glb"));
        let glb = format!("{stem}.glb");
        if !force && (recorded_current || trusted_current) && files.present(&glb) {
            skipped += 1;
            continue;
        }
        if dry {
            would_convert += 1;
            continue;
        }

        match convert_one(
            &corpus,
            stem,
            &msb_path,
            &bor_path,
            &bsi_path,
            &models_dir,
            &opts,
        ) {
            Ok(entry) => {
                manifest_entries.insert(stem.clone(), entry);
                changed = true;
                converted += 1;
                // Resumable: an interrupted run keeps what it finished.
                if converted.is_multiple_of(CHECKPOINT_EVERY) {
                    write_manifest(&manifest_path, &corpus, &out_root, &manifest_entries)?;
                }
            }
            Err(e) => {
                failed.push(json!({ "stem": stem, "reason": e.to_string() }));
            }
        }
    }

    let fell_back: Vec<&String> = manifest_entries
        .iter()
        .filter(|(_, e)| e.get("fell_back").and_then(Value::as_bool) == Some(true))
        .map(|(stem, _)| stem)
        .collect();
    if changed {
        write_manifest(&manifest_path, &corpus, &out_root, &manifest_entries)?;
    }
    // The models this run skipped keep their `.glb`; a folder converted before the cooked twins
    // (or a `.glb` written by hand) gets its twin here, and a stale or orphan twin goes. Only
    // loose models are cooked here: a packed folder's twins are already in the pack.
    let cook = if dry {
        sf_render::cooked_mesh::CookReport::default()
    } else {
        sf_render::cooked_mesh::cook_stale(&models_dir)?
    };

    // The whole second set is sealed; a partial run (names, a limit, a failure) is not a set.
    let whole = names.is_empty() && limit == 0 && failed.is_empty() && !cancelled;
    let pack = if extreme && !dry && whole {
        Some(seal_extreme(&out_root)?)
    } else {
        None
    };

    let _ = ctx;
    Ok(json!({
        "pack": pack,
        "out": out_root.display().to_string(),
        "dry": dry,
        "would_write": would_convert,
        "manifest": manifest_path.display().to_string(),
        "cooked": { "fresh": cook.fresh, "cooked": cook.cooked, "unreadable": cook.skipped, "removed": cook.removed },
        "candidates": stems.len(),
        "converted": converted,
        "skipped": skipped,
        "failed": failed.len(),
        "cancelled": cancelled,
        "failures": failed,
        "fell_back": fell_back,
    }))
}

/// Seal `<out>/models_hd_extreme` as `<out>/models_hd_extreme.ofpak`: the models, their cooked
/// twins and the stamp the setup reads (`openforce-setup`'s `packs`). The converter's manifest
/// stays out: it records this machine's paths and the pack is made to be published.
fn seal_extreme(out_root: &Path) -> R<Value> {
    let set = sf_meshhd::EXTREME_SET;
    let dir = out_root.join(set);
    let stamp = json!({
        "format": 1,
        "pack": set,
        "tool": TOOL_VERSION,
        "settings": format!("figure figure_segments {FIGURE_SEGMENTS_HIGH}"),
        "setup_version": env!("CARGO_PKG_VERSION"),
    });
    write_json(&dir.join("pack-info.json"), &stamp)?;
    let io = |what: &str, e: String| {
        Error::new(ErrorKind::Io)
            .context(format!("{what} {}", dir.display()))
            .context(e)
    };
    let mut inputs = Vec::new();
    for entry in std::fs::read_dir(&dir).map_err(|e| io("read", e.to_string()))? {
        let path = entry.map_err(|e| io("read", e.to_string()))?.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name == "pack-info.json" || name.ends_with(".glb") || name.ends_with(".ofm") {
            inputs.push(sf_pack::StreamInput::new(format!("{set}/{name}"), &path));
        }
    }
    inputs.sort_by(|a, b| a.name.cmp(&b.name));
    let out = out_root.join(format!("{set}.{}", sf_pack::PACK_EXTENSION));
    let temp = out.with_extension("ofpak.tmp");
    let report =
        sf_pack::pack_files(&temp, inputs, &mut |_| true).map_err(|e| io("pack", e.to_string()))?;
    std::fs::rename(&temp, &out).map_err(|e| io("replace the pack of", e.to_string()))?;
    Ok(json!({
        "path": out.display().to_string(),
        "entries": report.entries.len(),
        "bytes": report.file_len,
    }))
}

/// Convert one model and return its manifest entry.
fn convert_one(
    corpus: &Path,
    stem: &str,
    msb_path: &Path,
    bor_path: &Path,
    bsi_path: &Path,
    models_dir: &Path,
    opts: &HdOptions,
) -> R<Value> {
    let msb_bytes = read(msb_path)?;
    let msb = sf_assets::msb::MsbDocument::parse(&msb_bytes)
        .map_err(|e| e.context(format!("parse {}", msb_path.display())))?;
    let bor = std::fs::read(bor_path)
        .ok()
        .and_then(|b| sf_assets::bor::BorDocument::parse(&b).ok());
    let bsi = std::fs::read(bsi_path)
        .ok()
        .and_then(|b| sf_assets::bsi::BsiDocument::parse(&b).ok());
    let category = Category::of_name(stem);
    let (hd, stats) = build(&msb, bsi.as_ref(), bor.as_ref(), category, opts);
    let glb = sf_assets::gltf::write_glb(&hd);
    let out_path = models_dir.join(format!("{stem}.glb"));
    // The loader takes the cooked twin (`.ofm`, ASSETS-03-17) before the `.glb`: the old twin
    // goes first, so an interrupted run never leaves it shadowing the new model, and the new
    // twin is cooked from the mesh in hand.
    let twin = sf_render::cooked_mesh::twin_of(&out_path);
    if twin.exists() {
        std::fs::remove_file(&twin).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("remove the stale {}", twin.display()))
                .context(e.to_string())
        })?;
    }
    write_atomic(&out_path, &glb)?;
    let cooked_bytes = sf_render::cooked_mesh::write_twin(&out_path, &hd)?;
    let source_hash = source_hash(&[msb_path, bor_path, bsi_path]);
    let source = msb_path
        .strip_prefix(corpus)
        .unwrap_or(msb_path)
        .display()
        .to_string();
    Ok(json!({
        "source": source,
        "scheme": stats.scheme.map(|s| format!("{s:?}")),
        "skin_gap": stats.skin_gap,
        // A figure without the smooth surface (FACE-02-71): drawn with the patches of ASSETS-03-17.
        "fell_back": (category == Category::Figure && !stats.smooth).then_some(true),
        "bones": hd.bones.len(),
        "source_hash": source_hash,
        "tool": TOOL_VERSION,
        "bytes": glb.len(),
        "cooked_bytes": cooked_bytes,
        "category": format!("{category:?}"),
        "level": stats.level,
        "source_triangles": stats.source_triangles,
        "output_triangles": stats.output_triangles,
        "output_vertices": stats.output_vertices,
        "submeshes": stats.submeshes,
        "bbox_ratio": (stats.bbox_ratio * 1000.0).round() / 1000.0,
        "figure_segments": (category == Category::Figure)
            .then(|| opts.figure_segments.unwrap_or(FIGURE_SEGMENTS_DEFAULT)),
    }))
}

/// The figure quality a manifest entry was converted at: what it records, else the 4 segments
/// of the sf-meshhd 10 rule that wrote entries before the setting existed.
fn entry_figure_segments(entry: Option<&Value>) -> u32 {
    entry
        .and_then(|e| e.get("figure_segments"))
        .and_then(Value::as_u64)
        .map_or(FIGURE_SEGMENTS_HIGH, |v| v as u32)
}

fn read(path: &Path) -> R<Vec<u8>> {
    std::fs::read(path).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("read {}", path.display()))
            .context(e.to_string())
    })
}

fn resolve_corpus(params: &Value) -> PathBuf {
    if let Some(p) = params.get("corpus").and_then(Value::as_str) {
        return PathBuf::from(p);
    }
    if let Some(p) = std::env::var_os("SPELLFORCE_CORPUS").filter(|v| !v.is_empty()) {
        return PathBuf::from(p);
    }
    // The nearest ancestor of the workspace that has a `game_data` folder: the parent of `Rust`
    // in the main tree, but further up inside a worktree (`Rust/.claude/worktrees/<lane>`).
    crate::commands::repo_root()
        .and_then(|rust| {
            rust.ancestors()
                .skip(1)
                .map(|dir| dir.join("game_data").join("unpacked"))
                .find(|candidate| candidate.is_dir())
        })
        .unwrap_or_else(|| PathBuf::from("game_data/unpacked"))
}

fn resolve_out(params: &Value) -> PathBuf {
    if let Some(p) = params.get("out").and_then(Value::as_str) {
        return PathBuf::from(p);
    }
    sf_assets::gamedata::GamedataDir::resolve()
        .map(|d| d.root().to_path_buf())
        .unwrap_or_else(|| PathBuf::from("gamedata"))
}

fn category_of(name: &str) -> Option<Category> {
    match name.to_ascii_lowercase().as_str() {
        "building" | "buildings" => Some(Category::Building),
        "nature" => Some(Category::Nature),
        "figure" | "figures" => Some(Category::Figure),
        _ => None,
    }
}

/// A stable 64-bit FNV-1a over the files that feed one model (missing files hash as empty), so
/// the incremental skip survives a process restart.
fn source_hash(paths: &[&Path]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for path in paths {
        if let Ok(bytes) = std::fs::read(path) {
            for b in bytes {
                hash ^= u64::from(b);
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
        // A separator, so file boundaries matter.
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn read_manifest_bytes(bytes: Option<&[u8]>) -> BTreeMap<String, Value> {
    bytes
        .and_then(|b| serde_json::from_slice::<Value>(b).ok())
        .and_then(|v| {
            v.get("entries")
                .and_then(Value::as_object)
                .map(|o| o.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
        })
        .unwrap_or_default()
}

fn write_json(path: &Path, value: &Value) -> R<()> {
    let text = serde_json::to_string_pretty(value).map_err(|e| {
        Error::new(ErrorKind::Internal)
            .context("serialise hd manifest")
            .context(e.to_string())
    })?;
    write_atomic(path, text.as_bytes())
}

/// Write through a temporary sibling and rename, so a killed run never leaves a torn file.
fn write_atomic(path: &Path, bytes: &[u8]) -> R<()> {
    let tmp = path.with_extension("tmp");
    let io = |what: &str, e: std::io::Error| {
        Error::new(ErrorKind::Io)
            .context(format!("{what} {}", path.display()))
            .context(e.to_string())
    };
    std::fs::write(&tmp, bytes).map_err(|e| io("write", e))?;
    std::fs::rename(&tmp, path).map_err(|e| io("rename onto", e))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    /// O5-42: a figure entry records the quality it was converted at, and an entry from before
    /// the setting (the sf-meshhd 10 rule) counts as the 4-segment figure, so a default (3)
    /// run converts it again while a High (4) run keeps it.
    #[test]
    fn a_figure_entry_without_a_recorded_quality_is_the_four_segment_one() {
        assert_eq!(entry_figure_segments(None), FIGURE_SEGMENTS_HIGH);
        assert_eq!(
            entry_figure_segments(Some(&json!({ "tool": TOOL_VERSION }))),
            FIGURE_SEGMENTS_HIGH
        );
        assert_eq!(
            entry_figure_segments(Some(&json!({ "figure_segments": 3 }))),
            3
        );
    }

    /// A conversion that rewrites a model's `.glb` rewrites its cooked twin too: a twin left from
    /// an older model would be loaded first (ASSETS-03-17). Skips without `SPELLFORCE_CORPUS`.
    #[test]
    fn a_converted_model_gets_its_own_twin() {
        let Some(corpus) = std::env::var_os("SPELLFORCE_CORPUS").filter(|v| !v.is_empty()) else {
            return;
        };
        let out = std::env::temp_dir().join(format!("of-hdmesh-twin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&out);
        let models = out.join("models_hd");
        std::fs::create_dir_all(&models).unwrap();
        // A stale twin from some other model.
        let other = sf_assets::gltf::HdMesh {
            submeshes: Vec::new(),
            bones: Vec::new(),
            bounds: ([9.0; 3], [9.0; 3]),
        };
        std::fs::write(
            models.join("box.ofm"),
            sf_render::cooked_mesh::write_ofm(&other),
        )
        .unwrap();
        let ctx = Context::new_cli(&out);
        let params = json!({
            "corpus": PathBuf::from(corpus).to_string_lossy(),
            "out": out.to_string_lossy(),
            "names": ["box"],
            "force": true,
        });
        let report = run(&ctx, &params).unwrap();
        assert_eq!(report["converted"], 1, "{report}");
        let glb =
            sf_assets::gltf::read_glb(&std::fs::read(models.join("box.glb")).unwrap()).unwrap();
        let twin =
            sf_render::cooked_mesh::read_ofm(&std::fs::read(models.join("box.ofm")).unwrap())
                .unwrap();
        assert_eq!(twin.bounds, glb.bounds);
        assert_eq!(twin.submeshes.len(), glb.submeshes.len());
        // A second run skips the model and finds its twin fresh.
        let again = run(
            &ctx,
            &json!({
                "corpus": params["corpus"],
                "out": params["out"],
                "names": ["box"],
            }),
        )
        .unwrap();
        assert_eq!(again["skipped"], 1, "{again}");
        assert_eq!(again["cooked"]["fresh"], 1, "{again}");
        let _ = std::fs::remove_dir_all(&out);
    }
}
