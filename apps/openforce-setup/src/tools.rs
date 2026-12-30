// SPDX-License-Identifier: GPL-3.0-or-later
//! Third-party tools, downloaded **on demand from their own repositories** (owner 2026-12-02):
//! neither is in the release zip, and neither is fetched unless the player started the conversion
//! that needs it.
//!
//! * **Real-ESRGAN** (`realesrgan-ncnn-vulkan`, BSD-3-Clause): the pinned release archive of the
//!   platform, into `<location>/tools/realesrgan` with its licence, when the player upscales the
//!   textures himself (the HD texture stage without a ready-made pack). [`ensure_upscaler`].
//! * **ICT-FaceKit** (the face template, MIT): the archive of the pinned commit from
//!   `codeload.github.com`; the template pack is made from it with the same library code as
//!   `face.template_pack` (`sfkit::face_template::pack_template`) and kept in the work folder,
//!   when the player fits the speaking heads himself (the faces stage without a ready-made
//!   `faces.ofpak`). [`ensure_facekit`].
//! * A ready-made pack from Nexus Mods needs neither.
//!
//! Every download is anonymous (user agent `openforce-setup`), checked against the pinned length
//! and SHA-256 before anything is unpacked, and restartable: a finished download that is already
//! in the work folder is reused, a partial one is fetched again. A failure names the
//! repository to get the tool from by hand. All network access is behind [`Http`].

use std::path::{Path, PathBuf};

use crate::update::{sha256_file, Http};

/// Real-ESRGAN's release page (the link a failure names).
pub const ESRGAN_PAGE: &str = "https://github.com/xinntao/Real-ESRGAN/releases/tag/v0.2.5.0";
/// ICT-FaceKit's repository (the link a failure names).
pub const ICT_PAGE: &str = "https://github.com/ICT-VGL/ICT-FaceKit";
/// The ICT-FaceKit commit the template is made from.
pub const ICT_COMMIT: &str = "da5f95a607f5e6b37755b38d3385d7f2853732e5";
/// The model the setup's upscaler runs (owner 2026-12-06, from the `upscale31` measurement):
/// 4x LSDIR Compact C3, trained by Helaman, CC-BY-4.0. The ncnn conversion ships in the
/// `upscayl/custom-models` repository; the two files are pinned below and fetched on the player's
/// machine (as the Real-ESRGAN executable is), so nothing is redistributed by OpenForce.
pub const MODEL_NAME: &str = "4xLSDIRCompactC3";
/// The model's author (OpenModelDB's entry and the upscayl repository's credits).
pub const MODEL_AUTHOR: &str = "Helaman";
/// The model's licence, confirmed on its own release page (OpenModelDB) on 2026-12-06.
pub const MODEL_LICENSE: &str = "CC-BY-4.0";
/// The model's page: the licence, the training details and the download.
pub const MODEL_PAGE: &str = "https://openmodeldb.info/models/4x-LSDIRCompactC3";
/// The `upscayl/custom-models` commit the ncnn files are pinned at (a fixed ref, not `main`).
pub const MODEL_COMMIT: &str = "4b6d2cfa59c7442af115dfc6e50fd8d7d40b96ef";
/// The Real-ESRGAN licence (BSD-3-Clause), written beside the tool.
const ESRGAN_LICENSE: &str = include_str!("../../../packaging/realesrgan/LICENSE.txt");

/// The upscale model and its pinned files.
#[derive(Clone, Debug)]
pub struct UpscaleModel {
    pub name: &'static str,
    pub author: &'static str,
    pub license: &'static str,
    pub page: &'static str,
    /// The `.bin` weights and the `.param` graph, in that order.
    pub files: [Pin; 2],
}

/// The pinned 4xLSDIRCompact C3 files (the ncnn conversion, unchanged). The SHA-256 and the length
/// were taken from the files at [`MODEL_COMMIT`] on 2026-12-06; the licence is CC-BY-4.0 (see
/// [`MODEL_PAGE`]).
pub fn upscale_model() -> UpscaleModel {
    let file = |name: &str, bytes: u64, sha256: &str| Pin {
        name: name.to_string(),
        url: format!(
            "https://raw.githubusercontent.com/upscayl/custom-models/{MODEL_COMMIT}/models/{name}"
        ),
        bytes,
        sha256: sha256.to_string(),
        page: MODEL_PAGE,
    };
    UpscaleModel {
        name: MODEL_NAME,
        author: MODEL_AUTHOR,
        license: MODEL_LICENSE,
        page: MODEL_PAGE,
        files: [
            file(
                "4xLSDIRCompactC3.bin",
                1_247_368,
                "692aa5e70c86522ce2d72b94f372751339a2fee65f515d06da5d496d8cf93667",
            ),
            file(
                "4xLSDIRCompactC3.param",
                2_767,
                "6e3795fb5b6c68b2c39822e78bf83b575c918f96e9db6c36934a79e7d491d5e1",
            ),
        ],
    }
}

/// One pinned download.
#[derive(Clone, Debug)]
pub struct Pin {
    /// The file name in the work folder.
    pub name: String,
    pub url: String,
    /// The exact byte length.
    pub bytes: u64,
    /// The SHA-256, lower-case hex.
    pub sha256: String,
    /// The page to get it from by hand.
    pub page: &'static str,
}

/// The Real-ESRGAN archive of a platform and what is kept of it.
#[derive(Clone, Debug)]
pub struct Esrgan {
    pub pin: Pin,
    /// The executable, in the archive and in the folder.
    pub exe: &'static str,
    /// Files kept beside it (the Windows build links Microsoft's OpenMP runtime).
    pub siblings: &'static [&'static str],
}

/// The archive's own model folders are not kept (owner 2026-12-06): the upscaler runs
/// [`MODEL_NAME`], which is its own pinned download ([`ensure_models`]). The old x4plus and
/// x4plus-anime weights in the zip are what the `upscale31` measurement rejected.
fn esrgan(
    asset: &str,
    bytes: u64,
    sha256: &str,
    exe: &'static str,
    siblings: &'static [&'static str],
) -> Esrgan {
    Esrgan {
        pin: Pin {
            name: asset.to_string(),
            url: format!(
                "https://github.com/xinntao/Real-ESRGAN/releases/download/v0.2.5.0/{asset}"
            ),
            bytes,
            sha256: sha256.to_string(),
            page: ESRGAN_PAGE,
        },
        exe,
        siblings,
    }
}

/// The pinned archive of this platform (the release's v0.2.5.0 builds); none elsewhere.
pub fn esrgan_for_platform() -> Option<Esrgan> {
    match std::env::consts::OS {
        "windows" => Some(esrgan(
            "realesrgan-ncnn-vulkan-20220424-windows.zip",
            45_474_481,
            "abc02804e17982a3be33675e4d471e91ea374e65b70167abc09e31acb412802d",
            "realesrgan-ncnn-vulkan.exe",
            &["vcomp140.dll"],
        )),
        "linux" => Some(esrgan(
            "realesrgan-ncnn-vulkan-20220424-ubuntu.zip",
            46_931_474,
            "e5aa6eb131234b87c0c51f82b89390f5e3e642b7b70f2b9bbe95b6a285a40c96",
            "realesrgan-ncnn-vulkan",
            &[],
        )),
        "macos" => Some(esrgan(
            "realesrgan-ncnn-vulkan-20220424-macos.zip",
            51_817_124,
            "e0ad05580abfeb25f8d8fb55aaf7bedf552c375b5b4d9bd3c8d59764d2cc333a",
            "realesrgan-ncnn-vulkan",
            &[],
        )),
        _ => None,
    }
}

/// The pinned ICT-FaceKit archive (`codeload.github.com`, the commit's zip). `root` is the
/// folder the archive keeps everything under.
#[derive(Clone, Debug)]
pub struct Ict {
    pub pin: Pin,
    pub root: String,
}

/// The ICT-FaceKit archive of [`ICT_COMMIT`].
pub fn ict_pin() -> Ict {
    Ict {
        pin: Pin {
            name: format!("ICT-FaceKit-{ICT_COMMIT}.zip"),
            url: format!("https://codeload.github.com/ICT-VGL/ICT-FaceKit/zip/{ICT_COMMIT}"),
            bytes: 133_056_316,
            sha256: "4977943e45e9e421c2b94fa8a0538eb9e4f9cc93123bc96bab753e5c26a6b27c".to_string(),
            page: ICT_PAGE,
        },
        root: format!("ICT-FaceKit-{ICT_COMMIT}"),
    }
}

/// Download `pin` into `dest`, checked by length and SHA-256. A finished, matching file already
/// at `dest` is reused (no request: the restart after an interrupted run); anything else is
/// fetched again into `<dest>.part` and only a verified download takes the name. The error names
/// the page to get it from by hand.
pub fn download_checked(
    http: &dyn Http,
    pin: &Pin,
    dest: &Path,
    progress: &dyn Fn(u64, u64),
) -> Result<(), String> {
    let matches = |path: &Path| {
        std::fs::metadata(path).is_ok_and(|m| m.len() == pin.bytes)
            && sha256_file(path).is_ok_and(|h| h == pin.sha256)
    };
    if matches(dest) {
        return Ok(());
    }
    let fail = |what: String| format!("{what} (get it from {})", pin.page);
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir).map_err(|e| fail(format!("{}: {e}", dir.display())))?;
    }
    let part = dest.with_extension("part");
    let size = http
        .download(&pin.url, &part, progress)
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&part);
        })
        .map_err(fail)?;
    if size != pin.bytes {
        let _ = std::fs::remove_file(&part);
        return Err(fail(format!(
            "{} is {size} bytes; the pinned file is {}",
            pin.name, pin.bytes
        )));
    }
    if !sha256_file(&part).is_ok_and(|h| h == pin.sha256) {
        let _ = std::fs::remove_file(&part);
        return Err(fail(format!("{} failed its checksum", pin.name)));
    }
    std::fs::rename(&part, dest).map_err(|e| fail(format!("{}: {e}", dest.display())))
}

/// Whether `<location>/tools/realesrgan` holds the tool.
pub fn has_upscaler(location: &Path) -> bool {
    let dir = location.join("tools").join("realesrgan");
    dir.join("realesrgan-ncnn-vulkan.exe").is_file() || dir.join("realesrgan-ncnn-vulkan").is_file()
}

/// Download Real-ESRGAN into `<location>/tools/realesrgan` when it is not there. `Ok(false)`:
/// nothing to do (present: no request). The archive goes into `work`, is checked before it is
/// unpacked, and the folder appears whole or not at all.
pub fn ensure_upscaler(
    http: &dyn Http,
    location: &Path,
    work: &Path,
    tool: &Esrgan,
    progress: &dyn Fn(u64, u64),
    say: &dyn Fn(&str),
) -> Result<bool, String> {
    if has_upscaler(location) {
        return Ok(false);
    }
    say(&format!(
        "textures: downloading the upscaler, Real-ESRGAN v0.2.5.0 ({}), from {} ...",
        tool.pin.name, ESRGAN_PAGE
    ));
    let zip_path = work.join(&tool.pin.name);
    download_checked(http, &tool.pin, &zip_path, progress)?;
    let fail = |what: String| format!("{what} (get it from {ESRGAN_PAGE})");
    let mut zip =
        sf_pack::zip::Zip::open(&zip_path).map_err(|e| fail(format!("{}: {e}", tool.pin.name)))?;
    let tools = location.join("tools");
    let staging = tools.join("realesrgan.part");
    let target = tools.join("realesrgan");
    let _ = std::fs::remove_dir_all(&staging);
    let mut wanted: Vec<String> = vec![tool.exe.to_string()];
    wanted.extend(tool.siblings.iter().map(|s| (*s).to_string()));
    for name in &wanted {
        let member = zip
            .members
            .iter()
            .find(|m| &m.name == name)
            .cloned()
            .ok_or_else(|| fail(format!("{} has no {name}", tool.pin.name)))?;
        let bytes = zip
            .read(&member)
            .map_err(|e| fail(format!("{}: {e}", tool.pin.name)))?;
        let path = staging.join(name);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| fail(format!("{}: {e}", dir.display())))?;
        }
        std::fs::write(&path, bytes).map_err(|e| fail(format!("{}: {e}", path.display())))?;
    }
    std::fs::write(staging.join("LICENSE.txt"), ESRGAN_LICENSE)
        .map_err(|e| fail(format!("LICENSE.txt: {e}")))?;
    std::fs::write(
        staging.join("SOURCE.txt"),
        format!(
            "Real-ESRGAN (realesrgan-ncnn-vulkan), BSD-3-Clause, see LICENSE.txt.\n\
             Downloaded by the OpenForce setup from {}\n\
             {} (SHA-256 {})\n\
             The upscale model is a separate pinned download in models/: {MODEL_NAME} by\n\
             {MODEL_AUTHOR}, {MODEL_LICENSE}, from {MODEL_PAGE}\n",
            tool.pin.url, tool.pin.name, tool.pin.sha256
        ),
    )
    .map_err(|e| fail(format!("SOURCE.txt: {e}")))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let exe = staging.join(tool.exe);
        if let Ok(meta) = std::fs::metadata(&exe) {
            let mut permissions = meta.permissions();
            permissions.set_mode(0o755);
            let _ = std::fs::set_permissions(&exe, permissions);
        }
    }
    // A folder without the tool (an earlier failed attempt) gives way to the whole one.
    let _ = std::fs::remove_dir_all(&target);
    std::fs::rename(&staging, &target).map_err(|e| {
        let _ = std::fs::remove_dir_all(&staging);
        fail(format!("cannot place {}: {e}", target.display()))
    })?;
    let _ = std::fs::remove_file(&zip_path);
    Ok(true)
}

/// The model's folder inside the tool.
fn models_dir(location: &Path) -> PathBuf {
    location.join("tools").join("realesrgan").join("models")
}

/// Whether `path` is the pinned file: the exact length and SHA-256.
fn pin_matches(path: &Path, pin: &Pin) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.len() == pin.bytes)
        && sha256_file(path).is_ok_and(|h| h == pin.sha256)
}

/// Whether `<location>/tools/realesrgan/models` holds the upscale model.
#[cfg(test)]
pub fn has_model(location: &Path, model: &UpscaleModel) -> bool {
    let dir = models_dir(location);
    model
        .files
        .iter()
        .all(|pin| pin_matches(&dir.join(&pin.name), pin))
}

/// The attribution written beside the weights (the CC-BY-4.0 notice the licence asks for).
fn model_notice(model: &UpscaleModel) -> String {
    format!(
        "{} by {}, {}, see {}.\n\
         The ncnn conversion is from the upscayl custom-models repository (commit {}), unchanged.\n\
         Downloaded by the OpenForce setup, one file per pin, checked by length and SHA-256:\n\
         {}\n",
        model.name,
        model.author,
        model.license,
        model.page,
        MODEL_COMMIT,
        model
            .files
            .iter()
            .map(|pin| format!(
                "  {} ({} bytes, SHA-256 {})",
                pin.name, pin.bytes, pin.sha256
            ))
            .collect::<Vec<_>>()
            .join("\n")
    )
}

/// Download the upscale model into `<location>/tools/realesrgan/models` when the pinned files are
/// not there. `Ok(false)`: nothing to do (both files match: no request). Each file is checked
/// against its pinned length and SHA-256 before it is placed; a partial download stays in `work`
/// for the retry and the tool folder is not touched. The tools folder must exist
/// ([`ensure_upscaler`] or a carried copy).
pub fn ensure_models(
    http: &dyn Http,
    location: &Path,
    work: &Path,
    model: &UpscaleModel,
    progress: &dyn Fn(u64, u64),
    say: &dyn Fn(&str),
) -> Result<bool, String> {
    let dir = models_dir(location);
    if model
        .files
        .iter()
        .all(|pin| pin_matches(&dir.join(&pin.name), pin))
    {
        return Ok(false);
    }
    let total: u64 = model.files.iter().map(|p| p.bytes).sum();
    say(&format!(
        "textures: downloading the upscale model, {} by {} ({}, {:.1} MB), from {} ...",
        model.name,
        model.author,
        model.license,
        total as f64 / 1e6,
        model.page
    ));
    for pin in &model.files {
        download_checked(http, pin, &work.join(&pin.name), progress)?;
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for pin in &model.files {
        let from = work.join(&pin.name);
        std::fs::copy(&from, dir.join(&pin.name))
            .map_err(|e| format!("{}: {e}", dir.join(&pin.name).display()))?;
        let _ = std::fs::remove_file(&from);
    }
    let notice = dir.join(format!("{}.SOURCE.txt", model.name));
    std::fs::write(&notice, model_notice(model))
        .map_err(|e| format!("{}: {e}", notice.display()))?;
    Ok(true)
}

/// Make the face template pack from ICT-FaceKit when the player fits the heads himself:
/// download the commit's archive, take the files the fitter reads and the licence notices out of
/// it, and pack them with `sfkit::face_template::pack_template` (the library code behind
/// `face.template_pack`) into `<work>/ict-facekit.ofpak`. `Ok(None)`: the pack is already there
/// (no request). The pack stays in the work folder; the archive and the unpacked files go.
pub fn ensure_facekit(
    http: &dyn Http,
    work: &Path,
    ict: &Ict,
    progress: &dyn Fn(u64, u64),
    say: &dyn Fn(&str),
) -> Result<Option<PathBuf>, String> {
    let pack = work.join(sfkit::face_template::PACK_NAME);
    if pack.is_file() {
        return Ok(None);
    }
    say(&format!(
        "faces: downloading the face template, ICT-FaceKit {} ({:.0} MB), from {} ...",
        &ICT_COMMIT[..8],
        ict.pin.bytes as f64 / 1e6,
        ICT_PAGE
    ));
    let zip_path = work.join(&ict.pin.name);
    download_checked(http, &ict.pin, &zip_path, progress)?;
    let fail = |what: String| format!("{what} (get it from {ICT_PAGE})");
    let mut zip =
        sf_pack::zip::Zip::open(&zip_path).map_err(|e| fail(format!("{}: {e}", ict.pin.name)))?;
    let src = work.join("ict-src");
    let _ = std::fs::remove_dir_all(&src);
    let mut wanted: Vec<(String, PathBuf)> = Vec::new();
    for name in sfkit::face_template::required_names()
        .into_iter()
        .chain(std::iter::once("vertex_indices.json".to_string()))
    {
        wanted.push((
            format!("{}/FaceXModel/{name}", ict.root),
            src.join("FaceXModel").join(&name),
        ));
    }
    for notice in ["LICENSE", "CREDITS.md"] {
        wanted.push((format!("{}/{notice}", ict.root), src.join(notice)));
    }
    for (member_name, path) in &wanted {
        let member = zip
            .members
            .iter()
            .find(|m| &m.name == member_name)
            .cloned()
            .ok_or_else(|| fail(format!("{} has no {member_name}", ict.pin.name)));
        let member = match member {
            Ok(member) => member,
            // `vertex_indices.json` only enters the template hash; the packer takes it when there.
            Err(_) if member_name.ends_with("vertex_indices.json") => continue,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&src);
                return Err(e);
            }
        };
        let bytes = zip
            .read(&member)
            .map_err(|e| fail(format!("{}: {e}", ict.pin.name)))?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| fail(format!("{}: {e}", dir.display())))?;
        }
        std::fs::write(path, bytes).map_err(|e| fail(format!("{}: {e}", path.display())))?;
    }
    let made = sfkit::face_template::pack_template(&src.join("FaceXModel"), &pack)
        .map_err(|e| fail(format!("the template pack: {e}")));
    let _ = std::fs::remove_dir_all(&src);
    made?;
    let _ = std::fs::remove_file(&zip_path);
    Ok(Some(pack))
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
    use crate::update::tests::{scratch, sha_hex, stored_zip, Fake};
    use std::cell::RefCell;
    use std::collections::HashMap;

    struct Never;
    impl Http for Never {
        fn get_text(&self, url: &str) -> Result<String, String> {
            panic!("a request was made: {url}")
        }
        fn download(&self, url: &str, _: &Path, _: &dyn Fn(u64, u64)) -> Result<u64, String> {
            panic!("a download was made: {url}")
        }
    }

    fn fake(url: &str, bytes: &[u8]) -> Fake {
        let mut files = HashMap::new();
        files.insert(url.to_string(), bytes.to_vec());
        Fake {
            texts: HashMap::new(),
            files,
        }
    }

    /// A stand-in archive of the tool with its own pin (the real pins are for the real archives).
    fn tool_zip() -> (Vec<u8>, Esrgan) {
        let exe = if cfg!(windows) {
            "realesrgan-ncnn-vulkan.exe"
        } else {
            "realesrgan-ncnn-vulkan"
        };
        let members: Vec<(String, Vec<u8>)> = vec![
            (exe.to_string(), b"EXE".to_vec()),
            (
                "models/realesrgan-x4plus.param".to_string(),
                b"old".to_vec(),
            ),
            ("README.txt".to_string(), b"not kept".to_vec()),
        ];
        let refs: Vec<(&str, &[u8])> = members
            .iter()
            .map(|(n, b)| (n.as_str(), b.as_slice()))
            .collect();
        let zip = stored_zip(&refs);
        let tool = Esrgan {
            pin: Pin {
                name: "tool.zip".to_string(),
                url: "http://x/tool.zip".to_string(),
                bytes: zip.len() as u64,
                sha256: sha_hex(&zip),
                page: ESRGAN_PAGE,
            },
            exe: if cfg!(windows) {
                "realesrgan-ncnn-vulkan.exe"
            } else {
                "realesrgan-ncnn-vulkan"
            },
            siblings: &[],
        };
        (zip, tool)
    }

    /// The stand-in model's two bodies (its pins' hashes are of these).
    const BIN: &[u8] = b"WEIGHTS";
    const GRAPH: &[u8] = b"GRAPH";

    /// A stand-in model: two files at fake URLs with the real shape of a pin.
    fn model() -> UpscaleModel {
        let pin = |name: &str, url: &str, body: &[u8]| Pin {
            name: name.to_string(),
            url: url.to_string(),
            bytes: body.len() as u64,
            sha256: sha_hex(body),
            page: MODEL_PAGE,
        };
        UpscaleModel {
            name: MODEL_NAME,
            author: MODEL_AUTHOR,
            license: MODEL_LICENSE,
            page: MODEL_PAGE,
            files: [
                pin("4xLSDIRCompactC3.bin", "http://x/model.bin", BIN),
                pin("4xLSDIRCompactC3.param", "http://x/model.param", GRAPH),
            ],
        }
    }

    fn model_net() -> Fake {
        let mut files = HashMap::new();
        files.insert("http://x/model.bin".to_string(), BIN.to_vec());
        files.insert("http://x/model.param".to_string(), GRAPH.to_vec());
        Fake {
            texts: HashMap::new(),
            files,
        }
    }

    #[test]
    fn the_upscaler_is_downloaded_checked_and_laid_out_with_its_licence() {
        let (zip, tool) = tool_zip();
        let net = fake("http://x/tool.zip", &zip);
        let location = scratch("tools-esrgan");
        let work = location.join(".work");
        let said = RefCell::new(Vec::new());
        let done = ensure_upscaler(&net, &location, &work, &tool, &|_, _| {}, &|l| {
            said.borrow_mut().push(l.to_string())
        })
        .unwrap();
        assert!(done && has_upscaler(&location));
        let dir = location.join("tools/realesrgan");
        assert!(
            !dir.join("models").exists(),
            "the archive's old models are not kept"
        );
        assert!(dir.join("LICENSE.txt").is_file() && dir.join("SOURCE.txt").is_file());
        assert!(
            !dir.join("README.txt").exists(),
            "only what the converter reads"
        );
        assert!(!location.join("tools/realesrgan.part").exists());
        assert!(!work.join("tool.zip").exists(), "the archive is removed");
        assert!(said.borrow()[0].contains("Real-ESRGAN") && said.borrow()[0].contains(ESRGAN_PAGE));
        // Present: no request at all.
        assert!(!ensure_upscaler(&Never, &location, &work, &tool, &|_, _| {}, &|_| {}).unwrap());
        let _ = std::fs::remove_dir_all(&location);
    }

    #[test]
    fn the_upscale_model_is_downloaded_checked_and_placed_beside_the_tool() {
        let (zip, tool) = tool_zip();
        let location = scratch("tools-model");
        let work = location.join(".work");
        ensure_upscaler(
            &fake("http://x/tool.zip", &zip),
            &location,
            &work,
            &tool,
            &|_, _| {},
            &|_| {},
        )
        .unwrap();
        let model = model();
        let said = RefCell::new(Vec::new());
        let placed = ensure_models(
            &model_net(),
            &location,
            &work,
            &model,
            &|_, _| {},
            &|line| said.borrow_mut().push(line.to_string()),
        )
        .unwrap();
        assert!(placed && has_model(&location, &model));
        let models = location.join("tools/realesrgan/models");
        assert_eq!(
            std::fs::read(models.join("4xLSDIRCompactC3.bin")).unwrap(),
            BIN
        );
        assert_eq!(
            std::fs::read(models.join("4xLSDIRCompactC3.param")).unwrap(),
            GRAPH
        );
        // The attribution the CC-BY licence asks for travels with the weights.
        let notice = std::fs::read_to_string(models.join("4xLSDIRCompactC3.SOURCE.txt")).unwrap();
        assert!(
            notice.contains("Helaman")
                && notice.contains("CC-BY-4.0")
                && notice.contains(MODEL_PAGE),
            "{notice}"
        );
        assert!(said.borrow()[0].contains("CC-BY-4.0") && said.borrow()[0].contains(MODEL_PAGE));
        assert!(
            !work.join("4xLSDIRCompactC3.bin").exists(),
            "the download is placed"
        );
        // Present: no request at all.
        assert!(
            !ensure_models(&Never, &location, &work, &model, &|_, _| {}, &|_| {}).unwrap(),
            "a second run asks for nothing"
        );
        let _ = std::fs::remove_dir_all(&location);
    }

    #[test]
    fn a_changed_model_file_is_refused_and_nothing_is_placed() {
        let (zip, tool) = tool_zip();
        let location = scratch("tools-model-bad");
        let work = location.join(".work");
        ensure_upscaler(
            &fake("http://x/tool.zip", &zip),
            &location,
            &work,
            &tool,
            &|_, _| {},
            &|_| {},
        )
        .unwrap();
        let model = model();
        // Same length, other bytes: the hash refuses it, and the tool folder stays without it.
        let mut net = model_net();
        net.files.insert(
            "http://x/model.bin".to_string(),
            b"WEIGHTS".iter().map(|b| b ^ 0x20).collect(),
        );
        let err = ensure_models(&net, &location, &work, &model, &|_, _| {}, &|_| {}).unwrap_err();
        assert!(
            err.contains("checksum") && err.contains(MODEL_PAGE),
            "{err}"
        );
        assert!(!has_model(&location, &model));
        assert!(!location
            .join("tools/realesrgan/models/4xLSDIRCompactC3.bin")
            .exists());
        let _ = std::fs::remove_dir_all(&location);
    }

    #[test]
    fn a_changed_upscaler_archive_is_refused_and_nothing_is_placed() {
        let (zip, mut tool) = tool_zip();
        let location = scratch("tools-esrgan-bad");
        let work = location.join(".work");
        // Same length, other bytes: the hash refuses it.
        let mut forged = zip.clone();
        forged[10] ^= 0xff;
        let err = ensure_upscaler(
            &fake("http://x/tool.zip", &forged),
            &location,
            &work,
            &tool,
            &|_, _| {},
            &|_| {},
        )
        .unwrap_err();
        assert!(
            err.contains("checksum") && err.contains(ESRGAN_PAGE),
            "{err}"
        );
        assert!(!location.join("tools").exists());
        assert!(!work.join("tool.part").exists() && !work.join("tool.zip").exists());
        // Another length: refused by the length.
        tool.pin.bytes += 1;
        let err = ensure_upscaler(
            &fake("http://x/tool.zip", &zip),
            &location,
            &work,
            &tool,
            &|_, _| {},
            &|_| {},
        )
        .unwrap_err();
        assert!(err.contains("bytes"), "{err}");
        assert!(!has_upscaler(&location));
        let _ = std::fs::remove_dir_all(&location);
    }

    #[test]
    fn offline_names_the_repository_and_leaves_the_setup_usable() {
        let (_, tool) = tool_zip();
        let location = scratch("tools-offline");
        let net = Fake {
            texts: HashMap::new(),
            files: HashMap::new(),
        };
        let err = ensure_upscaler(
            &net,
            &location,
            &location.join(".work"),
            &tool,
            &|_, _| {},
            &|_| {},
        )
        .unwrap_err();
        assert!(
            err.contains("404") && err.contains("get it from https://github.com/xinntao"),
            "{err}"
        );
        assert!(!has_upscaler(&location));
        let ict = Ict {
            pin: Pin {
                name: "ict.zip".to_string(),
                url: "http://x/ict.zip".to_string(),
                bytes: 1,
                sha256: "0".repeat(64),
                page: ICT_PAGE,
            },
            root: "ICT".to_string(),
        };
        let err =
            ensure_facekit(&net, &location.join(".work"), &ict, &|_, _| {}, &|_| {}).unwrap_err();
        assert!(err.contains(ICT_PAGE), "{err}");
        let _ = std::fs::remove_dir_all(&location);
    }

    /// A stand-in ICT-FaceKit archive: every file the fitter reads, the notices, and files it
    /// does not read.
    fn ict_zip() -> (Vec<u8>, Ict) {
        let root = "ICT-FaceKit-test";
        let mut members: Vec<(String, Vec<u8>)> = Vec::new();
        for name in sfkit::face_template::required_names() {
            members.push((
                format!("{root}/FaceXModel/{name}"),
                format!("v 0 0 0 {name}\n").into_bytes(),
            ));
        }
        members.push((
            format!("{root}/FaceXModel/vertex_indices.json"),
            b"{}".to_vec(),
        ));
        members.push((format!("{root}/FaceXModel/texture.png"), b"PNG".to_vec()));
        members.push((format!("{root}/LICENSE"), b"MIT".to_vec()));
        members.push((format!("{root}/CREDITS.md"), b"credits".to_vec()));
        members.push((format!("{root}/Scripts/x.py"), b"py".to_vec()));
        let refs: Vec<(&str, &[u8])> = members
            .iter()
            .map(|(n, b)| (n.as_str(), b.as_slice()))
            .collect();
        let zip = stored_zip(&refs);
        let ict = Ict {
            pin: Pin {
                name: "ict.zip".to_string(),
                url: "http://x/ict.zip".to_string(),
                bytes: zip.len() as u64,
                sha256: sha_hex(&zip),
                page: ICT_PAGE,
            },
            root: root.to_string(),
        };
        (zip, ict)
    }

    #[test]
    fn the_face_template_is_made_from_the_pinned_archive_and_kept_in_the_work_folder() {
        let (zip, ict) = ict_zip();
        let net = fake("http://x/ict.zip", &zip);
        let location = scratch("tools-ict");
        let work = location.join(".work");
        let pack = ensure_facekit(&net, &work, &ict, &|_, _| {}, &|_| {})
            .unwrap()
            .expect("a pack was made");
        assert_eq!(pack, work.join("ict-facekit.ofpak"));
        // The pack reads back as a template the fitter can load.
        let out = work.join("check");
        let dir = sfkit::face_template::unpack_template(&pack, &out).unwrap();
        assert!(sfkit::face_template::is_template(&dir));
        assert_eq!(std::fs::read(dir.join("LICENSE")).unwrap(), b"MIT");
        assert!(!work.join("ict-src").exists() && !work.join("ict.zip").exists());
        // Present: no request at all.
        assert_eq!(
            ensure_facekit(&Never, &work, &ict, &|_, _| {}, &|_| {}).unwrap(),
            None
        );
        let _ = std::fs::remove_dir_all(&location);
    }

    #[test]
    fn a_changed_template_archive_makes_no_pack() {
        let (zip, mut ict) = ict_zip();
        ict.pin.sha256 = "0".repeat(64);
        let location = scratch("tools-ict-bad");
        let work = location.join(".work");
        let err = ensure_facekit(
            &fake("http://x/ict.zip", &zip),
            &work,
            &ict,
            &|_, _| {},
            &|_| {},
        )
        .unwrap_err();
        assert!(err.contains("checksum") && err.contains(ICT_PAGE), "{err}");
        assert!(!work.join("ict-facekit.ofpak").exists() && !work.join("ict.zip").exists());
        // An archive that lacks the notices is no template either (the licence travels with it).
        let (_, good) = ict_zip();
        let bare = stored_zip(&[(
            "ICT-FaceKit-test/FaceXModel/generic_neutral_mesh.obj",
            b"v 0 0 0\n",
        )]);
        let mut ict = good;
        ict.pin.bytes = bare.len() as u64;
        ict.pin.sha256 = sha_hex(&bare);
        let err = ensure_facekit(
            &fake("http://x/ict.zip", &bare),
            &work,
            &ict,
            &|_, _| {},
            &|_| {},
        )
        .unwrap_err();
        assert!(err.contains("has no"), "{err}");
        assert!(!work.join("ict-facekit.ofpak").exists());
        let _ = std::fs::remove_dir_all(&location);
    }

    /// The real downloads of setupdl27: the pinned Real-ESRGAN tool and its upscale model, and the
    /// pinned ICT-FaceKit commit's archive, fetched through the setup's own code into a scratch
    /// folder under `target/` (never the owner's install). Every file goes through
    /// [`download_checked`]'s exact length and SHA-256 checks; the tool is placed with its
    /// licence, the model beside it with its notice, and the face template pack is verified by
    /// unpacking it. Run with `--ignored --exact tools::tests::real_tools_download_through_the_setup`.
    #[test]
    #[ignore = "heavy: real downloads of Real-ESRGAN and ICT-FaceKit into target/setupdl27"]
    fn real_tools_download_through_the_setup() {
        let target = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target"));
        let scratch = target.join("setupdl27").join("scratch");
        let _ = std::fs::remove_dir_all(&scratch);
        std::fs::create_dir_all(&scratch).unwrap();
        let location = scratch.join("install");
        let work = scratch.join("work");
        let http = crate::update::UreqHttp;
        let say = |line: &str| println!("{line}");
        let tool = esrgan_for_platform().expect("this platform has a pinned Real-ESRGAN");
        let done = ensure_upscaler(&http, &location, &work, &tool, &|_, _| {}, &say)
            .expect("the pinned Real-ESRGAN archive downloads and verifies");
        assert!(done && has_upscaler(&location));
        let dir = location.join("tools/realesrgan");
        assert!(dir.join("LICENSE.txt").is_file() && dir.join("SOURCE.txt").is_file());
        let model = upscale_model();
        let placed = ensure_models(&http, &location, &work, &model, &|_, _| {}, &say)
            .expect("the pinned upscale model files download and verify");
        assert!(placed && has_model(&location, &model));
        let ict = ict_pin();
        let faces_work = scratch.join("faces-work");
        let pack = ensure_facekit(&http, &faces_work, &ict, &|_, _| {}, &say)
            .expect("the pinned ICT-FaceKit archive downloads, verifies and packs")
            .expect("the template pack was made");
        let unpacked = faces_work.join("check");
        let dir = sfkit::face_template::unpack_template(&pack, &unpacked)
            .expect("the face template pack unpacks");
        assert!(sfkit::face_template::is_template(&dir));
        assert!(std::fs::metadata(&pack).is_ok_and(|m| m.len() > 0));
        println!(
            "pins verified: {} ({} bytes, {}) ; {} ({} bytes, {}) ; {} ({} bytes, {}) ; template {} ({} bytes)",
            tool.pin.name,
            tool.pin.bytes,
            tool.pin.sha256,
            model.files[0].name,
            model.files[0].bytes,
            model.files[0].sha256,
            ict.pin.name,
            ict.pin.bytes,
            ict.pin.sha256,
            sfkit::face_template::PACK_NAME,
            std::fs::metadata(&pack).map(|m| m.len()).unwrap_or(0)
        );
        // Keep the scratch folder for the lane's report and for item 5's repair run.
    }

    #[test]
    fn the_pins_are_the_pinned_ones() {
        assert_eq!(ICT_COMMIT.len(), 40);
        let ict = ict_pin();
        assert!(ict.pin.url.ends_with(ICT_COMMIT));
        assert_eq!(ict.pin.sha256.len(), 64);
        assert_eq!(ict.root, format!("ICT-FaceKit-{ICT_COMMIT}"));
        if let Some(tool) = esrgan_for_platform() {
            assert!(tool.pin.url.contains("/v0.2.5.0/"));
            assert_eq!(tool.pin.sha256.len(), 64);
        }
        // The model's pins are the ones the converter asks for by name, at a fixed ref.
        let model = upscale_model();
        assert_eq!(model.name, sfkit::assets_convert::UPSCALE_MODEL);
        assert_eq!(model.license, "CC-BY-4.0");
        for pin in &model.files {
            assert_eq!(pin.sha256.len(), 64);
            assert!(pin.url.contains(MODEL_COMMIT) && pin.url.ends_with(&pin.name));
            assert!(pin.bytes > 0);
        }
        assert!(model.files[0].name.ends_with(".bin") && model.files[1].name.ends_with(".param"));
    }
}
