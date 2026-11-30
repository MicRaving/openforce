// SPDX-License-Identifier: GPL-3.0-or-later
//! The cutscene cue: what in the shipped game makes a cutscene start, and which file it names.
//!
//! # What the shipped data says
//!
//! **The Lua side names no cutscene file.** Over the 10,498 files of
//! `game_data/lua_sources/script/**` there is no occurrence of `.bik`, of `videos\` or of
//! `videos/`, and no quoted argument equal to one of the seven stems - and neither is there
//! one in the **33,458 compiled chunk entries** the installation's 46 archives carry, which is
//! the decisive read: a Lua 4.0 dump holds its string constants, so a script that named a
//! cutscene would carry the bytes in the chunk the game loads. The 346 maps and saves carry
//! none either. The Lua "cutscene" vocabulary is a *different* mechanism:
//! `GdsCameraHelper.lua:359` (`CreateCutScene`), `GdsActions.lua:678` (`CutSceneBegin`),
//! `:691` (`CutSceneEnd`) and `:704` (`CutSceneSay`) drive a **camera** flight with timed
//! actions, not a movie. The only place the scripts admit a Bink movie is the sound system:
//! `SndSystemInit.lua:230-232` switches to the `Movie` track when `MusicBinkRunning` is set,
//! `SndTracks.lua:38-39` declares that track, and `SndSystemInit.lua:347` (`SndTrigger`) is
//! the engine's call that carries the `_bBink` flag. The engine tells the scripts that a
//! movie is running; the scripts never start one.
//!
//! **The engine side carries the wiring, and it is a table.** The shipped `SpellForce.exe`
//! names the movies itself, in the form the VFS takes:
//!
//! | file name in the binary | what it is |
//! |---|---|
//! | `videos\intro`, `videos\intro2`, `videos\intro3` | the three campaigns' opening movies |
//! | `videos\extro`, `videos\extro2`, `videos\extro3` | the three campaigns' closing movies |
//! | `videos\credits` | the credits movie |
//! | `videos\prelude` | the "prelude" sequence slot (an add-on's opener) |
//!
//! The three-plus-three are chosen by an **id into a table**: the campaign slot, 0-based.
//! The engine reads the slot out of the menu object and selects
//! `intro` / `intro2` / `intro3` (and `extro` / `extro2` / `extro3`) from it, and the *same*
//! slot selects the campaign's folder (`map\Campaign\`, `map\Campaign2\`, `map\Campaign3\`),
//! so slot 0 is the first campaign, slot 1 the second and slot 2 the third. `credits` is a
//! **plain file name**: the trigger is the credits screen, not a slot. `prelude` is a plain
//! file name too, and **the shipped installation carries no `prelude.bik`**, so that slot is
//! refused by name here.
//!
//! # What a script can reach
//!
//! The closing movie is reached by a **condition**: the engine action `CGdsEndGame:new()`,
//! which the shipped scripts call with no parameters - so the action names no file either, and
//! the engine picks the campaign's own closing movie by slot. Its call sites are
//! `script/P115/n0.lua:743`, `script/P213/n32592_CutsceneExtro.lua:160` and `:269`,
//! `script/p32/n3028_CutsceneTheEnd.lua:176` and `script/P77/n3352.lua:82`.
//!
//! # The rule this module implements
//!
//! A trigger **either resolves to one of the seven shipped files, or is refused by name**.
//! There is no silent fallback: the engine's own selector falls back to the first campaign's
//! movie for a slot it does not know, and this module refuses that slot by name instead,
//! because a wrong campaign's cutscene is worse than a named refusal. The engine's fallback
//! is recorded in `evidence/wave-al-11-cue.md`.
//!
//! The evidence for every claim here, with the byte offsets it was read at, is in
//! `evidence/wave-al-11-cue.md`.

/// The seven cutscene files the shipped installation carries.
///
/// `docs/FORMATS.md` §11 and `sf_testkit::cutscenes`: 14 shipped paths carry 7 distinct `.bik`
/// files, and these are their stems. `credits` is the only silent one and `extro2` the only
/// 640x480 one.
pub const SHIPPED_CUTSCENE_FILES: [&str; 7] = [
    "intro", "intro2", "intro3", "extro", "extro2", "extro3", "credits",
];

/// The directory the engine looks the cutscenes up in, spelled the way the binary spells it.
pub const CUTSCENE_DIRECTORY: &str = "videos";

/// The extension the shipped files carry.
pub const CUTSCENE_EXTENSION: &str = "bik";

/// How many campaign slots the game has (the first, the second and the third campaign).
pub const CAMPAIGN_SLOT_COUNT: u8 = 3;

/// One campaign slot: the two movies the engine names for it, and where its maps live.
///
/// The slot index is the engine's own, 0-based; the same index selects the campaign's map
/// directory, so slot 0 is the first campaign, slot 1 the second and slot 2 the third.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CampaignSlot {
    /// The 0-based slot index the engine uses.
    pub slot: u8,
    /// The campaign's map directory in the installation (`Campaign`, `Campaign2`, `Campaign3`).
    pub directory: &'static str,
    /// The stem of the campaign's opening movie.
    pub intro: &'static str,
    /// The stem of the campaign's closing movie.
    pub outro: &'static str,
}

/// The three campaign slots, in the engine's order.
pub const CAMPAIGN_SLOTS: [CampaignSlot; 3] = [
    CampaignSlot {
        slot: 0,
        directory: "Campaign",
        intro: "intro",
        outro: "extro",
    },
    CampaignSlot {
        slot: 1,
        directory: "Campaign2",
        intro: "intro2",
        outro: "extro2",
    },
    CampaignSlot {
        slot: 2,
        directory: "Campaign3",
        intro: "intro3",
        outro: "extro3",
    },
];

/// The slot with this index, when the game has one.
pub fn campaign_slot(slot: u8) -> Option<CampaignSlot> {
    CAMPAIGN_SLOTS
        .iter()
        .copied()
        .find(|candidate| candidate.slot == slot)
}

/// What asks for a cutscene in the shipped game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CutsceneTrigger {
    /// The opening movie of a campaign, chosen in the main menu.
    ///
    /// The engine reads the campaign slot and picks the movie from the table.
    CampaignIntro {
        /// The 0-based campaign slot.
        slot: u8,
    },
    /// The closing movie of a campaign.
    ///
    /// Reached by the condition `CGdsEndGame`, which names no file: the engine picks the
    /// campaign's own closing movie by slot.
    CampaignOutro {
        /// The 0-based campaign slot.
        slot: u8,
    },
    /// The credits movie, played after a campaign's closing movie.
    ///
    /// A plain file name: the trigger is the screen, not a slot.
    Credits,
    /// The "prelude" sequence: the add-on campaigns' opener.
    ///
    /// A plain file name, and the shipped installation carries no `prelude.bik`, so this is
    /// refused by name until one is present.
    Prelude,
}

/// How a trigger names its file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriggerKind {
    /// The trigger names the file itself.
    FileName,
    /// The trigger is an index into the engine's campaign table.
    CampaignSlot,
}

impl CutsceneTrigger {
    /// The trigger's own identifier: the string a report can name the cue by.
    ///
    /// `campaign:1:intro`, `campaign:1:outro`, `credits`, `prelude`.
    pub fn identifier(&self) -> String {
        match *self {
            CutsceneTrigger::CampaignIntro { slot } => format!("campaign:{slot}:intro"),
            CutsceneTrigger::CampaignOutro { slot } => format!("campaign:{slot}:outro"),
            CutsceneTrigger::Credits => "credits".to_string(),
            CutsceneTrigger::Prelude => "prelude".to_string(),
        }
    }

    /// How this trigger names its file.
    pub fn kind(&self) -> TriggerKind {
        match *self {
            CutsceneTrigger::CampaignIntro { .. } | CutsceneTrigger::CampaignOutro { .. } => {
                TriggerKind::CampaignSlot
            }
            CutsceneTrigger::Credits | CutsceneTrigger::Prelude => TriggerKind::FileName,
        }
    }

    /// The file this trigger names, or the refusal that says why there is none.
    pub fn resolve(&self) -> Result<CutsceneFile, CueRefusal> {
        match *self {
            CutsceneTrigger::CampaignIntro { slot } => {
                let found = campaign_slot(slot).ok_or(CueRefusal::NoSuchCampaignSlot { slot })?;
                Ok(CutsceneFile { stem: found.intro })
            }
            CutsceneTrigger::CampaignOutro { slot } => {
                let found = campaign_slot(slot).ok_or(CueRefusal::NoSuchCampaignSlot { slot })?;
                Ok(CutsceneFile { stem: found.outro })
            }
            CutsceneTrigger::Credits => Ok(CutsceneFile { stem: "credits" }),
            CutsceneTrigger::Prelude => Err(CueRefusal::NotShipped {
                stem: "prelude",
                reason: "the shipped installation carries no prelude.bik",
            }),
        }
    }
}

/// The file a trigger names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CutsceneFile {
    /// The file's stem (`intro2`).
    pub stem: &'static str,
}

impl CutsceneFile {
    /// The path the engine opens, relative to the data root: `videos\intro2`.
    pub fn relative_path(&self) -> String {
        format!("{}\\{}", CUTSCENE_DIRECTORY, self.stem)
    }

    /// The file name as it sits in the installation: `intro2.bik`.
    pub fn file_name(&self) -> String {
        format!("{}.{}", self.stem, CUTSCENE_EXTENSION)
    }
}

/// Why a trigger names no file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CueRefusal {
    /// The campaign slot does not exist: the game has three.
    NoSuchCampaignSlot {
        /// The slot that was asked for.
        slot: u8,
    },
    /// The trigger names a file the shipped installation does not carry.
    NotShipped {
        /// The stem that was asked for.
        stem: &'static str,
        /// Why there is no file to play.
        reason: &'static str,
    },
}

impl CueRefusal {
    /// The refusal, by name: what was asked for and why it is not answered.
    pub fn message(&self) -> String {
        match *self {
            CueRefusal::NoSuchCampaignSlot { slot } => format!(
                "no such campaign slot: {slot} (the game has {CAMPAIGN_SLOT_COUNT} slots, 0..{})",
                CAMPAIGN_SLOT_COUNT.saturating_sub(1)
            ),
            CueRefusal::NotShipped { stem, reason } => format!("{stem}: {reason}"),
        }
    }
}

impl std::fmt::Display for CueRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

/// Every trigger the shipped engine has, in the order the engine's own code reaches them.
///
/// Eight triggers: three campaigns' opening movies, three campaigns' closing movies, the
/// credits and the prelude. Seven of them name a file the installation carries; the prelude
/// does not.
pub fn triggers() -> Vec<CutsceneTrigger> {
    let mut out = Vec::new();
    for slot in 0..CAMPAIGN_SLOT_COUNT {
        out.push(CutsceneTrigger::CampaignIntro { slot });
        out.push(CutsceneTrigger::CampaignOutro { slot });
    }
    out.push(CutsceneTrigger::Credits);
    out.push(CutsceneTrigger::Prelude);
    out
}

/// The triggers that name a file the shipped installation carries.
pub fn shipped_triggers() -> Vec<CutsceneTrigger> {
    triggers()
        .into_iter()
        .filter(|trigger| trigger.resolve().is_ok())
        .collect()
}

/// The stems the shipped triggers name, in trigger order.
///
/// A trigger that is refused by name is not in this list: a refused trigger names no file.
pub fn shipped_stems() -> Vec<&'static str> {
    triggers()
        .into_iter()
        .filter_map(|trigger| trigger.resolve().ok())
        .map(|file| file.stem)
        .collect()
}
