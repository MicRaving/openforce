// SPDX-License-Identifier: GPL-3.0-or-later
//! sf2-audio - SpellForce 2's sound, as data: the XML sound sets and the tables around them.
//!
//! Everything the game plays besides speech and music is named by an XML under `<layer>/sound/`:
//! a figure's footsteps and combat grunts (`characterSoundSet`), an effect's one-shot
//! (`fxSoundSet`), a weapon impact (`weaponSoundSet`), a region's ambience (`atmoSet`) and the
//! acknowledgement lines (`acknowledgements`). Three global files carry the volume multipliers
//! (`config.xml`), the music cross-fade durations (`crossfadedurationtable.xml`) and the safe
//! start points inside a music track (`trackskipinpoints.xml`).
//!
//! This crate **reads** those files and resolves what they name. It types every element, keeps
//! every variant whole, reports an element or a document it cannot read instead of dropping it,
//! and resolves each variant path through the install's PAK overlay ([`SoundPath::resolve`]).
//!
//! Speech is the one kind that is not a sound set: a dialog tag names a voice file directly
//! (`speech/[male|female/]<tag>.mp3`, `src: 0x00642090 [decomp]`), and the line's length and the
//! one-voice rule are engine rules rather than data. [`speech`] resolves and decodes a tag, builds
//! the [`sf_sound::PlayRequest`] the mixer takes, and keeps the one-voice queue as a pure
//! scheduler the app drives (`SF2-AUDIO-SPEECH-PATH`, `-PLAY`, `-ONE-VOICE`).
//!
//! A cutscene line is said by a **short** text tag (`Bor0`), not the tag its voice file is named
//! after: [`cutscene`] reads the map's `dialog\cutscenetext.lua` as data and turns the entry's
//! group, take and speaker into `p<map>_cut_<group>_t<take>_<speaker>.mp3` (the 9050 key in lower
//! case; `SF2-AUDIO-SPEECH-CUTSCENE`).
//!
//! Mixing, selection and fading for the other kinds belong to the cast lane
//! (`docs/spec/SF2-AUDIO.md`). [`ambience`] is here: the map's chunk-1010 zones, the world's
//! day/night pair and the weighted pick, which turns a listener position and a day fraction into
//! one `atmoSet` and the [`sf_sound::PlayRequest`] that plays it (`SF2-AUDIO-ATMO-DEFAULT`,
//! `SF2-AUDIO-ATMO-ZONE`). [`music`] is here too: chunk `1000`'s track pair and chunk `1011`'s
//! zones, the fight/death/menu/credits tracks, the cross-fade table and the [`music::Director`]
//! the window drives (`SF2-AUDIO-MUSIC-*`).
//!
//! ```no_run
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! let installs = sf2_pak::Installs::from_env();
//! let mount = installs.open(sf2_pak::Product::Gold)?;
//! let library = sf2_audio::SoundLibrary::read(mount.mount());
//! println!("{} figure sets, {} effect sets", library.figures.len(), library.fx.len());
//! for (path, failure) in &library.failed {
//!     println!("{path}: {failure}");
//! }
//! # Ok(())
//! # }
//! ```
//!
//! # Sources
//!
//! The rules below are read from the Gold executable and from the shipped files; each one is an
//! entry of `docs/spec/SF2-AUDIO.md` with its `src:` or `[data]` line. The readers the spec names:
//! `src: 0x007807F0 [decomp]` (`characterSoundSet`), `src: 0x00741180 [decomp]` (`weaponSoundSet`),
//! `src: 0x0077DBA0 [decomp]` (`atmoSet`), `src: 0x00782460 [decomp]` (`acknowledgements`),
//! `src: 0x0073AE40 [decomp]` (the animation-job cross-fade table),
//! `src: 0x00495DE0 [decomp]` (`trackSkipInPoints`), `src: 0x00535550 [decomp]` (`config.xml`)
//! and `src: 0x0073FE90 [decomp]` (a figure's fallback set). Speech: `src: 0x00642090 [decomp]`
//! (the tag's file), `src: 0x00642E10 [decomp]` (one voice, the length, the half second) and
//! `src: 0x00468170`/`0x00468270 [decomp]` (the 0.1 s latch).
//!
//! # What a set is, and what it is not
//!
//! A set names audio files and the numbers to place them in the world with (falloff endpoints,
//! volume, weight). The curve between the falloff endpoints belongs to the Miles provider the
//! original linked and is not recovered; OpenForce keeps its own attenuation between the data's
//! endpoints (the same conclusion as SpellForce 1's `D19`/`E-18`).

pub mod ambience;
pub mod bus;
pub mod cutscene;
pub mod music;
pub mod sets;
pub mod speech;

pub use ambience::{
    bed_request, inside_span, pick, pick_variant, total_weight, voice_request, world_side,
    Ambience, AmbienceError, Candidate, Selection, Side, ZoneShape, NIGHT_ENDS_HOUR,
    NIGHT_STARTS_HOUR, WORLD_CHUNK, ZONES_CHUNK,
};
pub use bus::{
    CrossFadeDurations, JobCrossFade, JobCrossFades, SoundCategory, SoundVolumeConfig, VolumeKind,
};
pub use cutscene::{
    map_prefix, script_key, text_key, voice_stem, CutsceneLine, CutsceneText, CUTSCENE_INFIX,
    CUTSCENE_TEXT_FILE,
};
pub use music::{
    credits_track, death_track, fight_track, fighting, gain, layer_of, menu_track, pair_of, slots,
    world_plays, Change, Director, Fighting, Frame, Layer, Music, MusicError, Pair, Playing, Team,
    ADDON_BATTLE_TRACK, ADDON_COMBAT_TRACKS, ADDON_CREDITS_TRACK, ADDON_MENU_TRACK,
    BATTLE_COUNT_PRODUCT, BATTLE_TRACKS, COMBAT_MIN_ENEMY_COUNT, COMBAT_TRACKS, CREDITS_TRACK,
    DEATH_SILENT_KIND, DEATH_TRACK, DEFAULT_FADE_MS, DUCK_GAIN, FIGHT_COOLDOWN_SECONDS,
    FIGHT_MIN_COUNTS, LAYER_SLOTS, MENU_TRACK, NIGHT_FROM_HOUR, NIGHT_UNTIL_HOUR, STOP_FADE_MS,
};
pub use sets::{
    parse_f32, AckEntry, AckSet, AckSetKind, AckType, Acknowledgements, Animation, AtmoSet,
    AtmoVariant, CharacterSoundSet, Error, FxSoundSet, Keyframe, Node, Scanner, SkipTrack, Tag,
    Token, TrackSkipPoints, Variant, WeaponAction, WeaponMaterial, WeaponRecord, WeaponSoundSet,
    DEFAULT_MAX_FALLOFF, DEFAULT_MIN_FALLOFF, DEFAULT_PITCH, DEFAULT_VOLUME, MAX_DEPTH, MAX_NODES,
    MAX_TOKENS, WEAPON_MATERIALS,
};
pub use speech::{
    installed_language, latch_ticks, no_clip_ticks, play_request, render_line, Latch, Sex,
    SpeechLine, SpeechResolver, SpeechScheduler, COMPANION_EXTENSION, LINE_TAIL_SECONDS,
    NO_CLIP_SECONDS, SPEECH_EXTENSION, TICKS_PER_SECOND,
};

use std::collections::BTreeMap;

/// A path to one audio file, exactly as a set writes it: `./`-prefixed or bare, `/`-separated and
/// relative to the install root (`[data]`, SF2-AUDIO-SETS-PATH).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SoundPath(String);

impl SoundPath {
    /// Take a path verbatim from a set.
    #[must_use]
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    /// The path as the data spells it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The mount's lookup key for this path: a leading `./` or `.\` dropped, `/` turned into `\`,
    /// lower case. That is exactly the key shape [`sf2_pak::Mount::keys`] reports, and the one
    /// form [`sf2_pak::Mount::source`] would miss for the 4,480 of Gold's variant paths that start
    /// with `./` (SF2-AUDIO-SETS-PATH).
    #[must_use]
    pub fn key(&self) -> String {
        let mut key = self.0.replace('/', "\\");
        while let Some(rest) = key.strip_prefix(".\\") {
            key = rest.to_string();
        }
        key.to_ascii_lowercase()
    }

    /// Whether the path names an audio payload this crate's sets use (`.wav` or `.mp3`).
    #[must_use]
    pub fn is_audio(&self) -> bool {
        let key = self.key();
        key.ends_with(".wav") || key.ends_with(".mp3")
    }

    /// Resolve the path against an install: the loose file first, then the PAK overlay - the
    /// order the engine searches in (`SF2-PAK-MOUNT`).
    #[must_use]
    pub fn resolve<'m>(&self, mount: &'m sf2_pak::Mount) -> Option<sf2_pak::Source<'m>> {
        mount.source(&self.key())
    }
}

/// The root element of a document, without reading the rest of it: the readers dispatch on it,
/// and a file this crate does not type is reported by it rather than skipped silently.
#[must_use]
pub fn root_element(bytes: &[u8]) -> Option<String> {
    let mut scanner = sets::Scanner::new(bytes);
    loop {
        match scanner.next_token()? {
            sets::Token::Tag(tag) if !tag.close => return Some(tag.name),
            sets::Token::Tag(_) | sets::Token::Text(_) | sets::Token::Unknown(_) => {}
        }
    }
}

/// Every sound document of one install, read and typed: the corpus view the later lanes look a
/// set up in.
///
/// The maps are keyed by the install-relative path in mount order, so a later layer's file is the
/// one a path resolves to. A document that fails to read lands in [`failed`](Self::failed) with
/// its reason; one whose root this crate does not type (the speech `language.xml`) lands in
/// [`other`](Self::other) with its root element. Nothing is dropped and nothing is guessed.
#[derive(Debug, Default)]
pub struct SoundLibrary {
    /// `<layer>/sound/**/fxSoundSet` documents, by path.
    pub fx: BTreeMap<String, FxSoundSet>,
    /// `<layer>/sound/figure_*.xml` documents, by path.
    pub figures: BTreeMap<String, CharacterSoundSet>,
    /// `<layer>/sound/00_atmoset_*.xml` documents, by path.
    pub atmos: BTreeMap<String, sets::AtmoSet>,
    /// `weaponSoundSet` documents in layer order (Gold ships `base/sound/weapons.xml`).
    pub weapons: Vec<(String, WeaponSoundSet)>,
    /// `acknowledgements` documents in layer order; the engine reads `base/sound` then
    /// `addon1/sound` (`src: 0x007830F0 [decomp]`).
    pub acknowledgements: Vec<(String, Acknowledgements)>,
    /// `trackSkipInPoints` documents in layer order.
    pub track_skip: Vec<(String, TrackSkipPoints)>,
    /// `soundVolume` documents in layer order (Gold: `base/sound/config.xml`).
    pub volume: Vec<(String, SoundVolumeConfig)>,
    /// The music categories' cross-fade table (`base/sound/crossfadedurationtable.xml`).
    pub crossfade: Vec<(String, CrossFadeDurations)>,
    /// The animation jobs' cross-fade table (`base/data/crossfadedurationtable.xml`).
    pub job_crossfade: Vec<(String, JobCrossFades)>,
    /// Documents this crate does not type: path and root element.
    pub other: Vec<(String, String)>,
    /// Documents that did not read: path and the reason.
    pub failed: Vec<(String, String)>,
}

impl SoundLibrary {
    /// Read every sound document of the install the mount covers: the mounted archives' XMLs in
    /// mount order, then the loose tree on top - the engine opens the real file first
    /// (`SF2-PAK-MOUNT`), so a loose set replaces the archive's.
    #[must_use]
    pub fn read(mount: &sf2_pak::Mount) -> Self {
        let mut library = Self::default();
        for key in mount.keys() {
            if !is_sound_document(key) {
                continue;
            }
            let path = key.to_string();
            match mount.read(key) {
                Ok(bytes) => library.add(path, &bytes),
                Err(error) => library.failed.push((path, error.to_string())),
            }
        }
        if let Some(root) = mount.loose_root() {
            let mut loose = Vec::new();
            collect_loose(root, root, 0, &mut loose);
            loose.sort();
            for (path, file) in loose {
                match std::fs::read(&file) {
                    Ok(bytes) => library.add(path, &bytes),
                    Err(error) => library.failed.push((path, error.to_string())),
                }
            }
        }
        // The per-file tables are read in layer order, not in path order: the engine reads `base`
        // and then each add-on on top of it (`SF2-ADDONS-LAYER-SLOTS`), so a consumer that takes
        // the last record of a path takes the layer's override.
        library
            .weapons
            .sort_by_key(|(path, _)| (layer_rank(path), path.clone()));
        library
            .acknowledgements
            .sort_by_key(|(path, _)| (layer_rank(path), path.clone()));
        library
            .track_skip
            .sort_by_key(|(path, _)| (layer_rank(path), path.clone()));
        library
            .volume
            .sort_by_key(|(path, _)| (layer_rank(path), path.clone()));
        library
            .crossfade
            .sort_by_key(|(path, _)| (layer_rank(path), path.clone()));
        library
            .job_crossfade
            .sort_by_key(|(path, _)| (layer_rank(path), path.clone()));
        library
    }

    /// Read one document into the right field. The path decides the two cross-fade files, whose
    /// root element and attribute vocabulary are the same name but different tables
    /// (SF2-AUDIO-XFADE).
    fn add(&mut self, path: String, bytes: &[u8]) {
        let Some(root) = root_element(bytes) else {
            self.failed.push((path, "no root element".to_string()));
            return;
        };
        let lower = path.to_ascii_lowercase();
        let outcome: Result<(), Error> = match root.as_str() {
            "fxSoundSet" => sets::read_fx(bytes).map(|set| {
                self.fx.insert(path.clone(), set);
            }),
            "characterSoundSet" => sets::read_character(bytes).map(|set| {
                self.figures.insert(path.clone(), set);
            }),
            "atmoSet" => sets::read_atmo(bytes).map(|set| {
                self.atmos.insert(path.clone(), set);
            }),
            "weaponSoundSet" => sets::read_weapon(bytes).map(|set| {
                self.weapons.push((path.clone(), set));
            }),
            "acknowledgements" => sets::read_acknowledgements(bytes).map(|set| {
                self.acknowledgements.push((path.clone(), set));
            }),
            "trackSkipInPoints" => sets::read_track_skip(bytes).map(|set| {
                self.track_skip.push((path.clone(), set));
            }),
            "soundVolume" => bus::read_sound_volume(bytes).map(|set| {
                self.volume.push((path.clone(), set));
            }),
            "crossFadeTable" if lower.contains("\\sound\\") => {
                bus::read_cross_fade_durations(bytes).map(|set| {
                    self.crossfade.push((path.clone(), set));
                })
            }
            "crossFadeTable" => bus::read_job_cross_fades(bytes).map(|set| {
                self.job_crossfade.push((path.clone(), set));
            }),
            _ => {
                self.other.push((path, root));
                return;
            }
        };
        if let Err(error) = outcome {
            self.failed.push((path, error.to_string()));
        }
    }

    /// The figure sets a path in the mount carries, e.g. `base/sound/figure_human_worker.xml`
    /// (the engine's own fallback when a figure names no set, SF2-AUDIO-SETS-FALLBACK).
    #[must_use]
    pub fn figure(&self, path: &str) -> Option<&CharacterSoundSet> {
        let key = SoundPath::new(path).key();
        self.figures
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(&key))
            .map(|(_, set)| set)
    }

    /// The atmosphere set a map zone's path names, e.g. `base/sound/00_atmoset_lake.xml`
    /// (`SF2-AUDIO-ATMO-ZONE`).
    #[must_use]
    pub fn atmo(&self, path: &str) -> Option<&AtmoSet> {
        let key = SoundPath::new(path).key();
        self.atmos
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(&key))
            .map(|(_, set)| set)
    }
}

/// Whether a mount key is a document this crate reads: an XML under a layer's `sound/` tree, plus
/// the one table that lives under `data/` (`base/data/crossfadedurationtable.xml`,
/// `src: 0x0073B3E0 [decomp]` names it).
fn is_sound_document(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    if !lower.ends_with(".xml") {
        return false;
    }
    lower.contains("\\sound\\") || lower == "base\\data\\crossfadedurationtable.xml"
}

/// The layer slot of a document's path (`SF2-ADDONS-LAYER-SLOTS`): `base` first, then the add-ons
/// in slot order, then the user mod and the DLC. Only the order the tables are read in uses it.
fn layer_rank(path: &str) -> u8 {
    let first = path.split('\\').next().unwrap_or_default();
    match first.to_ascii_lowercase().as_str() {
        "base" => 0,
        "addon1" => 1,
        "addon2" => 2,
        "addon3" => 3,
        "mod" => 4,
        "dlc" => 5,
        _ => 6,
    }
}

/// Deepest folder nesting the loose walk visits (an install's sound files sit three levels down).
const LOOSE_MAX_DEPTH: usize = 8;
/// Most files the loose walk looks at (Gold's loose tree is 4,010 files).
const LOOSE_MAX_FILES: usize = 1 << 16;

/// Collect the loose sound documents under an install root: `(install-relative key, path)`.
fn collect_loose(
    root: &std::path::Path,
    dir: &std::path::Path,
    depth: usize,
    out: &mut Vec<(String, std::path::PathBuf)>,
) {
    if depth > LOOSE_MAX_DEPTH || out.len() >= LOOSE_MAX_FILES {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_loose(root, &path, depth + 1, out);
            continue;
        }
        let relative = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('/', "\\");
        if is_sound_document(&relative) {
            out.push((relative.to_ascii_lowercase(), path));
        }
        if out.len() >= LOOSE_MAX_FILES {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dot_slash_path_becomes_the_mount_key() {
        let path = SoundPath::new("./base/sound/02_units/Step_Light1.wav");
        assert_eq!(path.key(), "base\\sound\\02_units\\step_light1.wav");
        assert!(path.is_audio());
        assert_eq!(
            SoundPath::new("base/sound/08_acks/x.mp3").key(),
            "base\\sound\\08_acks\\x.mp3"
        );
        assert_eq!(
            SoundPath::new("base\\sound\\a.wav").key(),
            "base\\sound\\a.wav"
        );
        assert!(!SoundPath::new("base/sound/a.txt").is_audio());
    }

    #[test]
    fn the_root_element_is_the_first_open_tag() {
        assert_eq!(
            root_element(b"<?xml version=\"1.0\"?><!-- c --><fxSoundSet></fxSoundSet>"),
            Some("fxSoundSet".to_string())
        );
        assert_eq!(
            root_element(b"\n\t<atmoSet volume=\"1\"/>"),
            Some("atmoSet".to_string())
        );
        assert_eq!(root_element(b""), None);
        assert_eq!(root_element(b"<"), None);
    }

    #[test]
    fn only_sound_documents_are_selected() {
        assert!(is_sound_document("base\\sound\\weapons.xml"));
        assert!(is_sound_document("addon1\\sound\\acknowledgement.xml"));
        assert!(is_sound_document("base\\data\\crossfadedurationtable.xml"));
        assert!(!is_sound_document("base\\sound\\speech\\einar.mp3"));
        assert!(!is_sound_document("base\\data\\abilityparameters.xml"));
    }
}
