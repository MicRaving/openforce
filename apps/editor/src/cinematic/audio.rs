// SPDX-License-Identifier: GPL-3.0-or-later
//! The scene view's speech: a `CutSceneSay` line's file, played while the transport runs forward
//! at speed 1 (CUTSCENE-01-05).
//!
//! # The file
//!
//! The line's `Tag` is the speech stem: the client plays `<bank>/<stem>.mp3` where the bank is
//! `sound/speech` for an NPC line and `sound/speech/female` or `sound/speech/male` for the
//! avatar's (`sf_audio::speech::speech_candidates_all`, the rule the panel's detail already
//! shows). A retail install keeps those files **inside its paks** (`sf10.pak` holds
//! `sound/speech/*.mp3`), with nothing loose on disk, so [`Source`] reads them the way the game
//! does: the mod's folder first, then the loose folders (the install and the unpacked corpus),
//! then the paks mounted in the install's own order. (Round 57 only looked for loose files, which
//! is why an install without an unpacked corpus played nothing.)
//!
//! # Which line plays
//!
//! [`Speech::follow`] is called once a frame with the playhead. While the transport runs forward
//! at speed 1 and speech is not muted, the line that has started most recently is the line that
//! should be heard, from its own offset (`time - start`). So a line is heard when the playhead
//! crosses it, **and** when play is pressed anywhere inside a line (the first part is skipped), and
//! a new line cuts the old one. A pause, a scrub, another speed or a mute silences it; a line
//! that has run out is not started again until the playhead leaves it.
//!
//! # Why a wrapper
//!
//! The editor had no audio output: this wrapper is the editor's whole device surface —
//! `sf_audio::decode` for the payload, `sf_audio::playback` for the rate/channel conversion to
//! the sink's shape and `sf_audio::device::open` for the sink. The sink is fed a small block at a
//! time from [`Speech::pump`], which the panel calls once a frame and which keeps about
//! [`AHEAD`] seconds queued, so the picture never waits.
//!
//! # Importing a line's recording
//!
//! A mod's own recording comes in through [`import_recording`]: the file is checked by the
//! decoder, refused unless it is MPEG audio (the engine looks for `<bank>/<stem>.mp3` only,
//! [`sf_audio::speech::speech_candidates`], so a WAV or an OGG would sit in the mod and never be
//! played), and written into the mod as `sound/speech/<stem>.mp3` - the candidate **both** an
//! NPC's line and an avatar's line reach (engine `0x005BEAC0` tries the avatar's own sex bank
//! `male/` or `female/` first and then the plain speech folder, so one imported file serves a
//! male and a female avatar; [`bank_dir`] names the first bank a speaker is looked in, for the
//! panel's text). A take the mod already holds is refused unless the caller passes `overwrite`.
//!
//! # What it does not do
//!
//! Nothing here is a sim rule: the window is the editor's preview. There is no mixing, no
//! positional rule and no gain beyond the decode's own samples. A machine with no output device
//! gets a note in the panel and a silent scene view. A stop drops what has not been queued, so
//! at most the queued fifth of a second still sounds; there is no fade.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sf_audio::decode;
use sf_audio::playback::{self, OutputFormat, RenderOptions};
use sf_audio::sink::Sink;
use sf_audio::speech::{speech_candidates_all, SpeechBank};
use sf_io::vfs::Vfs;

use super::player::Line;

/// How far ahead of the device the pump may queue, in seconds. A stop is heard within this.
const AHEAD: f64 = 0.2;
/// The block one write hands the sink, in seconds.
const BLOCK: f64 = 0.05;
/// The most blocks one [`Speech::pump`] hands over (a frame that was long overdue catches up
/// without queueing a whole line).
const BLOCKS_PER_PUMP: usize = 4;
/// The shape asked of the device before one is open (a device answers with its own shape).
const ASKED: OutputFormat = OutputFormat {
    sample_rate: 48_000,
    channels: 2,
};

/// The deepest folder a media walk descends into.
const MEDIA_WALK_MAX_DEPTH: usize = 12;
/// The most folders one media walk visits (a mount loop would otherwise repeat them).
const MEDIA_WALK_MAX_DIRS: usize = 4096;
/// The most files one media walk lists.
const MEDIA_WALK_MAX_FILES: usize = 100_000;

/// The files under `start`, for the media lists: a link or junction is never followed, a folder
/// is read once (by its real path) and the walk is bounded in depth, folders and files, so a
/// link loop cannot make it repeat a tree.
fn media_files(start: PathBuf) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![(start, 0usize)];
    let mut seen = std::collections::HashSet::new();
    let mut dirs = 0usize;
    while let Some((dir, depth)) = stack.pop() {
        if depth > MEDIA_WALK_MAX_DEPTH
            || dirs >= MEDIA_WALK_MAX_DIRS
            || out.len() >= MEDIA_WALK_MAX_FILES
        {
            continue;
        }
        let key = dir.canonicalize().unwrap_or_else(|_| dir.clone());
        if !seen.insert(key) {
            continue;
        }
        dirs += 1;
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if is_link_entry(&entry) {
                continue;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                stack.push((entry.path(), depth + 1));
            } else if kind.is_file() {
                out.push(entry.path());
            }
        }
    }
    out
}

/// Whether an entry is a link or a junction: the media walk never descends through one.
fn is_link_entry(entry: &std::fs::DirEntry) -> bool {
    entry.file_type().is_ok_and(|t| t.is_symlink()) || is_windows_reparse_point(entry)
}

/// A junction or other reparse point that Windows does not report as a symlink.
#[cfg(windows)]
fn is_windows_reparse_point(entry: &std::fs::DirEntry) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    entry
        .metadata()
        .is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

#[cfg(not(windows))]
fn is_windows_reparse_point(_entry: &std::fs::DirEntry) -> bool {
    false
}

/// Where a speech file is read from: the mod, the loose folders, then the install's mounted base
/// data (`base.ofpak`, the loose `pak/` folder, `patches/`) with the converted audio
/// (`audio.ofpak` or a loose `audio/`) and the enabled mods' audio over it - the mount order the
/// game's sound system uses (`apps/openforce/src/shell/audio.rs`). A converted `.opus` twin wins
/// over the original MP3 the way the game's cue reader resolves it
/// (`sf_audio::cues::opus_twin`).
pub struct Source {
    mod_dir: Option<PathBuf>,
    /// The install and the unpacked corpus, whose loose files are read first.
    loose: Vec<PathBuf>,
    /// The install's base data and the converted audio, in the game's mount order.
    vfs: Vfs,
    mounts: usize,
}

impl Source {
    /// Mount the install's base data, its converted audio and its mods' audio. A missing install
    /// or folder mounts nothing: never an error.
    pub fn open(install: &Path, mod_dir: Option<&Path>) -> Source {
        let mut vfs = Vfs::new();
        let mut loose = Vec::new();
        if !install.as_os_str().is_empty() {
            loose.push(install.to_path_buf());
            // The original's PAK entries: a packed install's `base.ofpak`, a loose `pak/` over
            // it, the delivery's patches over both.
            crate::install::base_mount_into(&mut vfs, install);
            // The setup's converted sounds: a loose `audio/sound/...opus` when a converter left
            // one, else the installer's `audio.ofpak`, mounted where the loose folder was. The
            // install's own folder is read first (on a 0.1.6 install it is the curated folder),
            // then the one the boot pointer resolved (an older layout's `<exe>/gamedata`).
            let mut candidates: Vec<sf_assets::GamedataDir> =
                vec![sf_assets::GamedataDir::at(install)];
            if let Some(gamedata) = sf_assets::GamedataDir::resolve() {
                if gamedata.root() != install {
                    candidates.push(gamedata);
                }
            }
            for gamedata in candidates {
                let dir = gamedata.root().join("audio");
                if dir.join("sound").is_dir() {
                    let _ = vfs.add_directory("", &dir);
                } else if let Some(mounted) =
                    sf_assets::gamedata::mount_folder_pack(&mut vfs, &gamedata, "audio", "")
                {
                    let _ = mounted;
                }
            }
            // The enabled mods' converted audio mounts over the base audio, the later layer
            // winning (`docs/MODS.md` 9, the one resolver).
            let mods = sf_mod::ModSet::resolve(&sf_mod::mods_root(install));
            mods.mount_audio(&mut vfs);
        }
        if let Some(corpus) = std::env::var_os("SPELLFORCE_CORPUS").filter(|v| !v.is_empty()) {
            let corpus = PathBuf::from(corpus);
            if corpus.is_dir() && !loose.contains(&corpus) {
                loose.push(corpus);
            }
        }
        let mounts = vfs.mounts().len();
        Source {
            mod_dir: mod_dir.map(Path::to_path_buf),
            loose,
            vfs,
            mounts,
        }
    }

    /// How many mounts the base data, the converted audio and the mods contributed.
    pub fn mounts(&self) -> usize {
        self.mounts
    }

    /// Whether the line's candidate exists (a loose file, a pack entry, or the `.opus` twin of an
    /// MP3 the prune left out of the base pack).
    pub fn exists(&self, name: &str) -> bool {
        self.locate(name).is_some()
    }

    /// The path a line's candidate has on disk when that is a loose file (the mod's, the
    /// install's or the corpus's). A file only a pack holds has no path: `None`, and the caller
    /// shows the virtual name instead.
    pub fn path_of(&self, name: &str) -> Option<PathBuf> {
        let roots = self.mod_dir.iter().chain(self.loose.iter());
        for root in roots {
            // The speech folder's case is the install's (`sound/Speech/...`); a loose file is
            // found ignoring case, as Windows does.
            if let Some(path) = sf_io::casefs::resolve(root, name).filter(|p| p.is_file()) {
                return Some(path);
            }
            if let Some(twin) = sf_audio::cues::opus_twin(name) {
                if let Some(path) = sf_io::casefs::resolve(root, &twin).filter(|p| p.is_file()) {
                    return Some(path);
                }
            }
        }
        None
    }

    /// Whether one candidate is served at all (a loose file or a mounted entry, twin first).
    fn locate(&self, name: &str) -> Option<String> {
        if self.path_of(name).is_some() {
            return Some(name.to_string());
        }
        if self.mounts == 0 {
            return None;
        }
        if let Some(twin) = sf_audio::cues::opus_twin(name) {
            if self.vfs.resolve_probe(&twin).is_some() {
                return Some(twin);
            }
        }
        self.vfs.resolve_probe(name).map(|_| name.to_string())
    }

    /// The first speech file the line's tag names that exists, with its virtual name
    /// (`sound/speech/darius001.mp3`): the avatar (speaker 0) speaks from its sex's player bank
    /// first and then from the plain speech folder, an npc from the plain folder
    /// (`0x005BEAC0`; the numbered `s<N>.mp3` fallbacks are the engine's last resort and are not
    /// modelled here).
    pub fn find(&self, speaker: u32, tag: &str) -> Option<(String, Vec<u8>)> {
        let banks: &[SpeechBank] = if speaker == 0 {
            &[SpeechBank::PcFemale, SpeechBank::PcMale, SpeechBank::Npc]
        } else {
            &[SpeechBank::Npc]
        };
        banks
            .iter()
            .flat_map(|bank| speech_candidates_all(*bank, tag))
            .find_map(|name| self.read(&name).map(|bytes| (name, bytes)))
    }

    /// Every speech file the mod, the loose folders and the base mount hold, as its `.mp3` name
    /// (a converted `.opus` twin is listed under the MP3 the engine asks for), lowercase and
    /// sorted: what a speech picker lists.
    pub fn speech_files(&self) -> Vec<String> {
        /// The picker's name for a stored file: a `.opus` twin is the MP3 the tag names.
        fn listed(name: &str) -> Option<String> {
            if !name.starts_with("sound/speech/") {
                return None;
            }
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".mp3") {
                return Some(lower);
            }
            lower
                .strip_suffix(".opus")
                .map(|stem| format!("{stem}.mp3"))
        }
        let mut out: Vec<String> = self.vfs.keys().into_iter().filter_map(listed).collect();
        for root in self.mod_dir.iter().chain(self.loose.iter()) {
            for path in media_files(root.join("sound").join("speech")) {
                let Ok(relative) = path.strip_prefix(root) else {
                    continue;
                };
                let name = relative
                    .components()
                    .map(|part| part.as_os_str().to_string_lossy().to_lowercase())
                    .collect::<Vec<_>>()
                    .join("/");
                if let Some(name) = listed(&name) {
                    out.push(name);
                }
            }
        }
        out.sort();
        out.dedup();
        out
    }

    /// Every sound the mod, the loose folders and the mounts hold under `sound/` (`.mp3`, `.wav`,
    /// `.opus`, `.ogg`, `.flac`), lowercase and sorted: what the media window lists. A converted
    /// `.opus` twin is listed once, under the original's name, because [`Source::read_sound`]
    /// tries the twin first (the game's cue reader); an `.opus` with no original is listed as it
    /// is.
    pub fn sound_files(&self) -> Vec<String> {
        const EXTENSIONS: [&str; 5] = ["mp3", "wav", "opus", "ogg", "flac"];
        fn wanted(name: &str) -> bool {
            name.starts_with("sound/")
                && name
                    .rsplit_once('.')
                    .is_some_and(|(_, extension)| EXTENSIONS.contains(&extension))
        }
        let mut names: std::collections::BTreeSet<String> = self
            .vfs
            .keys()
            .into_iter()
            .map(str::to_ascii_lowercase)
            .filter(|name| wanted(name))
            .collect();
        for root in self.mod_dir.iter().chain(self.loose.iter()) {
            for path in media_files(root.join("sound")) {
                let Ok(relative) = path.strip_prefix(root) else {
                    continue;
                };
                let name = relative
                    .components()
                    .map(|part| part.as_os_str().to_string_lossy().to_lowercase())
                    .collect::<Vec<_>>()
                    .join("/");
                if wanted(&name) {
                    names.insert(name);
                }
            }
        }
        // A twin whose original is also listed is the same sound.
        let twins: Vec<String> = names
            .iter()
            .filter(|name| name.ends_with(".opus"))
            .filter(|name| {
                let stem = name.trim_end_matches(".opus");
                ["mp3", "wav"]
                    .iter()
                    .any(|extension| names.contains(&format!("{stem}.{extension}")))
            })
            .cloned()
            .collect();
        for twin in twins {
            names.remove(&twin);
        }
        names.into_iter().collect()
    }

    /// The bytes the game would play for the sound `name` (a name of [`Source::sound_files`]):
    /// the converted `.opus` twin first, then the file itself.
    pub fn read_sound(&self, name: &str) -> Option<Vec<u8>> {
        self.read(name)
    }

    /// The length of each of `names` (names of [`Source::sound_files`]) as
    /// [`Source::read_sound`] would answer it, found without reading the file: the loose file's
    /// own length, else the length the mount's index records. 0 when no source serves the name.
    pub fn sound_sizes<'a>(&self, names: impl Iterator<Item = &'a str>) -> Vec<u64> {
        // Only the folders that hold sounds at all are asked, name by name.
        let roots: Vec<&PathBuf> = self
            .mod_dir
            .iter()
            .chain(self.loose.iter())
            .filter(|root| root.join("sound").is_dir())
            .collect();
        names
            .map(|name| self.sound_size(&roots, name).unwrap_or(0))
            .collect()
    }

    /// One entry of [`Source::sound_sizes`], in [`Source::read`]'s order.
    fn sound_size(&self, roots: &[&PathBuf], name: &str) -> Option<u64> {
        let twin = sf_audio::cues::opus_twin(name);
        let candidates = || twin.as_deref().into_iter().chain(std::iter::once(name));
        let file_len = |path: PathBuf| {
            std::fs::metadata(path)
                .ok()
                .filter(std::fs::Metadata::is_file)
                .map(|meta| meta.len())
        };
        for root in roots {
            for candidate in candidates() {
                if let Some(len) = sf_io::casefs::resolve(root, candidate).and_then(file_len) {
                    return Some(len);
                }
            }
        }
        for candidate in candidates() {
            let Some(found) = self.vfs.resolve_probe(candidate) else {
                continue;
            };
            // An archive's index records the length; a mounted folder's file is asked itself.
            return found.stored_len.or_else(|| {
                let mount = self.vfs.serving_mount(candidate)?;
                let inside = found
                    .key
                    .strip_prefix(mount.prefix.as_str())
                    .unwrap_or(&found.key);
                file_len(mount.path().join(inside.trim_start_matches('/')))
            });
        }
        None
    }

    /// The bytes of any virtual file, for a reader that is not the player: the Assets hub's
    /// "where is this used" reads the meshes the install keeps inside its archives
    /// (`mesh/…`) through the same mounts the game reads them from. The converted-sound twin is
    /// tried first, as [`read_sound`] does; for a mesh that is never a different file.
    pub fn read_any(&self, name: &str) -> Option<Vec<u8>> {
        self.read(name)
    }

    /// Every virtual name below `prefix` the mod's folder, the loose folders (the install's, the
    /// corpus's) and the base mount hold, lower case, sorted, each once, at most `cap` names.
    /// The walk of a loose folder skips names that start with `.`, like the asset browser's.
    pub fn names_under(&self, prefix: &str, cap: usize) -> Vec<String> {
        use std::collections::BTreeSet;
        let prefix = prefix.trim_end_matches('/');
        let prefix_slash = format!("{prefix}/");
        let mut names: BTreeSet<String> = self
            .vfs
            .keys()
            .into_iter()
            .map(str::to_ascii_lowercase)
            .filter(|name| name.starts_with(&prefix_slash))
            .collect();
        for root in self.mod_dir.iter().chain(self.loose.iter()) {
            let mut stack = vec![(root.join(prefix), 0usize)];
            while let Some((dir, depth)) = stack.pop() {
                if names.len() >= cap || depth > 8 {
                    continue;
                }
                let Ok(entries) = std::fs::read_dir(&dir) else {
                    continue;
                };
                let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
                paths.sort();
                for path in paths {
                    if names.len() >= cap {
                        break;
                    }
                    let hidden = path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name.starts_with('.'));
                    if path.is_dir() {
                        if !hidden {
                            stack.push((path, depth + 1));
                        }
                        continue;
                    }
                    let Ok(relative) = path.strip_prefix(root) else {
                        continue;
                    };
                    let name = relative
                        .components()
                        .filter_map(|part| part.as_os_str().to_str())
                        .collect::<Vec<_>>()
                        .join("/")
                        .to_ascii_lowercase();
                    if name.starts_with(&prefix_slash) {
                        names.insert(name);
                    }
                }
            }
        }
        names.into_iter().take(cap).collect()
    }

    /// The bytes of the candidate `name`: the mod's file, a loose file, else the base mount -
    /// each trying the converted `.opus` twin first, as the game's cue reader does.
    fn read(&self, name: &str) -> Option<Vec<u8>> {
        let twin = sf_audio::cues::opus_twin(name);
        for root in self.mod_dir.iter().chain(self.loose.iter()) {
            if let Some(twin) = &twin {
                if let Some(bytes) = sf_io::casefs::read(root, twin) {
                    return Some(bytes);
                }
            }
            if let Some(bytes) = sf_io::casefs::read(root, name) {
                return Some(bytes);
            }
        }
        if self.mounts == 0 {
            return None;
        }
        if let Some(twin) = &twin {
            if let Ok(bytes) = self.vfs.read_virtual(twin) {
                return Some(bytes);
            }
        }
        self.vfs.read_virtual(name).ok()
    }
}

/// The bank folder a speaker's line is read from, under `sound/speech`: an NPC's line sits in the
/// speech folder itself, the avatar's is looked up in its sex's player bank first and then in the
/// speech folder itself (engine `0x005BEAC0`: `sound\speech\male|female\%s.mp3`, then
/// `sound\speech\%s.mp3`, then the numbered `s<N>.mp3` fallbacks).
pub fn bank_dir(speaker: u32) -> &'static str {
    if speaker == 0 {
        "sound/speech/female"
    } else {
        "sound/speech"
    }
}

/// The mod's file for a line's recording: `<bank>/<stem>.mp3`, with the tag reduced the way the
/// engine reduces a cue name ([`sf_audio::cues::cue_stem`]: no folder, no extension, lower case).
///
/// An avatar's line is written to the plain speech folder, not to a sex bank: `0x005BEAC0` reads
/// `sound\speech\<tag>.mp3` for *both* sexes after the sex bank misses, so one imported recording
/// serves a male and a female avatar alike (a modder who wants two voices copies the file into
/// `male/` and `female/` by hand).
pub fn speech_target(tag: &str) -> Result<String, String> {
    let stem = sf_audio::cues::cue_stem(tag)
        .ok_or_else(|| format!("`{tag}` is not a usable tag (a tag is a file stem)"))?;
    check_stem(tag, &stem)?;
    Ok(format!("sound/speech/{stem}.mp3"))
}

/// Refuse a tag that would not be a plain file name on the mod's disk.
///
/// The stem is where the engine looks, so the tag has to be one name: no path separator anywhere
/// in what the modder typed (`cue_stem` would silently reduce `a/b` to `b`, which is not what the
/// tag said), no Windows-invalid character (`: * ? " < > |` - a `:` would even write an NTFS
/// alternate data stream), no `..`, no trailing dot or space (Windows drops them, so the file the
/// engine asks for would not exist), and no reserved device name (`con`, `prn`, `aux`, `nul`,
/// `com1..com9`, `lpt1..lpt9`).
pub fn check_stem(tag: &str, stem: &str) -> Result<(), String> {
    let typed = tag.trim();
    if typed.chars().any(|c| {
        c.is_control() || matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|' | '/' | '\\')
    }) {
        return Err(format!(
            "`{tag}` has a character a file name cannot hold (`: * ? \" < > | / \\`); a tag is a \
             plain file stem"
        ));
    }
    if typed.contains("..") || stem.contains("..") {
        return Err(format!(
            "`{tag}` holds `..`, which is not part of a file stem"
        ));
    }
    if tag.ends_with('.') || tag.ends_with(' ') || stem.ends_with('.') || stem.ends_with(' ') {
        return Err(format!(
            "`{tag}` ends with a dot or a space, which Windows drops from a file name"
        ));
    }
    let base = stem.split('.').next().unwrap_or(stem);
    const RESERVED: [&str; 22] = [
        "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
        "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
    ];
    if RESERVED.contains(&base) {
        return Err(format!(
            "`{tag}` is a device name Windows reserves; use another tag"
        ));
    }
    Ok(())
}

/// A recording that was placed in the mod as a line's speech file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Imported {
    /// The file's path inside the mod, `/` separated (`sound/speech/darius001.mp3`).
    pub target: String,
    /// The tag the line takes: the file's stem, lower case.
    pub tag: String,
    /// What the file holds (format, channels, rate, length).
    pub info: super::super::import::audio::AudioInfo,
}

/// Import a recording as the speech file of the line `tag`.
///
/// The file is decoded in full (proving it plays) and refused unless it is MPEG audio: the
/// engine's candidate for a tag is `<bank>/<stem>.mp3` and nothing else
/// (`sf_audio::speech::speech_candidates`, the rule the game and the scene view share), so any
/// other container would be copied into the mod and never heard. The tag may be empty: the
/// recording's own file name is used then. The write goes through the import manager's atomic
/// write, so a half-written speech file never shadows an existing one.
///
/// A take the mod already holds is **not** replaced silently: without `overwrite` an existing
/// target is refused with a message, so the caller can ask (the panel shows a confirm line; the
/// scripted step's `speech=FILE[,TAG[,overwrite]]` passes it).
pub fn import_recording(
    mod_dir: &Path,
    source: &Path,
    tag: &str,
    overwrite: bool,
) -> Result<Imported, String> {
    let bytes = crate::import::read_source(source).map_err(|error| error.to_string())?;
    let name = crate::import::file_name(source);
    let info = crate::import::audio::probe(&name, &bytes).map_err(|error| error.to_string())?;
    if info.format != sf_audio::decode::AudioFormat::Mp3 {
        return Err(format!(
            "{name} is {}, and the engine plays a line from `sound/speech/<tag>.mp3` only (an \
             MPEG audio file); encode the recording as MP3 first",
            info.format.label()
        ));
    }
    let tag = if tag.trim().is_empty() {
        let stem = sf_audio::cues::cue_stem(&name)
            .ok_or_else(|| format!("{name} has no usable file name"))?;
        check_stem(&name, &stem)?;
        stem
    } else {
        let stem = sf_audio::cues::cue_stem(tag)
            .ok_or_else(|| format!("`{tag}` is not a usable tag (a tag is a file stem)"))?;
        check_stem(tag, &stem)?;
        stem
    };
    let target = speech_target(&tag)?;
    let path = mod_dir.join(&target);
    if crate::staged::exists(&path) && !overwrite {
        return Err(format!(
            "{target} is already in this mod; import it again only to replace that take"
        ));
    }
    // A speech take is an import: inside the project's mod folder it waits for the one Save (B6).
    crate::import::write_staged(&path, &bytes).map_err(|error| error.to_string())?;
    Ok(Imported { target, tag, info })
}

/// The line the playhead is in and how far into it: the line that started most recently at or
/// before `time` (the later of two that start together), and `time - start`.
pub fn speech_cue(lines: &[Line], time: f64) -> Option<(usize, f64)> {
    let mut found: Option<(usize, f64)> = None;
    for (index, line) in lines.iter().enumerate() {
        if line.start <= time + 1e-9 && found.is_none_or(|(_, start)| line.start >= start) {
            found = Some((index, line.start));
        }
    }
    found.map(|(index, start)| (index, (time - start).max(0.0)))
}

/// The speech player the scene view keeps.
pub struct Speech {
    sink: Option<Box<dyn Sink>>,
    /// The sink's shape; a line is rendered to it.
    format: OutputFormat,
    /// Decoded and rendered lines, by virtual name (a rewind replays a line).
    cache: HashMap<String, Option<Arc<Vec<i16>>>>,
    /// The line being fed: its samples and how many have been handed over.
    current: Option<(Arc<Vec<i16>>, usize)>,
    /// The last thing that went wrong (no device, a file that does not decode).
    note: Option<String>,
    /// Where the files come from, opened on first use for an install and a mod folder.
    source: Option<((PathBuf, Option<PathBuf>), Source)>,
    /// The line last handled (its start and speaker): a line is started once per visit.
    handled: Option<(u64, u32)>,
    muted: bool,
}

impl Default for Speech {
    fn default() -> Self {
        Self::new()
    }
}

impl Speech {
    pub fn new() -> Speech {
        Speech {
            sink: None,
            format: ASKED,
            cache: HashMap::new(),
            current: None,
            note: None,
            source: None,
            handled: None,
            muted: false,
        }
    }

    /// A player over a given sink (a test's memory sink).
    #[cfg(test)]
    fn with_sink(sink: Box<dyn Sink>) -> Speech {
        let mut speech = Speech::new();
        speech.format = sink.format();
        speech.sink = Some(sink);
        speech
    }

    /// The last problem, for the panel's notice line.
    pub fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }

    /// Whether speech is muted.
    pub fn muted(&self) -> bool {
        self.muted
    }

    /// Mute or unmute. Muting silences the line at once; unmuting lets the line the playhead is
    /// in start from its own offset on the next frame.
    pub fn set_muted(&mut self, muted: bool) {
        if muted != self.muted {
            self.muted = muted;
            self.stop();
        }
    }

    /// Stop feeding the line and forget which one was handled (a pause, a scrub, a new scene), so
    /// pressing play inside a line starts it again from its offset.
    pub fn stop(&mut self) {
        self.current = None;
        self.handled = None;
    }

    /// Start, keep or stop the line for the playhead. `running` is "the transport plays forward at
    /// speed 1"; anything else silences speech. The line's measured length is written back into
    /// `lines` (`audio_seconds`) the first time its file is read, so the subtitle and the talking
    /// movie last as long as the voice does.
    pub fn follow(
        &mut self,
        lines: &mut [Line],
        time: f64,
        running: bool,
        install: &str,
        mod_dir: Option<&Path>,
    ) {
        let cue = if running && !self.muted {
            speech_cue(lines, time)
        } else {
            None
        };
        let Some((index, offset)) = cue else {
            if self.handled.is_some() || self.current.is_some() {
                self.stop();
            }
            return;
        };
        let Some(line) = lines.get(index) else {
            return;
        };
        let key = (line.start.to_bits(), line.speaker);
        if self.handled == Some(key) {
            return;
        }
        self.current = None;
        self.handled = Some(key);
        if line.tag.trim().is_empty() {
            return;
        }
        let (start, speaker, tag) = (line.start, line.speaker, line.tag.clone());
        self.ensure_source(install, mod_dir);
        let Some((_, source)) = self.source.as_ref() else {
            return;
        };
        let Some((name, bytes)) = source.find(speaker, &tag) else {
            eprintln!("editor: cinematic speech: no file for tag `{tag}` (line at {start:.2} s)");
            return;
        };
        let samples = match self.samples(&name, &bytes) {
            Ok(samples) => samples,
            Err(error) => {
                eprintln!("editor: cinematic speech: {name}: {error}");
                self.note = Some(error);
                return;
            }
        };
        self.ensure_sink();
        let Some(sink) = self.sink.as_ref() else {
            eprintln!(
                "editor: cinematic speech: {name} line at {start:.2} s: no output device ({})",
                self.note.as_deref().unwrap_or("unknown")
            );
            return;
        };
        let format = sink.format();
        let per_second = f64::from(format.sample_rate) * f64::from(format.channels);
        let seconds = samples.len() as f64 / per_second.max(1.0);
        if let Some(line) = lines.get_mut(index) {
            line.audio_seconds = Some(seconds);
        }
        if offset >= seconds {
            return;
        }
        // Whole frames, so the channels stay in step.
        let channels = usize::from(format.channels).max(1);
        let at = (offset * f64::from(format.sample_rate)) as usize * channels;
        eprintln!(
            "editor: cinematic speech: {name} line at {start:.2} s, from {offset:.2} s of {seconds:.2} s, device {}",
            sink.name()
        );
        self.current = Some((samples, at));
        self.pump();
    }

    /// Hand the device the next block of the running line while it has room. Called once a
    /// frame; a sink that is a fifth of a second ahead is left alone.
    pub fn pump(&mut self) {
        let Some(sink) = self.sink.as_mut() else {
            return;
        };
        let format = sink.format();
        let ahead = (f64::from(format.sample_rate) * AHEAD) as u64;
        let block = ((f64::from(format.sample_rate) * BLOCK) as usize)
            .saturating_mul(usize::from(format.channels))
            .max(1);
        let mut current = self.current.take();
        if let Some((samples, at)) = current.as_mut() {
            for _ in 0..BLOCKS_PER_PUMP {
                if sink.queued_frames().unwrap_or(0) >= ahead || *at >= samples.len() {
                    break;
                }
                let end = at.saturating_add(block).min(samples.len());
                let Some(chunk) = samples.get(*at..end) else {
                    current = None;
                    break;
                };
                match sink.write(chunk) {
                    Ok(_) => *at = end,
                    Err(error) => {
                        self.note = Some(format!("the audio device refused a block: {error}"));
                        current = None;
                        break;
                    }
                }
            }
        }
        self.current = current.filter(|(samples, at)| *at < samples.len());
    }

    /// Whether a line is still being fed to the device.
    pub fn feeding(&self) -> bool {
        self.current.is_some()
    }

    /// Open the file source once per install and mod folder.
    fn ensure_source(&mut self, install: &str, mod_dir: Option<&Path>) {
        let key = (
            PathBuf::from(install.trim()),
            mod_dir.map(Path::to_path_buf),
        );
        if self.source.as_ref().is_some_and(|(have, _)| *have == key) {
            return;
        }
        let started = std::time::Instant::now();
        let source = Source::open(&key.0, key.1.as_deref());
        eprintln!(
            "editor: cinematic speech: {} mount{} opened in {:.2} s",
            source.mounts(),
            crate::ui::widgets::plural_suffix(source.mounts()),
            started.elapsed().as_secs_f64()
        );
        self.source = Some((key, source));
    }

    /// A line's samples in the sink's shape, decoded on first use.
    fn samples(&mut self, name: &str, bytes: &[u8]) -> Result<Arc<Vec<i16>>, String> {
        self.ensure_sink();
        if let Some(hit) = self.cache.get(name) {
            return hit.clone().ok_or_else(|| format!("{name} does not decode"));
        }
        let entry = match render(bytes, self.format) {
            Ok(samples) => Some(Arc::new(samples)),
            Err(error) => {
                self.note = Some(format!("{name}: {error}"));
                None
            }
        };
        self.cache.insert(name.to_string(), entry.clone());
        entry.ok_or_else(|| format!("{name} does not decode"))
    }

    /// Open the device, once. A device that does not open is a note: the scene view then plays
    /// no speech.
    fn ensure_sink(&mut self) {
        if self.sink.is_some() {
            return;
        }
        match sf_audio::device::open(self.format) {
            Ok(sink) => {
                self.format = sink.format();
                self.sink = Some(sink);
            }
            Err(error) => self.note = Some(format!("no audio output: {error}")),
        }
    }
}

/// Decode a speech payload and convert it to `format` (the shape the sink takes).
pub fn render(bytes: &[u8], format: OutputFormat) -> Result<Vec<i16>, String> {
    let audio = decode::decode(bytes).map_err(|error| error.to_string())?;
    let rendered = playback::render(&audio, &RenderOptions::plain(format))
        .map_err(|error| error.to_string())?;
    Ok(rendered.samples)
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;
    use sf_audio::sink::MemorySink;

    /// A 16-bit mono RIFF/WAVE with `frames` samples of a square wave.
    fn wav(sample_rate: u32, frames: usize) -> Vec<u8> {
        let data: Vec<u8> = (0..frames)
            .flat_map(|i| {
                let value: i16 = if (i / 8) % 2 == 0 { 8_000 } else { -8_000 };
                value.to_le_bytes()
            })
            .collect();
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36u32 + data.len() as u32).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes()); // PCM
        out.extend_from_slice(&1u16.to_le_bytes()); // mono
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&(sample_rate * 2).to_le_bytes()); // byte rate
        out.extend_from_slice(&2u16.to_le_bytes()); // block align
        out.extend_from_slice(&16u16.to_le_bytes()); // bits
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&data);
        out
    }

    fn line(start: f64, speaker: u32, tag: &str) -> Line {
        Line {
            start,
            speaker,
            text: "x".to_string(),
            tag: tag.to_string(),
            ..Line::default()
        }
    }

    /// A temp folder holding `sound/speech/<name>.wav`-named files the source reads loose.
    fn install_with(stem: &str, bytes: &[u8]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("editor-speech-{stem}-{}", std::process::id()));
        let speech = dir.join("sound").join("speech");
        std::fs::create_dir_all(&speech).unwrap();
        std::fs::write(speech.join(format!("{stem}.mp3")), bytes).unwrap();
        dir
    }

    /// Make `link` a junction to `target` (Windows; no privilege needed) or a symbolic link
    /// (elsewhere). `false` when the platform refuses, and the test says it skipped.
    fn make_dir_link(link: &Path, target: &Path) -> bool {
        let target = std::path::absolute(target).unwrap_or_else(|_| target.to_path_buf());
        #[cfg(windows)]
        {
            std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(link)
                .arg(&target)
                .output()
                .is_ok_and(|out| out.status.success())
        }
        #[cfg(not(windows))]
        {
            std::os::unix::fs::symlink(&target, link).is_ok()
        }
    }

    /// Remove a directory link itself, never what it points at.
    fn remove_dir_link(link: &Path) {
        #[cfg(windows)]
        let _ = std::fs::remove_dir(link);
        #[cfg(not(windows))]
        let _ = std::fs::remove_file(link);
    }

    /// A link in the mod that leads back into the sound tree is neither followed nor repeated:
    /// both media lists show each file once and return.
    #[test]
    fn a_media_walk_does_not_repeat_a_link_loop() {
        let base = std::env::temp_dir().join(format!("editor-media-loop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let mod_dir = base.join("mod");
        let speech = mod_dir.join("sound").join("speech");
        std::fs::create_dir_all(&speech).unwrap();
        std::fs::write(speech.join("a001.mp3"), b"x").unwrap();
        let link = speech.join("loop");
        if !make_dir_link(&link, &mod_dir.join("sound")) {
            eprintln!("skipped: the platform refused a directory link");
            return;
        }
        // The walk fields alone: no install is mounted and no corpus is read.
        let source = Source {
            mod_dir: Some(mod_dir.clone()),
            loose: Vec::new(),
            vfs: Vfs::new(),
            mounts: 0,
        };
        assert_eq!(source.speech_files(), ["sound/speech/a001.mp3"]);
        assert_eq!(source.sound_files(), ["sound/speech/a001.mp3"]);
        remove_dir_link(&link);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_line_is_decoded_and_converted_to_the_sink_shape() {
        let target = OutputFormat::new(48_000, 2).expect("a shape");
        let samples = render(&wav(8_000, 800), target).expect("the line decodes");
        // 0.1 s at 48 kHz, two channels.
        assert_eq!(samples.len(), 48_000 / 10 * 2);
        assert!(samples.iter().any(|sample| *sample != 0));
    }

    #[test]
    fn a_payload_that_is_not_audio_is_a_refusal_not_a_panic() {
        let target = OutputFormat::new(48_000, 2).expect("a shape");
        assert!(render(b"not audio at all", target).is_err());
    }

    #[test]
    fn a_stop_before_any_line_and_a_pump_without_a_device_are_no_ops() {
        let mut speech = Speech::new();
        speech.stop();
        speech.pump();
        // Nothing was asked to play, so no device was opened and no note was made.
        assert!(speech.note().is_none());
        assert!(speech.sink.is_none());
    }

    #[test]
    fn the_cue_is_the_line_the_playhead_is_in_and_its_offset() {
        let lines = vec![line(2.0, 1, "a"), line(5.0, 2, "b")];
        assert_eq!(speech_cue(&lines, 1.9), None);
        let (index, offset) = speech_cue(&lines, 2.5).unwrap();
        assert_eq!(index, 0);
        assert!((offset - 0.5).abs() < 1e-9);
        // Past the second line's start it is the second, from its own offset.
        let (index, offset) = speech_cue(&lines, 6.0).unwrap();
        assert_eq!(index, 1);
        assert!((offset - 1.0).abs() < 1e-9);
        // Lines listed out of order still pick the latest start.
        let lines = vec![line(5.0, 2, "b"), line(2.0, 1, "a")];
        assert_eq!(speech_cue(&lines, 6.0).unwrap().0, 0);
    }

    #[test]
    fn a_line_plays_from_its_offset_once_and_a_pause_or_mute_silences_it() {
        // One second of speech at 8 kHz mono, loose under a stand-in install.
        let install = install_with("darius001", &wav(8_000, 8_000));
        let format = OutputFormat::new(48_000, 2).unwrap();
        let mut speech = Speech::with_sink(Box::new(MemorySink::with_format(format)));
        let mut lines = vec![line(2.0, 3107, "Darius001")];
        let install_text = install.display().to_string();
        // Playing forward 0.25 s into the line: it starts from there and says how long it is.
        speech.follow(&mut lines, 2.25, true, &install_text, None);
        assert!(speech.feeding(), "{:?}", speech.note());
        let seconds = lines[0].audio_seconds.expect("the length is measured");
        assert!((seconds - 1.0).abs() < 0.01, "{seconds}");
        // The same frame again does not restart it.
        speech.follow(&mut lines, 2.26, true, &install_text, None);
        // A pause silences it, and playing again inside the line starts it again.
        speech.follow(&mut lines, 2.3, false, &install_text, None);
        assert!(!speech.feeding());
        speech.follow(&mut lines, 2.3, true, &install_text, None);
        assert!(speech.feeding());
        // A mute silences it and keeps it silent.
        speech.set_muted(true);
        assert!(!speech.feeding());
        speech.follow(&mut lines, 2.4, true, &install_text, None);
        assert!(!speech.feeding());
        // A playhead past the end of the voice starts nothing.
        speech.set_muted(false);
        speech.follow(&mut lines, 3.5, true, &install_text, None);
        assert!(!speech.feeding());
        let _ = std::fs::remove_dir_all(install);
    }

    #[test]
    fn a_line_with_no_file_is_a_log_line_and_silence() {
        let mut speech = Speech::with_sink(Box::new(MemorySink::with_format(
            OutputFormat::new(48_000, 2).unwrap(),
        )));
        let mut lines = vec![line(0.0, 5, "nothere001")];
        speech.follow(&mut lines, 0.5, true, "no-such-install", None);
        assert!(!speech.feeding());
        assert!(lines[0].audio_seconds.is_none());
    }

    #[test]
    fn a_recording_lands_in_the_speech_folder_both_speakers_fall_back_to() {
        // An NPC's line sits in the speech folder; the avatar's sex bank is tried first and the
        // same folder second (`0x005BEAC0`), so one imported file serves every speaker.
        assert_eq!(bank_dir(3107), "sound/speech");
        assert_eq!(bank_dir(0), "sound/speech/female");
        assert_eq!(
            speech_target("Darius001").unwrap(),
            "sound/speech/darius001.mp3"
        );
        assert_eq!(
            speech_target("darius001pc").unwrap(),
            "sound/speech/darius001pc.mp3"
        );
        // A tag that says where it lives is refused, not silently reduced to its last part; nor is
        // a name Windows cannot store.
        for bad in [
            "voice/take",
            "voice\\take",
            "C:take",
            "take*1",
            "take?",
            "take\"1",
            "take<1",
            "take>1",
            "take|1",
            "..",
            "take..1",
            "take.",
            "take ",
            "con",
            "NUL",
            "aux",
            "com1",
            "lpt9",
            "prn.txt",
        ] {
            assert!(speech_target(bad).is_err(), "`{bad}` was accepted as a tag");
        }
        assert!(speech_target("   ").is_err());
        // A display name or an extension is still fine: the tag is a plain stem.
        assert_eq!(
            speech_target("Take 2.mp3").unwrap(),
            "sound/speech/take 2.mp3"
        );
    }

    /// The import refuses a container the engine does not look for, and writes an MP3 to the
    /// speech file of the line's tag; the scene view's own lookup finds it afterwards. A take the
    /// mod already holds is refused until the caller says to overwrite it.
    #[test]
    fn only_an_mp3_becomes_a_speech_file_and_the_lookup_finds_it() {
        let dir = std::env::temp_dir().join(format!("editor-speech-import-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mod_dir = dir.join("mod");
        std::fs::create_dir_all(&dir).unwrap();
        // A WAV decodes, but the engine reads `<bank>/<tag>.mp3` only: refused, nothing written.
        let take = dir.join("take.wav");
        std::fs::write(&take, wav(22_050, 2_205)).unwrap();
        let error = import_recording(&mod_dir, &take, "TakeOne", false).expect_err("a wav");
        assert!(error.contains("sound/speech/<tag>.mp3"), "{error}");
        assert!(
            !mod_dir.exists() || std::fs::read_dir(&mod_dir).unwrap().next().is_none(),
            "a refused import writes nothing"
        );

        // A shipped MP3 (the corpus's own speech) imports under the line's tag.
        let Some(corpus) = std::env::var_os("SPELLFORCE_CORPUS").filter(|value| !value.is_empty())
        else {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        };
        let speech_dir = PathBuf::from(corpus).join("sound").join("speech");
        let Some(source) = std::fs::read_dir(&speech_dir).ok().and_then(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .find(|path| path.extension().is_some_and(|ext| ext == "mp3"))
        }) else {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        };
        let imported =
            import_recording(&mod_dir, &source, "ModLine001", false).expect("the mp3 imports");
        assert_eq!(imported.target, "sound/speech/modline001.mp3");
        assert_eq!(imported.tag, "modline001");
        assert_eq!(imported.info.format, sf_audio::decode::AudioFormat::Mp3);
        assert!(mod_dir.join("sound/speech/modline001.mp3").is_file());
        // A second take under the same tag is refused, and the file keeps its bytes; `overwrite`
        // replaces it.
        let first = std::fs::read(mod_dir.join("sound/speech/modline001.mp3")).unwrap();
        let error = import_recording(&mod_dir, &source, "ModLine001", false)
            .expect_err("the take is already there");
        assert!(error.contains("already in this mod"), "{error}");
        assert_eq!(
            std::fs::read(mod_dir.join("sound/speech/modline001.mp3")).unwrap(),
            first
        );
        let replaced = import_recording(&mod_dir, &source, "ModLine001", true)
            .expect("overwrite replaces the take");
        assert_eq!(replaced.target, "sound/speech/modline001.mp3");
        // The line's own lookup (the scene view's `Source`) resolves the tag for an npc and for
        // the avatar alike: the plain folder is the avatar's second candidate.
        let lookup = Source::open(Path::new(""), Some(&mod_dir));
        for speaker in [3107, 0] {
            let (name, bytes) = lookup
                .find(speaker, "ModLine001")
                .expect("the file is found");
            assert_eq!(name, "sound/speech/modline001.mp3");
            assert!(!bytes.is_empty());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
