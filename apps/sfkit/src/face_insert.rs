// SPDX-License-Identifier: GPL-3.0-or-later
//! `face.insert` (FACE-02-17): the template face insert for figure meshes, written into
//! `<gamedata>/faces/heads/<stem>.glb` (the head asset FACE-02-20 reads), resumable through
//! `faces/manifest.json`. Per head: the sources from the mounted install (mods included) and the
//! game folder (`models_hd/<stem>.glb`, `faces/overrides/<stem>.json`), the fit, the quality gate,
//! the export and the packing ([`sf_facefit::pipeline`]). A head that fails the gate is recorded
//! with its reasons and not written; a head whose sources, template and tool are unchanged is
//! skipped. The setup's original install supplies shipped sources even when its packed copy has
//! pruned them; a record made against that older pruned view is accepted per output while the
//! stage record attests the same install and tool.

use crate::commands::{run_dir_for, Context};
use crate::face::mounted_vfs;
use crate::face_speakers::{INSERT_REJECTS, SPEAKING_MESHES};
use crate::folder_files::StandIn;
use crate::jobs::{Progress, Stage, Watcher};
use serde_json::{json, Value};
use sf_core::error::{Error, ErrorKind, R};
use sf_face::convert::{faces_dir, gamedata_dir, override_path, Entry, Manifest};
use sf_facefit::ict::{Template, EXPRESSIONS};
use sf_facefit::pipeline::{self, HeadResult, Settings, SourceHashes};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

fn schema(msg: impl Into<String>) -> Error {
    Error::new(ErrorKind::Schema).context(msg.into())
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The manifest key of a head.
pub fn head_key(stem: &str) -> String {
    format!("heads/{stem}")
}

/// The HD folder: `OPENFORCE_MODELS_HD`, else `<gamedata>/models_hd`.
fn hd_folder(gamedata: &Path) -> PathBuf {
    std::env::var_os("OPENFORCE_MODELS_HD")
        .filter(|v| !v.is_empty())
        .map_or_else(|| gamedata.join("models_hd"), PathBuf::from)
}

/// The template folder a call reads: `params.ict` (the installer's unpacked, bundled template),
/// else the fitter's own lookup (`ICT_FACEKIT`, then the development checkout).
fn ict_folder(params: &Value) -> PathBuf {
    params
        .get("ict")
        .and_then(Value::as_str)
        .map_or_else(sf_facefit::host::ict_dir, PathBuf::from)
}

/// Whether a face template is on this machine (`ict`: the folder to look in, else the fitter's
/// own lookup); without it no head can be fitted (the installer skips the heads then).
pub fn template_available(ict: Option<&Path>) -> bool {
    crate::face_template::is_template(
        &ict.map_or_else(sf_facefit::host::ict_dir, Path::to_path_buf),
    )
}

/// The fitter's tool tag as the manifest records it (a head made by another tag is refitted).
pub fn tool_tag() -> String {
    pipeline::tool_tag().to_string()
}

/// `face.insert`: fit, check, pack and write the face heads of the chosen meshes.
pub fn cmd_face_insert(ctx: &Context, params: &Value) -> R<Value> {
    cmd_face_insert_with(ctx, params, &Watcher::silent())
}

/// [`cmd_face_insert`] with progress (`Stage::FaceHeads`, one count per head, a current one
/// counted as done too) and a stop: the watcher's flag is looked at before each head, so the
/// heads being fitted finish (at most one head's budget) and the report says `"cancelled": true`.
/// Every finished head is already in `faces/manifest.json`, so the next run skips it.
pub fn cmd_face_insert_with(ctx: &Context, params: &Value, watcher: &Watcher) -> R<Value> {
    let gamedata = params
        .get("gamedata")
        .and_then(Value::as_str)
        .map_or_else(gamedata_dir, PathBuf::from);
    let faces = faces_dir(&gamedata);
    let threads = params
        .get("threads")
        .and_then(Value::as_u64)
        .map_or(4, |t| t.clamp(1, 32) as usize);
    let limit = params
        .get("limit")
        .and_then(Value::as_u64)
        .map_or(usize::MAX, |l| l as usize);
    let filter = params
        .get("filter")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    let speakers = params.get("speakers").and_then(Value::as_bool);
    let flag = |k: &str| params.get(k).and_then(Value::as_bool).unwrap_or(false);
    // A parameterless probe is a reach, not a job (`crate::probe`): name what to convert.
    if filter.is_empty() && limit == usize::MAX && speakers.is_none() {
        return Err(schema(
            "face.insert: name what to convert (filter, limit, speakers) - a parameterless \
             call would fit every speaking head",
        ));
    }
    if limit == 0 {
        return Ok(json!({
            "status": "dry",
            "read_semantics": "limit 0 selects no mesh; nothing was converted",
            "gamedata": gamedata.display().to_string(),
            "written": 0, "skipped": 0, "failed": 0,
        }));
    }
    let settings = Settings {
        nearest_weights: false,
        pack: (!flag("full")).then(Default::default),
        keep_failed: flag("keep_failed"),
        picture: flag("pictures"),
        cut: flag("cut"),
    };
    // `dry`: report what a run would do and write nothing (the setup's `--dry-run`).
    let dry = params.get("dry").and_then(Value::as_bool).unwrap_or(false);
    // The folders as a re-run sees them: the loose files, with `faces.ofpak`/`models_hd.ofpak`
    // behind them (a packed install keeps the heads and the hosts only in their packs).
    let files = crate::folder_files::FolderFiles::open(&gamedata, "faces");
    let hd_dir = hd_folder(&gamedata);
    let hd_files = match std::env::var_os("OPENFORCE_MODELS_HD") {
        Some(v) if !v.is_empty() => crate::folder_files::FolderFiles::loose(&hd_dir),
        _ => crate::folder_files::FolderFiles::open(&gamedata, "models_hd"),
    };
    // The setup's own stage record's outputs (`openforce-setup.json`): consulted only for a head
    // the converter manifest has no entry for.
    let trusted_set: std::collections::BTreeSet<String> = params
        .get("trusted")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let stand_in = StandIn::new(&trusted_set);
    // Only the setup supplies this: its stage record has the same install fingerprint, tool and
    // settings. It permits the copy's source view to stand as evidence for an existing record; it
    // never makes an unrecorded output current by itself.
    let stage_current = params
        .get("stage_current")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let vfs = mounted_vfs(params)?;
    let installed_vfs = if stage_current {
        let install = params
            .get("install")
            .and_then(Value::as_str)
            .filter(|path| !path.trim().is_empty())
            .map(PathBuf::from);
        install
            .map(|root| crate::face::mounted_vfs_over(&root, &root))
            .transpose()?
    } else {
        None
    };
    // The meshes: the speaking set (default), or every figure mesh the install has.
    let mut stems: Vec<String> = if speakers.unwrap_or(true) {
        SPEAKING_MESHES.iter().map(|s| (*s).to_string()).collect()
    } else {
        let mut all: Vec<String> = vfs
            .keys()
            .into_iter()
            .filter_map(|k| k.strip_prefix("skinning/b20/")?.strip_suffix(".msb"))
            .filter(|s| s.starts_with("figure_"))
            .map(str::to_string)
            .collect();
        all.sort();
        all
    };
    stems.retain(|s| s.contains(&filter));
    stems.truncate(limit);
    // FACE-02-28: covered faces get no insert; an older file and its manifest entry go.
    let rejected = take_rejects(&mut stems, &faces, &files, dry);

    let ict = ict_folder(params);
    let template_hash = pipeline::template_hash(&ict);
    let started = std::time::Instant::now();
    let template = Arc::new(Template::load(&ict, &EXPRESSIONS)?);
    // The per-head time budget (seconds): a head over it is recorded as failed (`timeout`).
    let budget = params
        .get("budget_seconds")
        .and_then(Value::as_u64)
        .map_or(pipeline::HEAD_BUDGET, |s| {
            std::time::Duration::from_secs(s.max(1))
        });
    let template_seconds = started.elapsed().as_secs_f64();
    let pictures = if settings.picture {
        Some(run_dir_for(ctx, params, "face_insert")?)
    } else {
        None
    };
    let manifest = Mutex::new(Manifest::from_bytes(
        &files.read("manifest.json").unwrap_or_default(),
    ));
    // The setup record is a per-output stand-in, never a verdict for the whole folder. A head it
    // names is consulted by `head_current` only when the converter record has no entry for it.
    let tool = pipeline::tool_tag();
    let next = AtomicUsize::new(0);
    let results: Mutex<Vec<(HeadResult, bool)>> = Mutex::new(Vec::new());
    let skipped = AtomicUsize::new(0);
    let would_write = AtomicUsize::new(0);
    let read = |vfs: &sf_io::vfs::Vfs, p: &str| vfs.read_virtual(p).ok();
    let sources = |vfs: &sf_io::vfs::Vfs, stem: &str| {
        // The host: the loose HD mesh, or the one `models_hd.ofpak` serves.
        let hd = hd_files.read(&format!("{stem}.glb"));
        let user = std::fs::read_to_string(override_path(&faces, stem)).ok();
        pipeline::gather(stem, &|p| read(vfs, p), hd, user)
    };
    // The original install is the authoritative source. An older packed copy may have recorded a
    // head against its pruned view (a converted texture or speech clip absent from base.ofpak); that
    // exact record remains current while the setup attests the same install/tool/settings. This is
    // still per output: the copy's view never makes an unrecorded head current.
    let current = |key: &str, stem: &str, hash: u64| {
        head_current(&manifest, &files, stand_in, &tool, key, stem, hash)
            || installed_vfs.as_ref().is_some_and(|view| {
                sources(view, stem).ok().is_some_and(|src| {
                    let hash = SourceHashes::of(&src, template_hash, settings.cut).combined();
                    head_current(&manifest, &files, stand_in, &tool, key, stem, hash)
                })
            })
    };
    // FACE-02-23: a head whose twin (a ghost and its living figure) comes earlier in the list
    // waits for it and takes its insert.
    let twin_of: BTreeMap<String, String> = {
        let mut first: BTreeMap<u64, String> = BTreeMap::new();
        let mut twins = BTreeMap::new();
        for stem in &stems {
            let Some(k) = sources(&vfs, stem)
                .ok()
                .and_then(|s| twin_key(&s, &SourceHashes::of(&s, template_hash, settings.cut)))
            else {
                continue;
            };
            match first.get(&k) {
                Some(lead) => drop(twins.insert(stem.clone(), lead.clone())),
                None => drop(first.insert(k, stem.clone())),
            }
        }
        twins
    };
    let leads: Vec<String> = stems
        .iter()
        .filter(|s| !twin_of.contains_key(*s))
        .cloned()
        .collect();
    let total = leads.len() + twin_of.len();
    let done = AtomicUsize::new(0);
    let written_n = AtomicUsize::new(0);
    let failed_n = AtomicUsize::new(0);
    // One progress line per head (a skipped one counts as done; a lead's twins come after).
    let tick = || {
        watcher.report(Progress {
            written: written_n.load(Ordering::Relaxed),
            skipped: skipped.load(Ordering::Relaxed),
            failed: failed_n.load(Ordering::Relaxed),
            ..Progress::counted(
                Stage::FaceHeads,
                done.fetch_add(1, Ordering::Relaxed) + 1,
                total,
            )
        });
    };
    let count = |written: bool| {
        let n = if written { &written_n } else { &failed_n };
        n.fetch_add(1, Ordering::Relaxed);
    };
    let cancelled = AtomicBool::new(false);
    // FACE-02-REST: the heads whose wall-time budget ran out while the machine was loaded,
    // `(source hash, hashes' description, the head still fitting)`; the drains wait for them.
    let deferred: Mutex<Vec<(u64, String, pipeline::DeferredHead)>> = Mutex::new(Vec::new());
    let drain_deferred = |results: &Mutex<Vec<(HeadResult, bool)>>| {
        if cancelled.load(Ordering::Relaxed) || watcher.cancelled() {
            // A cancelled run drops the wait: the head's manifest entry stays absent, so the
            // next run fits it.
            lock(&deferred).clear();
            return;
        }
        for (hash, describe, d) in lock(&deferred).drain(..) {
            let r = d.wait();
            let stem = r.stem.clone();
            let key = head_key(&stem);
            let mut output = String::new();
            let mut written = false;
            if let Some(glb) = &r.glb {
                let rel = format!("heads/{stem}.glb");
                let path = faces.join(&rel);
                let tmp = path.with_extension("glb.tmp");
                if path
                    .parent()
                    .map_or(Ok(()), std::fs::create_dir_all)
                    .and_then(|()| std::fs::write(&tmp, glb))
                    .and_then(|()| std::fs::rename(&tmp, &path))
                    .is_ok()
                {
                    output = rel;
                    written = true;
                }
            } else {
                // A head that failed now must not leave an older file behind.
                let _ = std::fs::remove_file(faces.join(format!("heads/{stem}.glb")));
            }
            if let (Some(dir), Some(png)) = (&pictures, &r.picture) {
                let _ = dir.write(&format!("{stem}_readback.png"), png);
            }
            record(
                &manifest, &faces, &key, &stem, hash, &tool, &r, &output, &describe,
            );
            lock(results).push((r, written));
            count(written);
            tick();
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..threads.min(leads.len()).max(1) {
            scope.spawn(|| loop {
                if watcher.cancelled() {
                    cancelled.store(true, Ordering::Relaxed);
                    break;
                }
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(stem) = leads.get(i) else { break };
                let key = head_key(stem);
                let src = match sources(&vfs, stem) {
                    Ok(s) => s,
                    Err(e) => {
                        if head_current(&manifest, &files, stand_in, &tool, &key, stem, 0) {
                            skipped.fetch_add(1, Ordering::Relaxed);
                            tick();
                            continue;
                        }
                        let r = HeadResult {
                            stem: stem.clone(),
                            error: Some(e.to_string()),
                            ..HeadResult::default()
                        };
                        if !dry {
                            record(&manifest, &faces, &key, stem, 0, &tool, &r, "", "");
                        }
                        lock(&results).push((r, false));
                        count(false);
                        tick();
                        continue;
                    }
                };
                let hashes = SourceHashes::of(&src, template_hash, settings.cut);
                let hash = hashes.combined();
                if current(&key, stem, hash) {
                    skipped.fetch_add(1, Ordering::Relaxed);
                    tick();
                    continue;
                }
                if dry {
                    would_write.fetch_add(1, Ordering::Relaxed);
                    tick();
                    continue;
                }
                let r = match pipeline::run_head(
                    Arc::clone(&template),
                    src.clone(),
                    settings.clone(),
                    budget,
                ) {
                    pipeline::HeadOutcome::Ready(r) => r,
                    // FACE-02-REST: the machine was loaded, the head was not done - the drain
                    // waits for it when the batch's own work is over, instead of dropping it.
                    pipeline::HeadOutcome::Deferred(d) => {
                        lock(&deferred).push((hash, hashes.describe(), d));
                        continue;
                    }
                };
                let mut output = String::new();
                let mut written = false;
                if let Some(glb) = &r.glb {
                    let rel = format!("heads/{stem}.glb");
                    let path = faces.join(&rel);
                    let tmp = path.with_extension("glb.tmp");
                    if path
                        .parent()
                        .map_or(Ok(()), std::fs::create_dir_all)
                        .and_then(|()| std::fs::write(&tmp, glb))
                        .and_then(|()| std::fs::rename(&tmp, &path))
                        .is_ok()
                    {
                        output = rel;
                        written = true;
                    }
                } else {
                    // A head that failed now must not leave an older file behind.
                    let _ = std::fs::remove_file(faces.join(format!("heads/{stem}.glb")));
                }
                if let (Some(dir), Some(png)) = (&pictures, &r.picture) {
                    let _ = dir.write(&format!("{stem}_readback.png"), png);
                }
                record(
                    &manifest,
                    &faces,
                    &key,
                    stem,
                    hash,
                    &tool,
                    &r,
                    &output,
                    &hashes.describe(),
                );
                lock(&results).push((r, written));
                count(written);
                tick();
            });
        }
    });
    // The twins: the lead's insert under the twin's name, or the lead's verdict; a twin whose
    // lead was not converted in this run (skipped as current) is converted itself.
    drain_deferred(&results);
    let mut results = results.into_inner().unwrap_or_else(|e| e.into_inner());
    for (stem, lead) in &twin_of {
        if cancelled.load(Ordering::Relaxed) || watcher.cancelled() {
            cancelled.store(true, Ordering::Relaxed);
            break;
        }
        let key = head_key(stem);
        let src = match sources(&vfs, stem) {
            Ok(s) => s,
            Err(e) => {
                if head_current(&manifest, &files, stand_in, &tool, &key, stem, 0) {
                    skipped.fetch_add(1, Ordering::Relaxed);
                    tick();
                    continue;
                }
                let r = HeadResult {
                    stem: stem.clone(),
                    error: Some(e.to_string()),
                    ..HeadResult::default()
                };
                if !dry {
                    record(&manifest, &faces, &key, stem, 0, &tool, &r, "", "");
                }
                results.push((r, false));
                count(false);
                tick();
                continue;
            }
        };
        let hashes = SourceHashes::of(&src, template_hash, settings.cut);
        let hash = hashes.combined();
        if current(&key, stem, hash) {
            skipped.fetch_add(1, Ordering::Relaxed);
            tick();
            continue;
        }
        if dry {
            would_write.fetch_add(1, Ordering::Relaxed);
            tick();
            continue;
        }
        let from_lead = results
            .iter()
            .find(|(r, _)| &r.stem == lead)
            .map(|(r, written)| {
                let mut r = r.clone();
                r.stem = stem.clone();
                r.seconds = 0.0;
                r.picture = None;
                r.notes = format!("twin of {lead} (FACE-02-23)\n{}", r.notes);
                if *written {
                    r.glb = r.glb.as_deref().and_then(|g| retarget_glb(g, lead, stem));
                    if r.glb.is_none() {
                        r.error = Some(format!("twin of {lead}: its asset did not retarget"));
                    }
                } else {
                    r.glb = None;
                }
                r
            });
        let r = match from_lead {
            Some(r) => r,
            None => {
                match pipeline::run_head(Arc::clone(&template), src, settings.clone(), budget) {
                    pipeline::HeadOutcome::Ready(r) => r,
                    // FACE-02-REST: deferred to the drain like a lead's own head.
                    pipeline::HeadOutcome::Deferred(d) => {
                        lock(&deferred).push((hash, hashes.describe(), d));
                        continue;
                    }
                }
            }
        };
        let (output, written) = match &r.glb {
            Some(glb) => {
                let rel = format!("heads/{stem}.glb");
                let path = faces.join(&rel);
                let tmp = path.with_extension("glb.tmp");
                match path
                    .parent()
                    .map_or(Ok(()), std::fs::create_dir_all)
                    .and_then(|()| std::fs::write(&tmp, glb))
                    .and_then(|()| std::fs::rename(&tmp, &path))
                {
                    Ok(()) => (rel, true),
                    Err(_) => (String::new(), false),
                }
            }
            None => {
                let _ = std::fs::remove_file(faces.join(format!("heads/{stem}.glb")));
                (String::new(), false)
            }
        };
        record(
            &manifest,
            &faces,
            &key,
            stem,
            hash,
            &tool,
            &r,
            &output,
            &hashes.describe(),
        );
        results.push((r, written));
        count(written);
        tick();
    }
    // The twins' own deferred heads (FACE-02-REST).
    {
        let m = Mutex::new(results);
        drain_deferred(&m);
        results = m.into_inner().unwrap_or_else(|e| e.into_inner());
    }
    results.sort_by(|a, b| a.0.stem.cmp(&b.0.stem));
    let written: Vec<&(HeadResult, bool)> = results.iter().filter(|r| r.1).collect();
    let bytes: usize = written
        .iter()
        .map(|r| r.0.glb.as_ref().map_or(0, Vec::len))
        .sum();
    let mut reasons: BTreeMap<String, usize> = BTreeMap::new();
    let mut failed = Vec::new();
    for (r, w) in &results {
        if *w {
            continue;
        }
        let verdict = r.verdict();
        for reason in verdict.trim_start_matches("fail: ").split(',').map(|s| {
            if s.starts_with("error") {
                "error"
            } else {
                s
            }
        }) {
            *reasons.entry(reason.to_string()).or_default() += 1;
        }
        failed.push(json!({"stem": r.stem, "verdict": verdict}));
    }
    let seconds: Vec<f32> = results.iter().map(|r| r.0.seconds).collect();
    Ok(json!({
        "faces": faces.display().to_string(),
        "cancelled": cancelled.load(Ordering::Relaxed),
        "tool": tool,
        "dry": dry,
        "would_write": would_write.load(Ordering::Relaxed),
        "meshes": stems.len(),
        "written": written.len(),
        "skipped": skipped.load(Ordering::Relaxed),
        "rejected": rejected,
        "failed": failed.len(),
        "fail_reasons": reasons,
        "failures": failed,
        "bytes_written": bytes,
        "mean_mb": if written.is_empty() { 0.0 } else { bytes as f64 / written.len() as f64 / 1e6 },
        "max_mb": written.iter().map(|r| r.0.glb.as_ref().map_or(0, Vec::len)).max().unwrap_or(0) as f64 / 1e6,
        "mean_vertices": written.iter().map(|r| r.0.vertices).sum::<usize>() / written.len().max(1),
        "mean_gpu_mb": written.iter().map(|r| r.0.gpu_bytes).sum::<usize>() as f64 / written.len().max(1) as f64 / 1e6,
        "cpu_seconds": seconds.iter().sum::<f32>(),
        "template_seconds": template_seconds,
        "seconds": started.elapsed().as_secs_f64(),
        "pictures": pictures.map(|d| d.root().display().to_string()),
    }))
}

/// Whether one head's folder record is current, or the setup's stage record names this exact
/// output when the folder record has no entry. A recorded gate failure has an empty output and is
/// current in exactly the same way: its verdict is evidence, not a missing file to retry.
fn head_current(
    manifest: &Mutex<Manifest>,
    files: &crate::folder_files::FolderFiles,
    stand_in: StandIn<'_>,
    tool: &str,
    key: &str,
    stem: &str,
    hash: u64,
) -> bool {
    let guard = lock(manifest);
    if guard.entries.contains_key(key) {
        guard.is_current_with(key, hash, tool, |relative| files.present(relative))
    } else {
        let relative = format!("faces/heads/{stem}.glb");
        stand_in.names(&relative) && files.present(&format!("heads/{stem}.glb"))
    }
}

/// A head's twin key (FACE-02-23): heads with the same key get the same insert. It covers what
/// the insert is made of - the head (positions, texture coordinates, triangles, head-bone
/// weights), every submesh's size (the hide list counts the host's triangles), the skeleton, the
/// face texture, the HD file, the overrides' landmark and eyeball edits and the rejection the
/// finder honours, the template and the fitter - and not the material blocks, which are all a
/// ghost changes against its living figure (blend mode and opacity). `None` when the mesh does
/// not parse (the head then converts on its own and reports why).
fn twin_key(src: &pipeline::HeadSources, hashes: &SourceHashes) -> Option<u64> {
    use sf_assets::{BorDocument, BsiDocument, MsbDocument};
    let msb = MsbDocument::parse(&src.msb).ok()?;
    let bsi = BsiDocument::parse(&src.bsi).ok()?;
    let bor = BorDocument::parse(&src.bor).ok()?;
    let head = sf_face::head::HeadMesh::extract(&msb, &bsi, &bor);
    let mut bytes: Vec<u8> = Vec::new();
    let mut put = |v: f32| bytes.extend(v.to_le_bytes());
    head.positions.iter().flatten().for_each(|v| put(*v));
    head.uvs.iter().flatten().for_each(|v| put(*v));
    head.head_weight.iter().for_each(|v| put(*v));
    for t in head.triangles.iter().flatten() {
        bytes.extend(t.to_le_bytes());
    }
    for s in &msb.submeshes {
        bytes.extend((s.vertex_count() as u64).to_le_bytes());
        bytes.extend((s.triangle_count() as u64).to_le_bytes());
    }
    let ov = sf_face::overrides::resolve(&src.stem, src.user_override.as_deref()).ok()?;
    bytes.extend(format!("{:?}{:?}{}", ov.landmarks, ov.eyeballs, ov.rejected()).as_bytes());
    bytes.extend(&src.bsi);
    bytes.extend(&src.bor);
    bytes.extend(
        format!(
            "{} {} {} {} {} {}",
            hashes.texture, hashes.hd, hashes.rig, hashes.template, hashes.fitter, hashes.cut
        )
        .as_bytes(),
    );
    Some(sf_face::track::fnv1a64(&bytes))
}

/// The head asset `glb` made for `from`, renamed for `to`: the JSON chunk's host
/// (`asset.extras.sf_face_head.host`) and the head node's name; the binary chunk is kept
/// byte for byte. `None` when the file is not a head asset made for `from`.
fn retarget_glb(glb: &[u8], from: &str, to: &str) -> Option<Vec<u8>> {
    let word = |at: usize| -> Option<usize> {
        let b: [u8; 4] = glb.get(at..at + 4)?.try_into().ok()?;
        Some(u32::from_le_bytes(b) as usize)
    };
    // Header (magic "glTF", version, length), then the JSON chunk (length, "JSON", text).
    if glb.get(0..4) != Some(b"glTF".as_slice()) || glb.get(16..20) != Some(b"JSON".as_slice()) {
        return None;
    }
    let json_len = word(12)?;
    let rest = glb.get(20 + json_len..)?;
    let mut doc: Value = serde_json::from_slice(glb.get(20..20 + json_len)?).ok()?;
    let host = doc.pointer_mut("/asset/extras/sf_face_head/host")?;
    if host.as_str() != Some(from) {
        return None;
    }
    *host = Value::String(to.to_string());
    if let Some(nodes) = doc.get_mut("nodes").and_then(Value::as_array_mut) {
        let old = format!("{from}_face");
        for n in nodes {
            if n.get("name").and_then(Value::as_str) == Some(old.as_str()) {
                n["name"] = Value::String(format!("{to}_face"));
            }
        }
    }
    let mut text = serde_json::to_vec(&doc).ok()?;
    while text.len() % 4 != 0 {
        text.push(b' ');
    }
    let total = 12 + 8 + text.len() + rest.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(glb.get(4..8)?);
    out.extend_from_slice(&u32::try_from(total).ok()?.to_le_bytes());
    out.extend_from_slice(&u32::try_from(text.len()).ok()?.to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&text);
    out.extend_from_slice(rest);
    Some(out)
}

/// Take the covered faces ([`INSERT_REJECTS`]) out of `stems`, remove any head file and manifest
/// entry an earlier run wrote for them, and report them with their reasons.
fn take_rejects(
    stems: &mut Vec<String>,
    faces: &Path,
    files: &crate::folder_files::FolderFiles,
    dry: bool,
) -> Vec<Value> {
    let reason = |s: &str| {
        INSERT_REJECTS
            .iter()
            .find(|(stem, _)| *stem == s)
            .map(|(_, why)| *why)
    };
    let mut out = Vec::new();
    let mut manifest = Manifest::from_bytes(&files.read("manifest.json").unwrap_or_default());
    let mut changed = false;
    stems.retain(|s| {
        let Some(why) = reason(s) else { return true };
        if !dry {
            let _ = std::fs::remove_file(faces.join(format!("heads/{s}.glb")));
        }
        changed |= manifest.entries.remove(&head_key(s)).is_some();
        out.push(json!({"stem": s, "reason": why}));
        false
    });
    if changed && !dry {
        if let Err(e) = manifest.save(faces) {
            eprintln!("face.insert: manifest: {e}");
        }
    }
    out
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// One head's manifest entry, saved at once (a long run resumes where it stopped).
#[allow(clippy::too_many_arguments)]
fn record(
    manifest: &Mutex<Manifest>,
    faces: &Path,
    key: &str,
    stem: &str,
    hash: u64,
    tool: &str,
    r: &HeadResult,
    output: &str,
    hashes: &str,
) {
    let mut m = lock(manifest);
    let entry = Entry {
        source: format!("skinning/b20/{stem}.msb"),
        source_hash: hash,
        tool: tool.to_string(),
        output: output.to_string(),
        note: format!("{}; {hashes}", r.verdict()),
        date: now(),
    };
    if m.entries.get(key) == Some(&entry) {
        return;
    }
    m.entries.insert(key.to_string(), entry);
    if let Err(e) = m.save(faces) {
        eprintln!("face.insert: manifest: {e}");
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn a_covered_face_gets_no_insert_and_loses_an_older_one() {
        for (stem, _) in INSERT_REJECTS {
            assert!(
                SPEAKING_MESHES.contains(&stem),
                "{stem} is not a speaking mesh"
            );
        }
        let faces = std::env::temp_dir().join(format!("sfkit-rejects-{}", std::process::id()));
        std::fs::create_dir_all(faces.join("heads")).unwrap();
        let old = faces.join("heads/figure_npc_desertwarrior1.glb");
        std::fs::write(&old, b"old").unwrap();
        let mut stems = vec![
            "figure_npc_desertwarrior1".to_string(),
            "figure_human_clan_wulfgar_chief".to_string(),
            // Lane facefit70 (FACE-02-48): a head whose refit fails the gate is rejected the
            // same way, so the setup ships its shipped face.
            "figure_npc_darkelf_bard".to_string(),
        ];
        let out = take_rejects(
            &mut stems,
            &faces,
            &crate::folder_files::FolderFiles::loose(&faces),
            false,
        );
        assert_eq!(stems, ["figure_human_clan_wulfgar_chief"]);
        assert_eq!(out.len(), 2);
        assert!(!old.exists());
        let _ = std::fs::remove_dir_all(&faces);
    }

    #[test]
    fn a_recorded_head_is_skipped_until_its_sources_tool_or_file_change() {
        // The resume rule a stopped run relies on: every head is in the manifest the moment it
        // is done, and a head whose hash and tool match and whose file is there is skipped.
        let faces = std::env::temp_dir().join(format!("sfkit-resume-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&faces);
        std::fs::create_dir_all(faces.join("heads")).unwrap();
        let file = faces.join("heads/figure_x.glb");
        std::fs::write(&file, b"glb").unwrap();
        let manifest = Mutex::new(Manifest::load(&faces));
        let key = head_key("figure_x");
        record(
            &manifest,
            &faces,
            &key,
            "figure_x",
            42,
            "fit/1",
            &HeadResult::default(),
            "heads/figure_x.glb",
            "",
        );
        // Read back from disk: the entry was saved at once.
        let saved = Manifest::load(&faces);
        assert!(saved.is_current(&faces, &key, 42, "fit/1"));
        assert!(
            !saved.is_current(&faces, &key, 43, "fit/1"),
            "a changed source refits"
        );
        assert!(
            !saved.is_current(&faces, &key, 42, "fit/2"),
            "a new fitter refits"
        );
        std::fs::remove_file(&file).unwrap();
        assert!(
            !saved.is_current(&faces, &key, 42, "fit/1"),
            "a missing file refits"
        );
        let _ = std::fs::remove_dir_all(&faces);
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("sfkit-face-currency-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn seal_faces(root: &Path, manifest: &Manifest, output: (&str, &[u8])) {
        let mut writer = sf_pack::PackWriter::new();
        writer.add(sf_pack::EntryInput::new(
            "faces/manifest.json",
            serde_json::to_vec(manifest).unwrap(),
        ));
        writer.add(sf_pack::EntryInput::new(
            format!("faces/{}", output.0),
            output.1.to_vec(),
        ));
        std::fs::write(root.join("faces.ofpak"), writer.finish().unwrap()).unwrap();
        std::fs::remove_dir_all(root.join("faces")).unwrap();
    }

    #[test]
    fn a_packed_face_record_is_a_no_op_on_the_second_dry_and_real_run() {
        let root = scratch("run1-run2");
        let faces = root.join("faces");
        std::fs::create_dir_all(faces.join("heads")).unwrap();
        std::fs::write(faces.join("heads/figure_x.glb"), b"glb").unwrap();
        let manifest = Mutex::new(Manifest::load(&faces));
        record(
            &manifest,
            &faces,
            &head_key("figure_x"),
            "figure_x",
            42,
            "fit/1",
            &HeadResult::default(),
            "heads/figure_x.glb",
            "msb 1 hd 2",
        );
        let failed = HeadResult {
            stem: "figure_y".to_string(),
            gate: Some(pipeline::Gate {
                fails: vec!["jaw-crossing"],
                ..pipeline::Gate::default()
            }),
            ..HeadResult::default()
        };
        record(
            &manifest,
            &faces,
            &head_key("figure_y"),
            "figure_y",
            43,
            "fit/1",
            &failed,
            "",
            "msb 3 hd 4",
        );
        let saved = Manifest::load(&faces);
        seal_faces(&root, &saved, ("heads/figure_x.glb", b"glb"));

        let files = crate::folder_files::FolderFiles::open(&root, "faces");
        let manifest = Mutex::new(Manifest::from_bytes(
            &files.read("manifest.json").unwrap_or_default(),
        ));
        let trusted = ["faces/heads/figure_x.glb".to_string()]
            .into_iter()
            .collect();
        let stand_in = StandIn::new(&trusted);
        let pack = root.join("faces.ofpak");
        let before = std::fs::metadata(&pack).unwrap();
        // The second run's dry plan and real pass ask the same per-output question. Neither the
        // successful head nor the recorded gate failure is work; neither writes a record.
        for dry in [true, false] {
            let mut planned = 0usize;
            let mut written = 0usize;
            for (stem, hash) in [("figure_x", 42), ("figure_y", 43)] {
                if !head_current(
                    &manifest,
                    &files,
                    stand_in,
                    "fit/1",
                    &head_key(stem),
                    stem,
                    hash,
                ) {
                    planned += 1;
                    if !dry {
                        written += 1;
                    }
                }
            }
            assert_eq!((planned, written), (0, 0), "dry={dry}");
        }
        assert!(
            !root.join("faces").exists(),
            "a current packed folder stays sealed"
        );
        let after = std::fs::metadata(&pack).unwrap();
        assert_eq!(
            (before.len(), before.modified().unwrap()),
            (after.len(), after.modified().unwrap())
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_partial_face_record_uses_the_setup_record_only_per_output() {
        let root = scratch("partial");
        let faces = root.join("faces");
        std::fs::create_dir_all(faces.join("heads")).unwrap();
        for stem in ["figure_x", "figure_z"] {
            std::fs::write(faces.join(format!("heads/{stem}.glb")), b"glb").unwrap();
        }
        let mut manifest = Manifest::load(&faces);
        manifest.entries.insert(
            head_key("figure_x"),
            Entry {
                source: "skinning/b20/figure_x.msb".into(),
                source_hash: 7,
                tool: "fit/1".into(),
                output: "heads/figure_x.glb".into(),
                note: "pass".into(),
                date: 1,
            },
        );
        manifest.entries.insert(
            head_key("figure_y"),
            Entry {
                source: "skinning/b20/figure_y.msb".into(),
                source_hash: 8,
                tool: "fit/1".into(),
                output: String::new(),
                note: "fail: jaw-crossing".into(),
                date: 1,
            },
        );
        seal_faces(&root, &manifest, ("heads/figure_z.glb", b"glb"));
        // x's packed output was not passed to seal_faces; add it by rebuilding the pack together.
        let mut writer = sf_pack::PackWriter::new();
        writer.add(sf_pack::EntryInput::new(
            "faces/manifest.json",
            serde_json::to_vec(&manifest).unwrap(),
        ));
        for stem in ["figure_x", "figure_z"] {
            writer.add(sf_pack::EntryInput::new(
                format!("faces/heads/{stem}.glb"),
                b"glb".to_vec(),
            ));
        }
        std::fs::write(root.join("faces.ofpak"), writer.finish().unwrap()).unwrap();

        let files = crate::folder_files::FolderFiles::open(&root, "faces");
        let manifest = Mutex::new(Manifest::from_bytes(
            &files.read("manifest.json").unwrap_or_default(),
        ));
        let trusted = [
            "faces/heads/figure_x.glb".to_string(),
            "faces/heads/figure_z.glb".to_string(),
        ]
        .into_iter()
        .collect();
        let stand_in = StandIn::new(&trusted);
        let current = |stem: &str, hash: u64, tool: &str| {
            head_current(
                &manifest,
                &files,
                stand_in,
                tool,
                &head_key(stem),
                stem,
                hash,
            )
        };
        assert!(current("figure_x", 7, "fit/1"));
        assert!(
            current("figure_y", 8, "fit/1"),
            "a recorded gate failure is current"
        );
        assert!(
            current("figure_z", 999, "fit/1"),
            "the stand-in fills only a missing entry"
        );
        assert!(
            !current("figure_w", 999, "fit/1"),
            "it is not a whole-folder trust"
        );
        assert!(
            !current("figure_x", 9, "fit/1"),
            "a present entry wins over the stand-in"
        );
        assert!(
            !current("figure_y", 9, "fit/1"),
            "changed inputs retry a recorded failure"
        );
        assert!(
            !current("figure_x", 7, "fit/2"),
            "a new tool retries the output"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_record_from_the_pruned_source_view_matches_the_copy_s_hash() {
        let root = scratch("pruned-view");
        let faces = root.join("faces");
        std::fs::create_dir_all(faces.join("heads")).unwrap();
        std::fs::write(faces.join("heads/figure_x.glb"), b"glb").unwrap();
        let manifest = Mutex::new(Manifest::load(&faces));
        record(
            &manifest,
            &faces,
            &head_key("figure_x"),
            "figure_x",
            7,
            "fit/1",
            &HeadResult::default(),
            "heads/figure_x.glb",
            "tex 0000000000000000",
        );
        seal_faces(
            &root,
            &Manifest::load(&faces),
            ("heads/figure_x.glb", b"glb"),
        );
        let files = crate::folder_files::FolderFiles::open(&root, "faces");
        let manifest = Mutex::new(Manifest::from_bytes(
            &files.read("manifest.json").unwrap_or_default(),
        ));
        let trusted = ["faces/heads/figure_x.glb".to_string()]
            .into_iter()
            .collect();
        let stand_in = StandIn::new(&trusted);
        let key = head_key("figure_x");
        // The original source now supplies the texture (hash 9); the pruned copy's record (hash 7)
        // is still the same output while the setup attests the same install and tool.
        assert!(!head_current(
            &manifest, &files, stand_in, "fit/1", &key, "figure_x", 9
        ));
        assert!(head_current(
            &manifest, &files, stand_in, "fit/1", &key, "figure_x", 7
        ));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_retargeted_head_names_its_new_host_and_keeps_its_binary() {
        let mut asset = sf_face::head_asset::synthetic();
        asset.host = "figure_x".into();
        let glb = sf_face::head_asset::write_glb(&asset).unwrap();
        let out = retarget_glb(&glb, "figure_x", "figure_x_ghost").unwrap();
        let back = sf_face::head_asset::read_glb(&out).unwrap();
        assert_eq!(back.host, "figure_x_ghost");
        let mut renamed = asset.clone();
        renamed.host = "figure_x_ghost".into();
        assert_eq!(
            back,
            sf_face::head_asset::read_glb(&sf_face::head_asset::write_glb(&renamed).unwrap())
                .unwrap()
        );
        // The binary chunk is the same bytes, at the end of both files.
        let bin = |g: &[u8]| {
            let n = u32::from_le_bytes(g[12..16].try_into().unwrap()) as usize;
            g[20 + n..].to_vec()
        };
        assert_eq!(bin(&glb), bin(&out));
        assert_eq!(out.len() % 4, 0);
        // A file made for another host, or no glTF, is refused.
        assert!(retarget_glb(&glb, "figure_y", "figure_z").is_none());
        assert!(retarget_glb(b"not a glb at all", "a", "b").is_none());
    }
}
