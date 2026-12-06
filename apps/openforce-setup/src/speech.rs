// SPDX-License-Identifier: GPL-3.0-or-later
//! Importing one speech language (owner row 2026-11-25, LANG-01 "Adding a speech language").
//!
//! A retail install carries **one** speech language at a time: the paths carry no language
//! component (`sound\speech\<tag>.mp3`, `sound\speech\{male,female}\<tag>.mp3`), and Steam's
//! language depot replaces the paks (and with them the recordings and `sound\speech\langid.lua`).
//! To keep a language the player already has before Steam replaces it, the setup reads the
//! install's speech files and writes them into the overlay folder the game mounts per language:
//!
//! ```text
//! <install>\languages\<tag>\sound\speech\<name>.opus      (converted, mono 32 kbit/s)
//! <install>\languages\<tag>\sound\speech\langid.lua       (copied as it is)
//! <install>\languages\<tag>\speech.json                   (what this folder is)
//! ```
//!
//! The folder is LANG-01's one place for a language depot's files: `sf_sound`'s
//! `set_speech_overlay` mounts it for `CueKind::Speech` and the avatar's bank, and
//! `sf_audio::cues` tries a converted `.opus` twin before every `.mp3`, so the converted files
//! are what plays (LANG-01 rule 6). Nothing here is a game rule: the engine has no per-language
//! speech folder; this file is **ours**, recorded in `docs/spec/SETUP-01-INSTALL.md`.
//!
//! # Which language the install holds
//!
//! The rule the engine itself reads: `sound\speech\langid.lua`'s `ClientLanguage` (the string at
//! `0x00BBBA84`, DIALOG-01-10), read from the loose tree or, as the retail install ships it,
//! from inside the paks ([`Detection::Install`]). The two other records on a machine do not
//! answer the same question and are only a fallback:
//!
//! * Steam's app manifest (`steamapps\appmanifest_<appid>.acf`) carries
//!   `UserConfig { language "german" }` - the **store/depot selection**, readable, and used when
//!   `langid.lua` cannot be read ([`Detection::Steam`]). On the owner's machine it says
//!   `german` while the installed paks are the English speech (`ClientLanguage = 1`), so it is
//!   a hint, not the truth (SETUP-01-16).
//! * The installers' registry key stores `Language` as a **path** -
//!   `<install>\sound\speech\` - not a language name, so it cannot name one at all.
//!
//! When neither answers, the player picks the language: [`Detection::Unknown`] says why, and the
//! command line needs `--speech-language`.
//!
//! # What is imported, and why only that
//!
//! Every `sound/speech/**.mp3` of the install goes through the audio converter's own rule
//! (`sfkit::audio_convert::convert_keys`: mono → Opus 32 kbit/s, vbr, complexity 10, a record per
//! source hash), and every other file of the speech tree (the language's `langid.lua`, the
//! battle barks' `sounds.txt`) is copied as it is. The sources are read, never changed; the
//! original install stays as Steam wrote it.
//!
//! # Another installation, or a disc folder, as the source
//!
//! A retail install holds one language at a time, so a second language usually lives somewhere
//! else: the player's other SpellForce copy, the language's depot unpacked into a folder, or a
//! disc folder. The import therefore names its **source** separately from the install it writes
//! into (`--speech-source`, the window's source field; empty: this install). A source is mounted
//! like an install (its `base.ofpak`/paks, then its loose `sound\` tree) or like a disc folder
//! that carries only `sound\speech\...`; its own `langid.lua` names the language, and a source
//! named differently than it declares is refused (see above). The source is only ever read: the
//! import refuses a destination inside it, and the import's tests compare the source tree before
//! and after.
//!
//! # Listing and removing what was imported
//!
//! [`imported`] lists the folders beside the install that hold speech (a language's name, its
//! files and its size), and [`remove`] deletes one such folder and nothing else. Both work on
//! `<install>\languages\<tag>\`, the one place LANG-01 gives a language (no engine rule is
//! involved; the game finds the folders itself, `apps/openforce/src/shell/language.rs`).
//!
//! # Space
//!
//! The import measures the source before it writes and refuses a run the destination volume
//! cannot hold ([`free_bytes`], the Opus estimate [`OPUS_PERCENT`]). The measure reads the files'
//! sizes, not their audio, so it costs a moment rather than the import's own time.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use sf_core::error::{Error, ErrorKind, R};
use sf_io::vfs::Vfs;
use sfkit::jobs::Watcher;

/// The folder beside the install's data that holds one language's speech (LANG-01).
pub const LANGUAGES_DIR: &str = "languages";
/// The overlay's record: what this language is and where it came from.
pub const RECORD: &str = "speech.json";
/// The virtual path the install's own language declaration lives at (`sf_audio::speech`).
const LANGID: &str = "sound/speech/langid.lua";
/// The speech tree under a mount.
const SPEECH: &str = "sound/speech/";
/// The share of a source MP3's bytes the converted Opus takes, in percent: the shard measured
/// 24.9 % (`12,196` clips, `876.7 MiB` of MP3 → `3.28 MB` of Opus for `13.17 MB` of source,
/// SETUP-01-16). The disk check uses a round 30 % so it refuses only what clearly does not fit.
pub const OPUS_PERCENT: u64 = 30;
/// The most files [`folder_size`] walks (a bound on a link loop or a damaged tree).
const MAX_LISTED_FILES: usize = 200_000;
/// The format [`RECORD`] carries. A folder whose `speech.json` is not this is **not** one of
/// ours: it is listed, and it is never deleted (the setup only removes what it wrote).
pub const RECORD_FORMAT: &str = "openforce.language.v1";

/// One language imported beside the install: `<install>\languages\<tag>\`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Imported {
    /// The three-letter tag (`ger`, `eng`, ...).
    pub tag: &'static str,
    /// The folder (`<install>\languages\<tag>`).
    pub dir: PathBuf,
    /// The files below it.
    pub files: usize,
    /// Their total size.
    pub bytes: u64,
    /// The setup's own import (it wrote `speech.json` in [`RECORD_FORMAT`]): only such a folder
    /// may be removed, and only its own files.
    pub own: bool,
}

/// What [`remove`] took and what it left.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Removal {
    /// The three-letter tag (`ger`, `eng`, ...).
    pub tag: &'static str,
    /// The folder it worked in (`<install>\languages\<tag>`).
    pub dir: PathBuf,
    /// The files it deleted.
    pub files: usize,
    /// Their total size.
    pub bytes: u64,
    /// The files it left: the import did not write them (a `.pak`, a player's own file), or
    /// their path reaches outside the folder (never followed). Named, never deleted.
    pub kept: Vec<String>,
}

/// What the machine says about the install's speech language.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Detection {
    /// `sound\speech\langid.lua` of the install: the rule the engine reads.
    Install { tag: &'static str, index: u8 },
    /// Steam's app manifest, when the install's own file could not be read.
    Steam {
        tag: &'static str,
        /// The word the manifest holds (`german`, `english`, ...).
        name: String,
        manifest: PathBuf,
    },
    /// Nothing could be read; the player picks.
    Unknown { why: String },
}

impl Detection {
    /// The language's tag (`ger`, `eng`, ...) when one was read.
    pub fn tag(&self) -> Option<&'static str> {
        match self {
            Detection::Install { tag, .. } | Detection::Steam { tag, .. } => Some(tag),
            Detection::Unknown { .. } => None,
        }
    }

    /// One line for the log and the window.
    pub fn describe(&self) -> String {
        match self {
            Detection::Install { tag, index } => format!(
                "the install's speech is {tag} (sound\\speech\\langid.lua: ClientLanguage = {index})"
            ),
            Detection::Steam {
                tag,
                name,
                manifest,
            } => format!(
                "the install's langid.lua cannot be read; Steam's app manifest says {name} ({tag}): {}",
                manifest.display()
            ),
            Detection::Unknown { why } => format!(
                "the speech language cannot be read ({why}): pick it for the import"
            ),
        }
    }
}

/// The tags of the seven languages the release ships, in the `langid.lua` index order.
pub const TAGS: [&str; 7] = ["ger", "eng", "fra", "spa", "ita", "rus", "pol"];

/// The tag's English name, for the window.
pub fn name_of_tag(tag: &str) -> &'static str {
    match tag {
        "ger" => "German",
        "eng" => "English",
        "fra" => "French",
        "spa" => "Spanish",
        "ita" => "Italian",
        "rus" => "Russian",
        "pol" => "Polish",
        _ => "unknown",
    }
}

/// The tag of a `langid.lua` index: 0 German, 1 English, 2 French, 3 Spanish, 4 Italian,
/// 5 Russian, 6 Polish (`docs/spec/LANG-01.md`, the release's own index).
pub fn tag_of_index(index: u8) -> Option<&'static str> {
    Some(match index {
        0 => "ger",
        1 => "eng",
        2 => "fra",
        3 => "spa",
        4 => "ita",
        5 => "rus",
        6 => "pol",
        _ => return None,
    })
}

/// The index of a tag (`ger` → 0), or `None` for a tag the release does not ship.
pub fn index_of_tag(tag: &str) -> Option<u8> {
    let tag = tag.trim().to_ascii_lowercase();
    (0..=6u8).find(|i| tag_of_index(*i) == Some(tag.as_str()))
}

/// A tag from what a user typed: a tag (`ger`), a number (`0`), or a language's English name
/// (`german`), as Steam spells it.
pub fn parse_tag(text: &str) -> Option<&'static str> {
    let text = text.trim().to_ascii_lowercase();
    if let Ok(index) = text.parse::<u8>() {
        return tag_of_index(index);
    }
    if let Some(tag) = index_of_tag(&text).and_then(tag_of_index) {
        return Some(tag);
    }
    let name = match text.as_str() {
        "german" | "deutsch" => "ger",
        "english" => "eng",
        "french" | "francais" | "français" => "fra",
        "spanish" | "espanol" | "español" => "spa",
        "italian" | "italiano" => "ita",
        "russian" | "russkiy" => "rus",
        "polish" | "polski" => "pol",
        _ => return None,
    };
    index_of_tag(name).and_then(tag_of_index)
}

/// The overlay folder of one language: `<install>\languages\<tag>`.
pub fn overlay_dir(location: &Path, tag: &str) -> PathBuf {
    location.join(LANGUAGES_DIR).join(tag)
}

/// The one-file form of a language: `<install>\languages\<tag>.ofpak` (owner 2026-12-05). Its
/// entries carry a `<tag>/` prefix (the shape a folder pack of `languages/<tag>/` has), so the game
/// mounts it by cutting that prefix off (`sf_assets::gamedata::mount_archive_folder`). The old
/// loose `languages\<tag>\` folder stays readable and removable beside it.
pub fn pack_path(location: &Path, tag: &str) -> PathBuf {
    location.join(LANGUAGES_DIR).join(format!("{tag}.ofpak"))
}

/// The `<tag>/` prefix a language pack's entries carry.
fn pack_prefix(tag: &str) -> String {
    format!("{tag}/")
}

/// Whether an opened language pack is one the setup wrote: its `<tag>/speech.json` carries
/// [`RECORD_FORMAT`]. A pack a player made by hand is not, and is never removed.
fn is_own_pack(archive: &sf_pack::Archive, tag: &str) -> bool {
    archive
        .read(&format!("{}{RECORD}", pack_prefix(tag)))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|json| {
            json.get("format")
                .and_then(serde_json::Value::as_str)
                .map(|format| format == RECORD_FORMAT)
        })
        .unwrap_or(false)
}

/// Read a language pack's `<tag>/` entries back into the staging folder `out`, so a re-run reads
/// the converter's own `manifest.json` and the `.opus` twins from the folder and converts only
/// what changed. The pack stays until the run packs again.
fn unpack_language(pack: &Path, tag: &str, out: &Path) -> R<()> {
    let archive = sf_pack::Archive::open(pack).map_err(|e| {
        Error::new(ErrorKind::Parse)
            .context(format!("read the language pack {}", pack.display()))
            .context(e.to_string())
    })?;
    let prefix = pack_prefix(tag);
    for entry in archive.entries() {
        let Some(relative) = entry.name.strip_prefix(&prefix) else {
            continue;
        };
        if relative.is_empty() || !safe(relative) {
            continue;
        }
        let bytes = archive.read(&entry.name).map_err(|e| {
            Error::new(ErrorKind::Parse)
                .context(format!("read {} from {}", entry.name, pack.display()))
                .context(e.to_string())
        })?;
        let target = out.join(relative.replace('/', std::path::MAIN_SEPARATOR_STR));
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                Error::new(ErrorKind::Io).context(format!("create {}: {e}", parent.display()))
            })?;
        }
        std::fs::write(&target, &bytes).map_err(|e| {
            Error::new(ErrorKind::Io).context(format!("write {}: {e}", target.display()))
        })?;
    }
    Ok(())
}

/// Pack the staging folder into `<install>\languages\<tag>.ofpak` (owner 2026-12-05): every file
/// under `out` becomes an entry `<tag>/<relative>`, a `.tmp` written and verified before it
/// replaces the pack, and the loose folder removed only then - the same rule the folder packs use
/// (SETUP-01-9). A failure leaves the folder exactly as it was.
fn pack_language(out: &Path, pack: &Path, tag: &str) -> R<()> {
    let prefix = pack_prefix(tag);
    let mut inputs: Vec<sf_pack::StreamInput> = Vec::new();
    let mut stack = vec![(out.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        if depth > sf_io::vfs::MAX_SCAN_DEPTH {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            // A symlink or junction is never packed (nothing outside the folder is read).
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                stack.push((path, depth + 1));
            } else if meta.is_file() {
                let Ok(relative) = path.strip_prefix(out) else {
                    continue;
                };
                let name = format!("{prefix}{}", relative.to_string_lossy().replace('\\', "/"));
                inputs.push(sf_pack::StreamInput::new(name, path));
            }
        }
    }
    if inputs.is_empty() {
        return Ok(());
    }
    inputs.sort_by(|a, b| a.name.cmp(&b.name));
    let tmp = pack.with_extension("ofpak.tmp");
    let fail = |what: &str, e: sf_pack::PackError| {
        let _ = std::fs::remove_file(&tmp);
        Error::new(ErrorKind::Io).context(format!("{what} {}: {e}", tmp.display()))
    };
    let mut progress = |_bytes: u64| true;
    sf_pack::pack_files(&tmp, inputs.clone(), &mut progress).map_err(|e| fail("write", e))?;
    sf_pack::verify_files(&tmp, &inputs, &mut progress).map_err(|e| fail("verify", e))?;
    // An unchanged pack is not replaced (a re-run writes nothing at all, and the pack keeps its
    // write time): the bytes of a deterministic pack are compared, which is cheap for a language.
    let same = std::fs::read(pack)
        .ok()
        .zip(std::fs::read(&tmp).ok())
        .is_some_and(|(old, new)| old == new);
    if same {
        let _ = std::fs::remove_file(&tmp);
    } else {
        std::fs::rename(&tmp, pack).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            Error::new(ErrorKind::Io).context(format!("replace {}: {e}", pack.display()))
        })?;
    }
    let _ = std::fs::remove_dir_all(out);
    Ok(())
}

/// Remove one of the setup's language packs (`<install>\languages\<tag>.ofpak`). The whole file
/// goes when every entry is the pack's own (`<tag>/`) and its record is [`RECORD_FORMAT`]; a pack
/// that holds anything else, or is not ours, is named and left.
fn remove_pack(pack: &Path, tag: &'static str) -> R<Removal> {
    let archive = sf_pack::Archive::open(pack).map_err(|e| {
        Error::new(ErrorKind::Parse)
            .context(format!("read the language pack {}", pack.display()))
            .context(e.to_string())
    })?;
    let prefix = pack_prefix(tag);
    let mut foreign: Vec<String> = Vec::new();
    let mut files = 0usize;
    let mut bytes = 0u64;
    for entry in archive.entries() {
        if entry.name.starts_with(&prefix) {
            files = files.saturating_add(1);
            bytes = bytes.saturating_add(entry.original_size);
        } else {
            foreign.push(entry.name.clone());
        }
    }
    if !is_own_pack(&archive, tag) {
        return Err(Error::new(ErrorKind::Schema).context(format!(
            "{} is not an import of the setup (no {} with {:?} inside): nothing was removed - the \
             pack is the player's own and stays as it is",
            pack.display(),
            RECORD,
            RECORD_FORMAT
        )));
    }
    if !foreign.is_empty() {
        foreign.sort();
        return Ok(Removal {
            tag,
            dir: pack.to_path_buf(),
            files: 0,
            bytes: 0,
            kept: foreign,
        });
    }
    std::fs::remove_file(pack).map_err(|e| {
        Error::new(ErrorKind::Io).context(format!("remove {}: {e}", pack.display()))
    })?;
    Ok(Removal {
        tag,
        dir: pack.to_path_buf(),
        files,
        bytes,
        kept: Vec::new(),
    })
}

/// The speech files of an installation as a mount: its `base.ofpak` and paks (the engine's mount
/// order), then its loose `sound/` tree over them (a music pack's lossless tracks sit there).
///
/// A **disc folder** or an unpacked depot has no archives at all and only the loose tree, so a
/// missing archive set is not an error here: the loose files still answer. The function fails
/// only when a present archive cannot be read or the loose tree cannot be indexed.
fn source_mount(source: &Path) -> R<Vfs> {
    let mut vfs = Vfs::new();
    if source.join("pak").is_dir() || source.join("base.ofpak").is_file() {
        sf_assets::gamedata::mount_install_base(&mut vfs, source, "")?;
    }
    let sound = source.join("sound");
    if sound.is_dir() {
        vfs.add_directory("sound", &sound)?;
    }
    Ok(vfs)
}

/// Whether a language folder holds speech: loose files under `sound\speech` or any `.pak`
/// (the same test the game makes when it decides whether the language is offerable,
/// `apps/openforce/src/shell/language.rs`).
fn has_speech(dir: &Path) -> bool {
    if dir.join("sound").join("speech").is_dir() {
        return true;
    }
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries.filter_map(Result::ok).any(|entry| {
            entry
                .path()
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("pak"))
        })
    })
}

/// Every file below `dir` and their total size, in a bounded walk.
pub fn folder_size(dir: &Path) -> (usize, u64) {
    let mut files = 0usize;
    let mut bytes = 0u64;
    let mut stack = vec![(dir.to_path_buf(), 0usize)];
    while let Some((next, depth)) = stack.pop() {
        if depth > sf_io::vfs::MAX_SCAN_DEPTH {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&next) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            if files >= MAX_LISTED_FILES {
                return (files, bytes);
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                stack.push((entry.path(), depth + 1));
            } else if meta.is_file() {
                files = files.saturating_add(1);
                bytes = bytes.saturating_add(meta.len());
            }
        }
    }
    (files, bytes)
}

/// The languages imported beside the install, in the release's index order: every
/// `<install>\languages\<tag>\` that holds speech, with its files and its size. `own` is false
/// for a folder the setup did not write: it is listed (so the player sees it) and never removed.
pub fn imported(location: &Path) -> Vec<Imported> {
    let mut out: Vec<Imported> = Vec::new();
    let Ok(entries) = std::fs::read_dir(location.join(LANGUAGES_DIR)) else {
        return out;
    };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        let Some(tag) = path
            .file_stem()
            .and_then(|name| name.to_str())
            .and_then(parse_tag)
        else {
            continue;
        };
        if out.iter().any(|found| found.tag == tag) {
            continue;
        }
        // The one-file form (`<tag>.ofpak`, owner 2026-12-05): listed with its entries and size
        // when it holds speech; `own` when its record is inside it.
        if path.is_file()
            && path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case(sf_pack::PACK_EXTENSION))
        {
            let Ok(archive) = sf_pack::Archive::open(&path) else {
                continue;
            };
            let prefix = pack_prefix(tag);
            let mut files = 0usize;
            let mut bytes = 0u64;
            let mut speech = false;
            for item in archive.entries() {
                if let Some(relative) = item.name.strip_prefix(&prefix) {
                    files = files.saturating_add(1);
                    bytes = bytes.saturating_add(item.original_size);
                    if relative.to_ascii_lowercase().starts_with("sound/speech") {
                        speech = true;
                    }
                }
            }
            if speech {
                let own = is_own_pack(&archive, tag);
                out.push(Imported {
                    tag,
                    dir: path.clone(),
                    files,
                    bytes,
                    own,
                });
            }
            continue;
        }
        // The loose folder (the layout before the pack, or a player's own).
        if !path.is_dir() || !has_speech(&path) {
            continue;
        }
        let (files, bytes) = folder_size(&path);
        out.push(Imported {
            tag,
            dir: path.clone(),
            files,
            bytes,
            own: is_own_import(&path),
        });
    }
    out.sort_by_key(|found| index_of_tag(found.tag).unwrap_or(u8::MAX));
    out
}

/// Whether `dir` is one of the setup's own imports: its `speech.json` carries [`RECORD_FORMAT`].
/// A language folder a player prepared by hand (the depot's paks, a loose tree) is not, and the
/// setup never deletes such a folder.
pub fn is_own_import(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join(RECORD))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|json| {
            json.get("format")
                .and_then(serde_json::Value::as_str)
                .map(|format| format == RECORD_FORMAT)
        })
        .unwrap_or(false)
}

/// The files one of the setup's imports wrote, relative to its folder: the ones `speech.json`
/// lists, the outputs the converter's `manifest.json` records, and the two records themselves.
/// Nothing else is ever deleted.
fn owned_files(dir: &Path) -> BTreeSet<String> {
    let mut owned: BTreeSet<String> = BTreeSet::new();
    owned.insert(RECORD.to_string());
    owned.insert("manifest.json".to_string());
    if let Some(json) = std::fs::read_to_string(dir.join(RECORD))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
    {
        if let Some(list) = json.get("outputs").and_then(serde_json::Value::as_array) {
            for name in list.iter().filter_map(serde_json::Value::as_str) {
                owned.insert(name.to_string());
            }
        }
    }
    if let Some(json) = std::fs::read_to_string(dir.join("manifest.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
    {
        if let Some(entries) = json.get("entries").and_then(serde_json::Value::as_object) {
            for key in entries.keys() {
                owned.insert(format!(
                    "{}.opus",
                    key.trim_end_matches(".mp3").trim_end_matches(".MP3")
                ));
            }
        }
    }
    owned
}

/// Every real directory below `dir` (a symlink or junction is never entered), deepest first.
fn directories_below(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![(dir.to_path_buf(), 0usize)];
    while let Some((next, depth)) = stack.pop() {
        if depth > sf_io::vfs::MAX_SCAN_DEPTH || out.len() >= MAX_LISTED_FILES {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&next) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() || !meta.is_dir() {
                continue;
            }
            out.push(path.clone());
            stack.push((path, depth + 1));
        }
    }
    out.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
    out
}

/// Every file still below `root`, relative to it and forward-slashed. A symlink or junction is
/// named and never entered, so nothing outside the folder is read or listed as reachable.
fn files_below(root: &Path, dir: &Path, out: &mut Vec<String>, depth: usize) {
    if depth > sf_io::vfs::MAX_SCAN_DEPTH || out.len() >= MAX_LISTED_FILES {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        let relative = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        if meta.file_type().is_symlink() {
            out.push(relative);
        } else if meta.is_dir() {
            files_below(root, &path, out, depth + 1);
        } else if meta.is_file() {
            out.push(relative);
        }
    }
}

/// Remove one of the setup's imports: only the files its own records name, then the folders
/// they leave empty. A foreign file stays (and is named in [`Removal::kept`]); a folder that is
/// not the setup's own import is refused. A tag the release does not ship, or a folder that is
/// not there, is a clean refusal (never a guessed path).
pub fn remove(location: &Path, tag: &str) -> R<Removal> {
    let Some(tag) = parse_tag(tag) else {
        return Err(Error::new(ErrorKind::Schema).context(format!(
            "{tag}: not a speech language; the release ships {}",
            TAGS.join(", ")
        )));
    };
    let dir = overlay_dir(location, tag);
    // The one-file form (`<tag>.ofpak`, owner 2026-12-05) is removed as a whole when there is no
    // loose folder (a pack the setup wrote).
    if !dir.is_dir() {
        let pack = pack_path(location, tag);
        if pack.is_file() {
            return remove_pack(&pack, tag);
        }
    }
    if !dir.is_dir() {
        return Err(Error::new(ErrorKind::Io).context(format!(
            "no {} speech is imported ({} does not exist)",
            name_of_tag(tag),
            dir.display()
        )));
    }
    if !is_own_import(&dir) {
        return Err(Error::new(ErrorKind::Schema).context(format!(
            "{} is not an import of the setup (no {} with {:?} inside): nothing was removed - \
             the folder is the player's own and stays as it is",
            dir.display(),
            RECORD,
            RECORD_FORMAT
        )));
    }
    // The folder's own identity, for the check that a file really lives below it (a symlink or
    // junction inside is never followed out).
    let root = std::fs::canonicalize(&dir).map_err(|e| {
        Error::new(ErrorKind::Io).context(format!("resolve {}: {e}", dir.display()))
    })?;
    let mut files = 0usize;
    let mut bytes = 0u64;
    let mut kept: Vec<String> = Vec::new();
    for relative in owned_files(&dir) {
        // A record may only name a plain path inside the folder: no root, no drive, no `.`/`..`.
        let plain = matches!(
            std::path::Path::new(&relative).components().next(),
            Some(std::path::Component::Normal(_))
        );
        if !safe(&relative) || !plain {
            kept.push(relative);
            continue;
        }
        let full = dir.join(relative.replace('/', std::path::MAIN_SEPARATOR_STR));
        let Ok(meta) = std::fs::symlink_metadata(&full) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            kept.push(relative);
            continue;
        }
        let inside = std::fs::canonicalize(&full).is_ok_and(|real| real.starts_with(&root));
        if !inside {
            kept.push(relative);
            continue;
        }
        match std::fs::remove_file(&full) {
            Ok(()) => {
                files = files.saturating_add(1);
                bytes = bytes.saturating_add(meta.len());
            }
            Err(_) => kept.push(relative),
        }
    }
    // The folders the deleted files left empty; a folder that still holds something stays.
    for folder in directories_below(&dir) {
        let _ = std::fs::remove_dir(&folder);
    }
    let dir_gone = std::fs::remove_dir(&dir).is_ok();
    if !dir_gone {
        // Everything still there is not the import's: named, never touched.
        let mut left: Vec<String> = Vec::new();
        files_below(&dir, &dir, &mut left, 0);
        kept.extend(left);
    }
    kept.sort();
    kept.dedup();
    Ok(Removal {
        tag,
        dir,
        files,
        bytes,
        kept,
    })
}

/// The free bytes on the volume `path` lives on, when the platform can tell: the nearest folder
/// that exists is asked (an install location may not be made yet).
#[cfg(windows)]
pub fn free_bytes(path: &Path) -> Option<u64> {
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let mut probe = path.to_path_buf();
    while !probe.is_dir() {
        if !probe.pop() {
            return None;
        }
    }
    let wide: Vec<u16> = std::os::windows::ffi::OsStrExt::encode_wide(probe.as_os_str())
        .chain(std::iter::once(0))
        .collect();
    let mut available = 0u64;
    // SAFETY: `wide` is a NUL-terminated path buffer that outlives the call; the three out
    // pointers are valid, and the two this function does not use are allowed to be null.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(available)
}

/// No portable reader: the disk check then reports no free space and writes as asked.
#[cfg(not(windows))]
pub fn free_bytes(_path: &Path) -> Option<u64> {
    None
}

/// The bytes a mounted file stores: the archive entry's size, or the loose file's own length
/// (a directory mount does not record sizes). `0` when neither can tell.
fn mounted_len(vfs: &Vfs, key: &str) -> u64 {
    if let Some(len) = vfs.resolve_probe(key).and_then(|entry| entry.stored_len) {
        return len;
    }
    let Some(mount) = vfs.serving_mount(key) else {
        return 0;
    };
    let within = key
        .strip_prefix(mount.prefix.trim_end_matches('/'))
        .unwrap_or(key)
        .trim_start_matches('/');
    let path = mount
        .path()
        .join(within.replace('/', std::path::MAIN_SEPARATOR_STR));
    std::fs::metadata(&path).map_or(0, |meta| meta.len())
}

/// The Steam app manifest that holds the app's `UserConfig.language`, when the machine has one.
pub fn steam_manifest(original: &Path) -> Option<(String, PathBuf)> {
    let app = sf_install::steam_app_id(original)?;
    let libraries = sf_install::steam_libraries(&sf_install::steam_roots());
    for library in libraries {
        let manifest = library
            .join("steamapps")
            .join(format!("appmanifest_{app}.acf"));
        let Ok(text) = std::fs::read_to_string(&manifest) else {
            continue;
        };
        if let Some(name) = sf_install::vdf_values(&text, "language").first() {
            return Some((name.clone(), manifest));
        }
    }
    None
}

/// What the source's speech language is, from the two records that can name it. The **source** is
/// an installation (its paks and loose tree) or a disc folder (its loose `sound\speech`).
pub fn detect(source: &Path) -> Detection {
    let langid_error = match source_mount(source) {
        Ok(vfs) => match sf_audio::LangId::from_mount(&vfs) {
            Ok(id) => {
                let tag = id.client_language.tag();
                let index = index_of_tag(tag).unwrap_or(1);
                return Detection::Install { tag, index };
            }
            Err(e) => e.to_string(),
        },
        Err(e) => e.to_string(),
    };
    if let Some((name, manifest)) = steam_manifest(source) {
        if let Some(tag) = parse_tag(&name) {
            return Detection::Steam {
                tag,
                name,
                manifest,
            };
        }
    }
    Detection::Unknown {
        why: format!("{LANGID}: {langid_error}"),
    }
}

/// What one import did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub language: &'static str,
    /// The speech files the source holds (`sound/speech/**.mp3`).
    pub total: usize,
    pub written: usize,
    pub would_write: usize,
    pub current: usize,
    /// The sources the audio rule keeps as they are (a stereo track, a WAV), never converted.
    pub kept: usize,
    /// The non-MP3 speech files (the language's `langid.lua`, `sounds.txt`): copied, never
    /// converted.
    pub copied: usize,
    pub would_copy: usize,
    pub failed: usize,
    pub cancelled: bool,
    /// The bytes the run writes (a dry run's plan), and the destination volume's free bytes when
    /// the platform can tell.
    pub needed: u64,
    pub free: Option<u64>,
    /// The outputs, relative to the install (`languages/<tag>/...`).
    pub outputs: Vec<String>,
}

impl ImportReport {
    /// One line for the log and the stage bar.
    pub fn line(&self, dry: bool) -> String {
        let space = match self.free {
            Some(free) if dry => format!(
                "; needs {} of {} free",
                crate::launcher::size_words(self.needed),
                crate::launcher::size_words(free)
            ),
            _ => String::new(),
        };
        if dry {
            return format!(
                "(dry) {} of {} speech clip(s) would be converted into {} ({} current, {} kept), \
                 {} file(s) copied, {} failed{space}",
                self.would_write,
                self.total,
                self.language,
                self.current,
                self.kept,
                self.would_copy,
                self.failed
            );
        }
        format!(
            "{} speech clip(s) converted into {} ({} current, {} kept), {} file(s) copied, \
             {} failed{space}",
            self.written, self.language, self.current, self.kept, self.copied, self.failed
        )
    }
}

/// A relative path that may reach the disk: no empty part, no `.` or `..`.
fn safe(relative: &str) -> bool {
    !relative.is_empty()
        && relative
            .split(['/', '\\'])
            .filter(|part| !part.is_empty())
            .all(|part| part != "." && part != "..")
}

/// Whether a run that needs `needed` bytes fits in `free` (no answer from the platform: yes).
fn fits(needed: u64, free: Option<u64>) -> bool {
    free.is_none_or(|free| needed <= free)
}

/// Import one speech language from `source` into `<location>\languages\<tag>`.
///
/// `asked` is the language the player named (`None`: the source's own `langid.lua` decides); a
/// source that declares another language is refused by name. `trusted` names the outputs the
/// setup's own record already lists, relative to the install
/// (`languages/<tag>/sound/speech/x.opus`). A dry run plans every file exactly as a real run
/// does and writes nothing, so its counters are the real run's.
pub fn import(
    source: &Path,
    location: &Path,
    asked: Option<&'static str>,
    trusted: &[String],
    limit: Option<usize>,
    dry: bool,
    watcher: &Watcher,
) -> R<ImportReport> {
    let vfs = source_mount(source)?;
    // The bytes the source holds must be the language the import files them under: a mismatch
    // would file one language's recordings under another's name. The source's own declaration
    // decides; only a source that cannot name a language takes the player's pick unopposed.
    let langid = sf_audio::LangId::from_mount(&vfs);
    let detected = langid.as_ref().ok().map(|id| id.client_language.tag());
    let tag = match (asked, detected) {
        (Some(asked), Some(present)) if asked != present => {
            return Err(Error::new(ErrorKind::Schema).context(format!(
                "the source's speech is {present} (sound\\speech\\langid.lua), not {asked}: pick \
                 {present}, or choose the folder or installation that holds {asked}'s speech"
            )));
        }
        (Some(asked), _) => asked,
        (None, Some(present)) => present,
        (None, None) => {
            let why = langid
                .as_ref()
                .err()
                .map_or_else(|| "no langid.lua".to_string(), ToString::to_string);
            return Err(Error::new(ErrorKind::Schema).context(format!(
                "{}: the speech language cannot be read ({why}): pass --speech-language (ger, eng, \
                 fra, spa, ita, rus, pol) or pick one",
                source.display()
            )));
        }
    };
    let mut keys: Vec<String> = Vec::new();
    let mut other: Vec<String> = Vec::new();
    for key in vfs.keys() {
        let Some(relative) = key.strip_prefix(SPEECH) else {
            continue;
        };
        if relative.is_empty() || !safe(relative) {
            continue;
        }
        if key.to_ascii_lowercase().ends_with(".mp3") {
            keys.push(key.to_string());
        } else {
            other.push(key.to_string());
        }
    }
    keys.sort();
    other.sort();
    // A trial run (`--speech-limit`) imports the first N clips: the same code, a bounded set.
    if let Some(limit) = limit {
        keys.truncate(limit);
    }
    let out = overlay_dir(location, tag);
    // The source is only ever read: a folder chosen as the source must not also be the folder
    // this import writes (an already imported language picked as its own source).
    if out == source || source.starts_with(&out) {
        return Err(Error::new(ErrorKind::Schema).context(format!(
            "the import would write into its source ({} is the source): choose the installation \
             or folder the recordings come from, not their imported copy",
            out.display()
        )));
    }
    let pack = pack_path(location, tag);
    // A re-run finds the language packed: read its entries back into the staging folder so the
    // converter's own `manifest.json` and the `.opus` twins make it incremental, then pack again
    // at the end (owner 2026-12-05). A dry run reads them the same way and puts the folder back
    // as it found it, so its plan is the real run's plan and the install is untouched.
    let folder_existed = out.is_dir();
    if pack.is_file() {
        unpack_language(&pack, tag, &out)?;
    }
    if keys.is_empty() {
        return Err(Error::new(ErrorKind::Schema).context(format!(
            "{} holds no speech: no `sound/speech/**.mp3` in its paks or loose tree",
            source.display()
        )));
    }
    // Enough room first: the Opus takes about a quarter of the MP3, plus the copied files. The
    // measure is the files' own sizes, so a disk that clearly cannot hold the import refuses now
    // rather than halfway through the conversion.
    let opus_path = |key: &str| {
        out.join(
            format!(
                "{}.opus",
                key.trim_end_matches(".mp3").trim_end_matches(".MP3")
            )
            .replace('/', std::path::MAIN_SEPARATOR_STR),
        )
    };
    let mut source_bytes = 0u64;
    for key in &keys {
        let target = opus_path(key);
        if std::fs::metadata(&target).is_ok_and(|meta| meta.len() > 0) {
            continue;
        }
        source_bytes = source_bytes.saturating_add(mounted_len(&vfs, key));
    }
    let mut copy_bytes = 0u64;
    for key in &other {
        let target = out.join(key.replace('/', std::path::MAIN_SEPARATOR_STR));
        let len = mounted_len(&vfs, key);
        if std::fs::metadata(&target).is_ok_and(|meta| meta.len() == len) {
            continue;
        }
        copy_bytes = copy_bytes.saturating_add(len);
    }
    let needed = source_bytes
        .saturating_mul(OPUS_PERCENT)
        .saturating_div(100)
        .saturating_add(copy_bytes)
        .saturating_add(1 << 20);
    let free = free_bytes(location);
    if !dry && !fits(needed, free) {
        return Err(Error::new(ErrorKind::Io).context(format!(
            "the speech import needs {} but {} has {} free: free some space and run it again \
             (the import resumes where it stopped)",
            crate::launcher::size_words(needed),
            location.display(),
            crate::launcher::size_words(free.unwrap_or(0))
        )));
    }
    let prefix = format!("{LANGUAGES_DIR}/{tag}/");
    // The folder's own record marks it as the setup's from the first write, so a stopped or
    // failed run stays removable and a folder the player made is never mistaken for ours. The
    // full list of what the import wrote is filled in at the end.
    let record_path = out.join(RECORD);
    if !dry && !is_own_import(&out) {
        if let Err(e) = std::fs::create_dir_all(&out) {
            return Err(Error::new(ErrorKind::Io).context(format!("create {}: {e}", out.display())));
        }
        let initial = serde_json::json!({
            "format": RECORD_FORMAT,
            "language": tag,
            "index": index_of_tag(tag),
            "converter": sfkit::audio_convert::CONVERTER,
            "outputs": [],
        });
        std::fs::write(
            &record_path,
            serde_json::to_string_pretty(&initial).unwrap_or_default(),
        )
        .map_err(|e| {
            Error::new(ErrorKind::Io).context(format!("write {}: {e}", record_path.display()))
        })?;
    }
    let trusted: BTreeSet<String> = trusted
        .iter()
        .filter_map(|name| name.strip_prefix(prefix.as_str()))
        .map(str::to_string)
        .collect();
    let read = |key: &str| vfs.read_virtual(key);
    let report =
        sfkit::audio_convert::convert_keys(&read, &keys, &out, &trusted, dry, 10, watcher)?;
    let cancelled = report.cancelled;
    // Everything else of the speech tree (the language's own `langid.lua`, the barks' index)
    // is copied as it is: it describes the language and is no audio for the converter. A stopped
    // run leaves them to the next one.
    let mut copied = 0usize;
    let mut would_copy = 0usize;
    let mut outputs: Vec<String> = Vec::new();
    if !cancelled {
        for (at, key) in other.iter().enumerate() {
            if watcher.cancelled() {
                break;
            }
            let bytes = vfs.read_virtual(key)?;
            let target = out.join(key.replace('/', std::path::MAIN_SEPARATOR_STR));
            outputs.push(format!("{prefix}{key}"));
            let current = std::fs::metadata(&target).is_ok_and(|m| m.len() == bytes.len() as u64);
            if current {
                continue;
            }
            if dry {
                would_copy += 1;
            } else {
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| {
                        Error::new(ErrorKind::Io)
                            .context(format!("create {}: {e}", parent.display()))
                    })?;
                }
                std::fs::write(&target, &bytes).map_err(|e| {
                    Error::new(ErrorKind::Io).context(format!("write {}: {e}", target.display()))
                })?;
                copied += 1;
            }
            watcher.report(sfkit::jobs::Progress {
                written: copied,
                skipped: at.saturating_sub(copied),
                ..sfkit::jobs::Progress::counted(sfkit::jobs::Stage::Sound, at, other.len())
            });
        }
    }
    // The folder's own record: what this language is and every file the import wrote, so a
    // removal deletes exactly that and names whatever else is there. Written only when its text
    // changes, so a re-run writes nothing.
    let mut owned: Vec<String> = Vec::new();
    for key in &keys {
        let relative = format!(
            "{}.opus",
            key.trim_end_matches(".mp3").trim_end_matches(".MP3")
        );
        let path = out.join(relative.replace('/', std::path::MAIN_SEPARATOR_STR));
        if path.is_file() {
            owned.push(relative.clone());
            if !dry {
                outputs.push(format!("{prefix}{relative}"));
            }
        }
    }
    for key in &other {
        let path = out.join(key.replace('/', std::path::MAIN_SEPARATOR_STR));
        if path.is_file() {
            owned.push(key.clone());
        }
    }
    for extra in ["manifest.json", RECORD] {
        if out.join(extra).is_file() {
            owned.push(extra.to_string());
        }
    }
    owned.sort();
    owned.dedup();
    let record = serde_json::json!({
        "format": RECORD_FORMAT,
        "language": tag,
        "index": index_of_tag(tag),
        "converter": sfkit::audio_convert::CONVERTER,
        "outputs": owned,
    });
    let text = serde_json::to_string_pretty(&record).unwrap_or_default();
    let record_current = std::fs::read_to_string(&record_path).is_ok_and(|old| old == text);
    if !record_current {
        if dry {
            would_copy += 1;
        } else {
            if let Err(e) = std::fs::create_dir_all(&out) {
                return Err(
                    Error::new(ErrorKind::Io).context(format!("create {}: {e}", out.display()))
                );
            }
            std::fs::write(&record_path, &text).map_err(|e| {
                Error::new(ErrorKind::Io).context(format!("write {}: {e}", record_path.display()))
            })?;
        }
    }
    if !dry {
        outputs.push(format!("{prefix}{RECORD}"));
    }
    outputs.sort();
    outputs.dedup();
    // The language becomes one `.ofpak` (owner 2026-12-05): packed, verified and renamed only
    // when the run was not a dry run and did not stop. A dry run removes the staging folder it
    // read the pack into; a stop keeps the loose folder so the next run resumes from it.
    if dry {
        if !folder_existed {
            let _ = std::fs::remove_dir_all(&out);
        }
    } else if !cancelled {
        pack_language(&out, &pack, tag)?;
    }
    Ok(ImportReport {
        language: tag,
        total: keys.len(),
        written: report.written,
        would_write: report.would_write,
        current: report.current,
        kept: report.kept,
        copied,
        would_copy,
        failed: report.failed,
        cancelled,
        needed,
        free,
        outputs,
    })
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

    fn shard() -> Option<PathBuf> {
        std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .filter(|root| root.join("pak").is_dir())
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("setup-speech-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The fixture install from the shard: three **real** speech clips of its paks plus the
    /// language's `langid.lua` and its barks' index, in a `base.ofpak` and no `pak/` folder - the
    /// packed layout the setup writes. Returns the number of clips.
    fn fixture(root: &Path, shard: &Path) -> usize {
        let vfs = source_mount(shard).unwrap();
        let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
        let mut keys: Vec<String> = vfs
            .keys()
            .into_iter()
            .filter(|key| key.starts_with(SPEECH) && key.to_ascii_lowercase().ends_with(".mp3"))
            .map(str::to_string)
            .collect();
        keys.sort();
        keys.truncate(3);
        for key in &keys {
            entries.push((key.clone(), vfs.read_virtual(key).unwrap()));
        }
        entries.push((LANGID.to_string(), vfs.read_virtual(LANGID).unwrap()));
        entries.push((
            "sound/speech/battle/sounds.txt".to_string(),
            b"battle01.wav\n".to_vec(),
        ));
        let mut writer = sf_pack::PackWriter::new();
        for (name, bytes) in entries {
            writer.add(sf_pack::EntryInput::new(name, bytes));
        }
        std::fs::write(root.join("base.ofpak"), writer.finish().unwrap()).unwrap();
        keys.len()
    }

    /// Every file below `root` with its size and write time: the only-changed proof.
    fn snapshot(root: &Path) -> Vec<(String, u64, std::time::SystemTime)> {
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
                } else if let Ok(meta) = entry.metadata() {
                    out.push((
                        path.strip_prefix(root)
                            .unwrap_or(&path)
                            .to_string_lossy()
                            .replace('\\', "/"),
                        meta.len(),
                        meta.modified().unwrap(),
                    ));
                }
            }
        }
        out.sort();
        out
    }

    /// Every entry name of an `.ofpak`, sorted.
    fn pack_entries(pack: &Path) -> Vec<String> {
        let archive = sf_pack::Archive::open(pack).unwrap();
        let mut names: Vec<String> = archive.entries().iter().map(|e| e.name.clone()).collect();
        names.sort();
        names
    }

    #[test]
    fn a_tag_is_read_as_a_tag_a_number_or_steams_name() {
        assert_eq!(parse_tag("ger"), Some("ger"));
        assert_eq!(parse_tag("2"), Some("fra"));
        assert_eq!(parse_tag("Russian"), Some("rus"));
        assert_eq!(parse_tag("polish"), Some("pol"));
        assert_eq!(parse_tag("klingon"), None);
        assert_eq!(tag_of_index(6), Some("pol"));
        assert_eq!(index_of_tag("eng"), Some(1));
        // The seven languages in the release's own index order.
        for (index, tag) in TAGS.into_iter().enumerate() {
            assert_eq!(tag_of_index(index as u8), Some(tag));
            assert_eq!(index_of_tag(tag), Some(index as u8));
        }
    }

    #[test]
    fn an_import_is_written_once_and_a_second_run_writes_nothing() {
        let Some(shard) = shard() else {
            eprintln!("skipping: SPELLFORCE_INSTALL is not set");
            return;
        };
        let original = scratch("original");
        let clips = fixture(&original, &shard);
        assert_eq!(clips, 3, "the shard carries speech clips");
        let location = scratch("install");
        let watcher = Watcher::silent();
        let none: Vec<String> = Vec::new();

        // The detection is the install's own `langid.lua`, read from the packed layout.
        assert_eq!(detect(&original).tag(), Some("eng"));
        assert!(detect(&original).describe().contains("langid.lua"));

        // Run 1 (real): every clip converted, the language's own files copied.
        let first = import(
            &original,
            &location,
            Some("eng"),
            &none,
            None,
            false,
            &watcher,
        )
        .unwrap();
        assert_eq!(first.total, clips);
        assert_eq!(first.written, clips);
        assert_eq!(first.current, 0);
        assert_eq!(first.copied, 2, "langid.lua and the barks' index");
        assert_eq!(first.failed, 0);
        // The language is one pack (owner 2026-12-05): the loose folder is gone, and the pack
        // holds every output under its `<tag>/` prefix.
        let pack = pack_path(&location, "eng");
        assert!(pack.is_file(), "the language pack is written");
        assert!(
            !location.join("languages/eng").exists(),
            "the loose folder is packed away"
        );
        let entries = pack_entries(&pack);
        assert!(entries.contains(&"eng/sound/speech/langid.lua".to_string()));
        assert!(entries.contains(&"eng/speech.json".to_string()));
        for output in &first.outputs {
            let relative = output.strip_prefix("languages/eng/").unwrap_or(output);
            assert!(
                entries.contains(&format!("eng/{relative}")),
                "{output} is in the pack"
            );
        }
        let before = snapshot(&location);

        // Run 2 (dry): the plan of a re-run is empty, and it writes nothing at all.
        let dry = import(
            &original,
            &location,
            Some("eng"),
            &none,
            None,
            true,
            &watcher,
        )
        .unwrap();
        assert_eq!(
            (dry.would_write, dry.current, dry.would_copy),
            (0, clips, 0)
        );
        assert_eq!(snapshot(&location), before, "a dry run writes nothing");

        // Run 2 (real): the same counts, and still no file is written.
        let again = import(
            &original,
            &location,
            Some("eng"),
            &none,
            None,
            false,
            &watcher,
        )
        .unwrap();
        assert_eq!((again.written, again.current, again.copied), (0, clips, 0));
        assert_eq!(snapshot(&location), before, "a second run writes nothing");

        // Naming a language the install does not hold is refused by name, never filed wrongly.
        let err = import(
            &original,
            &location,
            Some("ger"),
            &none,
            None,
            false,
            &watcher,
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("not ger"),
            "the refusal names both languages: {err}"
        );
        let _ = std::fs::remove_dir_all(&original);
        let _ = std::fs::remove_dir_all(&location);
    }

    #[test]
    fn a_trial_run_imports_only_the_clips_it_addresses() {
        let Some(shard) = shard() else {
            eprintln!("skipping: SPELLFORCE_INSTALL is not set");
            return;
        };
        let original = scratch("trial-original");
        fixture(&original, &shard);
        let location = scratch("trial-install");
        let watcher = Watcher::silent();
        let trial = import(
            &original,
            &location,
            Some("eng"),
            &[],
            Some(2),
            false,
            &watcher,
        )
        .unwrap();
        assert_eq!((trial.total, trial.written), (2, 2));
        assert_eq!(
            trial
                .outputs
                .iter()
                .filter(|o| o.ends_with(".opus"))
                .count(),
            2
        );
        let _ = std::fs::remove_dir_all(&original);
        let _ = std::fs::remove_dir_all(&location);
    }

    #[test]
    fn the_setup_record_stands_in_for_a_missing_converter_record() {
        let Some(shard) = shard() else {
            eprintln!("skipping: SPELLFORCE_INSTALL is not set");
            return;
        };
        let original = scratch("record-original");
        let clips = fixture(&original, &shard);
        let location = scratch("record-install");
        let watcher = Watcher::silent();
        let first = import(
            &original,
            &location,
            Some("eng"),
            &[],
            None,
            false,
            &watcher,
        )
        .unwrap();
        assert_eq!(first.written, clips);
        // The converter's record is gone (an install packed before the records were embedded),
        // the outputs are there: the setup's own list of them makes the run a no-op. The pack is
        // unpacked to its staging folder, the record removed, and the pack dropped so the folder
        // is the source the run reads.
        unpack_language(
            &pack_path(&location, "eng"),
            "eng",
            &overlay_dir(&location, "eng"),
        )
        .unwrap();
        std::fs::remove_file(location.join("languages/eng/manifest.json")).unwrap();
        std::fs::remove_file(pack_path(&location, "eng")).unwrap();
        let trusted: Vec<String> = first.outputs.clone();
        let dry = import(
            &original,
            &location,
            Some("eng"),
            &trusted,
            None,
            true,
            &watcher,
        )
        .unwrap();
        assert_eq!((dry.would_write, dry.current), (0, clips));
        let real = import(
            &original,
            &location,
            Some("eng"),
            &trusted,
            None,
            false,
            &watcher,
        )
        .unwrap();
        assert_eq!((real.written, real.current), (0, clips));
        let _ = std::fs::remove_dir_all(&original);
        let _ = std::fs::remove_dir_all(&location);
    }

    /// A made-up source with no game data: a `sound\speech` tree with a `langid.lua` of `index`,
    /// two speech "clips" and the barks' index. The clips are RIFF/WAV bytes (the audio rule keeps
    /// a source it cannot measure as a speech MP3, so nothing is decoded and no shipped file is
    /// needed); their bytes are what the disk estimate measures.
    fn made_up(root: &Path, index: u8) {
        let speech = root.join("sound").join("speech");
        std::fs::create_dir_all(speech.join("male")).unwrap();
        std::fs::create_dir_all(speech.join("battle")).unwrap();
        std::fs::write(
            speech.join("langid.lua"),
            format!("LangId =\n{{\n\tClientLanguage = {index},\n}}\n"),
        )
        .unwrap();
        let wav = b"RIFF\x24\x00\x00\x00WAVEfmt \x10\x00\x00\x00\x01\x00\x01\x00\x44\xac\x00\x00\x88X\x01\x00\x02\x00\x10\x00";
        std::fs::write(speech.join("darius001.mp3"), wav).unwrap();
        std::fs::write(speech.join("male").join("darius001pc.mp3"), wav).unwrap();
        std::fs::write(speech.join("battle").join("sounds.txt"), b"battle01.wav\n").unwrap();
    }

    /// The source of a language is a separate folder (another installation, a disc folder), and
    /// the import reads it and writes only the destination's `languages\<tag>\`.
    #[test]
    fn a_disc_folder_is_read_by_its_own_langid_and_only_its_speech_is_imported() {
        let source = scratch("disc-source");
        made_up(&source, 0);
        let location = scratch("disc-install");
        let before = snapshot(&source);
        let watcher = Watcher::silent();
        let none: Vec<String> = Vec::new();

        // No langid named: the source's own file decides, and it says German.
        assert_eq!(detect(&source).tag(), Some("ger"));
        assert!(detect(&source).describe().contains("ClientLanguage = 0"));
        let report = import(&source, &location, None, &none, None, false, &watcher).unwrap();
        assert_eq!(report.language, "ger");
        assert_eq!(report.total, 2);
        assert_eq!(report.written, 0);
        assert_eq!(
            report.kept, 2,
            "the audio rule keeps a source it cannot measure"
        );
        assert_eq!(report.failed, 0);
        assert_eq!(report.copied, 2, "the langid and the barks' index");
        assert!(report.needed > 0, "the plan measures the source");
        let entries = pack_entries(&pack_path(&location, "ger"));
        assert!(entries.contains(&"ger/sound/speech/langid.lua".to_string()));
        assert!(entries.contains(&"ger/sound/speech/battle/sounds.txt".to_string()));
        assert!(entries.contains(&"ger/speech.json".to_string()));
        // The source is only read: not a byte, not a timestamp moved.
        assert_eq!(snapshot(&source), before, "the source is never written");

        // The folder is listed with its files and size, and it is the only one.
        let listed = imported(&location);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].tag, "ger");
        assert!(listed[0].files >= 3, "{:?}", listed[0]);
        assert!(listed[0].bytes > 0);

        let _ = std::fs::remove_dir_all(&source);
        let _ = std::fs::remove_dir_all(&location);
    }

    /// A source that does not hold the language the player named is refused by name, before any
    /// folder is made: a wrong label would file one language's recordings under another's.
    #[test]
    fn a_language_the_source_does_not_hold_is_refused_before_writing() {
        let source = scratch("disc-mismatch");
        made_up(&source, 0);
        let location = scratch("mismatch-install");
        let err = import(
            &source,
            &location,
            Some("eng"),
            &[],
            None,
            false,
            &Watcher::silent(),
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("not eng"),
            "the refusal names both languages: {err}"
        );
        assert!(!location.join("languages").exists(), "nothing was made");

        let _ = std::fs::remove_dir_all(&source);
        let _ = std::fs::remove_dir_all(&location);
    }

    /// An imported folder is its own source only by mistake: a folder picked as its own
    /// destination is refused instead of rewritten in place.
    #[test]
    fn a_destination_inside_the_source_is_refused() {
        let source = scratch("guard-source");
        made_up(&source, 0);
        let location = scratch("guard-install");
        import(
            &source,
            &location,
            None,
            &[],
            None,
            false,
            &Watcher::silent(),
        )
        .unwrap();
        // The overlay folder (the layout the guard names) is the import's destination: picking it
        // as its own source is refused instead of rewriting it in place.
        let picked = overlay_dir(&location, "ger");
        made_up(&picked, 0);
        let err = import(
            &picked,
            &location,
            None,
            &[],
            None,
            false,
            &Watcher::silent(),
        )
        .unwrap_err();
        assert!(
            err.to_string().contains("into its source"),
            "the refusal says why: {err}"
        );
        let _ = std::fs::remove_dir_all(&source);
        let _ = std::fs::remove_dir_all(&location);
    }

    /// Imported languages are listed in the release's order, with their size; only the setup's
    /// own import can be removed, and removing it takes only the files it wrote.
    #[test]
    fn imported_languages_are_listed_sized_and_removed() {
        let source = scratch("list-source");
        made_up(&source, 0);
        let location = scratch("list-install");
        let watcher = Watcher::silent();
        // The setup's own import of the made-up source.
        import(&source, &location, None, &[], None, false, &watcher).unwrap();
        // A folder the player prepared by hand: speech, but no `speech.json`.
        made_up(&overlay_dir(&location, "pol"), 6);
        // An empty folder is not a language.
        std::fs::create_dir_all(overlay_dir(&location, "fra")).unwrap();
        let listed = imported(&location);
        assert_eq!(
            listed.iter().map(|found| found.tag).collect::<Vec<_>>(),
            vec!["ger", "pol"],
            "index order, and an empty folder is not a language"
        );
        assert!(listed[0].own && !listed[1].own);
        assert!(listed
            .iter()
            .all(|found| found.files >= 3 && found.bytes > 0));

        // The player's own folder is refused and stays.
        let err = remove(&location, "pol").unwrap_err();
        assert!(
            err.to_string().contains("not an import of the setup"),
            "{err}"
        );
        assert!(overlay_dir(&location, "pol").is_dir());

        let removed = remove(&location, "ger").unwrap();
        assert_eq!(removed.tag, "ger");
        assert!(removed.files >= 3 && removed.bytes > 0);
        assert!(removed.kept.is_empty(), "nothing foreign was there");
        assert!(!overlay_dir(&location, "ger").exists());
        assert_eq!(
            imported(&location)
                .iter()
                .map(|f| f.tag)
                .collect::<Vec<_>>(),
            vec!["pol"]
        );
        assert!(remove(&location, "ger").is_err(), "removing twice refuses");
        assert!(
            remove(&location, "klingon").is_err(),
            "an unknown tag refuses"
        );

        let _ = std::fs::remove_dir_all(&source);
        let _ = std::fs::remove_dir_all(&location);
    }

    /// A removal deletes only what the import's records name: a dropped-in pack or the player's
    /// own file stays, and is named.
    #[test]
    fn a_removal_keeps_and_names_files_the_import_did_not_write() {
        // The loose folder is the layout before the pack (owner 2026-12-05 amended it to a pack);
        // it stays readable and removable, so the removal rule is tested on it directly.
        let location = scratch("foreign-install");
        let dir = overlay_dir(&location, "ger");
        made_up(&dir, 0);
        std::fs::write(
            dir.join("speech.json"),
            r#"{"format":"openforce.language.v1","language":"ger","outputs":["sound/speech/darius001.opus"]}"#,
        )
        .unwrap();
        std::fs::write(dir.join("sound/speech/darius001.opus"), b"opus").unwrap();
        std::fs::write(dir.join("speech.pak"), b"not a pak").unwrap();
        std::fs::write(dir.join("sound/speech/notes.txt"), b"mine").unwrap();

        let removed = remove(&location, "ger").unwrap();
        assert!(removed.files >= 1, "{removed:?}");
        assert!(
            removed.kept.contains(&"speech.pak".to_string())
                && removed.kept.contains(&"sound/speech/notes.txt".to_string()),
            "the foreign files are named: {:?}",
            removed.kept
        );
        assert!(dir.join("speech.pak").is_file());
        assert!(dir.join("sound/speech/notes.txt").is_file());
        assert!(
            !dir.join("speech.json").exists(),
            "the import's record is gone"
        );
        assert!(
            !dir.join("sound/speech/darius001.opus").exists(),
            "the import's clip is gone"
        );

        let _ = std::fs::remove_dir_all(&location);
    }

    /// A record that names a path above the folder never reaches it: the file outside stays.
    #[test]
    fn an_outputs_path_outside_the_folder_is_refused_and_named() {
        let location = scratch("escape-install");
        let dir = overlay_dir(&location, "ger");
        std::fs::create_dir_all(dir.join("sound/speech")).unwrap();
        std::fs::write(dir.join("sound/speech/a.opus"), b"x").unwrap();
        std::fs::write(
            dir.join(RECORD),
            serde_json::to_string(&serde_json::json!({
                "format": RECORD_FORMAT,
                "language": "ger",
                "outputs": ["../escape.opus", "/absolute.opus", "sound/speech/a.opus"],
            }))
            .unwrap(),
        )
        .unwrap();
        let outside = location.join("escape.opus");
        std::fs::write(&outside, b"keep").unwrap();

        let removed = remove(&location, "ger").unwrap();
        assert!(
            removed.kept.iter().any(|name| name == "../escape.opus")
                && removed.kept.iter().any(|name| name == "/absolute.opus"),
            "{:?}",
            removed.kept
        );
        assert!(outside.is_file(), "nothing above the folder is deleted");
        assert!(!dir.join("sound/speech/a.opus").exists());
        let _ = std::fs::remove_dir_all(&location);
    }

    /// A dry run plans the same work and writes nothing; the space estimate is the Opus share of
    /// the source plus the copies, and the check refuses only what does not fit.
    #[test]
    fn a_dry_run_plans_the_work_and_says_how_much_it_needs() {
        let source = scratch("plan-source");
        made_up(&source, 1);
        let location = scratch("plan-install");
        let before = snapshot(&location);
        let report = import(
            &source,
            &location,
            None,
            &[],
            None,
            true,
            &Watcher::silent(),
        )
        .unwrap();
        assert_eq!(report.language, "eng");
        assert_eq!(
            report.would_copy, 3,
            "the langid, the barks' index and the record"
        );
        assert!(
            report.needed >= 1 << 20 && report.needed < (1 << 20) + 4096,
            "the estimate is the tiny made-up source plus the record's MiB: {}",
            report.needed
        );
        assert!(fits(report.needed, report.free));
        assert_eq!(snapshot(&location), before, "a dry run writes nothing");

        #[cfg(windows)]
        assert!(report.free.is_some(), "the platform reports free bytes");

        // The rule, on its own: a need larger than the free bytes does not fit, and no answer
        // from the platform never blocks a run.
        assert!(!fits(10, Some(9)));
        assert!(fits(9, Some(9)));
        assert!(fits(u64::MAX, None));

        let _ = std::fs::remove_dir_all(&source);
        let _ = std::fs::remove_dir_all(&location);
    }
}
