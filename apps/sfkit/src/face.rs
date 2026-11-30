// SPDX-License-Identifier: GPL-3.0-or-later
//! `face.lipsync` and `face.convert` (FACE-01): the lipsync analyser on one speech clip, with
//! its timeline picture, and the conversion of the install's speech banks and figure meshes into
//! `<gamedata>/faces/` (tracks and face rigs, resumable through `faces/manifest.json`).

use crate::commands::{default_path, env_path, run_dir_for, Context};
use crate::folder_files::StandIn;
use crate::jobs::{Progress, Stage, Watcher};
use serde_json::{json, Value};
use sf_core::error::{Error, ErrorKind, R};
use sf_face::convert::{
    convert_lipsync_with_texts_in, convert_rig_in, faces_dir, gamedata_dir, speech_bank, Manifest,
    Report, RigSource,
};
use sf_face::dsp::Mono;
use sf_face::lipsync::analyse_with_text;
use sf_face::track::{fnv1a64, Channel, Class};
use sf_io::vfs::Vfs;
use sf_mod::{apply, discover, plan_mounts, MountOrder, PlanOptions};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn install_root(params: &Value) -> PathBuf {
    default_path(
        params.get("install"),
        env_path("SPELLFORCE_INSTALL"),
        |root| root.join("game_data").join("gamefiles_shard"),
    )
}

/// The install mounted the way the game mounts it (base tree, PAKs, mods in recorded order).
///
/// The setup's copy can be pruned: `base.ofpak` no longer carries a texture or speech clip that a
/// converted pack serves. Those files are still inputs to a face conversion, so the setup passes
/// `source_install` (the player's original install). The base is mounted from there and the mods
/// are discovered in `install`, exactly as the copy's `mod/config.des` declares them.
pub(crate) fn mounted_vfs(params: &Value) -> R<Vfs> {
    let install = install_root(params);
    let source = params
        .get("source_install")
        .and_then(Value::as_str)
        .filter(|path| !path.trim().is_empty())
        .map_or_else(|| install.clone(), PathBuf::from);
    mounted_vfs_over(&install, &source)
}

/// The same mount over one explicit base root. `face.insert` also asks for the copy's own view:
/// a record written while the pruned base was mistaken for the source stays current, per output,
/// while the setup attests that the install and tool are unchanged.
pub(crate) fn mounted_vfs_over(install: &Path, source: &Path) -> R<Vfs> {
    let discovery = discover(install)?;
    let plan = plan_mounts(
        source,
        &discovery,
        PlanOptions {
            order: MountOrder::Recorded,
            base_tree: true,
            loose_trees: true,
            hash_base: false,
        },
    );
    let mut vfs = Vfs::new();
    apply(&mut vfs, &plan)?;
    Ok(vfs)
}

fn schema(msg: impl Into<String>) -> Error {
    Error::new(ErrorKind::Schema).context(msg.into())
}

/// The clip's bytes and virtual path: a file that exists, else a virtual path, else a tag in a
/// bank (`npc` by default, `male`/`female` for the player character).
fn read_clip(params: &Value, clip: &str) -> R<(String, Vec<u8>)> {
    let as_file = PathBuf::from(clip);
    if as_file.is_file() {
        let bytes = std::fs::read(&as_file)
            .map_err(|e| Error::new(ErrorKind::Io).context(format!("{clip}: {e}")))?;
        // Name it like the install would, so the bank and tag come out right.
        let lower = clip.replace('\\', "/").to_ascii_lowercase();
        let virt = lower
            .find("sound/speech/")
            .and_then(|i| lower.get(i..))
            .map_or_else(
                || format!("sound/speech/{}", file_name(&lower)),
                str::to_string,
            );
        return Ok((virt, bytes));
    }
    let vfs = mounted_vfs(params)?;
    let virt = if clip.contains('/') || clip.contains('\\') {
        clip.replace('\\', "/").to_ascii_lowercase()
    } else {
        let bank = params.get("bank").and_then(Value::as_str).unwrap_or("npc");
        let dir = match bank {
            "npc" => "sound/speech".to_string(),
            "male" | "female" => format!("sound/speech/{bank}"),
            other => return Err(schema(format!("face.lipsync: unknown bank {other:?}"))),
        };
        format!("{dir}/{}.mp3", clip.to_ascii_lowercase())
    };
    let bytes = vfs.read_virtual(&virt)?;
    Ok((virt, bytes))
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// `face.lipsync`: analyse one clip; write `<tag>.lip` and `<tag>.png` under the run directory.
pub fn cmd_face_lipsync(ctx: &Context, params: &Value) -> R<Value> {
    let clip = params
        .get("clip")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            schema("face.lipsync needs params.clip (a file, a virtual path or a tag)")
        })?;
    let (virt, bytes) = read_clip(params, clip)?;
    let (bank, tag) = speech_bank(&virt).unwrap_or(("npc", file_name(&virt).to_string()));
    let decoded = sf_audio::decode::decode(&bytes)?;
    let mono = Mono::from_decoded(&decoded);
    // The line's text guides the analysis (FACE-01-12): `caption` overrides the text table, and
    // `text: false` forces the audio-only analysis.
    let caption = params
        .get("caption")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| caption_for(params, &tag))
        .unwrap_or_default();
    let use_text = params.get("text").and_then(Value::as_bool).unwrap_or(true);
    let a = analyse_with_text(
        &mono,
        fnv1a64(&bytes),
        (use_text && !caption.is_empty()).then_some(caption.as_str()),
    );
    let run = run_dir_for(ctx, params, "face")?;
    let lip = run.write(&format!("{tag}.lip"), &a.track.encode())?;
    let mut picture = Value::Null;
    if params.get("plot").and_then(Value::as_bool).unwrap_or(true) {
        let png = sf_face::timeline::draw(&mono, &a, &tag, &caption, 200).to_png()?;
        picture = json!(run
            .write(&format!("{tag}.png"), &png)?
            .display()
            .to_string());
    }
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for s in &a.track.segments {
        *counts.entry(s.class.label()).or_default() += 1;
    }
    let t = &a.track;
    let mean = |c: Channel| {
        (0..t.frame_count()).map(|f| t.value(c, f)).sum::<f32>() / t.frame_count().max(1) as f32
    };
    let sequence: Vec<&str> = t
        .segments
        .iter()
        .filter(|s| s.class != Class::Rest)
        .map(|s| s.class.label())
        .collect();
    Ok(json!({
        "clip": virt,
        "bank": bank,
        "tag": tag,
        "sample_rate": decoded.sample_rate,
        "seconds": mono.seconds(),
        "frames": t.frame_count(),
        "frame_rate": t.frame_rate,
        "analyzer_version": t.analyzer_version,
        "text_aligned": a.text.as_ref().map(|x| json!({
            "sound_cost": x.aligned.sound_cost,
            "closures": sf_face::g2p::closure_count(&x.tokens),
        })),
        "segments": counts,
        "sequence": sequence.join(" "),
        "mean_jaw_open": mean(Channel::JawOpen),
        "silence_db": a.levels.silence_db,
        "speech_db": a.levels.speech_db,
        "lip": lip.display().to_string(),
        "picture": picture,
    }))
}

/// The spoken text of a tag, when the database is at hand.
fn caption_for(params: &Value, tag: &str) -> Option<String> {
    let install = install_root(params);
    let db = sf_data::Database::load(&sf_install::game_files(&install).data().join("GameData.cff"))
        .ok()?;
    sf_face::texts::tag_texts(&db, 1).remove(&tag.to_ascii_lowercase())
}

/// `face.convert`: speech banks -> `faces/lipsync`, figure meshes -> `faces/rigs`.
pub fn cmd_face_convert(ctx: &Context, params: &Value) -> R<Value> {
    cmd_face_convert_with(ctx, params, &Watcher::silent())
}

/// Clips analysed per batch: the manifest is saved, progress reported and a stop honoured after each.
const CLIP_BATCH: usize = 64;

/// [`cmd_face_convert`] with progress (`Stage::FaceTracks`, one count per clip and per mesh) and a
/// stop between batches (the report then says `"cancelled": true`; the manifest holds what was
/// done, so the next run continues). `params.all = true` names the whole install, which a
/// parameterless call refuses (the installer's call).
pub fn cmd_face_convert_with(_ctx: &Context, params: &Value, watcher: &Watcher) -> R<Value> {
    let gamedata = params
        .get("gamedata")
        .and_then(Value::as_str)
        .map_or_else(gamedata_dir, PathBuf::from);
    let faces = faces_dir(&gamedata);
    // `dry`: report what a run would do and write nothing (the setup's `--dry-run`).
    let dry = params.get("dry").and_then(Value::as_bool).unwrap_or(false);
    // The folder as a re-run sees it: the loose files, with `faces.ofpak` behind them.
    let files = crate::folder_files::FolderFiles::open(&gamedata, "faces");
    // The setup's own stage record's outputs (`openforce-setup.json`): consulted only for a key
    // the converter manifest has no entry for (an install packed before the record was embedded).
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
    let present = |relative: &str| files.present(relative);
    let stand_in = StandIn::new(&trusted_set);
    let trusted = |relative: &str| stand_in.names(&format!("faces/{relative}"));
    let threads = params
        .get("threads")
        .and_then(Value::as_u64)
        .map_or(4, |t| t.clamp(1, 32) as usize);
    let limit = params
        .get("limit")
        .and_then(Value::as_u64)
        .map_or(usize::MAX, |l| l as usize);
    let do_lip = params
        .get("lipsync")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let do_rig = params.get("rigs").and_then(Value::as_bool).unwrap_or(true);
    let filter = params
        .get("filter")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    // A parameterless probe is a reach, not a job (`crate::probe`): with neither a filter nor a
    // limit named, the call would convert the whole install - the work itself. The answer is a
    // refusal that names what a conversion run says, before the install is mounted. `limit: 0`
    // selects nothing and answers dryly.
    let all = params.get("all").and_then(Value::as_bool).unwrap_or(false);
    if filter.is_empty() && limit == usize::MAX && !all {
        return Err(schema(
            "face.convert: name what to convert (filter, limit) - a parameterless call would \
             convert the whole install",
        ));
    }
    if limit == 0 {
        return Ok(json!({
            "status": "dry",
            "read_semantics": "limit 0 selects no clip or mesh; nothing was converted",
            "gamedata": gamedata.display().to_string(),
            "lipsync": do_lip,
            "rigs": do_rig,
            "written": 0,
            "skipped": 0,
            "lipsync_report": { "written": 0, "skipped": 0, "failed": 0 },
            "rigs_report": { "written": 0, "skipped": 0, "failed": 0 },
        }));
    }
    let vfs = mounted_vfs(params)?;
    let mut manifest = Manifest::from_bytes(&files.read("manifest.json").unwrap_or_default());
    let started = std::time::Instant::now();
    let mut lip_report = Report::default();
    // The spoken text of every tag, English: the lipsync of a clip is aligned to it.
    let texts = sf_data::Database::load(&install_root(params).join("data").join("GameData.cff"))
        .map(|db| sf_face::texts::tag_texts(&db, 1))
        .unwrap_or_default();
    let mut paths: Vec<String> = Vec::new();
    if do_lip {
        // The install's MP3s are the analysis source; a converted `.opus` twin (`audio.ofpak`)
        // names the same bank and tag but is a lossy re-encode, so it is never a source here.
        paths = vfs
            .keys()
            .into_iter()
            .filter(|k| k.ends_with(".mp3") && speech_bank(k).is_some() && k.contains(&filter))
            .map(str::to_string)
            .collect();
        paths.sort();
        paths.truncate(limit);
    }
    let mut stems: Vec<String> = Vec::new();
    if do_rig {
        stems = vfs
            .keys()
            .into_iter()
            .filter_map(|k| k.strip_prefix("skinning/b20/")?.strip_suffix(".msb"))
            .filter(|s| s.starts_with("figure_") && s.contains(&filter))
            .map(str::to_string)
            .collect();
        stems.sort();
        stems.truncate(limit);
    }
    let total = paths.len() + stems.len();
    let mut done = 0usize;
    let mut cancelled = false;
    let mut rig_report = Report::default();
    let say = |done: usize, lip: &Report, rig: &Report| {
        watcher.report(Progress {
            written: lip.written + rig.written,
            skipped: lip.skipped + rig.skipped,
            failed: lip.failed.len() + rig.failed.len(),
            ..Progress::counted(Stage::FaceTracks, done, total)
        });
    };
    if do_lip {
        // Batches keep memory bounded: the clips are read here, analysed on the workers.
        let mut lip_changed = false;
        for batch in paths.chunks(CLIP_BATCH) {
            if watcher.cancelled() {
                cancelled = true;
                break;
            }
            let jobs: Vec<(String, Vec<u8>)> = batch
                .iter()
                .filter_map(|p| {
                    // A clip the setup record attests and a record has no entry for needs no read
                    // at all (the owner's install reads 10,871 speech clips from a pack otherwise:
                    // about half a gigabyte for a run that writes nothing).
                    if let Some((bank, tag)) = speech_bank(p) {
                        let key = format!("lip:{bank}/{tag}");
                        let rel = sf_face::convert::lip_relative(bank, &tag);
                        if !manifest.entries.contains_key(&key) && trusted(&rel) && present(&rel) {
                            lip_report.skipped += 1;
                            return None;
                        }
                    }
                    match vfs.read_virtual(p) {
                        Ok(b) => Some((p.clone(), b)),
                        Err(e) => {
                            lip_report.failed.push(format!("{p}: {e}"));
                            None
                        }
                    }
                })
                .collect();
            let r = convert_lipsync_with_texts_in(
                jobs,
                &texts,
                &faces,
                &present,
                &trusted,
                dry,
                &mut manifest,
                threads,
            );
            lip_report.written += r.written;
            lip_report.skipped += r.skipped;
            lip_report.no_output += r.no_output;
            lip_report.failed.extend(r.failed);
            lip_report.warnings.extend(r.warnings);
            lip_changed |= r.changed;
            // Saved after a batch that converted something (a long run resumes there); a batch
            // that only re-stamped entries from the setup record is saved once at the end.
            if !dry && r.written > 0 {
                manifest.save(&faces)?;
            }
            done += batch.len();
            say(done, &lip_report, &rig_report);
        }
        if !dry && lip_changed {
            // The record is saved only when it changed: an unchanged record must not make the
            // folder's pack new on every run.
            manifest.save(&faces)?;
        }
    }
    if do_rig && !cancelled {
        let texture = |name: &str| -> Option<(u32, u32, Vec<u8>)> {
            let bytes = vfs
                .read_virtual(&format!("texture/{}.dds", name.to_ascii_lowercase()))
                .ok()?;
            let d = sf_image::decode_dds(&bytes).ok()?;
            Some((d.width, d.height, d.pixels))
        };
        let mut rig_changed = false;
        for stem in &stems {
            if watcher.cancelled() {
                cancelled = true;
                break;
            }
            done += 1;
            say(done, &lip_report, &rig_report);
            let read = |p: String| vfs.read_virtual(&p).ok();
            let (Some(msb), Some(bsi), Some(bor)) = (
                read(format!("skinning/b20/{stem}.msb")),
                read(format!("skinning/b20/{stem}.bsi")),
                read(format!("animation/{stem}.bor")),
            ) else {
                rig_report.no_output += 1;
                continue;
            };
            rig_changed |= convert_rig_in(
                &RigSource {
                    stem,
                    msb: &msb,
                    bsi: &bsi,
                    bor: &bor,
                    texture: &texture,
                },
                &faces,
                &present,
                &trusted,
                dry,
                &mut manifest,
                &mut rig_report,
            );
        }
        if !dry && rig_changed {
            manifest.save(&faces)?;
        }
    }
    let cap = |v: &Vec<String>| v.iter().take(20).cloned().collect::<Vec<_>>();
    Ok(json!({
        "faces": faces.display().to_string(),
        "seconds": started.elapsed().as_secs_f64(),
        "cancelled": cancelled,
        "dry": dry,
        "would_write": if dry { lip_report.written + rig_report.written } else { 0 },
        "lipsync": {
            "written": lip_report.written,
            "skipped": lip_report.skipped,
            "failed": lip_report.failed.len(),
            "failures": cap(&lip_report.failed),
            "no_output": lip_report.no_output,
            "warnings": cap(&lip_report.warnings),
        },
        "rigs": {
            "written": rig_report.written,
            "skipped": rig_report.skipped,
            "no_rig": rig_report.no_output,
            // Why a mesh got no rig: reason -> how many, and the stems (first 40 each).
            "rejected": rig_report
                .rejected
                .iter()
                .map(|(k, v)| (k.clone(), v.len()))
                .collect::<BTreeMap<_, _>>(),
            "rejected_stems": rig_report
                .rejected
                .iter()
                .map(|(k, v)| (k.clone(), v.iter().take(40).cloned().collect::<Vec<_>>()))
                .collect::<BTreeMap<_, _>>(),
            "failed": rig_report.failed.len(),
            "failures": cap(&rig_report.failed),
        },
        "manifest_entries": manifest.entries.len(),
    }))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_original_install_supplies_sources_the_pruned_copy_no_longer_has() {
        let root = std::env::temp_dir().join(format!("sfkit-face-source-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let source = root.join("original");
        let install = root.join("copy");
        std::fs::create_dir_all(source.join("texture")).unwrap();
        std::fs::create_dir_all(&install).unwrap();
        std::fs::write(source.join("texture/a.dds"), b"original texture").unwrap();
        let mut writer = sf_pack::PackWriter::new();
        writer.add(sf_pack::EntryInput::new(
            "texture/b.dds",
            b"kept texture".to_vec(),
        ));
        std::fs::write(install.join("base.ofpak"), writer.finish().unwrap()).unwrap();
        let params = json!({
            "install": install.display().to_string(),
            "source_install": source.display().to_string(),
        });

        let authoritative = mounted_vfs(&params).unwrap();
        assert_eq!(
            authoritative.read_virtual("texture/a.dds").unwrap(),
            b"original texture"
        );
        let pruned = mounted_vfs_over(&install, &install).unwrap();
        assert!(pruned.read_virtual("texture/a.dds").is_err());
        assert_eq!(
            pruned.read_virtual("texture/b.dds").unwrap(),
            b"kept texture"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
