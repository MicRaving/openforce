// SPDX-License-Identifier: GPL-3.0-or-later
//! Cue resolution: how the shipped game names an audio cue, and where that name is looked up.
//!
//! # The rule, established from the game's own files
//!
//! A cue is named by a **stem** — a file base name with no directory and (usually) no extension.
//! The engine resolves it by one of five rules, each attested in the shipped scripts and the
//! shipped tree (see the per-variant docs on [`CueKind`]). The naming is *not* a guess: the
//! shipped `script\DrwSound.lua` contains the resolution function itself,
//!
//! ```lua
//! function GetSoundFile(file)                    -- DrwSound.lua:929-935
//!     if Find(file, %BattleSounds) then
//!         return "sound\\speech\\battle\\" .. file .. ".wav"
//!     end
//!     return "sound\\" .. file .. ".wav"
//! end
//! ```
//!
//! with `BattleSounds` the union of the `sound\speech\battle\*` directory listing and the lines of
//! `sound\speech\battle\sounds.txt` (`DrwSound.lua:924-927`). The other rules are named in
//! [`CueKind`] and measured by [`census_cues`]. The sixth, [`CueKind::SpeechPc`], is the
//! **player-character** voice bank: the `Answer`/`OfferAnswer` tag of a dialogue
//! (`Answer{Tag = "darius001PC", ...}`) is recorded under `sound/speech/{female,male}/`, not
//! under `sound/speech/` — the shipped `sf10.pak` holds `sound\speech\female\darius001pc.mp3`
//! and `sound\speech\male\darius001pc.mp3` and holds `darius001` (the NPC's line) at
//! `sound\speech\`. See [`crate::speech`] for the bank model, the language rule and the census.
//!
//! # The lookup goes through the mount, never a loose-tree path join
//!
//! The installed game's names are not stored plainly in the archives: every PAK entry name is
//! obfuscated, and `segassem\hceeps\dnuos` decodes to `sound\speech\messages`
//! (`knowledge\CURRENT\10_FILE_FORMATS.md` §7.3). So a resolver that joins a loose path is not
//! resolving what the running game mounted. Every lookup here goes through [`sf_io::vfs::Vfs`],
//! the same case-folded view every other resource uses, which means **a later mount wins**: a mod
//! whose `assets.pak` carries `sound\ui_default_click.wav` shadows the base copy exactly as it
//! shadows every other resource (`crates\sf-io\src\vfs.rs` module docs). The rewrite records the
//! same design and the same reason (`rewrite\src\audio\include\sfr\audio\vfs_audio_assets.hpp`).
//!
//! # What is NOT here
//!
//! Variant selection is the caller's: a logical cue in `DrwSound.lua` maps to a *list* of files
//! and `SndPlayDrw` picks one at random (`SndSystemInit.lua:506-510`). This module resolves one
//! file reference at a time and never picks a variant, so the same request always answers the
//! same path. Nor is a *logical* cue name (`spell_cast_fire`) resolved here — that mapping lives
//! in a Lua table and belongs to the script layer; what this module owns is the name → path rule.

use std::collections::BTreeSet;

use sf_core::error::{Error, ErrorKind, R};
use sf_io::vfs::Vfs;

use crate::decode::{self, DecodedAudio};
use crate::playback::MAX_CUE_BYTES;

/// The most stems one `sounds.txt` will contribute — a bounded read of a file we did not write
/// (`AGENTS.md`, rule "No panics on input").
pub const MAX_BATTLE_SOUNDS: usize = 65_536;

/// The most references one census will resolve.
pub const MAX_CENSUS_REFS: usize = 200_000;

/// Which shipped name space a cue belongs to; each has its own path rule.
///
/// Every variant is established from a shipped file, and the citation is the evidence:
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CueKind {
    /// A Drw/effect/animation sample: `sound/<stem>.wav`, or `sound/speech/battle/<stem>.wav`
    /// when the stem is a battle sound. `script\DrwSound.lua:929-935` (`GetSoundFile`).
    Sample,
    /// An environmental sample registered with `EnvSoundCol:AttachSound("<stem>", ...)`:
    /// `sound/<stem>.wav`. `script\SndEnvSounds.lua`; the rewrite's own parser agrees
    /// (`rewrite\src\audio\src\trigger_inventory.cpp:331`).
    Environment,
    /// A UI sample: the stored name already carries its extension, and the path is
    /// `sound/<file>`. `SndSystemInit.lua:479-490` (`SndPlayUi`) over `SndAddUiSample` in
    /// `SndTracks.lua`.
    Ui,
    /// A streaming music track: `sound/<stem>.mp3`. `script\SndTracks.lua` (`SndAddTrack{File=...}`).
    Stream,
    /// A character-speech tag (`Say`/`CutSceneSay`/`Outcry`/`SetInfoText` `Tag=`):
    /// `sound/speech/<tag>.mp3`. The tag is matched case-insensitively.
    Speech,
    /// A **player-character** speech tag — the `Answer`/`OfferAnswer` lines of a dialogue, whose
    /// shipped tag ends in `PC` (`Answer{Tag = "darius001PC", ...}`), and the cutscene/outcry
    /// lines spoken by the avatar (`cs01maincharp101_001`, `outcrymaincharswd001`). They are
    /// recorded in the two **PC voice banks**, `sound/speech/female/<tag>.mp3` and
    /// `sound/speech/male/<tag>.mp3`; the bank is the avatar's gender. `GdsDialogSystem.lua:193-220`
    /// (`Answer`/`OfferAnswer` carry the tag into `CGdsTalk:AddAnswer`), and the shipped layout:
    /// `sf10.pak` holds `sound\speech\female\darius001pc.mp3` and
    /// `sound\speech\male\darius001pc.mp3`, and holds `darius001` (the NPC line) at
    /// `sound\speech\`. See [`crate::speech`] for the bank and language model.
    SpeechPc,
    /// A name in the shipped **`messages`** bank: `sound/speech/messages/<name>.mp3`. The *bank
    /// path* is measured (`sf10.pak` holds 840 such entries, `sf23.pak` 186, `sf33.pak` 390; the
    /// loose tree holds 1,230), but **what produces the name is not established**: no shipped
    /// script names one (0 of the 9,842 distinct dialogue tags over all five call kinds), and no
    /// file in the installation references one (22,292 non-asset files scanned; the only hits are
    /// two modding ReadMes naming the directory, not a file). See
    /// [`crate::speech`] §"the `messages` bank".
    SpeechMessage,
}

impl CueKind {
    /// The label a report or a census prints.
    pub fn label(&self) -> &'static str {
        match self {
            CueKind::Sample => "sample",
            CueKind::Environment => "environment",
            CueKind::Ui => "ui",
            CueKind::Stream => "stream",
            CueKind::Speech => "speech",
            CueKind::SpeechPc => "speech_pc",
            CueKind::SpeechMessage => "speech_message",
        }
    }

    /// The `CueKind` an argument names, or `None`. Kept beside [`CueKind::label`] so a front can
    /// round-trip the label without a second table.
    pub fn from_label(label: &str) -> Option<Self> {
        match label.trim().to_ascii_lowercase().as_str() {
            "sample" => Some(CueKind::Sample),
            "environment" | "env" => Some(CueKind::Environment),
            "ui" => Some(CueKind::Ui),
            "stream" | "music" => Some(CueKind::Stream),
            "speech" => Some(CueKind::Speech),
            "speech_pc" | "speech-pc" | "pc" => Some(CueKind::SpeechPc),
            "speech_message" | "message" | "messages" => Some(CueKind::SpeechMessage),
            _ => None,
        }
    }
}

/// The stems the engine treats as battle sounds, and therefore looks up under
/// `sound/speech/battle/` rather than `sound/` (`DrwSound.lua:924-935`). The engine builds this
/// set live from the directory listing plus `sounds.txt`; here it is a value the caller builds
/// from the mount ([`BattleSounds::from_mount`]) or from that file's text
/// ([`BattleSounds::from_sounds_txt`]).
#[derive(Clone, Debug, Default)]
pub struct BattleSounds {
    stems: BTreeSet<String>,
}

impl BattleSounds {
    /// An empty set: every sample resolves under `sound/`.
    pub fn empty() -> Self {
        Self::default()
    }

    /// Add one stem (any extension is stripped, the case is folded).
    pub fn insert(&mut self, stem: &str) {
        if self.stems.len() >= MAX_BATTLE_SOUNDS {
            return;
        }
        if let Some(s) = stem_of(stem) {
            self.stems.insert(s);
        }
    }

    /// Whether a stem is a battle sound.
    pub fn contains(&self, stem: &str) -> bool {
        match stem_of(stem) {
            Some(s) => self.stems.contains(&s),
            None => false,
        }
    }

    /// How many stems the set holds.
    pub fn len(&self) -> usize {
        self.stems.len()
    }

    /// Whether the set is empty.
    pub fn is_empty(&self) -> bool {
        self.stems.is_empty()
    }

    /// Every stem under `sound/speech/battle/` in the mount (`DrwSound.lua:924`,
    /// `dir_readdirectory("sound\\speech\\battle\\*.*")`).
    pub fn from_mount(vfs: &Vfs) -> Self {
        let mut set = Self::empty();
        for key in vfs.keys() {
            if let Some(rest) = key.strip_prefix("sound/speech/battle/") {
                if !rest.contains('/') {
                    set.insert(rest);
                }
            }
        }
        set
    }

    /// Every line of a `sounds.txt` (`DrwSound.lua:925`, `readfile("sound\\speech\\battle\\
    /// sounds.txt")`). Blank lines are skipped; the count is bounded by [`MAX_BATTLE_SOUNDS`].
    pub fn from_sounds_txt(text: &str) -> Self {
        let mut set = Self::empty();
        for line in text.lines() {
            set.insert(line.trim());
        }
        set
    }
}

/// The engine's candidate virtual paths for a cue name, in lookup order.
///
/// This is the rule itself, split out from the mount so a census can ask "what *would* this
/// resolve to" without a mount. Paths are lower-case and `/`-separated — the normalised form
/// [`Vfs`] compares in. An empty or whitespace-only name yields no candidates.
pub fn cue_candidates(kind: CueKind, name: &str, battle: &BattleSounds) -> Vec<String> {
    // A UI name already carries its extension (`SndAddUiSample(..., "ui_default_click.wav")`), so
    // the UI rule keeps the leaf whole; every other rule builds the name from a bare stem.
    if kind == CueKind::Ui {
        return match leaf_of(name) {
            Some(leaf) => vec![format!("sound/{leaf}")],
            None => Vec::new(),
        };
    }
    let Some(stem) = stem_of(name) else {
        return Vec::new();
    };
    match kind {
        CueKind::Sample => {
            if battle.contains(&stem) {
                vec![format!("sound/speech/battle/{stem}.wav")]
            } else {
                vec![format!("sound/{stem}.wav")]
            }
        }
        CueKind::Environment => vec![format!("sound/{stem}.wav")],
        CueKind::Ui => Vec::new(), // handled above
        CueKind::Stream => vec![format!("sound/{stem}.mp3")],
        CueKind::Speech => vec![format!("sound/speech/{stem}.mp3")],
        // The two PC voice banks, in a fixed, documented order. Both carry the same file names
        // in the shipped data (2,367 vs 2,371 of 2,786 distinct tags; 26 names differ), so the
        // order decides which *recording* serves a tag that both banks carry, and a tag that
        // only one bank carries is found through that bank's candidate. The engine picks the
        // bank by the avatar's gender (`crate::speech`); a caller that knows the gender should
        // ask for that bank first rather than rely on this order.
        CueKind::SpeechPc => vec![
            format!("sound/speech/female/{stem}.mp3"),
            format!("sound/speech/male/{stem}.mp3"),
        ],
        CueKind::SpeechMessage => vec![format!("sound/speech/messages/{stem}.mp3")],
    }
}

/// A cue that resolved to a shipped entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedCue {
    /// Which rule resolved it.
    pub kind: CueKind,
    /// The name the caller asked for, as given (the engine's spelling).
    pub name: String,
    /// The normalised virtual path that served it.
    pub virtual_path: String,
    /// The id of the mount that serves the key. Because a later mount wins, a mod mount that
    /// carries the same key has a higher id than the base it shadows — see [`shadowed`].
    pub mount_id: Option<u32>,
    /// The stored size in bytes, when the mount can know it without a read.
    pub stored_len: Option<u64>,
}

/// Resolve one cue name through the mount. A miss is a clean `Err` naming the cue, its kind and
/// the paths tried — never a panic and never a silent empty answer.
pub fn resolve_cue(vfs: &Vfs, kind: CueKind, name: &str, battle: &BattleSounds) -> R<ResolvedCue> {
    let candidates = cue_candidates(kind, name, battle);
    resolve_candidates(vfs, kind, name, &candidates)
}

/// Resolve a cue from an explicit candidate list — the shared body of [`resolve_cue`], exposed so
/// a caller whose own rule is not one of [`cue_candidates`] (the speech banks, whose path carries
/// a bank directory) resolves through the same lookup and the same refusal text.
pub fn resolve_candidates(
    vfs: &Vfs,
    kind: CueKind,
    name: &str,
    candidates: &[String],
) -> R<ResolvedCue> {
    if candidates.is_empty() {
        return Err(Error::new(ErrorKind::Schema).context(format!(
            "cue: {} has an empty {} name",
            kind.label(),
            name.trim()
        )));
    }
    for path in candidates {
        // A converted .opus beside the original .mp3 wins (audio-r48); with no converted file
        // mounted the lookup is exactly the original one.
        let converted = opus_twin(path);
        // (The twin is a candidate expected to miss: the read audit logs only the final answer.)
        let found = converted
            .as_deref()
            .and_then(|p| vfs.resolve_probe(p))
            .or_else(|| vfs.resolve_probe(path));
        vfs.audit(path, found.as_ref().map(|r| r.mount_id));
        if let Some(resolved) = found {
            return Ok(ResolvedCue {
                kind,
                name: name.to_string(),
                virtual_path: resolved.key,
                mount_id: Some(resolved.mount_id),
                stored_len: resolved.stored_len,
            });
        }
    }
    Err(Error::new(ErrorKind::Io).context(format!(
        "cue: no shipped file for {} '{}' (tried {})",
        kind.label(),
        name.trim(),
        candidates.join(", ")
    )))
}

/// The .opus twin of an .mp3 virtual path (None for any other extension).
pub fn opus_twin(path: &str) -> Option<String> {
    let stem = path
        .strip_suffix(".mp3")
        .or_else(|| path.strip_suffix(".MP3"))?;
    Some(format!("{stem}.opus"))
}

/// Whether more than one mount contributes a key — i.e. a later mount shadows an earlier one. The
/// mod-aware test uses this to prove the shadow is real rather than inferred from the id.
pub fn shadowed(vfs: &Vfs, virtual_path: &str) -> bool {
    let key = sf_io::vfs::normalise(virtual_path);
    let mut contributors = 0usize;
    for mount in vfs.mounts() {
        if mount.keys.iter().any(|k| k == &key) {
            contributors = contributors.saturating_add(1);
            if contributors > 1 {
                return true;
            }
        }
    }
    false
}

/// Resolve a cue and read its stored bytes through the mount.
///
/// The stored size is checked against [`MAX_CUE_BYTES`] **before** the read, so a crafted archive
/// entry cannot drive an unbounded allocation (`AGENTS.md`, rule "No panics on input").
pub fn read_cue(vfs: &Vfs, kind: CueKind, name: &str, battle: &BattleSounds) -> R<Vec<u8>> {
    let resolved = resolve_cue(vfs, kind, name, battle)?;
    if let Some(len) = resolved.stored_len {
        if len > MAX_CUE_BYTES {
            return Err(Error::new(ErrorKind::Limit).context(format!(
                "cue: {} is {len} bytes; the maximum is {MAX_CUE_BYTES}",
                resolved.virtual_path
            )));
        }
    }
    let bytes = vfs
        .read_virtual(&resolved.virtual_path)
        .map_err(|e| e.context(format!("cue: read {}", resolved.virtual_path)))?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_CUE_BYTES {
        return Err(Error::new(ErrorKind::Limit).context(format!(
            "cue: {} is {} bytes; the maximum is {MAX_CUE_BYTES}",
            resolved.virtual_path,
            bytes.len()
        )));
    }
    Ok(bytes)
}

/// Resolve, read and decode a cue through the mount — the mount-backed twin of
/// [`crate::playback::load_cue`], using the same decoder so a mounted cue and a loose cue cannot
/// drift.
pub fn load_cue_mounted(
    vfs: &Vfs,
    kind: CueKind,
    name: &str,
    battle: &BattleSounds,
) -> R<DecodedAudio> {
    let bytes = read_cue(vfs, kind, name, battle)?;
    decode::decode(&bytes).map_err(|e| e.context(format!("cue: {} ('{name}')", kind.label())))
}

/// One reference to resolve in a census.
#[derive(Clone, Debug)]
pub struct CueProbe {
    pub kind: CueKind,
    pub name: String,
}

impl CueProbe {
    pub fn new(kind: CueKind, name: impl Into<String>) -> Self {
        Self {
            kind,
            name: name.into(),
        }
    }
}

/// A census over a list of cue references: how many resolve, and which do not.
#[derive(Clone, Debug, Default)]
pub struct CueCensus {
    /// References offered.
    pub total: usize,
    /// References that resolved to a shipped entry.
    pub resolved: usize,
    /// The misses, in input order, as `(kind, name)`.
    pub misses: Vec<(CueKind, String)>,
}

impl CueCensus {
    /// The resolved fraction, `0.0` when nothing was offered.
    pub fn fraction(&self) -> f64 {
        if self.total == 0 {
            0.0
        } else {
            self.resolved as f64 / self.total as f64
        }
    }

    /// A one-line summary with its own value/denominator semantics.
    pub fn summary(&self) -> String {
        format!(
            "{} of {} cue references resolve ({:.1}%); {} miss",
            self.resolved,
            self.total,
            self.fraction() * 100.0,
            self.misses.len()
        )
    }
}

/// Resolve every reference and count. The input length is bounded by [`MAX_CENSUS_REFS`]; extra
/// references are ignored rather than read (a bounded instrument, per `AGENTS.md`, rule "No panics on input").
pub fn census_cues(vfs: &Vfs, refs: &[CueProbe], battle: &BattleSounds) -> CueCensus {
    let mut census = CueCensus::default();
    for probe in refs.iter().take(MAX_CENSUS_REFS) {
        census.total = census.total.saturating_add(1);
        match resolve_cue(vfs, probe.kind, &probe.name, battle) {
            Ok(_) => census.resolved = census.resolved.saturating_add(1),
            Err(_) => census
                .misses
                .push((probe.kind, probe.name.trim().to_string())),
        }
    }
    census
}

/// The most sample-reference lines one `sounds.txt` contributes to the census population.
///
/// A bounded read of files we did not write (`AGENTS.md`, rule "No panics on input"); the shipped lists are far
/// below it.
pub const MAX_CENSUS_SAMPLE_LINES: usize = 4_000;

/// The most speech references the census population takes.
///
/// The mount carries more speech stems than this; the cap is what makes the census a *bounded*
/// instrument over a *stated* population rather than a number that moves with the corpus.
pub const MAX_CENSUS_SPEECH_STEMS: usize = 6_000;

/// The `sounds.txt` files the engine reads its sample lists from.
const SOUNDS_TXT: [&str; 2] = ["sound/speech/battle/sounds.txt", "sound/speech/sounds.txt"];

/// The census population: the shipped cue references a census offers, and the battle set they
/// resolve against.
///
/// One instrument, two callers: the census example and the test that pins its number. The rules
/// are the engine's own:
///
/// * **sample references** - every non-blank line of `sound/speech/battle/sounds.txt` and
///   `sound/speech/sounds.txt` is a name the game plays;
/// * **speech references** - every `sound/speech/<tag>.mp3` the mount carries is a dialogue tag
///   the game speaks, up to [`MAX_CENSUS_SPEECH_STEMS`] of them;
/// * the **battle set** is `sound/speech/battle/`'s directory listing plus the lines of
///   `sound/speech/battle/sounds.txt` (`DrwSound.lua:924-927`), so a sample named in the battle
///   list is looked up under `sound/speech/battle/` rather than `sound/`.
#[derive(Clone, Debug, Default)]
pub struct CuePopulation {
    /// Every reference, samples first and then the speech stems.
    pub refs: Vec<CueProbe>,
    /// The battle set the sample references resolve against.
    pub battle: BattleSounds,
    /// How many of `refs` are sample references.
    pub sample_refs: usize,
    /// How many of `refs` are speech references.
    pub speech_refs: usize,
}

/// Build the census population from a mount. A missing `sounds.txt` is not an error: the mount
/// simply carries fewer references, and the census says so with its own denominator.
pub fn census_population(vfs: &Vfs) -> CuePopulation {
    // The engine's battle set: the directory listing plus the battle list file.
    let mut battle = BattleSounds::from_mount(vfs);
    if let Ok(bytes) = vfs.read_virtual(SOUNDS_TXT[0]) {
        let text = String::from_utf8_lossy(&bytes).into_owned();
        for line in text.lines() {
            battle.insert(line);
        }
    }

    let mut refs: Vec<CueProbe> = Vec::new();
    let mut sample_refs = 0usize;
    for file in SOUNDS_TXT {
        let Ok(bytes) = vfs.read_virtual(file) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes).into_owned();
        for line in text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .take(MAX_CENSUS_SAMPLE_LINES)
        {
            refs.push(CueProbe::new(CueKind::Sample, line.trim()));
            sample_refs = sample_refs.saturating_add(1);
        }
    }

    let mut speech_refs = 0usize;
    for key in vfs.keys() {
        let Some(rest) = key.strip_prefix("sound/speech/") else {
            continue;
        };
        if rest.contains('/') || !rest.ends_with(".mp3") {
            continue;
        }
        refs.push(CueProbe::new(CueKind::Speech, rest));
        speech_refs = speech_refs.saturating_add(1);
        if speech_refs >= MAX_CENSUS_SPEECH_STEMS {
            break;
        }
    }

    CuePopulation {
        refs,
        battle,
        sample_refs,
        speech_refs,
    }
}

/// The lower-case stem of a name or path: strip any directory and any extension. `None` when the
/// result is empty. Public because a caller with its own bank directory (the speech banks) needs
/// the same reduction the built-in rules use.
pub fn cue_stem(name: &str) -> Option<String> {
    stem_of(name)
}

/// The lower-case stem of a name or path: strip any directory and any extension. `None` when the
/// result is empty.
fn stem_of(name: &str) -> Option<String> {
    let leaf = leaf_of(name)?;
    let stem = match leaf.rsplit_once('.') {
        Some((base, _ext)) if !base.is_empty() => base,
        _ => leaf.as_str(),
    };
    let stem = stem.trim().to_ascii_lowercase();
    (!stem.is_empty()).then_some(stem)
}

/// The lower-case file leaf of a name or path: strip any directory, keep the extension. `None`
/// when the result is empty.
fn leaf_of(name: &str) -> Option<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let leaf = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    let leaf = leaf.trim().to_ascii_lowercase();
    (!leaf.is_empty()).then_some(leaf)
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

    #[test]
    fn a_battle_stem_goes_to_the_battle_directory_and_a_plain_one_does_not() {
        let mut battle = BattleSounds::empty();
        battle.insert("battle_hit_1hsword.wav");
        assert_eq!(
            cue_candidates(CueKind::Sample, "battle_hit_1hsword", &battle),
            vec!["sound/speech/battle/battle_hit_1hsword.wav".to_string()]
        );
        assert_eq!(
            cue_candidates(CueKind::Sample, "spell_cast_fire", &battle),
            vec!["sound/spell_cast_fire.wav".to_string()]
        );
    }

    #[test]
    fn the_other_rules_have_their_own_paths() {
        let battle = BattleSounds::empty();
        assert_eq!(
            cue_candidates(CueKind::Environment, "atmo_snow_loop_wind", &battle),
            vec!["sound/atmo_snow_loop_wind.wav".to_string()]
        );
        assert_eq!(
            cue_candidates(CueKind::Ui, "ui_default_click.wav", &battle),
            vec!["sound/ui_default_click.wav".to_string()]
        );
        assert_eq!(
            cue_candidates(CueKind::Stream, "spellforce.mp3", &battle),
            vec!["sound/spellforce.mp3".to_string()]
        );
        assert_eq!(
            cue_candidates(CueKind::Speech, "CS01GrimP101_001", &battle),
            vec!["sound/speech/cs01grimp101_001.mp3".to_string()]
        );
        // The player-character bank: both banks are tried, in the documented order.
        assert_eq!(
            cue_candidates(CueKind::SpeechPc, "Darius001PC", &battle),
            vec![
                "sound/speech/female/darius001pc.mp3".to_string(),
                "sound/speech/male/darius001pc.mp3".to_string(),
            ]
        );
        // The messages bank: the path is measured; the name rule is not (see `crate::speech`).
        assert_eq!(
            cue_candidates(CueKind::SpeechMessage, "a_0101_00_1_1_01", &battle),
            vec!["sound/speech/messages/a_0101_00_1_1_01.mp3".to_string()]
        );
    }

    #[test]
    fn an_empty_name_has_no_candidate() {
        let battle = BattleSounds::empty();
        assert!(cue_candidates(CueKind::Sample, "   ", &battle).is_empty());
    }

    #[test]
    fn a_sounds_txt_line_becomes_a_stem() {
        let set = BattleSounds::from_sounds_txt(
            "battle_char_m_hit_01.wav\r\n\r\n  battle_orcblower.wav  \n",
        );
        assert_eq!(set.len(), 2);
        assert!(set.contains("battle_char_m_hit_01"));
        assert!(set.contains("battle_orcblower.wav"));
        assert!(!set.contains(""));
    }

    #[test]
    fn a_kind_round_trips_through_its_label() {
        for kind in [
            CueKind::Sample,
            CueKind::Environment,
            CueKind::Ui,
            CueKind::Stream,
            CueKind::Speech,
            CueKind::SpeechPc,
            CueKind::SpeechMessage,
        ] {
            assert_eq!(CueKind::from_label(kind.label()), Some(kind));
        }
        assert_eq!(CueKind::from_label("music"), Some(CueKind::Stream));
        assert_eq!(CueKind::from_label("pc"), Some(CueKind::SpeechPc));
        assert_eq!(CueKind::from_label("nope"), None);
    }
}
