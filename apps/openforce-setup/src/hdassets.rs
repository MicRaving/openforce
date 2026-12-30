// SPDX-License-Identifier: GPL-3.0-or-later
//! The owner's HD assets, which the setup fetches from where they are hosted.
//!
//! | asset | where | what it becomes |
//! |---|---|---|
//! | **HD textures (old)** | a `.7z` of images on Nexus Mods (`NEXUS_FILES_URL`, mod 28) | `textures_hd/*.ktx2` (the textures stage's HD path; no upscale run) |
//! | **Soundtrack** | Steam Workshop item `WORKSHOP_ITEM` | the music outputs of the audio stage (the lossless files are the source) |
//! | **HD figures** | published later | `models_hd/` (no download yet: `pack_url`) |
//!
//! These are literal assets, not mod packs: they never reach the mod browser or `mods.json`.
//!
//! # How each is obtained (their public rules)
//!
//! * **Nexus Mods** gives a direct file link only to a logged-in player. A free player downloads a
//!   file in the browser (the files page), or through the site's "Mod Manager Download", whose
//!   `nxm://` link carries a one-time key that the manager redeems with the player's own API key.
//!   Registering as the `nxm://` handler and redeeming links needs that personal key, which this
//!   programme never stores. So: the button **opens the files page** in the browser, then
//!   **watches the Downloads folder** for the new `.7z` ([`newest_pack_since`]); a `.7z` the player
//!   saved elsewhere is picked with the file dialog.
//! * **Steam Workshop** items live in the player's Steam library once subscribed:
//!   `steamapps/workshop/content/<appid>/<item>/`. [`workshop_item`] looks there; if the item is
//!   not there the button opens `steam://url/CommunityFilePage/<item>` so the player can
//!   subscribe, and the check is repeated.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use sf_core::error::{Error, ErrorKind, R};

/// The Nexus Mods files page of the OpenForce asset packs: HD textures, HD models and faces
/// (SpellForce Platinum Edition, mod 100). Each is a `.7z` holding one `.ofpak` (crate::packs).
pub const NEXUS_PACKS_URL: &str =
    "https://www.nexusmods.com/spellforceplatinumedition/mods/100?tab=files";
/// The ModDB download pages of the OpenForce asset packs (owner 2026-12-05): each is a `.7z`
/// holding one `.ofpak`.
pub const MODDB_TEXTURES_URL: &str = "https://www.moddb.com/mods/openforce/downloads/textures-hd";
pub const MODDB_MODELS_URL: &str = "https://www.moddb.com/mods/openforce/downloads/models-hd";
pub const MODDB_FACES_URL: &str = "https://www.moddb.com/mods/openforce/downloads/faces1";
/// The Nexus Mods files page of the older High Res Textures (mod 28): a `.7z` of HD images that
/// the setup converts itself (the 7z choice of the Textures row).
pub const NEXUS_FILES_URL: &str =
    "https://www.nexusmods.com/spellforceplatinumedition/mods/28?tab=files";
/// The Steam Workshop item of the soundtrack.
pub const WORKSHOP_ITEM: &str = "3451871593";
/// The Workshop page in the browser.
pub const WORKSHOP_URL: &str = "https://steamcommunity.com/sharedfiles/filedetails/?id=3451871593";
/// The same page in the Steam client, where "Subscribe" is one click.
pub const STEAM_URL: &str = "steam://url/CommunityFilePage/3451871593";
/// The Platinum Edition's Steam app id, when the install does not say.
pub const DEFAULT_APP_ID: u32 = 39540;
/// The hosted pack of an asset row (`ASSET-PACKS`): the Nexus files page the Download choice
/// opens, `None` while the pack is not published. Set a URL here when its pack goes up; the
/// window enables the row's Download choice by itself.
pub fn pack_url(asset: crate::sources::Asset) -> Option<&'static str> {
    use crate::sources::Asset;
    match asset {
        // The OpenForce packs (mod 100): HD textures, HD models and faces.
        Asset::Textures | Asset::Models | Asset::Faces => Some(NEXUS_PACKS_URL),
        // Not hosted yet.
        Asset::Videos | Asset::Audio => None,
    }
}

/// Where a row's ready-made pack may be fetched from (owner 2026-12-05): **ModDB first, then
/// Nexus, then Steam** only where the row has a Workshop item (HD textures: the two parts;
/// Music & sound: the soundtrack). One "Get the pack" control per row offers these.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackHost {
    Moddb,
    Nexus,
    Steam,
}

impl PackHost {
    /// The hosts a row's pack may come from, in the order they are offered.
    pub fn for_asset(asset: crate::sources::Asset) -> Vec<PackHost> {
        let mut hosts = PackHost::always(asset);
        // The OpenForce pack's own Workshop items, once they are published (MOD-WS-6).
        if !crate::steampacks::items(asset).is_empty() && !hosts.contains(&PackHost::Steam) {
            hosts.push(PackHost::Steam);
        }
        hosts
    }

    fn always(asset: crate::sources::Asset) -> Vec<PackHost> {
        use crate::sources::Asset;
        match asset {
            // The HD textures have a ModDB/Nexus pack and the two Steam Workshop parts.
            Asset::Textures => vec![PackHost::Moddb, PackHost::Nexus, PackHost::Steam],
            Asset::Models | Asset::Faces => vec![PackHost::Moddb, PackHost::Nexus],
            // Music & sound: the high-quality soundtrack is the Steam Workshop item.
            Asset::Audio => vec![PackHost::Steam],
            Asset::Videos => Vec::new(),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PackHost::Moddb => "ModDB",
            PackHost::Nexus => "Nexus Mods",
            PackHost::Steam => "Steam Workshop",
        }
    }

    /// The page to open for `asset` on this host (`None`: no such page, e.g. a ModDB pack that is
    /// not published; Steam hands the row to the Workshop source instead).
    pub fn url(self, asset: crate::sources::Asset) -> Option<&'static str> {
        use crate::sources::Asset;
        match (self, asset) {
            (PackHost::Moddb, Asset::Textures) => Some(MODDB_TEXTURES_URL),
            (PackHost::Moddb, Asset::Models) => Some(MODDB_MODELS_URL),
            (PackHost::Moddb, Asset::Faces) => Some(MODDB_FACES_URL),
            (PackHost::Nexus, Asset::Textures | Asset::Models | Asset::Faces) => {
                Some(NEXUS_PACKS_URL)
            }
            // Steam is a source of its own: the row keeps the Workshop item the setup knows.
            (PackHost::Steam, Asset::Audio) => Some(WORKSHOP_URL),
            _ => None,
        }
    }

    /// Whether the host hands the download to the browser and the setup watches the Downloads
    /// folder for the finished file (ModDB and Nexus do; Steam uses the Workshop item).
    pub fn watches_downloads(self) -> bool {
        matches!(self, PackHost::Moddb | PackHost::Nexus)
    }
}

/// A published pack's download size, measured on the owner's uploads (the placed `.7z`): the
/// estimate line's figure. `None` for a part with no pack of its own.
pub fn pack_bytes(asset: crate::sources::Asset) -> Option<u64> {
    use crate::sources::Asset;
    match asset {
        Asset::Textures => Some(4_867_890_472),
        Asset::Models => Some(434_851_855),
        Asset::Faces => Some(232_850_944),
        Asset::Videos | Asset::Audio => None,
    }
}

/// The Workshop item's folder in one of the Steam `libraries` (each holds `steamapps/`), if the
/// player is subscribed to it. A folder that is empty does not count (Steam creates it first).
pub fn workshop_item(libraries: &[PathBuf], app_id: u32) -> Option<PathBuf> {
    libraries.iter().find_map(|lib| {
        let dir = lib
            .join("steamapps")
            .join("workshop")
            .join("content")
            .join(app_id.to_string())
            .join(WORKSHOP_ITEM);
        let filled = std::fs::read_dir(&dir).ok()?.next().is_some();
        filled.then_some(dir)
    })
}

/// The soundtrack's folder on this machine: every Steam library, the install's app id first.
pub fn find_soundtrack(app_id: Option<u32>) -> Option<PathBuf> {
    let libraries = sf_install::steam_libraries(&sf_install::steam_roots());
    workshop_item(&libraries, app_id.unwrap_or(DEFAULT_APP_ID))
}

/// The player's Downloads folder.
pub fn downloads_dir() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    let dir = PathBuf::from(home).join("Downloads");
    dir.is_dir().then_some(dir)
}

/// The newest finished download in dir since since that can be an asset pack: a `.7z`, a`n/// `.zip` or a bare `.ofpak` (a browser's half-finished file has another extension). What is in
/// it is read afterwards (crate::packs::scan), never its name.
pub fn newest_pack_since(dir: &Path, since: SystemTime) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| has_extension(&e.path(), &["7z", "zip", "ofpak"]))
        .filter_map(|e| {
            let modified = e.metadata().ok()?.modified().ok()?;
            (modified >= since).then_some((modified, e.path()))
        })
        .max()
        .map(|(_, path)| path)
}

/// The image types the texture converter reads from a folder.
const IMAGE_EXTENSIONS: [&str; 3] = ["png", "dds", "tga"];
/// The audio types the sound converter takes as a source (a lossless one is used as it is).
const TRACK_EXTENSIONS: [&str; 4] = ["flac", "wav", "mp3", "ogg"];

fn walk_files(root: &Path) -> Vec<PathBuf> {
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
            } else {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

fn has_extension(path: &Path, wanted: &[&str]) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| wanted.iter().any(|w| e.eq_ignore_ascii_case(w)))
}

/// Move every image below `src` (any depth) into `dst` as one flat folder with lower-case names:
/// the texture converter reads a single folder and matches by file stem. Returns the stems
/// written, sorted. A name that occurs twice keeps the first (path order).
pub fn flatten_images(src: &Path, dst: &Path) -> R<Vec<String>> {
    std::fs::create_dir_all(dst)
        .map_err(|e| Error::new(ErrorKind::Io).context(format!("create {}: {e}", dst.display())))?;
    let mut stems = Vec::new();
    for path in walk_files(src) {
        if !has_extension(&path, &IMAGE_EXTENSIONS) {
            continue;
        }
        // A set's alternative art (its `Optional` folder) is not part of the set.
        let alternative = path.strip_prefix(src).is_ok_and(|relative| {
            relative
                .components()
                .any(|c| c.as_os_str().eq_ignore_ascii_case("optional"))
        });
        if alternative {
            continue;
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let target = dst.join(&name);
        if target.exists() {
            continue;
        }
        // A rename is free on one volume; across volumes it falls back to a copy.
        if std::fs::rename(&path, &target).is_err() {
            std::fs::copy(&path, &target).map_err(|e| {
                Error::new(ErrorKind::Io).context(format!("copy {}: {e}", path.display()))
            })?;
        }
        if let Some((stem, _)) = name.rsplit_once('.') {
            stems.push(stem.to_string());
        }
    }
    stems.sort();
    stems.dedup();
    Ok(stems)
}

/// The tracks of the soundtrack folder and where each goes below the install's `sound/` folder:
/// the path below a `sound` folder of the item when it has one, else `music/<file name>`.
pub fn soundtrack_tracks(item: &Path) -> Vec<(PathBuf, PathBuf)> {
    walk_files(item)
        .into_iter()
        .filter(|p| has_extension(p, &TRACK_EXTENSIONS))
        .filter_map(|path| {
            let rel = path.strip_prefix(item).ok()?;
            let parts: Vec<String> = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase())
                .collect();
            let at = parts.iter().position(|p| p == "sound");
            let dest = match at {
                Some(at) if at + 1 < parts.len() => parts.get(at + 1..)?.iter().collect(),
                _ => PathBuf::from("music").join(parts.last()?),
            };
            Some((path, dest))
        })
        .collect()
}
/// Open one of this module's own URLs in the player's browser or Steam. Only the constants above
/// (and the Steam item page built from an id) are ever passed here.
pub fn open_url(url: &str) {
    debug_assert!(
        [
            NEXUS_PACKS_URL,
            NEXUS_FILES_URL,
            MODDB_TEXTURES_URL,
            MODDB_MODELS_URL,
            MODDB_FACES_URL,
            WORKSHOP_URL,
            STEAM_URL,
        ]
        .contains(&url)
            || url.starts_with("steam://url/CommunityFilePage/")
    );
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(url).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
}

/// Unpack a `.7z` into `dest`, refusing any entry that would land outside it. Returns the number
/// of files written.
pub fn extract_7z(archive: &Path, dest: &Path) -> R<usize> {
    std::fs::create_dir_all(dest).map_err(|e| {
        Error::new(ErrorKind::Io).context(format!("create {}: {e}", dest.display()))
    })?;
    let mut written = 0usize;
    sevenz_rust::decompress_file_with_extract_fn(archive, dest, |entry, reader, target| {
        let name = entry.name().replace('\\', "/");
        let safe = Path::new(&name).components().all(|c| {
            matches!(
                c,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        });
        if !safe {
            return Err(sevenz_rust::Error::other(format!(
                "the entry '{name}' would leave the target folder"
            )));
        }
        if !entry.is_directory() {
            written += 1;
        }
        sevenz_rust::default_entry_extract_fn(entry, reader, target)
    })
    .map_err(|e| {
        Error::new(ErrorKind::Unsupported)
            .context(format!(
                "{}: not a .7z this setup can unpack",
                archive.display()
            ))
            .context(e.to_string())
    })?;
    Ok(written)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("openforce-hd-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_subscribed_workshop_item_is_found_in_the_library_that_holds_it() {
        let root = scratch("steam");
        let first = root.join("A");
        let second = root.join("B");
        std::fs::create_dir_all(&first).unwrap();
        let item = second
            .join("steamapps/workshop/content/39540")
            .join(WORKSHOP_ITEM);
        std::fs::create_dir_all(&item).unwrap();
        // Steam makes the folder before the download: empty does not count.
        assert_eq!(workshop_item(&[first.clone(), second.clone()], 39540), None);
        std::fs::write(item.join("track.flac"), b"x").unwrap();
        assert_eq!(workshop_item(&[first, second], 39540), Some(item));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_downloads_watch_takes_only_a_new_finished_7z() {
        let root = scratch("downloads");
        std::fs::write(root.join("old.7z"), b"o").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        let since = SystemTime::now();
        std::thread::sleep(std::time::Duration::from_millis(30));
        std::fs::write(root.join("hd.7z.crdownload"), b"p").unwrap();
        std::fs::write(root.join("note.txt"), b"t").unwrap();
        assert_eq!(newest_pack_since(&root, since), None);
        std::fs::write(root.join("hd-textures.7z"), b"n").unwrap();
        assert_eq!(
            newest_pack_since(&root, since),
            Some(root.join("hd-textures.7z"))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_file_that_is_not_a_7z_is_refused() {
        let root = scratch("bad7z");
        std::fs::write(root.join("x.7z"), b"not an archive").unwrap();
        assert!(extract_7z(&root.join("x.7z"), &root.join("out")).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_7z_unpacks_into_its_folder() {
        let root = scratch("good7z");
        let src = root.join("src");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::write(src.join("a.dds"), b"aaaa").unwrap();
        std::fs::write(src.join("sub/b.dds"), b"bbbb").unwrap();
        let archive = root.join("pack.7z");
        sevenz_rust::compress_to_path(&src, &archive).unwrap();
        let count = extract_7z(&archive, &root.join("out")).unwrap();
        assert_eq!(count, 2);
        assert_eq!(std::fs::read(root.join("out/sub/b.dds")).unwrap(), b"bbbb");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unpacked_images_are_flattened_by_name_and_other_files_stay() {
        let root = scratch("flat");
        let src = root.join("src");
        std::fs::create_dir_all(src.join("a/b")).unwrap();
        std::fs::write(src.join("a/Grass.DDS"), b"1").unwrap();
        std::fs::write(src.join("a/b/stone.png"), b"2").unwrap();
        std::fs::write(src.join("readme.txt"), b"t").unwrap();
        let stems = flatten_images(&src, &root.join("flat")).unwrap();
        assert_eq!(stems, vec!["grass".to_string(), "stone".to_string()]);
        assert!(root.join("flat/grass.dds").is_file());
        assert!(root.join("flat/stone.png").is_file());
        assert!(src.join("readme.txt").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn soundtrack_tracks_keep_the_path_below_a_sound_folder_else_go_to_music() {
        let root = scratch("tracks");
        std::fs::create_dir_all(root.join("Sound/music")).unwrap();
        std::fs::create_dir_all(root.join("extra")).unwrap();
        std::fs::write(root.join("Sound/music/Theme.flac"), b"a").unwrap();
        std::fs::write(root.join("extra/Battle.WAV"), b"b").unwrap();
        std::fs::write(root.join("cover.jpg"), b"c").unwrap();
        let tracks = soundtrack_tracks(&root);
        let mut dests: Vec<PathBuf> = tracks.into_iter().map(|(_, d)| d).collect();
        dests.sort();
        assert_eq!(
            dests,
            vec![
                PathBuf::from("music").join("battle.wav"),
                PathBuf::from("music").join("theme.flac")
            ]
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
