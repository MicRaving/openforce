// SPDX-License-Identifier: GPL-3.0-or-later
//! Mod packs: a texture, model or music mod the player points a picker at, identified, extracted
//! into a staging folder under the install location and handed to the same conversion as the
//! game's own files.
//!
//! # What a location can be
//!
//! * a **Steam Workshop** item: `...\steamapps\workshop\content\<appid>\<item>\` holding
//!   `assets.pak` (the game's own `MASSIVE PAKFILE V 4.0` container, read by `sf_io::vfs`), or
//!   that `.pak` itself;
//! * a **NexusMods** download: a `.zip` (named `<name>-<mod id>-<version>-<timestamp>.zip` by the
//!   site), or the folder holding one;
//! * a folder of loose files (an already extracted pack).
//!
//! # What is taken from it
//!
//! The picker says what the pack is for, and only those files are extracted:
//!
//! | picker | files | staging |
//! |---|---|---|
//! | textures | `.dds .tga .png .jpg .jpeg .bmp` | `<location>/modpacks/<pack>/textures/<file>` (flat: the converter keys on the stem) |
//! | models | `mesh/ skinning/ animation/` members | `<location>/modpacks/<pack>/loose/...` (the converter's loose tree) |
//! | music | `.flac .wav .mp3 .ogg` | `<location>/sound/<path below sound/>` - the copy's own `sound/` tree, where the sound converter takes a lossless file beside the MP3 it replaces |
//!
//! A pack that holds none of what its picker is for is refused with what it does hold.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use sf_core::error::{Error, ErrorKind, R};
use sf_io::vfs::Vfs;

use sf_pack::zip::Zip;

/// What a picker is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Textures,
    Models,
    Music,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Textures => "texture pack",
            Kind::Models => "model pack",
            Kind::Music => "music pack",
        }
    }
}

/// Where a pack comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// A Steam Workshop item (`workshop/content/<app>/<item>`).
    Workshop { app: String, item: String },
    /// A NexusMods download, from its file name.
    Nexus {
        name: String,
        mod_id: Option<String>,
        version: Option<String>,
    },
    /// A loose folder or an archive with no recognisable origin.
    Local,
}

impl Origin {
    /// The origin in words.
    pub fn describe(&self) -> String {
        match self {
            Origin::Workshop { app, item } => format!("Steam Workshop item {item} (app {app})"),
            Origin::Nexus {
                name,
                mod_id,
                version,
            } => {
                let mut text = format!("NexusMods \"{name}\"");
                if let Some(id) = mod_id {
                    text.push_str(&format!(", mod {id}"));
                }
                if let Some(v) = version {
                    text.push_str(&format!(", version {v}"));
                }
                text
            }
            Origin::Local => "a local pack".to_string(),
        }
    }

    /// A short folder-safe name for the staging folder.
    pub fn slug(&self, fallback: &str) -> String {
        let raw = match self {
            Origin::Workshop { item, .. } => format!("workshop-{item}"),
            Origin::Nexus {
                name,
                mod_id: Some(id),
                ..
            } => format!("nexus-{id}-{name}"),
            Origin::Nexus { name, .. } => format!("nexus-{name}"),
            Origin::Local => format!("local-{fallback}"),
        };
        let slug: String = raw
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c.to_ascii_lowercase()
                } else {
                    '_'
                }
            })
            .collect();
        slug.chars().take(64).collect()
    }
}

/// The container a pack is read from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Pak,
    Zip,
    Loose,
}

/// What a pack holds, by family.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Contents {
    pub textures: usize,
    pub meshes: usize,
    pub music: usize,
    pub other: usize,
}

impl Contents {
    pub fn count(&self, kind: Kind) -> usize {
        match kind {
            Kind::Textures => self.textures,
            Kind::Models => self.meshes,
            Kind::Music => self.music,
        }
    }

    pub fn describe(&self) -> String {
        format!(
            "{} image(s), {} model file(s), {} audio file(s), {} other",
            self.textures, self.meshes, self.music, self.other
        )
    }
}

/// An identified pack.
#[derive(Clone, Debug)]
pub struct Pack {
    /// The archive (or the loose folder) the files are read from.
    pub source: PathBuf,
    pub format: Format,
    pub origin: Origin,
    /// Every file member, `/`-separated, as stored.
    pub entries: Vec<String>,
    pub contents: Contents,
}

const IMAGE: [&str; 6] = ["dds", "tga", "png", "jpg", "jpeg", "bmp"];
const AUDIO: [&str; 4] = ["flac", "wav", "mp3", "ogg"];
const MODEL_FOLDERS: [&str; 3] = ["mesh", "skinning", "animation"];

fn extension(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default()
}

/// The path below the first `mesh/`, `skinning/` or `animation/` folder, kept with that folder.
fn model_path(name: &str) -> Option<String> {
    let lower = name.to_ascii_lowercase();
    let parts: Vec<&str> = lower.split('/').collect();
    let at = parts.iter().position(|p| MODEL_FOLDERS.contains(p))?;
    // A folder entry or a folder itself is not a file to extract.
    (at + 1 < parts.len()).then(|| parts.get(at..).unwrap_or(&[]).join("/"))
}

/// The path below the first `sound/` folder, else `music/<file name>`.
fn music_path(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    let parts: Vec<&str> = lower.split('/').collect();
    match parts.iter().position(|p| *p == "sound") {
        Some(at) if at + 1 < parts.len() => parts.get(at + 1..).unwrap_or(&[]).join("/"),
        _ => format!("music/{}", parts.last().copied().unwrap_or("track")),
    }
}

fn classify(entries: &[String]) -> Contents {
    let mut contents = Contents::default();
    for entry in entries {
        let ext = extension(entry);
        if IMAGE.contains(&ext.as_str()) {
            contents.textures += 1;
        } else if model_path(entry).is_some() {
            contents.meshes += 1;
        } else if AUDIO.contains(&ext.as_str()) {
            contents.music += 1;
        } else {
            contents.other += 1;
        }
    }
    contents
}

/// Where a pack comes from, from its path and its file name.
pub fn origin_of(path: &Path) -> Origin {
    let parts: Vec<String> = path
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    let lower: Vec<String> = parts.iter().map(|p| p.to_ascii_lowercase()).collect();
    for (at, window) in lower.windows(2).enumerate() {
        if let [workshop, content] = window {
            if workshop == "workshop" && content == "content" {
                let app = parts.get(at + 2).cloned();
                let item = parts.get(at + 3).cloned();
                if let (Some(app), Some(item)) = (app, item) {
                    if app.chars().all(|c| c.is_ascii_digit())
                        && item.chars().all(|c| c.is_ascii_digit())
                    {
                        return Origin::Workshop { app, item };
                    }
                }
            }
        }
    }
    if extension(&path.to_string_lossy()) == "zip" {
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        return nexus_name(&stem);
    }
    Origin::Local
}

/// A NexusMods download name: `<name>-<mod id>-<version parts>-<timestamp>`. The timestamp is
/// the last token (nine or more digits); the run of numeric tokens before it is the mod id and
/// then the version. A name that does not follow the pattern keeps the whole stem as its name.
pub fn nexus_name(stem: &str) -> Origin {
    let tokens: Vec<&str> = stem.split('-').collect();
    let numeric = |t: &&str| !t.is_empty() && t.chars().all(|c| c.is_ascii_digit());
    let plain = Origin::Nexus {
        name: stem.to_string(),
        mod_id: None,
        version: None,
    };
    let Some((last, rest)) = tokens.split_last() else {
        return plain;
    };
    if !(numeric(last) && last.len() >= 9) {
        return plain;
    }
    let run = rest.iter().rev().take_while(|t| numeric(t)).count();
    if run == 0 || run == rest.len() {
        return plain;
    }
    let split = rest.len() - run;
    let (name, numbers) = rest.split_at(split);
    let Some((id, version)) = numbers.split_first() else {
        return plain;
    };
    Origin::Nexus {
        name: name.join("-"),
        mod_id: Some((*id).to_string()),
        version: (!version.is_empty()).then(|| version.join(".")),
    }
}

/// Every file below `root`, `/`-separated and relative to it.
fn walk(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if let Ok(rel) = path.strip_prefix(root) {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    out.sort();
    out
}

/// The archive a folder holds: its one `.pak`, else its one `.zip` (the largest when there are
/// several, which a Workshop item never has).
fn archive_in(dir: &Path) -> Option<PathBuf> {
    let files: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    for wanted in ["pak", "zip"] {
        let best = files
            .iter()
            .filter(|p| extension(&p.to_string_lossy()) == wanted)
            .max_by_key(|p| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0));
        if let Some(best) = best {
            return Some(best.clone());
        }
    }
    None
}

/// Identify the pack at `location` (a file or the folder holding one).
pub fn identify(location: &Path) -> R<Pack> {
    let (source, format) = if location.is_file() {
        match extension(&location.to_string_lossy()).as_str() {
            "pak" => (location.to_path_buf(), Format::Pak),
            "zip" => (location.to_path_buf(), Format::Zip),
            other => {
                return Err(Error::new(ErrorKind::Unsupported).context(format!(
                    "{}: a .{other} file is not a mod pack this setup reads (a Steam Workshop .pak \
                     or a NexusMods .zip is)",
                    location.display()
                )))
            }
        }
    } else if location.is_dir() {
        match archive_in(location) {
            Some(archive) => {
                let format = if extension(&archive.to_string_lossy()) == "pak" {
                    Format::Pak
                } else {
                    Format::Zip
                };
                (archive, format)
            }
            None => (location.to_path_buf(), Format::Loose),
        }
    } else {
        return Err(
            Error::new(ErrorKind::Io).context(format!("{} does not exist", location.display()))
        );
    };
    let entries = match format {
        Format::Pak => {
            let mut vfs = Vfs::new();
            vfs.add_pak("", &source).map_err(|e| {
                Error::new(ErrorKind::Unsupported)
                    .context(format!(
                        "{}: not a pak this setup can read",
                        source.display()
                    ))
                    .context(e.to_string())
            })?;
            let mut keys: Vec<String> = vfs.keys().into_iter().map(str::to_string).collect();
            keys.sort();
            keys
        }
        Format::Zip => Zip::open(&source)?
            .members
            .into_iter()
            .filter(|m| !m.is_dir())
            .map(|m| m.name)
            .collect(),
        Format::Loose => walk(&source),
    };
    let contents = classify(&entries);
    Ok(Pack {
        origin: origin_of(&source),
        source,
        format,
        entries,
        contents,
    })
}

/// The staging folder of `pack` under the install location.
pub fn staging(location: &Path, pack: &Pack) -> PathBuf {
    // A folder already staged here (the Mods page merges the Workshop packs into one) is its
    // own staging: its files are where the extraction would put them.
    if pack.format == Format::Loose && pack.source.starts_with(location.join("modpacks")) {
        return pack.source.clone();
    }
    let fallback = pack
        .source
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "pack".to_string());
    location.join("modpacks").join(pack.origin.slug(&fallback))
}

/// Where one member goes for `kind`, relative to the destination root ([`staging`] for textures
/// and models, the install location for music); `None`: not for this picker.
pub fn destination(kind: Kind, entry: &str) -> Option<PathBuf> {
    let ext = extension(entry);
    match kind {
        // A set's alternative art (its `Optional` folder) is not part of the set.
        Kind::Textures
            if entry
                .split(['/', '\\'])
                .any(|p| p.eq_ignore_ascii_case("optional")) =>
        {
            None
        }
        Kind::Textures => IMAGE.contains(&ext.as_str()).then(|| {
            let name = entry
                .rsplit('/')
                .next()
                .unwrap_or(entry)
                .to_ascii_lowercase();
            PathBuf::from("textures").join(name)
        }),
        Kind::Models => model_path(entry).map(|p| PathBuf::from("loose").join(p)),
        Kind::Music => AUDIO
            .contains(&ext.as_str())
            .then(|| PathBuf::from("sound").join(music_path(entry))),
    }
}

/// What an extraction wrote.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Extracted {
    pub written: usize,
    pub current: usize,
    pub failed: Vec<String>,
    pub cancelled: bool,
}

/// Extract the members of `pack` that `kind` takes into `root`. A file already there with the
/// member's size is current (a re-run does not rewrite a 2 GiB pack). `progress` is called with
/// (done, total).
pub fn extract(
    pack: &Pack,
    kind: Kind,
    root: &Path,
    cancel: &AtomicBool,
    progress: &dyn Fn(u64, u64),
) -> R<Extracted> {
    extract_with(pack, kind, root, cancel, progress, false)
}

/// [`extract`], with `overwrite`: every member is written even when a file of its size is
/// already there. A merge of several packs needs it - the later pack's file replaces the
/// earlier one's whatever the sizes are.
pub fn extract_with(
    pack: &Pack,
    kind: Kind,
    root: &Path,
    cancel: &AtomicBool,
    progress: &dyn Fn(u64, u64),
    overwrite: bool,
) -> R<Extracted> {
    let wanted: Vec<(String, PathBuf)> = pack
        .entries
        .iter()
        .filter_map(|e| destination(kind, e).map(|d| (e.clone(), root.join(d))))
        .collect();
    if wanted.is_empty() {
        return Err(Error::new(ErrorKind::Schema).context(format!(
            "{} holds nothing a {} uses ({})",
            pack.source.display(),
            kind.label(),
            pack.contents.describe()
        )));
    }
    let total = wanted.len() as u64;
    let mut out = Extracted::default();
    let mut vfs = None;
    let mut zip = None;
    match pack.format {
        Format::Pak => {
            let mut v = Vfs::new();
            v.add_pak("", &pack.source)?;
            vfs = Some(v);
        }
        Format::Zip => zip = Some(Zip::open(&pack.source)?),
        Format::Loose => {}
    }
    let members: std::collections::HashMap<String, sf_pack::zip::Member> = zip
        .as_ref()
        .map(|z| {
            z.members
                .iter()
                .map(|m| (m.name.clone(), m.clone()))
                .collect()
        })
        .unwrap_or_default();
    for (done, (entry, target)) in wanted.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            out.cancelled = true;
            break;
        }
        let expected = match pack.format {
            Format::Zip => members.get(entry).map(|m| m.size),
            Format::Loose => std::fs::metadata(pack.source.join(entry))
                .ok()
                .map(|m| m.len()),
            Format::Pak => None,
        };
        let on_disk = std::fs::metadata(target).ok().map(|m| m.len());
        if !overwrite && expected.is_some() && expected == on_disk {
            out.current += 1;
        } else {
            let bytes = match pack.format {
                Format::Pak => vfs
                    .as_ref()
                    .map(|v| v.read_virtual(entry))
                    .unwrap_or_else(|| Err(Error::new(ErrorKind::Io))),
                Format::Zip => match (zip.as_mut(), members.get(entry)) {
                    (Some(z), Some(m)) => z.read(m),
                    _ => Err(Error::new(ErrorKind::Io).context("no such member")),
                },
                Format::Loose => std::fs::read(pack.source.join(entry))
                    .map_err(|e| Error::new(ErrorKind::Io).context(e.to_string())),
            };
            match bytes {
                Ok(bytes) if !overwrite && on_disk == Some(bytes.len() as u64) => out.current += 1,
                Ok(bytes) => {
                    if let Some(parent) = target.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    match std::fs::write(target, &bytes) {
                        Ok(()) => out.written += 1,
                        Err(e) => out.failed.push(format!("{entry}: {e}")),
                    }
                }
                Err(e) => out.failed.push(format!("{entry}: {e}")),
            }
        }
        let done = done as u64 + 1;
        if done.is_multiple_of(50) || done == total {
            progress(done, total);
        }
    }
    out.failed.truncate(20);
    Ok(out)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_workshop_item_is_named_by_its_folder() {
        let path = Path::new(
            "D:/Program Files/Steam/steamapps/workshop/content/39540/2686959980/assets.pak",
        );
        assert_eq!(
            origin_of(path),
            Origin::Workshop {
                app: "39540".to_string(),
                item: "2686959980".to_string()
            }
        );
    }

    #[test]
    fn a_nexus_download_is_named_by_its_file_name() {
        assert_eq!(
            nexus_name("SpellForce HD Music-42-1-2-1700000000"),
            Origin::Nexus {
                name: "SpellForce HD Music".to_string(),
                mod_id: Some("42".to_string()),
                version: Some("1.2".to_string()),
            }
        );
        // A name without the site's pattern keeps its whole stem.
        assert_eq!(
            nexus_name("my-textures"),
            Origin::Nexus {
                name: "my-textures".to_string(),
                mod_id: None,
                version: None,
            }
        );
    }

    #[test]
    fn each_picker_takes_its_own_files() {
        assert_eq!(
            destination(Kind::Textures, "Pack/texture/Hero_Body.DDS"),
            Some(PathBuf::from("textures").join("hero_body.dds"))
        );
        assert_eq!(destination(Kind::Textures, "mesh/a.msh"), None);
        assert_eq!(
            destination(Kind::Models, "Mod/mesh/building_house.msh"),
            Some(PathBuf::from("loose").join("mesh/building_house.msh"))
        );
        assert_eq!(
            destination(Kind::Music, "HQ/sound/music/battle1.flac"),
            Some(PathBuf::from("sound").join("music/battle1.flac"))
        );
        assert_eq!(
            destination(Kind::Music, "battle1.wav"),
            Some(PathBuf::from("sound").join("music/battle1.wav"))
        );
    }

    #[test]
    fn a_pack_with_nothing_for_its_picker_is_refused_with_what_it_holds() {
        let dir = std::env::temp_dir().join(format!("openforce-pack-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("mesh")).unwrap();
        std::fs::write(dir.join("mesh").join("a.msh"), b"x").unwrap();
        let pack = identify(&dir).unwrap();
        assert_eq!(pack.format, Format::Loose);
        assert_eq!(pack.contents.meshes, 1);
        let cancel = AtomicBool::new(false);
        let refused = extract(&pack, Kind::Music, &dir.join("out"), &cancel, &|_, _| {});
        assert!(refused.unwrap_err().to_string().contains("model file"));
        let done = extract(&pack, Kind::Models, &dir.join("out"), &cancel, &|_, _| {}).unwrap();
        assert_eq!(done.written, 1);
        assert!(dir.join("out/loose/mesh/a.msh").is_file());
        let again = extract(&pack, Kind::Models, &dir.join("out"), &cancel, &|_, _| {}).unwrap();
        assert_eq!((again.written, again.current), (0, 1));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
