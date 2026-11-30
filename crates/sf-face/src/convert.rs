// SPDX-License-Identifier: GPL-3.0-or-later
//! The offline conversion into the curated game folder (ASSETS-r41, FACE-01-08):
//! `<gamedata>/faces/lipsync/<bank>/<tag>.lip` from the speech clips and
//! `<gamedata>/faces/rigs/<stem>.facerig` from the figure meshes, with a resumable manifest
//! (`<gamedata>/faces/manifest.json`): an entry whose source hash and tool version match is
//! skipped.

use crate::dsp::Mono;
use crate::head::HeadMesh;
use crate::landmarks::{find_rig, NoRig, FINDER_VERSION};
use crate::lipsync::{analyse_with_text, ANALYZER_VERSION};
use crate::preview::Texture;
use crate::track::fnv1a64;
use serde::{Deserialize, Serialize};
use sf_core::error::{Error, ErrorKind, R};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

/// One analysed clip: virtual path, bank, tag, source hash, and the encoded track or the error.
type LipResult = (String, &'static str, String, u64, Result<Vec<u8>, String>);

/// Reads `texture/<name>.dds` and decodes it to RGBA8 `(width, height, pixels)`.
pub type TextureReader<'a> = &'a dyn Fn(&str) -> Option<(u32, u32, Vec<u8>)>;

/// The faces manifest's format version.
pub const MANIFEST_VERSION: u32 = 1;

/// Where the curated game folder is: `OPENFORCE_GAMEDATA`, else the shard a lane or a test was
/// given when it holds a conversion (`GamedataDir::resolve_shard`; owner row 2026-11-25: a test
/// routine works in its shard), else `%LOCALAPPDATA%\OpenForce\gamedata` (ASSETS-r41), else
/// `./gamedata`.
pub fn gamedata_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("OPENFORCE_GAMEDATA").filter(|v| !v.is_empty()) {
        return PathBuf::from(p);
    }
    if let Some(dir) = sf_assets::GamedataDir::resolve_shard() {
        return dir.root().to_path_buf();
    }
    if let Some(p) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
        return PathBuf::from(p).join("OpenForce").join("gamedata");
    }
    PathBuf::from("gamedata")
}

/// `<gamedata>/faces`.
pub fn faces_dir(gamedata: &Path) -> PathBuf {
    gamedata.join("faces")
}

/// One converted output.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// The source's virtual path in the install.
    pub source: String,
    pub source_hash: u64,
    /// `lipsync/<version>` or `facerig/<version>`.
    pub tool: String,
    /// Output path relative to the faces folder; empty when the source gave no output (a mesh
    /// without a face).
    pub output: String,
    /// Why there is no output (a mesh that does not speak, or has no usable face); empty
    /// otherwise.
    #[serde(default)]
    pub note: String,
    /// Seconds since the Unix epoch.
    pub date: u64,
}

/// The faces manifest.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub version: u32,
    pub entries: BTreeMap<String, Entry>,
}

impl Manifest {
    pub fn load(faces: &Path) -> Self {
        std::fs::read_to_string(faces.join("manifest.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<Manifest>(&t).ok())
            .filter(|m| m.version == MANIFEST_VERSION)
            .unwrap_or(Manifest {
                version: MANIFEST_VERSION,
                entries: BTreeMap::new(),
            })
    }

    /// The record from its own bytes: the loose `faces/manifest.json`, or the entry inside
    /// `faces.ofpak` when the installer sealed the folder (a packed install has no loose file).
    pub fn from_bytes(bytes: &[u8]) -> Self {
        serde_json::from_slice::<Manifest>(bytes)
            .ok()
            .filter(|m| m.version == MANIFEST_VERSION)
            .unwrap_or(Manifest {
                version: MANIFEST_VERSION,
                entries: BTreeMap::new(),
            })
    }

    /// Write the record only when its text differs from the loose record already there. A batch
    /// that saved a moment ago must not replace it again at the end of the run; a newer loose
    /// record makes the folder's pack new even when the text is unchanged.
    pub fn save(&self, faces: &Path) -> R<()> {
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| Error::new(ErrorKind::Internal).context(format!("manifest: {e}")))?;
        if std::fs::read(faces.join("manifest.json"))
            .ok()
            .is_some_and(|have| have == text.as_bytes())
        {
            return Ok(());
        }
        std::fs::create_dir_all(faces).map_err(io("create faces folder"))?;
        let tmp = faces.join("manifest.json.tmp");
        std::fs::write(&tmp, text).map_err(io("write manifest"))?;
        std::fs::rename(&tmp, faces.join("manifest.json")).map_err(io("replace manifest"))
    }

    /// Is `key` already converted from these bytes by this tool version?
    pub fn is_current(&self, faces: &Path, key: &str, hash: u64, tool: &str) -> bool {
        self.is_current_with(key, hash, tool, |relative| faces.join(relative).is_file())
    }

    /// [`Manifest::is_current`] with the output looked up by `present`: the folder's files are
    /// loose or sealed in `faces.ofpak`, and the caller knows which.
    pub fn is_current_with(
        &self,
        key: &str,
        hash: u64,
        tool: &str,
        present: impl Fn(&str) -> bool,
    ) -> bool {
        self.entries.get(key).is_some_and(|e| {
            e.source_hash == hash && e.tool == tool && (e.output.is_empty() || present(&e.output))
        })
    }
}

fn io(what: &'static str) -> impl Fn(std::io::Error) -> Error {
    move |e| Error::new(ErrorKind::Io).context(format!("{what}: {e}"))
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The lipsync tool tag.
pub fn lip_tool() -> String {
    format!("lipsync/{ANALYZER_VERSION}")
}

/// The rig tool tag.
pub fn rig_tool() -> String {
    format!("facerig/{FINDER_VERSION}.{}", crate::coverage::VERSION)
}

/// The speech bank folder name of a clip's virtual path: `npc` for `sound/speech/<tag>.mp3`,
/// `male`/`female` for the player character's banks. `None` for other paths. The converted
/// `.opus` twin of a clip names the same bank and tag.
pub fn speech_bank(virtual_path: &str) -> Option<(&'static str, String)> {
    let lower = virtual_path.replace('\\', "/").to_ascii_lowercase();
    let rest = lower.strip_prefix("sound/speech/")?;
    let (bank, file) = match rest.split_once('/') {
        None => ("npc", rest),
        Some(("male", f)) => ("male", f),
        Some(("female", f)) => ("female", f),
        Some(_) => return None,
    };
    if file.contains('/') {
        return None;
    }
    let tag = file
        .strip_suffix(".mp3")
        .or_else(|| file.strip_suffix(".opus"))
        .or_else(|| file.strip_suffix(".wav"))?;
    Some((bank, tag.to_string()))
}

/// Output path of a clip's track, relative to the faces folder.
pub fn lip_relative(bank: &str, tag: &str) -> String {
    format!("lipsync/{bank}/{tag}.lip")
}

/// Output path of a mesh's rig, relative to the faces folder.
pub fn rig_relative(stem: &str) -> String {
    format!("rigs/{stem}.facerig")
}

/// Counts of one conversion run.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Report {
    pub written: usize,
    pub skipped: usize,
    pub no_output: usize,
    /// Whether the run added or changed a manifest entry: an unchanged record is not rewritten
    /// (a loose record makes the folder's pack new, `docs/spec/ASSETS-04-PACK.md`).
    pub changed: bool,
    pub failed: Vec<String>,
    /// Clips the original ships broken and nothing opens (the speech dummies `s0.mp3`/`s1.mp3`):
    /// named in the log as a warning, never counted as failed (they also count in `no_output`).
    pub warnings: Vec<String>,
    /// Meshes left without a rig: reason -> stems (rigs only).
    pub rejected: BTreeMap<String, Vec<String>>,
}

/// Convert speech clips. `jobs` are `(virtual path, bytes)`; clips are analysed on `threads`
/// worker threads. The manifest is updated in memory; the caller saves it.
pub fn convert_lipsync(
    jobs: Vec<(String, Vec<u8>)>,
    faces: &Path,
    manifest: &mut Manifest,
    threads: usize,
) -> Report {
    convert_lipsync_with_texts(jobs, &HashMap::new(), faces, manifest, threads)
}

/// [`convert_lipsync`] with the spoken texts (lower-cased tag -> text, [`crate::texts::tag_texts`]):
/// a clip whose tag has a text is aligned to it (FACE-01-12), the others are analysed from the
/// audio alone.
pub fn convert_lipsync_with_texts(
    jobs: Vec<(String, Vec<u8>)>,
    texts: &HashMap<String, String>,
    faces: &Path,
    manifest: &mut Manifest,
    threads: usize,
) -> Report {
    convert_lipsync_with_texts_in(
        jobs,
        texts,
        faces,
        &|rel| faces.join(rel).is_file(),
        &|_| false,
        false,
        manifest,
        threads,
    )
}

/// [`convert_lipsync_with_texts`] with the outputs looked up by `present`: the faces folder is
/// loose or sealed in `faces.ofpak`, and the caller knows which (`sfkit::folder_files`).
/// `trusted` names the outputs the setup's own stage record attests (it is consulted only for a
/// key the manifest has no entry for: a present entry is per file and wins).
#[allow(clippy::too_many_arguments)] // the record, the two lookups, the dry flag and the report
pub fn convert_lipsync_with_texts_in(
    jobs: Vec<(String, Vec<u8>)>,
    texts: &HashMap<String, String>,
    faces: &Path,
    present: &dyn Fn(&str) -> bool,
    trusted: &dyn Fn(&str) -> bool,
    dry: bool,
    manifest: &mut Manifest,
    threads: usize,
) -> Report {
    let tool = lip_tool();
    let mut report = Report::default();
    let todo: Vec<(String, &'static str, String, Vec<u8>, u64)> = jobs
        .into_iter()
        .filter_map(|(path, bytes)| {
            let Some((bank, tag)) = speech_bank(&path) else {
                report
                    .failed
                    .push(format!("{path}: not a speech clip path"));
                return None;
            };
            let hash = fnv1a64(&bytes);
            let key = format!("lip:{bank}/{tag}");
            let rel = lip_relative(bank, &tag);
            let current = if manifest.entries.contains_key(&key) {
                manifest.is_current_with(&key, hash, &tool, present)
            } else {
                trusted(&rel) && present(&rel)
            };
            if current {
                report.skipped += 1;
                return None;
            }
            // A dry run: the clip is one the run would analyse (counted as written).
            if dry {
                report.written += 1;
                return None;
            }
            Some((path, bank, tag, bytes, hash))
        })
        .collect();
    let threads = threads.clamp(1, 32);
    let chunk = todo.len().div_ceil(threads).max(1);
    let results: Vec<LipResult> = std::thread::scope(|s| {
        let handles: Vec<_> = todo
            .chunks(chunk)
            .map(|part| {
                s.spawn(move || {
                    part.iter()
                        .map(|(path, bank, tag, bytes, hash)| {
                            let text = texts.get(tag).map(String::as_str);
                            let out = sf_audio::decode::decode(bytes)
                                .map(|d| {
                                    analyse_with_text(&Mono::from_decoded(&d), *hash, text)
                                        .track
                                        .encode()
                                })
                                .map_err(|e| e.to_string());
                            (path.clone(), *bank, tag.clone(), *hash, out)
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_default())
            .collect()
    });
    for (path, bank, tag, hash, out) in results {
        match out {
            Ok(bytes) => {
                let rel = lip_relative(bank, &tag);
                let full = faces.join(&rel);
                let written = full
                    .parent()
                    .map_or(Ok(()), std::fs::create_dir_all)
                    .and_then(|()| std::fs::write(&full, bytes));
                match written {
                    Ok(()) => {
                        report.written += 1;
                        report.changed = true;
                        manifest.entries.insert(
                            format!("lip:{bank}/{tag}"),
                            Entry {
                                source: path,
                                source_hash: hash,
                                tool: tool.clone(),
                                output: rel,
                                note: String::new(),
                                date: now(),
                            },
                        );
                    }
                    Err(e) => report.failed.push(format!("{path}: {e}")),
                }
            }
            // The original's own dummies (8,098 bytes, no legal bitstream; nothing opens them)
            // are a fact about the original, not a failure of this conversion.
            Err(e) if sf_audio::census::is_unreferenced_speech_stub(&path) => {
                report.no_output += 1;
                report.warnings.push(format!(
                    "{path}: the original's own placeholder, not a playable clip ({e}); skipped"
                ));
            }
            Err(e) => report.failed.push(format!("{path}: {e}")),
        }
    }
    report
}

/// The inputs of one mesh's rig.
pub struct RigSource<'a> {
    pub stem: &'a str,
    pub msb: &'a [u8],
    pub bsi: &'a [u8],
    pub bor: &'a [u8],
    pub texture: TextureReader<'a>,
}

/// Where a player's override of a mesh lives: `<faces>/overrides/<stem>.json` (FACE-01-13).
pub fn override_path(faces: &Path, stem: &str) -> PathBuf {
    faces.join("overrides").join(format!("{stem}.json"))
}

/// Convert one mesh's rig. Written only when the mesh speaks ([`crate::coverage::classify`]),
/// has a findable face, passes [`crate::coverage::trust`] and the mesh's override
/// ([`crate::overrides`]) does not reject it; a mesh left without a rig is recorded in
/// `report.rejected` with the reason, and any rig an earlier run wrote for it is removed.
pub fn convert_rig(
    src: &RigSource<'_>,
    faces: &Path,
    manifest: &mut Manifest,
    report: &mut Report,
) {
    convert_rig_in(
        src,
        faces,
        &|rel| faces.join(rel).is_file(),
        &|_| false,
        false,
        manifest,
        report,
    );
}

/// [`convert_rig`] with the outputs looked up by `present` (the faces folder is loose or sealed in
/// `faces.ofpak`) and `trusted` naming the outputs the setup's stage record attests.
#[allow(clippy::too_many_arguments)] // the record, the two lookups, the dry flag and the report
pub fn convert_rig_in(
    src: &RigSource<'_>,
    faces: &Path,
    present: &dyn Fn(&str) -> bool,
    trusted: &dyn Fn(&str) -> bool,
    dry: bool,
    manifest: &mut Manifest,
    report: &mut Report,
) -> bool {
    let tool = rig_tool();
    let msb_hash = fnv1a64(src.msb);
    let key = format!("rig:{}", src.stem);
    // The override is part of the input: a changed one converts the mesh again.
    let user_text = std::fs::read_to_string(override_path(faces, src.stem)).ok();
    let ov = match crate::overrides::resolve(src.stem, user_text.as_deref()) {
        Ok(o) => o,
        Err(e) => {
            report.failed.push(format!("{}: {e}", src.stem));
            return false;
        }
    };
    let hash = msb_hash ^ fnv1a64(serde_json::to_string(&ov).unwrap_or_default().as_bytes());
    let rel = rig_relative(src.stem);
    let current = if manifest.entries.contains_key(&key) {
        manifest.is_current_with(&key, hash, &tool, present)
    } else {
        trusted(&rel) && present(&rel)
    };
    if current {
        report.skipped += 1;
        return false;
    }
    // A dry run: the rig is one the run would make (counted as written).
    if dry {
        report.written += 1;
        return false;
    }
    let entry = Entry {
        source: format!("skinning/b20/{}.msb", src.stem),
        source_hash: hash,
        tool: tool.clone(),
        output: String::new(),
        note: String::new(),
        date: now(),
    };
    let rel = rig_relative(src.stem);
    let leave_out = |report: &mut Report, manifest: &mut Manifest, reason: &str| {
        // An earlier run's rig of a mesh that is now left out must not linger.
        let _ = std::fs::remove_file(faces.join(&rel));
        report.no_output += 1;
        report
            .rejected
            .entry(reason.to_string())
            .or_default()
            .push(src.stem.to_string());
        let mut e = entry.clone();
        e.note = reason.to_string();
        report.changed = true;
        manifest.entries.insert(key.clone(), e);
    };
    if ov.rejected() {
        let reason = ov
            .reason
            .clone()
            .unwrap_or_else(|| "rejected by override".into());
        leave_out(report, manifest, &reason);
        return true;
    }
    if let (Err(reason), false) = (crate::coverage::classify(src.stem), ov.included()) {
        leave_out(report, manifest, reason);
        return true;
    }
    let parsed = (
        sf_assets::MsbDocument::parse(src.msb),
        sf_assets::BsiDocument::parse(src.bsi),
        sf_assets::BorDocument::parse(src.bor),
    );
    let (Ok(msb), Ok(bsi), Ok(bor)) = parsed else {
        report.failed.push(format!("{}: unreadable mesh", src.stem));
        return false;
    };
    let head = HeadMesh::extract(&msb, &bsi, &bor);
    let tex = head
        .face_texture
        .as_deref()
        .and_then(|name| (src.texture)(name));
    let t = tex.as_ref().map(|(w, h, px)| Texture {
        width: *w,
        height: *h,
        rgba: px,
    });
    let changed = match find_rig(src.stem, msb_hash, &head, t.as_ref()) {
        Ok(mut rig) => {
            if let Err(e) = ov.apply(&mut rig) {
                report.failed.push(format!("{}: {e}", src.stem));
                false
            } else if let (Err(reason), false) = (crate::coverage::trust(&rig), ov.included()) {
                leave_out(report, manifest, reason);
                true
            } else {
                let full = faces.join(&rel);
                let written = rig.to_json().map_err(|e| e.to_string()).and_then(|text| {
                    full.parent()
                        .map_or(Ok(()), std::fs::create_dir_all)
                        .and_then(|()| std::fs::write(&full, text))
                        .map_err(|e| e.to_string())
                });
                match written {
                    Ok(()) => {
                        report.written += 1;
                        report.changed = true;
                        let mut written = entry.clone();
                        written.output = rel.clone();
                        manifest.entries.insert(key.clone(), written);
                        true
                    }
                    Err(e) => {
                        report.failed.push(format!("{}: {e}", src.stem));
                        false
                    }
                }
            }
        }
        Err(NoRig::NoHead) => {
            leave_out(report, manifest, "no head bone");
            true
        }
        Err(NoRig::TooFewVertices(_)) => {
            leave_out(report, manifest, "too few head vertices");
            true
        }
        Err(NoRig::NoFace) => {
            leave_out(report, manifest, "no face found");
            true
        }
    };
    changed
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn an_unchanged_manifest_save_keeps_its_write_time() {
        let faces =
            std::env::temp_dir().join(format!("sf-face-manifest-{}-unchanged", std::process::id()));
        let _ = std::fs::remove_dir_all(&faces);
        std::fs::create_dir_all(&faces).unwrap();
        let mut manifest = Manifest::load(&faces);
        manifest.entries.insert(
            "heads/figure_x".to_string(),
            Entry {
                source: "skinning/b20/figure_x.msb".to_string(),
                source_hash: 7,
                tool: "fit/1".to_string(),
                output: "heads/figure_x.glb".to_string(),
                note: "pass".to_string(),
                date: 1,
            },
        );
        manifest.save(&faces).unwrap();
        let path = faces.join("manifest.json");
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(10);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(old)
            .unwrap();
        manifest.save(&faces).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), old);
        let _ = std::fs::remove_dir_all(&faces);
    }

    #[test]
    fn a_rejected_rig_is_recorded_and_not_retried_by_a_whole_stage_stand_in() {
        let faces = std::env::temp_dir().join(format!("sf-face-rig-record-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&faces);
        std::fs::create_dir_all(faces.join("overrides")).unwrap();
        std::fs::write(
            override_path(&faces, "figure_x"),
            br#"{"reject":true,"reason":"helmet"}"#,
        )
        .unwrap();
        let src = RigSource {
            stem: "figure_x",
            msb: b"mesh",
            bsi: b"skeleton",
            bor: b"animation",
            texture: &|_| None,
        };
        let mut manifest = Manifest::load(&faces);
        let mut first = Report::default();
        // The old whole-stage branch skipped this unrecorded stem. The per-output rule records
        // its rejection; the second run then sees that empty-output verdict as current.
        assert!(convert_rig_in(
            &src,
            &faces,
            &|_| false,
            &|_| true,
            false,
            &mut manifest,
            &mut first,
        ));
        assert_eq!((first.no_output, first.skipped), (1, 0));
        let entry = manifest.entries.get("rig:figure_x").unwrap();
        assert!(entry.output.is_empty());
        assert_eq!(entry.note, "helmet");

        let mut second = Report::default();
        assert!(!convert_rig_in(
            &src,
            &faces,
            &|_| false,
            &|_| true,
            false,
            &mut manifest,
            &mut second,
        ));
        assert_eq!((second.no_output, second.skipped), (0, 1));
        let _ = std::fs::remove_dir_all(&faces);
    }
}
