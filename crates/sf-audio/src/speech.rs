// SPDX-License-Identifier: GPL-3.0-or-later
//! The speech banks and the language rule (WP-12 T12.3).
//!
//! # The five name spaces, and the two that are speech
//!
//! The shipped tree has exactly five directories under `sound\speech\`:
//!
//! | directory | what it holds | how it is named |
//! |---|---|---|
//! | `sound\speech\` (root) | the NPC / narrator voice set | the dialogue `Tag` of a `Say` / `CutSceneSay` / `Outcry` / `SetInfoText` |
//! | `sound\speech\battle\` | combat barks | the stem of `sounds.txt` and the directory listing (`DrwSound.lua:924-935`) |
//! | `sound\speech\female\` | the **player character**, female avatar | the dialogue `Tag` of an `Answer` / `OfferAnswer` (`…PC`) |
//! | `sound\speech\male\` | the **player character**, male avatar | the same tags |
//! | `sound\speech\messages\` | a bank of `a_<4d>_<…>.mp3` names | the figure's **local animation speech** (`A_%S_%02d.mp3`, 0x005C2600, DIALOG-01-31) |
//!
//! `modding\tool_filepacker\ReadMe.txt:36-38` names four of them as the modding layout
//! (`/sound/speech/female`, `/sound/speech/male`, `/sound/speech/messages`; the ReadMe calls them
//! `.wav` banks — the shipped corpus is `.mp3`). This module models the four banks as
//! [`SpeechBank`] and gives each its measured path rule.
//!
//! # The player-character bank is a real rule, not a fallback
//!
//! The dialogue system carries the tag into the engine (`GdsDialogSystem.lua:193-220`, the
//! `Answer`/`OfferAnswer` constructors) and the engine plays it. The **shipped PAK** settles
//! where that tag lives, and the answer is a different directory, not a different suffix:
//!
//! ```text
//! sf10.pak  sound\speech\darius001.mp3        size 41694     <- the NPC's line (a `Say`)
//! sf10.pak  sound\speech\female\darius001pc.mp3 size 55904   <- the player's reply, female
//! sf10.pak  sound\speech\male\darius001pc.mp3   size 59248   <- the player's reply, male
//! ```
//!
//! So `Answer{Tag = "darius001PC", …}` is **not** `sound\speech\darius001pc.mp3`: it is the
//! **PC voice bank**, chosen by the avatar's gender. Measured over the whole GPL script tree:
//! **2,174 of the 2,786 distinct `Answer`/`OfferAnswer` tags resolve (78.0 %)**, from a standing
//! **0 / 2,786** under the NPC rule. (The earlier reading — "stripping `PC` resolves only 859"
//! — stripped the suffix and looked in the *wrong bank*; the suffix is part of the file name,
//! and the directory is what changes.)
//!
//! The bank is also the home of the avatar's cutscene and outcry lines, whose tags name the
//! speaker instead of carrying `PC`: `cs01maincharp101_001` and `outcrymaincharswd001` are in
//! `sf10.pak`/`sf23.pak`/`sf33.pak` under `female\` and `male\` only. So the rule is "the tag of
//! a line the *player character* speaks", and the two naming conventions (`…PC`, `…mainchar…`)
//! are the two ways the shipped content marks that.
//!
//! # Which `Answer` tags are voice cues at all
//!
//! The 2,786 `Answer`/`OfferAnswer` tags are not all lines someone says. An answer whose
//! `String` is a **stage direction** — `OfferAnswer{Tag = "altar001PC", String = "(1000 Einheiten
//! Lenya opfern.)"}`, an action the player performs at an object — has no recording, and the
//! census counted it as a miss of the *naming* rule. It is not:
//!
//! | class | test on the answer's `String` | PC tags | resolved |
//! |---|---|---:|---:|
//! | stage direction | starts `(` or `[` | 601 | 0 |
//! | empty | no text at all | 1 | 0 |
//! | placeholder | dots only (`...`, a line the writer never wrote) | 4 | 1 |
//! | spoken | anything else | 2,180 | 2,173 |
//!
//! The one unvoiced tag that does resolve is `flinkP204_042PC`, a `...` line that has a file — the
//! mirror of the narrated diary pages below, and the reason the census counts it instead of
//! assuming it. [`AnswerVoice`] is that test and [`census_pc_answers`] is the instrument. The
//! split is not fitted to the PC bank: the **same** test on the NPC class predicts its misses too —
//! of 1,022 parenthetical `Say` tags only **10 resolve (1.0 %)**, of 4,534 spoken ones **4,497
//! (99.2 %)**, and the ten exceptions are diary pages and reward lines that really are narrated
//! (`tent_diaryP203_006`, `giantP207_005`). So the classifier earns its keep on a class it was
//! not derived from.
//!
//! Where the test and the content disagree, the content wins and the disagreement is recorded.
//! Both remaining spoken misses are that case, and they are the whole `bonealtar` answer family:
//! `script\p101\n7514.lua` carries 43 `Say` lines (the altar speaks) and **30** `OfferAnswer`s (the
//! player's crafting menu), of which 28 are parenthetical and the two spoken ones —
//! `bonealtarP101_017PC` (*"Das Sägeschwert des Berserkers herstellen…"*) and `bonealtarP101_047PC`
//! (*"Frostwerfer herstellen."*) — are the same kind of menu label with the parentheses left off.
//! **No `bonealtar*` recording exists in any speech directory** (0 of 30), so the pair is a
//! misclassification by a two-character convention, not a missing voice: the census reports them
//! instead of hiding them, and they are the reason the 612 is not simply "606 unvoiced".
//!
//! # Two tag irregularities the bank names against
//!
//! Five of the 612 misses are tags the shipped file names disagree with. Neither is an engine
//! rule; both are recorded here because the data is what it is, and both are confined to their
//! witnesses — [`speech_alias_candidates`] returns them, [`resolve_speech`] does not use them:
//!
//! * **the map separator** — `Urias209_002PC` has no `urias209_002pc.mp3` anywhere, but the bank
//!   carries `uriasp209_002pc.mp3`, and all four of `Urias209_00{2,5,7,8}PC` line up with
//!   `uriasp209_00{2,5,7,8}pc` by stem and line number. The `p` is the corpus's own convention: the
//!   same speaker's map-204 answers are written `uriasP204_*` and resolve exactly. **The caveat is
//!   part of the record**: those same four stems are also the player's answers in
//!   `script\P209\n8694.lua` (`uriasP209_00{2,5,7,8}PC`, different text), so the binding is a
//!   candidate, not a proof. Four witnesses, 0 of the 2,174 resolved tags rebind.
//! * **the `PC` suffix** — `Answer{Tag = "sickHermit010"}` (`script\P63\n2865.lua`) is a spoken
//!   line whose recording is `sickhermit010pc.mp3`, a file **only** the PC banks carry and **no
//!   other tag claims**. One witness, 0 rebinds — and the same caveat: a lost `PC` is inferred from
//!   the stem, while the line reads like an NPC's.
//!
//! # The `messages` bank
//!
//! 1,230 files, every one shaped `a_<f1>_<f2>_<f3>_<f4>_<f5>.mp3` (e.g. `a_0101_00_1_1_01.mp3`),
//! shipped in `sf10.pak` (840), `sf23.pak` (186) and `sf33.pak` (390) — a Wave-R measurement, when
//! the archives were still on the machine. The **path** is measured
//! ([`SpeechBank::Messages`]), and so is the **producer**: the figure's **local animation speech**
//! (`DIALOG-01-31`, round 25, SCR-06). The client builds
//! `sound\speech\messages\A_%S_%02d.mp3` (the format string at 0x00B96798): `%S` is the animation's
//! name and `%02d` a take; 0x005C2600 plays one take of a walk's speech (the take index is an
//! inline hash of the game clock modulo the take count, plus 1) and 0x005C2750 searches the name
//! and take candidates, both checking each file with `Eng_File_Cff_CheckFile`. So no shipped script
//! names a file of this bank (0 of the 2,786 PC tags; 0 of the 9,842 distinct tags over all five
//! call kinds) because nothing scripted plays it; the two modding ReadMes that mention the
//! *directory* call it `.wav`, which the 1,230 shipped `.mp3`s contradict.
//!
//! The grammar is measured, and the name fields are not yet mapped to the animation's data:
//! `f1` takes 15 values in two blocks
//! (`0100`–`0106`, `0201`–`0208`); `f2` `00`–`06` plus `1709`, `1710`, `1727`–`1731` and
//! `2319`–`2322`; `f3` `0`–`2`; `f4` `1`–`5` and `7`–`10` (no `6`); `f5`, the take, `01`–`06`.
//! `f1` is a **recording-set** axis, not a name component: 243 of the 258 distinct `(f2..f5)`
//! keys occur under more than one `f1` block and **every one of them carries different bytes
//! there**, while the remaining 15 occur under a single block — the same line inventory
//! re-recorded per block. What the block *is* (language, voice set, disc) is what the corpus does
//! not say; the two callers name it from the local animation's own tables, which OpenForce does not
//! model yet. Consistency is not evidence: no transform is invented here.
//! The bank is carried as [`crate::cues::CueKind::SpeechMessage`] (path only); playing a walk's
//! speech needs the local-animation system it belongs to and is recorded open.
//!
//! # The language rule
//!
//! `sound\speech\langid.lua` is the **only file in the whole corpus** that mentions `LangId` or
//! `ClientLanguage` (one occurrence each, over 10,523 `.lua` files and 22,424 non-asset files):
//!
//! ```lua
//! LangId = { ClientLanguage = 1, }
//! -- 0 = ger ; 1 = eng ; 2 = fra ; 3 = spa ; 4 = ita
//! ```
//!
//! [`LangId::parse`] reads that index into a [`Language`]. Patch 1.61 added **5 Russian** and
//! **6 Polish** to the engine's slots: `0x00AFECE0` reads the same `langid.lua` at boot, uses the
//! default code page for 0..4 and gives 5 and 6 their own text-conversion slots (globals
//! `0x00C86D68` / `0x00C86D6C`; LANG-01 section 1). The game's *text* languages are those seven
//! (`sf_data::language`); the **speech** paths still carry no language component: the shipped
//! corpus has no `sound\speech\<language>\` directory — measured as [`language_banks`], which
//! counts 0 files for every one of the seven language tags — and the archive name tables carry
//! the same directories and nothing else. So `ClientLanguage` selects the *localised text* and
//! the machine's voice set is whatever the installer laid down. A resolver that inserted a
//! language directory would find nothing; [`language_banks`] is the instrument that would notice
//! if a corpus ever grew one.
//!
//! # What is NOT established
//!
//! * which block (`f1`) the `messages` bank's names select, and therefore what a name field means;
//! * how a local animation maps to the `%S` fields of its speech name (the two callers build it
//!   from the animation's tables, which OpenForce does not model yet);
//! * whether the retail engine tolerates the two tag irregularities above (it may resolve
//!   nothing for them); [`resolve_speech`] keeps the exact rule and
//!   [`resolve_speech_relaxed`] is the separate, opt-in repair;
//! * which bank the engine picks when the avatar's gender is not a setting it exposes — this
//!   module offers both banks and lets the caller declare the gender.

use std::collections::BTreeMap;

use sf_core::error::{Error, ErrorKind, R};
use sf_io::vfs::Vfs;

use crate::cues::{cue_stem, resolve_candidates, CueKind, ResolvedCue};

/// The most files one bank census will count.
pub const MAX_BANK_FILES: usize = 200_000;

/// The most bytes [`LangId::parse`] will read from a `langid.lua`.
pub const MAX_LANGID_BYTES: usize = 64 * 1024;

/// The language index `langid.lua` records. The values are the file's own comment
/// (`0 = ger ; 1 = eng ; 2 = fra ; 3 = spa ; 4 = ita`), and patch 1.61 added **5 Russian**
/// and **6 Polish** to the engine's slots (`0x00AFECE0` switches 0..4 on the default code
/// page and gives 5/6 their own global slots; LANG-01 section 1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Language {
    German,
    English,
    French,
    Spanish,
    Italian,
    Russian,
    Polish,
}

impl Language {
    /// Every language the index names, in index order.
    pub const ALL: [Language; 7] = [
        Language::German,
        Language::English,
        Language::French,
        Language::Spanish,
        Language::Italian,
        Language::Russian,
        Language::Polish,
    ];

    /// The index `langid.lua` stores.
    pub const fn index(self) -> u8 {
        match self {
            Language::German => 0,
            Language::English => 1,
            Language::French => 2,
            Language::Spanish => 3,
            Language::Italian => 4,
            Language::Russian => 5,
            Language::Polish => 6,
        }
    }

    /// The language an index names, or `None` for an index no engine slot covers (7 and above).
    pub const fn from_index(index: u8) -> Option<Self> {
        match index {
            0 => Some(Language::German),
            1 => Some(Language::English),
            2 => Some(Language::French),
            3 => Some(Language::Spanish),
            4 => Some(Language::Italian),
            5 => Some(Language::Russian),
            6 => Some(Language::Polish),
            _ => None,
        }
    }

    /// The three-letter tag the file's comment uses (`ger`, `eng`, …). Used only for reporting
    /// and for [`language_banks`], which looks for a directory of that name.
    pub const fn tag(self) -> &'static str {
        match self {
            Language::German => "ger",
            Language::English => "eng",
            Language::French => "fra",
            Language::Spanish => "spa",
            Language::Italian => "ita",
            Language::Russian => "rus",
            Language::Polish => "pol",
        }
    }

    /// The language a tag names, or `None`.
    pub fn from_tag(tag: &str) -> Option<Self> {
        let t = tag.trim().to_ascii_lowercase();
        Language::ALL.into_iter().find(|l| l.tag() == t)
    }
}

/// What `sound\speech\langid.lua` declares: the language the installation is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LangId {
    /// The `ClientLanguage` value, resolved through the file's own index comment.
    pub client_language: Language,
}

impl LangId {
    /// Read `ClientLanguage = <index>` out of a `langid.lua` body. The scan is a byte scan: find
    /// the identifier, the next `=`, then the decimal digits after it. An index outside the
    /// file's own comment is refused (it names no language) rather than defaulted.
    pub fn parse(text: &str) -> R<Self> {
        let bytes = text.as_bytes();
        if bytes.len() > MAX_LANGID_BYTES {
            return Err(Error::new(ErrorKind::Limit).context(format!(
                "langid: {} bytes exceeds the {MAX_LANGID_BYTES} bound",
                bytes.len()
            )));
        }
        let at = text.find("ClientLanguage").ok_or_else(|| {
            Error::new(ErrorKind::Schema).context("langid: no `ClientLanguage` assignment")
        })?;
        let after = bytes.get(at..).unwrap_or_default();
        let eq = after.iter().position(|&b| b == b'=').ok_or_else(|| {
            Error::new(ErrorKind::Schema).context("langid: `ClientLanguage` has no `=`")
        })?;
        let rest = after.get(eq.saturating_add(1)..).unwrap_or_default();
        let digits: Vec<u8> = rest
            .iter()
            .skip_while(|b| b.is_ascii_whitespace())
            .take_while(|b| b.is_ascii_digit())
            .copied()
            .collect();
        if digits.is_empty() {
            return Err(Error::new(ErrorKind::Schema)
                .context("langid: `ClientLanguage` is not a decimal index"));
        }
        let index = digits
            .iter()
            .try_fold(0u32, |acc, d| {
                acc.checked_mul(10)
                    .and_then(|v| v.checked_add(u32::from(d.saturating_sub(b'0'))))
            })
            .and_then(|v| u8::try_from(v).ok())
            .ok_or_else(|| Error::new(ErrorKind::Limit).context("langid: index overflows"))?;
        let client_language = Language::from_index(index).ok_or_else(|| {
            Error::new(ErrorKind::Schema).context(format!(
                "langid: ClientLanguage {index} names no language (the engine's slots are 0..=6: \
                 the file's comment covers 0..=4, patch 1.61 added 5 Russian and 6 Polish)"
            ))
        })?;
        Ok(Self { client_language })
    }

    /// Read and parse the installation's `sound\speech\langid.lua` through the mount.
    pub fn from_mount(vfs: &Vfs) -> R<Self> {
        let bytes = vfs
            .read_virtual(LANGID_VIRTUAL_PATH)
            .map_err(|e| e.context(format!("langid: read {LANGID_VIRTUAL_PATH}")))?;
        if bytes.len() > MAX_LANGID_BYTES {
            return Err(Error::new(ErrorKind::Limit).context(format!(
                "langid: {LANGID_VIRTUAL_PATH} is {} bytes, over the {MAX_LANGID_BYTES} bound",
                bytes.len()
            )));
        }
        let text = String::from_utf8_lossy(&bytes).into_owned();
        Self::parse(&text)
    }
}

/// The one virtual path the language declaration lives at (`sound\speech\langid.lua`).
pub const LANGID_VIRTUAL_PATH: &str = "sound/speech/langid.lua";

/// A shipped speech bank: one directory under `sound\speech\`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SpeechBank {
    /// The NPC / narrator voice set, `sound\speech\`.
    Npc,
    /// The player character's lines, female avatar, `sound\speech\female\`.
    PcFemale,
    /// The player character's lines, male avatar, `sound\speech\male\`.
    PcMale,
    /// The `a_<…>` bank, `sound\speech\messages\`.
    Messages,
}

impl SpeechBank {
    /// Every shipped bank.
    pub const ALL: [SpeechBank; 4] = [
        SpeechBank::Npc,
        SpeechBank::PcFemale,
        SpeechBank::PcMale,
        SpeechBank::Messages,
    ];

    /// The label a report or a census prints.
    pub const fn label(self) -> &'static str {
        match self {
            SpeechBank::Npc => "npc",
            SpeechBank::PcFemale => "pc_female",
            SpeechBank::PcMale => "pc_male",
            SpeechBank::Messages => "messages",
        }
    }

    /// The bank an argument names, or `None`. `pc` / `female` / `male` are accepted aliases.
    pub fn from_label(label: &str) -> Option<Self> {
        match label.trim().to_ascii_lowercase().as_str() {
            "npc" | "speech" => Some(SpeechBank::Npc),
            "pc_female" | "pc-female" | "female" => Some(SpeechBank::PcFemale),
            "pc_male" | "pc-male" | "male" => Some(SpeechBank::PcMale),
            "messages" | "message" => Some(SpeechBank::Messages),
            _ => None,
        }
    }

    /// The virtual directory the bank's files live in.
    pub const fn directory(self) -> &'static str {
        match self {
            SpeechBank::Npc => "sound/speech",
            SpeechBank::PcFemale => "sound/speech/female",
            SpeechBank::PcMale => "sound/speech/male",
            SpeechBank::Messages => "sound/speech/messages",
        }
    }

    /// The cue kind a bank resolves as — the kind a report labels the hit with.
    pub const fn cue_kind(self) -> CueKind {
        match self {
            SpeechBank::Npc => CueKind::Speech,
            SpeechBank::PcFemale | SpeechBank::PcMale => CueKind::SpeechPc,
            SpeechBank::Messages => CueKind::SpeechMessage,
        }
    }
}

/// The engine's candidate paths for a tag in one bank: `<bank directory>/<stem>.mp3`. The stem
/// reduction is the same one the built-in cue rules use, so `Darius001PC`, `darius001pc` and
/// `sound\speech\female\darius001pc.mp3` all reduce to one name.
pub fn speech_candidates(bank: SpeechBank, tag: &str) -> Vec<String> {
    match cue_stem(tag) {
        Some(stem) => vec![format!("{}/{stem}.mp3", bank.directory())],
        None => Vec::new(),
    }
}

/// Resolve one speech tag in one bank through the mount. A miss is a clean refusal naming the tag
/// and the path tried.
pub fn resolve_speech(vfs: &Vfs, bank: SpeechBank, tag: &str) -> R<ResolvedCue> {
    let candidates = speech_candidates(bank, tag);
    resolve_candidates(vfs, bank.cue_kind(), tag, &candidates)
}

/// The candidate paths of the two **tag irregularities** the shipped file names disagree with, in
/// the order they are tried: neither is an engine rule and neither is used by [`resolve_speech`].
///
/// * the **map separator**: a tag that glues a speaker's name to a map number (`Urias209_005PC`)
///   gets the `p` the bank's file name carries (`uriasp209_005pc.mp3`);
/// * the **`PC` suffix**: a tag that is a player-character answer but does not end in `pc`
///   (`sickHermit010`) gets it (`sickhermit010pc.mp3`).
///
/// Both are last-resort candidates after the exact name, so a tag the bank carries exactly is
/// never served by an alias. The witnesses and the null are in the module docs; this function
/// returns strings and never touches a mount.
pub fn speech_alias_candidates(bank: SpeechBank, tag: &str) -> Vec<String> {
    let Some(stem) = cue_stem(tag) else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    if !stem.ends_with("pc") {
        out.push(format!("{}/{stem}pc.mp3", bank.directory()));
    }
    if let Some(separated) = with_map_separator(&stem) {
        out.push(format!("{}/{separated}.mp3", bank.directory()));
    }
    let direct = format!("{}/{stem}.mp3", bank.directory());
    out.retain(|path| path != &direct);
    out.dedup();
    out
}

/// The exact candidate, then the aliases of [`speech_alias_candidates`].
pub fn speech_candidates_all(bank: SpeechBank, tag: &str) -> Vec<String> {
    let mut out = speech_candidates(bank, tag);
    out.extend(speech_alias_candidates(bank, tag));
    out
}

/// The **opt-in repair** for the two tag irregularities: the exact rule first, then the witnessed
/// aliases. Kept apart from [`resolve_speech`] because the original engine's rule is the exact
/// one; a caller that wants the retail-or-louder behaviour asks for it by name.
pub fn resolve_speech_relaxed(vfs: &Vfs, bank: SpeechBank, tag: &str) -> R<ResolvedCue> {
    let candidates = speech_candidates_all(bank, tag);
    resolve_candidates(vfs, bank.cue_kind(), tag, &candidates)
}

/// The file `<letters>p<digits>_<digits>pc` for a stem `<letters><digits>_<digits>pc`, i.e. the
/// map separator the bank's names carry and a few tags drop. `None` for every other shape: the
/// irregularity is only attested inside this family, so a name outside it gets no candidate at all
/// (the null — an unconstrained "insert a `p` before the first digit" would invent one for
/// `sickhermit010`).
fn with_map_separator(stem: &str) -> Option<String> {
    if !stem.ends_with("pc") || !stem.contains('_') {
        return None;
    }
    let at = stem.find(|c: char| c.is_ascii_digit())?;
    if at == 0 {
        return None;
    }
    let (head, rest) = stem.split_at(at);
    if !head.chars().all(|c| c.is_ascii_alphabetic() || c == '_') {
        return None;
    }
    Some(format!("{head}p{rest}"))
}

/// How many audio files one bank carries in the mount.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BankCount {
    pub bank: SpeechBank,
    /// Files directly in the bank's directory with a `.mp3` or `.wav` extension.
    pub files: usize,
}

/// Count the files of every shipped bank in the mount. A bank's directory that the mount does
/// not carry reports `0` — the instrument is a real count, not a presence flag.
pub fn bank_counts(vfs: &Vfs) -> Vec<BankCount> {
    let keys = vfs.keys();
    let mut counts: BTreeMap<SpeechBank, usize> = BTreeMap::new();
    for bank in SpeechBank::ALL {
        let prefix = format!("{}/", bank.directory());
        let mut n = 0usize;
        for key in &keys {
            if n >= MAX_BANK_FILES {
                break;
            }
            let Some(rest) = key.strip_prefix(prefix.as_str()) else {
                continue;
            };
            if rest.contains('/') {
                continue;
            }
            if rest.ends_with(".mp3") || rest.ends_with(".wav") {
                n = n.saturating_add(1);
            }
        }
        counts.insert(bank, n);
    }
    SpeechBank::ALL
        .into_iter()
        .map(|bank| BankCount {
            bank,
            files: counts.get(&bank).copied().unwrap_or(0),
        })
        .collect()
}

/// How many files the mount carries under a **language-named** directory
/// (`sound/speech/<tag>/`), for every language `langid.lua` names.
///
/// This is the instrument behind the language rule: the shipped corpus answers **0 for all
/// five**, i.e. the speech path has no language component. It is a real count, so a corpus that
/// ever grew a `sound/speech/fra/` would move the number instead of hiding.
pub fn language_banks(vfs: &Vfs) -> Vec<(Language, usize)> {
    let keys = vfs.keys();
    Language::ALL
        .into_iter()
        .map(|language| {
            let prefix = format!("sound/speech/{}/", language.tag());
            let n = keys
                .iter()
                .take(MAX_BANK_FILES)
                .filter(|k| k.starts_with(prefix.as_str()))
                .count();
            (language, n)
        })
        .collect()
}

/// The `PC`-class census: how many of a set of dialogue-answer tags resolve in each PC bank.
#[derive(Clone, Debug, Default)]
pub struct PcCensus {
    /// Tags offered.
    pub total: usize,
    /// Tags that resolved in the female bank.
    pub female: usize,
    /// Tags that resolved in the male bank.
    pub male: usize,
    /// Tags that resolved in at least one bank.
    pub either: usize,
    /// The tags that resolved in neither bank, in input order.
    pub misses: Vec<String>,
}

impl PcCensus {
    /// The resolved fraction of the offered tags.
    pub fn fraction(&self) -> f64 {
        if self.total == 0 {
            0.0
        } else {
            self.either as f64 / self.total as f64
        }
    }

    /// A one-line summary with its own value/denominator semantics.
    pub fn summary(&self) -> String {
        format!(
            "{} of {} PC dialogue tags resolve in a PC bank ({:.1}%); female {}, male {}; {} miss",
            self.either,
            self.total,
            self.fraction() * 100.0,
            self.female,
            self.male,
            self.misses.len()
        )
    }
}

/// Resolve every tag in each PC bank and count. The input length is bounded by
/// [`MAX_BANK_FILES`]; extra tags are ignored rather than read.
pub fn census_pc(vfs: &Vfs, tags: &[String]) -> PcCensus {
    let mut census = PcCensus::default();
    for tag in tags.iter().take(MAX_BANK_FILES) {
        census.total = census.total.saturating_add(1);
        let female = resolve_speech(vfs, SpeechBank::PcFemale, tag).is_ok();
        let male = resolve_speech(vfs, SpeechBank::PcMale, tag).is_ok();
        if female {
            census.female = census.female.saturating_add(1);
        }
        if male {
            census.male = census.male.saturating_add(1);
        }
        if female || male {
            census.either = census.either.saturating_add(1);
        } else {
            census.misses.push(tag.trim().to_string());
        }
    }
    census
}

/// Every non-empty `Tag` of an `Answer` / `OfferAnswer` action in one dialogue script — the
/// **PC class**.
///
/// The tag is the engine's speech name (`GdsDialogSystem.lua:202`, `:219`); this is the reader a
/// census uses to get the population out of the shipped scripts. It goes through
/// [`crate::stream::declarative_calls`], so a tag nested inside
/// `OnBeginDialog{ Actions = { Answer{ Tag = … } } }` is found — a statement-level scan would
/// see none.
pub fn pc_tags(text: &str) -> R<Vec<String>> {
    let mut out = Vec::new();
    for call in crate::stream::declarative_calls(text, crate::stream::ScriptFlags::platinum())? {
        if call.name != "Answer" && call.name != "OfferAnswer" {
            continue;
        }
        if let Some(tag) = call.fields.get("Tag") {
            let tag = tag.trim();
            if !tag.is_empty() {
                out.push(tag.to_string());
            }
        }
    }
    Ok(out)
}

/// Every non-empty `Tag` of a `Say` action - the NPC class, the control group for a PC census.
pub fn npc_tags(text: &str) -> R<Vec<String>> {
    let mut out = Vec::new();
    for call in crate::stream::declarative_calls(text, crate::stream::ScriptFlags::platinum())? {
        if call.name != "Say" {
            continue;
        }
        if let Some(tag) = call.fields.get("Tag") {
            let tag = tag.trim();
            if !tag.is_empty() {
                out.push(tag.to_string());
            }
        }
    }
    Ok(out)
}

/// What an `Answer`/`OfferAnswer` says, and therefore whether it can be a voice cue at all.
///
/// The classification is a test on the action's own `String`, not on its tag: an answer that
/// describes an action the player performs at an object (`"(1000 Einheiten Lenya opfern.)"`) is
/// not something anyone says. The NPC class corroborates the test — see the module docs.
///
/// The variants are declared **most speakable first**, so [`Ord`] is the merge rule: the class of
/// a tag that appears more than once is the minimum of the classes it is given, i.e. one spoken
/// occurrence makes the tag a voice cue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AnswerVoice {
    /// Real text: the engine has something to play, so the tag is a voice cue.
    Spoken,
    /// A stage direction in parentheses or brackets: an action, never a line.
    StageDirection,
    /// No text at all.
    Empty,
    /// Dots only (`...`): a line the writer never wrote.
    Placeholder,
}

impl AnswerVoice {
    /// Classify an answer's `String`. The test is the whole rule: trimmed to nothing it is
    /// [`AnswerVoice::Empty`]; opening `(` or `[` makes it a [`AnswerVoice::StageDirection`]; dots
    /// and nothing else make it a [`AnswerVoice::Placeholder`]; anything else is spoken.
    pub fn classify(text: &str) -> Self {
        let text = text.trim();
        if text.is_empty() {
            return AnswerVoice::Empty;
        }
        if text.starts_with('(') || text.starts_with('[') {
            return AnswerVoice::StageDirection;
        }
        if text.chars().all(|c| c == '.') {
            return AnswerVoice::Placeholder;
        }
        AnswerVoice::Spoken
    }

    /// The label a report or a census prints.
    pub const fn label(self) -> &'static str {
        match self {
            AnswerVoice::Spoken => "spoken",
            AnswerVoice::StageDirection => "stage_direction",
            AnswerVoice::Empty => "empty",
            AnswerVoice::Placeholder => "placeholder",
        }
    }

    /// Whether a recording can exist for the answer.
    pub const fn is_voiced(self) -> bool {
        matches!(self, AnswerVoice::Spoken)
    }
}

/// One player-character answer: its tag and what the answer says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PcAnswer {
    pub tag: String,
    pub voice: AnswerVoice,
}

/// Every `Answer` / `OfferAnswer` of one dialogue script with its [`AnswerVoice`], one entry per
/// distinct tag.
///
/// A tag that appears more than once keeps the **most speakable** class it is ever given (the
/// minimum under [`AnswerVoice`]'s order): if any occurrence is spoken, the tag is
/// [`AnswerVoice::Spoken`], because that occurrence is a voice cue. An action with no `String`
/// field is treated as spoken — the absence of text is not evidence that the line is not said.
pub fn pc_answers(text: &str) -> R<Vec<PcAnswer>> {
    let mut out: Vec<PcAnswer> = Vec::new();
    for call in crate::stream::declarative_calls(text, crate::stream::ScriptFlags::platinum())? {
        if call.name != "Answer" && call.name != "OfferAnswer" {
            continue;
        }
        let Some(tag) = call.fields.get("Tag") else {
            continue;
        };
        let tag = tag.trim();
        if tag.is_empty() || out.len() >= MAX_BANK_FILES {
            continue;
        }
        let voice = match call.fields.get("String") {
            Some(text) => AnswerVoice::classify(text),
            None => AnswerVoice::Spoken,
        };
        match out.iter_mut().find(|answer| answer.tag == tag) {
            Some(answer) => answer.voice = answer.voice.min(voice),
            None => out.push(PcAnswer {
                tag: tag.to_string(),
                voice,
            }),
        }
    }
    Ok(out)
}

/// The voice-class census over a set of player-character answers.
#[derive(Clone, Debug, Default)]
pub struct AnswerCensus {
    /// Distinct tags offered.
    pub tags: usize,
    /// Tags whose answer is a stage direction, an empty answer or a bare placeholder — no
    /// recording can exist for any of them.
    pub unvoiced: usize,
    /// Tags with real text.
    pub spoken: usize,
    /// Spoken tags the **exact** rule resolves — the number the PC bank's coverage means.
    pub spoken_exact: usize,
    /// Spoken tags only an alias of [`speech_alias_candidates`] resolves.
    pub spoken_alias: usize,
    /// Unvoiced tags that resolve anyway. A control: if the classifier were fitted to the miss
    /// list this number would be the miss count, and a real corpus movement would show here.
    pub unvoiced_resolved: usize,
    /// The spoken tags that resolve nowhere, in input order.
    pub spoken_misses: Vec<String>,
}

impl AnswerCensus {
    /// The exact-rule coverage of the **spoken** class, `0.0` when nothing was offered.
    pub fn fraction(&self) -> f64 {
        if self.spoken == 0 {
            0.0
        } else {
            self.spoken_exact as f64 / self.spoken as f64
        }
    }

    /// A one-line summary that keeps the two denominators apart.
    pub fn summary(&self) -> String {
        format!(
            "{} PC tags: {} unvoiced ({} resolve anyway), {} spoken; exact {}/{} ({:.2}%), \
             alias +{}, {} still miss",
            self.tags,
            self.unvoiced,
            self.unvoiced_resolved,
            self.spoken,
            self.spoken_exact,
            self.spoken,
            self.fraction() * 100.0,
            self.spoken_alias,
            self.spoken_misses.len()
        )
    }
}

/// Census a set of [`PcAnswer`]s: count the classes, resolve the spoken ones **exactly** (the
/// engine's rule), then ask the aliases only for the tags the exact rule missed. The unvoiced
/// class is resolved too, purely as a control on the classifier.
pub fn census_pc_answers(vfs: &Vfs, answers: &[PcAnswer]) -> AnswerCensus {
    let mut census = AnswerCensus::default();
    for answer in answers.iter().take(MAX_BANK_FILES) {
        census.tags = census.tags.saturating_add(1);
        let female = resolve_speech(vfs, SpeechBank::PcFemale, &answer.tag).is_ok();
        let male = resolve_speech(vfs, SpeechBank::PcMale, &answer.tag).is_ok();
        let exact = female || male;
        if !answer.voice.is_voiced() {
            census.unvoiced = census.unvoiced.saturating_add(1);
            if exact {
                census.unvoiced_resolved = census.unvoiced_resolved.saturating_add(1);
            }
            continue;
        }
        census.spoken = census.spoken.saturating_add(1);
        if exact {
            census.spoken_exact = census.spoken_exact.saturating_add(1);
            continue;
        }
        let aliased = resolve_speech_relaxed(vfs, SpeechBank::PcFemale, &answer.tag).is_ok()
            || resolve_speech_relaxed(vfs, SpeechBank::PcMale, &answer.tag).is_ok();
        if aliased {
            census.spoken_alias = census.spoken_alias.saturating_add(1);
        } else {
            census.spoken_misses.push(answer.tag.clone());
        }
    }
    census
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
    fn the_index_round_trips_through_the_comment_table() {
        for language in Language::ALL {
            assert_eq!(Language::from_index(language.index()), Some(language));
            assert_eq!(Language::from_tag(language.tag()), Some(language));
        }
        // Patch 1.61's two slots: 5 Russian, 6 Polish (0x00AFECE0; LANG-01 section 1).
        assert_eq!(Language::from_index(5), Some(Language::Russian));
        assert_eq!(Language::from_index(6), Some(Language::Polish));
        assert_eq!(
            [Language::Russian.tag(), Language::Polish.tag()],
            ["rus", "pol"]
        );
        // No engine slot above 6.
        assert_eq!(Language::from_index(7), None);
        assert_eq!(Language::from_index(255), None);
        assert_eq!(Language::from_tag("xyz"), None);
    }

    #[test]
    fn a_langid_is_read_and_an_unknown_index_is_refused() {
        let langid = LangId::parse("LangId =\n{\n\tClientLanguage = 1,\n}\n").unwrap();
        assert_eq!(langid.client_language, Language::English);
        assert_eq!(
            LangId::parse("ClientLanguage=2").unwrap().client_language,
            Language::French
        );
        // A Russian or Polish install's own langid.lua (the 1.61 depots) now reads.
        assert_eq!(
            LangId::parse("LangId = { ClientLanguage = 5, }")
                .unwrap()
                .client_language,
            Language::Russian
        );
        assert_eq!(
            LangId::parse("LangId = { ClientLanguage = 6, }")
                .unwrap()
                .client_language,
            Language::Polish
        );
        assert!(LangId::parse("LangId = { }").is_err());
        assert!(LangId::parse("ClientLanguage = 7").is_err());
        assert!(LangId::parse("ClientLanguage = 9").is_err());
        assert!(LangId::parse("ClientLanguage = x").is_err());
    }

    #[test]
    fn a_banks_paths_are_its_directory() {
        assert_eq!(
            speech_candidates(SpeechBank::Npc, "darius001"),
            vec!["sound/speech/darius001.mp3"]
        );
        assert_eq!(
            speech_candidates(SpeechBank::PcMale, "Darius001PC"),
            vec!["sound/speech/male/darius001pc.mp3"]
        );
        assert_eq!(
            speech_candidates(SpeechBank::Messages, "a_0101_00_1_1_01"),
            vec!["sound/speech/messages/a_0101_00_1_1_01.mp3"]
        );
        assert!(speech_candidates(SpeechBank::Npc, "  ").is_empty());
    }

    #[test]
    fn a_nested_answer_tag_is_found_and_a_say_is_not_an_answer() {
        // The shape the AllClear exporter writes (`script\p1\n1240.lua`).
        let script = r#"
            OnBeginDialog{
                Conditions = { },
                Actions = {
                    Say{Tag = "darius001", String = "Was f?hrt Euch zu mir?"},
                    Answer{Tag = "darius001PC", String = "Der Orden schickt mich!", AnswerId = 1},
                }}
        "#;
        assert_eq!(pc_tags(script).unwrap(), vec!["darius001PC".to_string()]);
        assert_eq!(npc_tags(script).unwrap(), vec!["darius001".to_string()]);
        // An empty tag is excluded, as the census excludes it.
        assert!(pc_tags(r#"Answer{Tag = "", String = "", AnswerId = 4}"#)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn an_answers_voice_class_is_read_from_its_own_text() {
        assert_eq!(
            AnswerVoice::classify("Der Orden schickt mich!"),
            AnswerVoice::Spoken
        );
        assert_eq!(
            AnswerVoice::classify("  (1000 Einheiten Lenya opfern.)  "),
            AnswerVoice::StageDirection
        );
        assert_eq!(
            AnswerVoice::classify("[Schwert anlegen]"),
            AnswerVoice::StageDirection
        );
        assert_eq!(AnswerVoice::classify("   "), AnswerVoice::Empty);
        assert_eq!(AnswerVoice::classify("..."), AnswerVoice::Placeholder);
        // Only the voiced class can carry a recording, and the labels round-trip by hand.
        assert!(AnswerVoice::Spoken.is_voiced());
        for voice in [
            AnswerVoice::StageDirection,
            AnswerVoice::Empty,
            AnswerVoice::Placeholder,
        ] {
            assert!(!voice.is_voiced(), "{voice:?} is not a voice cue");
        }
    }

    #[test]
    fn a_tags_voice_class_is_the_speakable_one_it_appears_with() {
        let script = r#"
            OnBeginDialog{ Conditions = { },
                Actions = {
                    Say{Tag = "altar001", String = "(Ein Brunnen.)"},
                    OfferAnswer{Tag = "altar001PC", String = "(1000 Einheiten opfern.)"},
                }}
            OnAnswer{1;
                Actions = { Answer{Tag = "altar001PC", String = "Ja, ich opfere!", AnswerId = 2} }}
        "#;
        let answers = pc_answers(script).unwrap();
        assert_eq!(answers.len(), 1, "one entry per distinct tag");
        assert_eq!(answers[0].tag, "altar001PC");
        // One spoken occurrence makes the tag a voice cue.
        assert_eq!(answers[0].voice, AnswerVoice::Spoken);
        // An answer with no `String` at all is not evidence of silence.
        let bare = pc_answers(r#"Answer{Tag = "quiet001PC", AnswerId = 1}"#).unwrap();
        assert_eq!(bare[0].voice, AnswerVoice::Spoken);
    }

    #[test]
    fn the_aliases_are_the_two_witnessed_tag_irregularities() {
        // The map separator the bank's file name carries and the tag drops.
        assert_eq!(
            speech_alias_candidates(SpeechBank::PcMale, "Urias209_005PC"),
            vec!["sound/speech/male/uriasp209_005pc.mp3"]
        );
        // The `PC` suffix the tag drops.
        assert_eq!(
            speech_alias_candidates(SpeechBank::PcFemale, "sickHermit010"),
            vec!["sound/speech/female/sickhermit010pc.mp3"]
        );
        // A tag the bank carries exactly gets no alias: `darius001PC` ends in `pc` and carries no
        // `_`, so neither irregularity applies and the exact candidate stands alone.
        assert_eq!(
            speech_candidates_all(SpeechBank::PcFemale, "darius001PC"),
            vec!["sound/speech/female/darius001pc.mp3"]
        );
        assert!(speech_alias_candidates(SpeechBank::PcFemale, "   ").is_empty());
        // The null: a stem that does not start with a letter run, and one outside the attested
        // family, get no invented `p`.
        assert!(speech_alias_candidates(SpeechBank::PcFemale, "1_2pc").is_empty());
        // A tag that does not end in `pc` gets exactly the one `pc` candidate — the suffix rule
        // applies to the whole class of tags that lack it, and it adds no map separator because
        // this stem carries no `_<line>pc` family.
        assert_eq!(
            speech_alias_candidates(SpeechBank::PcFemale, "room_1"),
            vec!["sound/speech/female/room_1pc.mp3"]
        );
    }
}
