// SPDX-License-Identifier: GPL-3.0-or-later
//! The face template as a release file (`face.template_pack`) and its unpacking at install time.
//!
//! The fitter (`sf_facefit::ict::Template::load`) reads, from the ICT-FaceKit `FaceXModel` folder,
//! `generic_neutral_mesh.obj` (positions, texture coordinates and faces), the 100
//! `identityNNN.obj` and the 53 expression `.obj` files (their `v` lines only), and
//! `pipeline::template_hash` takes the size of those plus `vertex_indices.json`. Nothing else of
//! the 398 MB folder (`.png` textures, `.mtl`, scripts, the other `.obj` files) is read.
//!
//! [`pack_template`] writes exactly those files, byte for byte, into one OFPAK (zstd) beside the
//! ICT-FaceKit `LICENSE` and `CREDITS.md` (MIT: the notice must travel with the data).
//! [`unpack_template`] puts the same bytes back, with the original file names, into a folder the
//! fitter reads as it reads a checkout: so a packed template gives the same heads, and the same
//! `template_hash`, as the checkout it was made from. The fitter itself is untouched.

use serde_json::{json, Value};
use sf_core::error::{Error, ErrorKind, R};
use sf_facefit::ict::EXPRESSIONS;
use sf_pack::{Archive, StreamInput};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The packed template's file name (beside `openforce-setup.exe` in the release).
pub const PACK_NAME: &str = "ict-facekit.ofpak";

/// The neutral mesh's file name, the one file whose presence says a folder is a template.
pub const NEUTRAL: &str = "generic_neutral_mesh.obj";

fn schema(msg: impl Into<String>) -> Error {
    Error::new(ErrorKind::Schema).context(msg.into())
}

fn io(what: &str, path: &Path, e: std::io::Error) -> Error {
    Error::new(ErrorKind::Io).context(format!("{what} {}: {e}", path.display()))
}

/// The template files, in the checkout's own spelling: (name, required). Required ones are what
/// `Template::load` opens; `vertex_indices.json` only enters the template hash.
fn template_files() -> Vec<(String, bool)> {
    let mut out = vec![(NEUTRAL.to_string(), true)];
    out.extend((0..100).map(|k| (format!("identity{k:03}.obj"), true)));
    out.extend(EXPRESSIONS.iter().map(|e| (format!("{e}.obj"), true)));
    out.push(("vertex_indices.json".to_string(), false));
    out
}

/// The 154 files `Template::load` opens, in the checkout's spelling.
pub fn required_names() -> Vec<String> {
    template_files()
        .into_iter()
        .filter(|f| f.1)
        .map(|f| f.0)
        .collect()
}

/// The notice files, in the folder above `FaceXModel`.
const NOTICE_FILES: [&str; 2] = ["LICENSE", "CREDITS.md"];

/// Whether `dir` holds a template the fitter can load (its neutral mesh is there).
pub fn is_template(dir: &Path) -> bool {
    dir.join(NEUTRAL).is_file()
}

/// `face.template_pack`: pack the template of the ICT-FaceKit checkout `ict` (default: the
/// fitter's own lookup, `ICT_FACEKIT` then the development folder) into the file `out`.
pub fn cmd_face_template_pack(_ctx: &crate::commands::Context, params: &Value) -> R<Value> {
    let ict = params
        .get("ict")
        .and_then(Value::as_str)
        .map_or_else(sf_facefit::host::ict_dir, PathBuf::from);
    let out = params
        .get("out")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| {
            schema(format!(
                "face.template_pack needs params.out (e.g. {PACK_NAME})"
            ))
        })?;
    pack_template(&ict, &out)
}

/// Pack the template files of `ict` (the `FaceXModel` folder) and its notices into `out`.
pub fn pack_template(ict: &Path, out: &Path) -> R<Value> {
    let mut inputs = Vec::new();
    let mut raw = 0u64;
    for (name, required) in template_files() {
        let path = ict.join(&name);
        match std::fs::metadata(&path) {
            Ok(m) => {
                raw += m.len();
                inputs.push(StreamInput::new(name, path));
            }
            Err(e) if required => return Err(io("template file", &path, e)),
            Err(_) => {}
        }
    }
    let notices = ict.parent().unwrap_or(ict);
    for name in NOTICE_FILES {
        let path = notices.join(name);
        if let Err(e) = std::fs::metadata(&path) {
            // The MIT licence obliges the notice to travel with the data: no notice, no pack.
            return Err(io("licence notice", &path, e));
        }
        inputs.push(StreamInput::new(name.to_string(), path));
    }
    let count = inputs.len();
    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| io("create", parent, e))?;
    }
    let tmp = out.with_extension("ofpak.tmp");
    let _ = std::fs::remove_file(&tmp);
    let report = sf_pack::pack_files(&tmp, inputs.clone(), &mut |_| true)
        .map_err(|e| Error::new(ErrorKind::Io).context(format!("pack the template: {e}")))?;
    // Read it back before it replaces anything: every file's bytes must come out as they went in.
    let archive = Archive::open(&tmp).map_err(Error::from)?;
    if archive.entries().len() != count {
        let _ = std::fs::remove_file(&tmp);
        return Err(schema(format!(
            "template pack: {} entries, expected {count}",
            archive.entries().len()
        )));
    }
    for input in &inputs {
        let want = std::fs::read(&input.path).map_err(|e| io("read", &input.path, e))?;
        let got = archive
            .read(&input.name.to_ascii_lowercase())
            .map_err(Error::from)?;
        if want != got {
            let _ = std::fs::remove_file(&tmp);
            return Err(schema(format!(
                "template pack: {} reads back differently",
                input.name
            )));
        }
    }
    std::fs::rename(&tmp, out).map_err(|e| io("write", out, e))?;
    Ok(json!({
        "pack": out.display().to_string(),
        "files": count,
        "raw_bytes": raw,
        "pack_bytes": report.file_len,
        "pack_mb": report.file_len as f64 / 1e6,
        "raw_mb": raw as f64 / 1e6,
        "notices": NOTICE_FILES,
    }))
}

/// Put the template of `pack` into `dest` (created), with the checkout's file names and the two
/// notices. Files already there with the packed size are kept (a re-run costs nothing). Only the
/// names this module knows are written, whatever the archive holds. Returns `dest`.
pub fn unpack_template(pack: &Path, dest: &Path) -> R<PathBuf> {
    let mut known: Vec<String> = template_files().into_iter().map(|(n, _)| n).collect();
    known.extend(NOTICE_FILES.iter().map(|n| (*n).to_string()));
    unpack_known(pack, dest, &known)
}

fn unpack_known(pack: &Path, dest: &Path, known: &[String]) -> R<PathBuf> {
    let archive = Archive::open(pack).map_err(Error::from)?;
    std::fs::create_dir_all(dest).map_err(|e| io("create", dest, e))?;
    // The archive's keys are lower case; the fitter opens the checkout's spelling.
    let spelling: BTreeMap<String, &String> =
        known.iter().map(|n| (n.to_ascii_lowercase(), n)).collect();
    for entry in archive.entries() {
        let Some(name) = spelling.get(&entry.name) else {
            continue;
        };
        let path = dest.join(name);
        if std::fs::metadata(&path).is_ok_and(|m| m.len() == entry.original_size) {
            continue;
        }
        let bytes = archive.read_entry(entry).map_err(Error::from)?;
        let tmp = path.with_extension("part");
        std::fs::write(&tmp, bytes)
            .and_then(|()| std::fs::rename(&tmp, &path))
            .map_err(|e| io("write", &path, e))?;
    }
    if !is_template(dest) {
        return Err(schema(format!(
            "{} holds no {NEUTRAL}: not a face template pack",
            pack.display()
        )));
    }
    Ok(dest.to_path_buf())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn the_names_the_fitter_opens_are_the_ones_packed() {
        let files = template_files();
        // The neutral, 100 identities, 53 expressions, and the hash-only index.
        assert_eq!(files.len(), 1 + 100 + 53 + 1);
        assert!(files.iter().filter(|f| f.1).count() == 154);
        assert!(files.iter().any(|(n, _)| n == "browDown_L.obj"));
    }

    #[test]
    fn a_pack_unpacks_to_the_same_bytes_in_the_checkouts_spelling() {
        let root = std::env::temp_dir().join(format!("sfkit-ict-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let model = root.join("FaceXModel");
        std::fs::create_dir_all(&model).unwrap();
        let mut want = BTreeMap::new();
        for (name, required) in template_files() {
            if required || name.ends_with(".json") {
                let bytes = format!("v 0 0 0 # {name}\n").into_bytes();
                std::fs::write(model.join(&name), &bytes).unwrap();
                want.insert(name, bytes);
            }
        }
        std::fs::write(root.join("LICENSE"), b"MIT test").unwrap();
        std::fs::write(root.join("CREDITS.md"), b"credits").unwrap();
        // An unrelated file in the checkout is not packed.
        std::fs::write(model.join("ICTFaceModelMaterial.mtl"), b"mtl").unwrap();
        let pack = root.join("out").join(PACK_NAME);
        let report = pack_template(&model, &pack).unwrap();
        assert_eq!(report["files"], json!(154 + 1 + 2));
        let dest = root.join("unpacked");
        unpack_template(&pack, &dest).unwrap();
        for (name, bytes) in &want {
            assert_eq!(&std::fs::read(dest.join(name)).unwrap(), bytes, "{name}");
        }
        assert_eq!(std::fs::read(dest.join("LICENSE")).unwrap(), b"MIT test");
        assert!(!dest.join("ICTFaceModelMaterial.mtl").exists());
        // A second unpack keeps what is there.
        let stamp = std::fs::metadata(dest.join(NEUTRAL))
            .unwrap()
            .modified()
            .unwrap();
        unpack_template(&pack, &dest).unwrap();
        assert_eq!(
            std::fs::metadata(dest.join(NEUTRAL))
                .unwrap()
                .modified()
                .unwrap(),
            stamp
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_folder_without_the_notices_is_not_packed() {
        let root = std::env::temp_dir().join(format!("sfkit-ict-nonotice-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let model = root.join("FaceXModel");
        std::fs::create_dir_all(&model).unwrap();
        for (name, required) in template_files() {
            if required {
                std::fs::write(model.join(name), b"v 0 0 0\n").unwrap();
            }
        }
        assert!(pack_template(&model, &root.join("x.ofpak")).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
