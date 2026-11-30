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

/// The install's speech files as a mount: `base.ofpak` and the paks (the engine's mount order),
/// then a loose `sound/` tree over them (a music pack's lossless tracks sit there).
fn install_mount(install: &Path) -> R<Vfs> {
    let mut vfs = Vfs::new();
    sf_assets::gamedata::mount_install_base(&mut vfs, install, "")?;
    let sound = install.join("sound");
    if sound.is_dir() {
        vfs.add_directory("sound", &sound)?;
    }
    Ok(vfs)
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

/// What the install's speech language is, from the two records that can name it.
pub fn detect(original: &Path) -> Detection {
    let langid_error = match install_mount(original) {
        Ok(vfs) => match sf_audio::LangId::from_mount(&vfs) {
            Ok(id) => {
                // `LangId` refuses an index outside the shipped file's comment (0..=4); 5 and 6
                // are the patch 1.61 languages, so a refusal here falls through to Steam.
                let tag = id.client_language.tag();
                let index = index_of_tag(tag).unwrap_or(1);
                return Detection::Install { tag, index };
            }
            Err(e) => e.to_string(),
        },
        Err(e) => e.to_string(),
    };
    if let Some((name, manifest)) = steam_manifest(original) {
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
    /// The speech files the install holds (`sound/speech/**.mp3`).
    pub total: usize,
    pub written: usize,
    pub would_write: usize,
    pub current: usize,
    /// The non-MP3 speech files (the language's `langid.lua`, `sounds.txt`): copied, never
    /// converted.
    pub copied: usize,
    pub would_copy: usize,
    pub failed: usize,
    pub cancelled: bool,
    /// The outputs, relative to the install (`languages/<tag>/...`).
    pub outputs: Vec<String>,
}

impl ImportReport {
    /// One line for the log and the stage bar.
    pub fn line(&self, dry: bool) -> String {
        if dry {
            return format!(
                "(dry) {} of {} speech clip(s) would be converted into {} ({} current), \
                 {} file(s) copied, {} failed",
                self.would_write,
                self.total,
                self.language,
                self.current,
                self.would_copy,
                self.failed
            );
        }
        format!(
            "{} speech clip(s) converted into {} ({} current), {} file(s) copied, {} failed",
            self.written, self.language, self.current, self.copied, self.failed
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

/// Import the install's current speech as `tag` into `<location>\languages\<tag>`.
///
/// `trusted` names the outputs the setup's own record already list, relative to the install
/// (`languages/<tag>/sound/speech/x.opus`). A dry run plans every file exactly as a real run
/// does and writes nothing, so its counters are the real run's.
pub fn import(
    original: &Path,
    location: &Path,
    tag: &'static str,
    trusted: &[String],
    limit: Option<usize>,
    dry: bool,
    watcher: &Watcher,
) -> R<ImportReport> {
    let vfs = install_mount(original)?;
    // The bytes the folder holds must be the language the import names: a mismatch would file
    // one language's recordings under another's name. The install's own declaration decides.
    if let Ok(id) = sf_audio::LangId::from_mount(&vfs) {
        let present = id.client_language.tag();
        if present != tag {
            return Err(Error::new(ErrorKind::Schema).context(format!(
                "the install's speech is {present} (sound\\speech\\langid.lua), not {tag}: switch \
                 Steam's language for the game and download that language's speech first, or \
                 import {present}"
            )));
        }
    }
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
    if keys.is_empty() {
        return Err(Error::new(ErrorKind::Schema).context(format!(
            "{} holds no speech: no `sound/speech/**.mp3` in its paks or loose tree",
            original.display()
        )));
    }
    let out = overlay_dir(location, tag);
    let prefix = format!("{LANGUAGES_DIR}/{tag}/");
    let trusted: BTreeSet<String> = trusted
        .iter()
        .filter_map(|name| name.strip_prefix(prefix.as_str()))
        .map(str::to_string)
        .collect();
    let read = |key: &str| vfs.read_virtual(key);
    let report =
        sfkit::audio_convert::convert_keys(&read, &keys, &out, &trusted, dry, 10, watcher)?;
    if report.cancelled {
        return Ok(ImportReport {
            language: tag,
            total: keys.len(),
            written: report.written,
            would_write: report.would_write,
            current: report.current,
            copied: 0,
            would_copy: 0,
            failed: report.failed,
            cancelled: true,
            outputs: Vec::new(),
        });
    }
    // Everything else of the speech tree (the language's own `langid.lua`, the barks' index)
    // is copied as it is: it describes the language and is no audio for the converter.
    let mut copied = 0usize;
    let mut would_copy = 0usize;
    let mut outputs: Vec<String> = Vec::new();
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
                    Error::new(ErrorKind::Io).context(format!("create {}: {e}", parent.display()))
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
    // The folder's own record: what this language is, for the next run and for a reader. Written
    // only when its text changes, so a re-run writes nothing.
    let record = serde_json::json!({
        "format": "openforce.language.v1",
        "language": tag,
        "index": index_of_tag(tag),
        "converter": sfkit::audio_convert::CONVERTER,
    });
    let text = serde_json::to_string_pretty(&record).unwrap_or_default();
    let record_path = out.join(RECORD);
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
        outputs.push(format!("{prefix}{RECORD}"));
    }
    if !dry {
        for key in &keys {
            let relative = format!(
                "{prefix}{}.opus",
                key.trim_end_matches(".mp3").trim_end_matches(".MP3")
            );
            let path = location.join(relative.replace('/', std::path::MAIN_SEPARATOR_STR));
            if path.is_file() {
                outputs.push(relative);
            }
        }
    }
    outputs.sort();
    outputs.dedup();
    Ok(ImportReport {
        language: tag,
        total: keys.len(),
        written: report.written,
        would_write: report.would_write,
        current: report.current,
        copied,
        would_copy,
        failed: report.failed,
        cancelled: watcher.cancelled(),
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
        let vfs = install_mount(shard).unwrap();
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
        let first = import(&original, &location, "eng", &none, None, false, &watcher).unwrap();
        assert_eq!(first.total, clips);
        assert_eq!(first.written, clips);
        assert_eq!(first.current, 0);
        assert_eq!(first.copied, 2, "langid.lua and the barks' index");
        assert_eq!(first.failed, 0);
        assert!(location
            .join("languages/eng/sound/speech/langid.lua")
            .is_file());
        assert!(location.join("languages/eng/speech.json").is_file());
        for output in &first.outputs {
            assert!(
                location
                    .join(output.replace('/', std::path::MAIN_SEPARATOR_STR))
                    .is_file(),
                "{output} is there"
            );
        }
        let before = snapshot(&location);

        // Run 2 (dry): the plan of a re-run is empty, and it writes nothing at all.
        let dry = import(&original, &location, "eng", &none, None, true, &watcher).unwrap();
        assert_eq!(
            (dry.would_write, dry.current, dry.would_copy),
            (0, clips, 0)
        );
        assert_eq!(snapshot(&location), before, "a dry run writes nothing");

        // Run 2 (real): the same counts, and still no file is written.
        let again = import(&original, &location, "eng", &none, None, false, &watcher).unwrap();
        assert_eq!((again.written, again.current, again.copied), (0, clips, 0));
        assert_eq!(snapshot(&location), before, "a second run writes nothing");

        // Naming a language the install does not hold is refused by name, never filed wrongly.
        let err = import(&original, &location, "ger", &none, None, false, &watcher).unwrap_err();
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
        let trial = import(&original, &location, "eng", &[], Some(2), false, &watcher).unwrap();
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
        let first = import(&original, &location, "eng", &[], None, false, &watcher).unwrap();
        assert_eq!(first.written, clips);
        // The converter's record is gone (an install packed before the records were embedded),
        // the outputs are there: the setup's own list of them makes the run a no-op.
        std::fs::remove_file(location.join("languages/eng/manifest.json")).unwrap();
        let trusted: Vec<String> = first.outputs.clone();
        let dry = import(&original, &location, "eng", &trusted, None, true, &watcher).unwrap();
        assert_eq!((dry.would_write, dry.current), (0, clips));
        let real = import(&original, &location, "eng", &trusted, None, false, &watcher).unwrap();
        assert_eq!((real.written, real.current), (0, clips));
        let _ = std::fs::remove_dir_all(&original);
        let _ = std::fs::remove_dir_all(&location);
    }
}
